use super::syntax::parse_string;
use syn::Attribute;

fn skip_nested_value(meta: &syn::meta::ParseNestedMeta<'_>) -> syn::Result<()> {
    if meta.input.peek(syn::Token![=]) {
        let value = meta.value()?;
        let _expr: syn::Expr = value.parse()?;
    } else if meta.input.peek(syn::token::Paren) {
        let content;
        syn::parenthesized!(content in meta.input);
        let _tokens: proc_macro2::TokenStream = content.parse()?;
    }
    Ok(())
}

pub(crate) fn sqlx_rename(attrs: &[Attribute]) -> syn::Result<Option<String>> {
    let mut rename = None;
    for attribute in attrs.iter().filter(|attr| attr.path().is_ident("sqlx")) {
        attribute.parse_nested_meta(|meta| {
            if meta.path.is_ident("rename") {
                let value = parse_string(meta.value()?)?;
                if rename.replace(value).is_some() {
                    return Err(meta.error("duplicate sqlx rename"));
                }
            } else {
                skip_nested_value(&meta)?;
            }
            Ok(())
        })?;
    }
    Ok(rename)
}

pub(crate) fn has_sqlx_skip_or_default(attrs: &[Attribute]) -> syn::Result<bool> {
    let mut found = false;
    for attribute in attrs.iter().filter(|attr| attr.path().is_ident("sqlx")) {
        attribute.parse_nested_meta(|meta| {
            if meta.path.is_ident("skip") || meta.path.is_ident("default") {
                found = true;
            }
            skip_nested_value(&meta)?;
            Ok(())
        })?;
    }
    Ok(found)
}

pub(crate) fn reject_sqlx_rename_all(attrs: &[Attribute]) -> syn::Result<()> {
    for attribute in attrs.iter().filter(|attr| attr.path().is_ident("sqlx")) {
        attribute.parse_nested_meta(|meta| {
            if meta.path.is_ident("rename_all") || meta.path.is_ident("flatten") {
                return Err(
                    meta.error("sqlx rename_all/flatten is not supported by SearchEntity M1")
                );
            }
            skip_nested_value(&meta)?;
            Ok(())
        })?;
    }
    Ok(())
}

pub(crate) fn has_attribute(attrs: &[Attribute], name: &str) -> bool {
    attrs
        .iter()
        .any(|attribute| attribute.path().is_ident(name))
}

#[cfg(test)]
mod tests {
    use super::{has_attribute, has_sqlx_skip_or_default, reject_sqlx_rename_all, sqlx_rename};
    use quote::quote;
    use syn::parse::Parser;
    use syn::{Attribute, Field};

    fn field_attrs(tokens: proc_macro2::TokenStream) -> Vec<Attribute> {
        let field: Field = Field::parse_named.parse2(tokens).expect("valid field");
        field.attrs
    }

    #[test]
    fn sqlx_rename_returns_none_without_sqlx_attribute() {
        let attrs = field_attrs(quote!(name: String));
        assert_eq!(sqlx_rename(&attrs).unwrap(), None);
    }

    #[test]
    fn sqlx_rename_extracts_value() {
        let attrs = field_attrs(quote!(
            #[sqlx(rename = "user_name")]
            name: String
        ));
        assert_eq!(sqlx_rename(&attrs).unwrap().as_deref(), Some("user_name"));
    }

    #[test]
    fn sqlx_rename_ignores_unrelated_sqlx_options() {
        let attrs = field_attrs(quote!(
            #[sqlx(default)]
            name: String
        ));
        assert_eq!(sqlx_rename(&attrs).unwrap(), None);
    }

    #[test]
    fn sqlx_rename_rejects_duplicate() {
        let attrs = field_attrs(quote!(
            #[sqlx(rename = "a", rename = "b")]
            name: String
        ));
        assert!(sqlx_rename(&attrs).is_err());
    }

    #[test]
    fn sqlx_rename_rejects_duplicate_across_attributes() {
        let attrs = field_attrs(quote!(
            #[sqlx(rename = "a")]
            #[sqlx(rename = "b")]
            name: String
        ));
        assert!(sqlx_rename(&attrs).is_err());
    }

    #[test]
    fn sqlx_rename_rejects_non_string_value() {
        let attrs = field_attrs(quote!(
            #[sqlx(rename = 42)]
            name: String
        ));
        assert!(sqlx_rename(&attrs).is_err());
    }

    #[test]
    fn skip_or_default_detects_skip() {
        let attrs = field_attrs(quote!(
            #[sqlx(skip)]
            name: String
        ));
        assert!(has_sqlx_skip_or_default(&attrs).unwrap());
    }

    #[test]
    fn skip_or_default_detects_default() {
        let attrs = field_attrs(quote!(
            #[sqlx(default)]
            name: String
        ));
        assert!(has_sqlx_skip_or_default(&attrs).unwrap());
    }

    #[test]
    fn skip_or_default_false_for_plain_field() {
        let plain = field_attrs(quote!(name: String));
        assert!(!has_sqlx_skip_or_default(&plain).unwrap());
    }

    #[test]
    fn skip_or_default_ignores_value_carrying_sqlx_keys() {
        let attrs = field_attrs(quote!(
            #[sqlx(rename = "a", try_from = "i32")]
            name: String
        ));
        assert!(!has_sqlx_skip_or_default(&attrs).unwrap());

        let attrs_with_default = field_attrs(quote!(
            #[sqlx(rename = "a", default)]
            name: String
        ));
        assert!(has_sqlx_skip_or_default(&attrs_with_default).unwrap());
    }

    #[test]
    fn reject_sqlx_rename_all_passes_plain_attributes() {
        let attrs = field_attrs(quote!(
            #[sqlx(skip)]
            name: String
        ));
        assert!(reject_sqlx_rename_all(&attrs).is_ok());
    }

    #[test]
    fn reject_sqlx_rename_all_ignores_other_value_carrying_keys() {
        let attrs = field_attrs(quote!(
            #[sqlx(type_name = "user_status", rename = "a")]
            name: String
        ));
        assert!(reject_sqlx_rename_all(&attrs).is_ok());
    }

    #[test]
    fn sqlx_rename_ignores_other_value_carrying_keys() {
        let attrs = field_attrs(quote!(
            #[sqlx(try_from = "i32")]
            name: String
        ));
        assert_eq!(sqlx_rename(&attrs).unwrap(), None);

        let combined = field_attrs(quote!(
            #[sqlx(try_from = "i32", rename = "user_id")]
            name: String
        ));
        assert_eq!(sqlx_rename(&combined).unwrap().as_deref(), Some("user_id"));
    }

    #[test]
    fn reject_sqlx_rename_all_rejects_rename_all() {
        let attrs = field_attrs(quote!(
            #[sqlx(rename_all = "camelCase")]
            name: String
        ));
        assert!(reject_sqlx_rename_all(&attrs).is_err());
    }

    #[test]
    fn reject_sqlx_rename_all_rejects_flatten() {
        let attrs = field_attrs(quote!(
            #[sqlx(flatten)]
            name: String
        ));
        assert!(reject_sqlx_rename_all(&attrs).is_err());
    }

    #[test]
    fn has_attribute_matches_any_attribute() {
        let attrs = field_attrs(quote!(
            #[sqlx(skip)]
            #[serde(default)]
            name: String
        ));
        assert!(has_attribute(&attrs, "sqlx"));
        assert!(has_attribute(&attrs, "serde"));
        assert!(!has_attribute(&attrs, "search_ignore"));
    }
}
