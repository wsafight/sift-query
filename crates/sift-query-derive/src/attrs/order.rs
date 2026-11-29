use super::FieldConfig;
use proc_macro2::TokenStream as TokenStream2;
use quote::quote;
use std::collections::{BTreeMap, BTreeSet};

pub(crate) fn parse_order_list(
    input: Option<&str>,
    label: &str,
    fields: &BTreeMap<String, &FieldConfig>,
    span: proc_macro2::Span,
) -> syn::Result<Vec<(u16, bool)>> {
    let Some(input) = input else {
        return Ok(Vec::new());
    };
    if input.is_empty() {
        return Err(syn::Error::new(span, format!("{label} cannot be empty")));
    }
    let mut output = Vec::new();
    let mut seen = BTreeSet::new();
    for item in input.split(',') {
        let (name, direction) = item.split_once(':').ok_or_else(|| {
            syn::Error::new(span, format!("{label} item {item} has no direction"))
        })?;
        let field = fields.get(name).ok_or_else(|| {
            syn::Error::new(span, format!("{label} references unknown field {name}"))
        })?;
        if !field.sortable {
            return Err(syn::Error::new(
                span,
                format!("{label} field {name} is not sortable"),
            ));
        }
        if !seen.insert(name) {
            return Err(syn::Error::new(
                span,
                format!("{label} contains duplicate field {name}"),
            ));
        }
        let ascending = match direction {
            "asc" => true,
            "desc" => false,
            _ => {
                return Err(syn::Error::new(
                    span,
                    format!("{label} has invalid direction {direction}"),
                ));
            }
        };
        output.push((field.index, ascending));
    }
    Ok(output)
}

pub(crate) fn order_tokens(order: &[(u16, bool)]) -> Vec<TokenStream2> {
    order
        .iter()
        .map(|(field, ascending)| {
            let direction = if *ascending {
                quote!(::sift_query::__private::SortOrder::Asc)
            } else {
                quote!(::sift_query::__private::SortOrder::Desc)
            };
            quote! {
                ::sift_query::__private::OrderMeta {
                    field: ::sift_query::__private::FieldId(#field),
                    direction: #direction,
                }
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{order_tokens, parse_order_list};
    use crate::attrs::{FieldConfig, Kind};
    use quote::quote;
    use std::collections::BTreeMap;

    fn field(index: u16, sortable: bool) -> FieldConfig {
        FieldConfig {
            index,
            ident: syn::Ident::new(&format!("field{index}"), proc_macro2::Span::call_site()),
            const_ident: syn::Ident::new(
                &format!("FIELD{index}"),
                proc_macro2::Span::call_site(),
            ),
            public_name: format!("field{index}"),
            column: format!("col{index}"),
            result_alias: None,
            value_type: quote!(),
            rust_value_type: syn::parse_str("i64").unwrap(),
            kind: Kind::Scalar,
            filterable: true,
            selectable: true,
            sortable,
            cursor_non_null: false,
            operators: Vec::new(),
            codec: None,
            label: None,
            sort_from: None,
            sort_operator: None,
            sort_template: None,
            custom_operators: Vec::new(),
        }
    }

    fn fields(entries: &[(&str, u16, bool)]) -> BTreeMap<String, FieldConfig> {
        entries
            .iter()
            .map(|(name, index, sortable)| ((*name).to_owned(), field(*index, *sortable)))
            .collect()
    }

    fn parse(
        input: Option<&str>,
        fields: &BTreeMap<String, FieldConfig>,
    ) -> syn::Result<Vec<(u16, bool)>> {
        let refs = fields.iter().map(|(k, v)| (k.clone(), v)).collect();
        parse_order_list(input, "test_order", &refs, proc_macro2::Span::call_site())
    }

    #[test]
    fn none_input_produces_empty_order() {
        let fields = fields(&[("id", 0, true)]);
        assert_eq!(parse(None, &fields).unwrap(), Vec::<(u16, bool)>::new());
    }

    #[test]
    fn empty_string_is_rejected() {
        let fields = fields(&[("id", 0, true)]);
        assert!(parse(Some(""), &fields).is_err());
    }

    #[test]
    fn single_ascending_entry() {
        let fields = fields(&[("id", 3, true)]);
        assert_eq!(parse(Some("id:asc"), &fields).unwrap(), vec![(3, true)]);
    }

    #[test]
    fn single_descending_entry() {
        let fields = fields(&[("id", 3, true)]);
        assert_eq!(parse(Some("id:desc"), &fields).unwrap(), vec![(3, false)]);
    }

    #[test]
    fn multiple_entries_preserve_input_order() {
        let fields = fields(&[("id", 0, true), ("name", 1, true), ("age", 2, true)]);
        assert_eq!(
            parse(Some("name:desc,id:asc,age:desc"), &fields).unwrap(),
            vec![(1, false), (0, true), (2, false)]
        );
    }

    #[test]
    fn missing_direction_is_rejected() {
        let fields = fields(&[("id", 0, true)]);
        let error = parse(Some("id"), &fields).unwrap_err();
        assert!(error.to_string().contains("no direction"));
    }

    #[test]
    fn unknown_direction_is_rejected() {
        let fields = fields(&[("id", 0, true)]);
        let error = parse(Some("id:up"), &fields).unwrap_err();
        assert!(error.to_string().contains("invalid direction"));
    }

    #[test]
    fn direction_is_case_sensitive() {
        let fields = fields(&[("id", 0, true)]);
        assert!(parse(Some("id:ASC"), &fields).is_err());
        assert!(parse(Some("id:Asc"), &fields).is_err());
    }

    #[test]
    fn unknown_field_is_rejected() {
        let fields = fields(&[("id", 0, true)]);
        let error = parse(Some("missing:asc"), &fields).unwrap_err();
        assert!(error.to_string().contains("unknown field missing"));
    }

    #[test]
    fn unsortable_field_is_rejected() {
        let fields = fields(&[("id", 0, false)]);
        let error = parse(Some("id:asc"), &fields).unwrap_err();
        assert!(error.to_string().contains("not sortable"));
    }

    #[test]
    fn duplicate_field_is_rejected() {
        let fields = fields(&[("id", 0, true)]);
        let error = parse(Some("id:asc,id:desc"), &fields).unwrap_err();
        assert!(error.to_string().contains("duplicate field id"));
    }

    #[test]
    fn label_appears_in_error_messages() {
        let fields = fields(&[("id", 0, true)]);
        let error = parse(Some(""), &fields).unwrap_err();
        assert!(error.to_string().contains("test_order"));
    }

    #[test]
    fn order_tokens_emit_field_id_and_direction() {
        let tokens = order_tokens(&[(2, true), (5, false)]);
        assert_eq!(tokens.len(), 2);
        let first = tokens[0].to_string();
        assert!(first.contains("FieldId"));
        assert!(first.contains('2'));
        assert!(first.contains("SortOrder :: Asc"));
        let second = tokens[1].to_string();
        assert!(second.contains('5'));
        assert!(second.contains("SortOrder :: Desc"));
    }

    #[test]
    fn order_tokens_empty_input() {
        assert!(order_tokens(&[]).is_empty());
    }
}
