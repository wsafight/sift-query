use super::syntax::parse_string;
use crate::naming::to_snake_case;
use syn::{Attribute, Ident, LitBool, LitInt, LitStr, Token};

pub(crate) const DEFAULT_CONTROL_NAMES: &[&str] = &[
    "page",
    "size",
    "offset",
    "sort",
    "order",
    "orderBy",
    "gexpr",
    "onlySelect",
    "selectExclude",
];

pub(crate) struct EntityConfig {
    pub(crate) from: String,
    pub(crate) joins: Vec<String>,
    pub(crate) base_where: Option<String>,
    pub(crate) fixed_having: Option<String>,
    pub(crate) distinct: bool,
    pub(crate) default_order: Option<String>,
    pub(crate) stable_order: Option<String>,
    pub(crate) max_page_size: u32,
    pub(crate) max_offset: u64,
    pub(crate) timeout_ms: u64,
    pub(crate) column_prefix: String,
    pub(crate) column_case: String,
}

pub(crate) fn parse_entity_config(attrs: &[Attribute], ident: &Ident) -> syn::Result<EntityConfig> {
    let mut config = EntityConfig {
        from: to_snake_case(&ident.to_string()),
        joins: Vec::new(),
        base_where: None,
        fixed_having: None,
        distinct: false,
        default_order: None,
        stable_order: None,
        max_page_size: 100,
        max_offset: 20_000,
        timeout_ms: 5_000,
        column_prefix: String::new(),
        column_case: "snake".to_owned(),
    };
    let mut explicit_from = false;
    let mut table_prefix = String::new();
    let mut strip_suffix = String::new();
    for attribute in attrs
        .iter()
        .filter(|attr| attr.path().is_ident("search_entity"))
    {
        attribute.parse_nested_meta(|meta| {
            if meta.path.is_ident("from") {
                config.from = parse_string(meta.value()?)?;
                explicit_from = true;
            } else if meta.path.is_ident("joins") {
                let input = meta.value()?;
                let content;
                syn::bracketed!(content in input);
                let joins =
                    syn::punctuated::Punctuated::<LitStr, Token![,]>::parse_terminated(&content)?;
                for join in joins {
                    let value = join.value();
                    let upper = value.trim_start().to_ascii_uppercase();
                    if ![
                        "JOIN ",
                        "INNER JOIN ",
                        "LEFT JOIN ",
                        "LEFT OUTER JOIN ",
                        "RIGHT JOIN ",
                        "RIGHT OUTER JOIN ",
                        "FULL JOIN ",
                        "FULL OUTER JOIN ",
                        "CROSS JOIN ",
                    ]
                    .iter()
                    .any(|prefix| upper.starts_with(prefix))
                    {
                        return Err(
                            meta.error("joins entries must start with a server-owned JOIN variant")
                        );
                    }
                    config.joins.push(value);
                }
            } else if meta.path.is_ident("table_prefix") {
                table_prefix = parse_string(meta.value()?)?;
            } else if meta.path.is_ident("strip_suffix") {
                strip_suffix = parse_string(meta.value()?)?;
            } else if meta.path.is_ident("column_prefix") {
                config.column_prefix = parse_string(meta.value()?)?;
            } else if meta.path.is_ident("column_case") {
                config.column_case = parse_string(meta.value()?)?;
                if !matches!(
                    config.column_case.as_str(),
                    "snake" | "upper_snake" | "verbatim"
                ) {
                    return Err(meta.error("column_case must be snake, upper_snake or verbatim"));
                }
            } else if meta.path.is_ident("base_where") {
                config.base_where = Some(parse_string(meta.value()?)?);
            } else if meta.path.is_ident("fixed_having") {
                config.fixed_having = Some(parse_string(meta.value()?)?);
            } else if meta.path.is_ident("distinct") {
                config.distinct = if meta.input.peek(Token![=]) {
                    meta.value()?.parse::<LitBool>()?.value
                } else {
                    true
                };
            } else if meta.path.is_ident("default_order") {
                config.default_order = Some(parse_string(meta.value()?)?);
            } else if meta.path.is_ident("stable_order") {
                config.stable_order = Some(parse_string(meta.value()?)?);
            } else if meta.path.is_ident("max_page_size") {
                config.max_page_size = meta.value()?.parse::<LitInt>()?.base10_parse()?;
            } else if meta.path.is_ident("max_offset") {
                config.max_offset = meta.value()?.parse::<LitInt>()?.base10_parse()?;
            } else if meta.path.is_ident("timeout_ms") {
                config.timeout_ms = meta.value()?.parse::<LitInt>()?.base10_parse()?;
            } else if meta.path.is_ident("group_by") {
                return Err(
                    meta.error("group_by was removed in v0.4; mark fields with kind = GroupKey")
                );
            } else {
                return Err(meta.error("unknown search_entity option"));
            }
            Ok(())
        })?;
    }
    if !explicit_from {
        let name = ident.to_string();
        let name = if strip_suffix.is_empty() {
            name.as_str()
        } else {
            name.strip_suffix(&strip_suffix).unwrap_or(&name)
        };
        config.from = format!("{table_prefix}{}", to_snake_case(name));
    }
    if !config.joins.is_empty() {
        config.from.push(' ');
        config.from.push_str(&config.joins.join(" "));
    }
    Ok(config)
}

#[cfg(test)]
mod tests {
    use super::parse_entity_config;
    use quote::quote;
    use syn::DeriveInput;

    fn config_for(tokens: proc_macro2::TokenStream) -> syn::Result<super::EntityConfig> {
        let input: DeriveInput = syn::parse2(tokens).expect("valid struct input");
        parse_entity_config(&input.attrs, &input.ident)
    }

    fn bare_struct(name: &str) -> proc_macro2::TokenStream {
        let ident = syn::Ident::new(name, proc_macro2::Span::call_site());
        quote!(struct #ident {})
    }

    #[test]
    fn defaults_derive_table_from_struct_name() {
        let config = config_for(bare_struct("UserAccount")).unwrap();
        assert_eq!(config.from, "user_account");
        assert_eq!(config.joins, Vec::<String>::new());
        assert!(config.base_where.is_none());
        assert!(config.fixed_having.is_none());
        assert!(!config.distinct);
        assert_eq!(config.default_order, None);
        assert_eq!(config.stable_order, None);
        assert_eq!(config.max_page_size, 100);
        assert_eq!(config.max_offset, 20_000);
        assert_eq!(config.timeout_ms, 5_000);
        assert_eq!(config.column_prefix, "");
        assert_eq!(config.column_case, "snake");
    }

    #[test]
    fn explicit_from_overrides_derived_table_name() {
        let config = config_for(quote!(
            #[search_entity(from = "custom_table")]
            struct UserAccount {}
        ))
        .unwrap();
        assert_eq!(config.from, "custom_table");
    }

    #[test]
    fn table_prefix_applies_to_derived_name() {
        let config = config_for(quote!(
            #[search_entity(table_prefix = "app_")]
            struct User {}
        ))
        .unwrap();
        assert_eq!(config.from, "app_user");
    }

    #[test]
    fn strip_suffix_removes_suffix_before_deriving() {
        let config = config_for(quote!(
            #[search_entity(strip_suffix = "Row")]
            struct UserRow {}
        ))
        .unwrap();
        assert_eq!(config.from, "user");
    }

    #[test]
    fn strip_suffix_is_ignored_when_absent_in_name() {
        let config = config_for(quote!(
            #[search_entity(strip_suffix = "Entity")]
            struct User {}
        ))
        .unwrap();
        assert_eq!(config.from, "user");
    }

    #[test]
    fn table_prefix_and_strip_suffix_combine() {
        let config = config_for(quote!(
            #[search_entity(table_prefix = "t_", strip_suffix = "Row")]
            struct UserRow {}
        ))
        .unwrap();
        assert_eq!(config.from, "t_user");
    }

    #[test]
    fn explicit_from_ignores_prefix_and_suffix() {
        let config = config_for(quote!(
            #[search_entity(from = "exact", table_prefix = "t_", strip_suffix = "Row")]
            struct UserRow {}
        ))
        .unwrap();
        assert_eq!(config.from, "exact");
    }

    #[test]
    fn accepts_all_supported_join_variants() {
        let config = config_for(quote!(
            #[search_entity(joins = [
                "JOIN a ON a.id = t.id",
                "INNER JOIN b ON b.id = t.id",
                "LEFT JOIN c ON c.id = t.id",
                "LEFT OUTER JOIN d ON d.id = t.id",
                "RIGHT JOIN e ON e.id = t.id",
                "RIGHT OUTER JOIN f ON f.id = t.id",
                "FULL JOIN g ON g.id = t.id",
                "FULL OUTER JOIN h ON h.id = t.id",
                "CROSS JOIN i",
            ])]
            struct User {}
        ))
        .unwrap();
        assert_eq!(config.joins.len(), 9);
        assert!(config.from.starts_with("user "));
        assert!(config.from.contains("CROSS JOIN i"));
    }

    #[test]
    fn join_matching_is_case_insensitive() {
        let config = config_for(quote!(
            #[search_entity(joins = ["left join a ON a.id = t.id"])]
            struct User {}
        ))
        .unwrap();
        assert_eq!(config.joins.len(), 1);
    }

    #[test]
    fn join_matching_ignores_leading_whitespace() {
        let config = config_for(quote!(
            #[search_entity(joins = ["   JOIN a ON a.id = t.id"])]
            struct User {}
        ))
        .unwrap();
        assert_eq!(config.joins.len(), 1);
    }

    #[test]
    fn rejects_non_join_fragments() {
        assert!(
            config_for(quote!(
                #[search_entity(joins = ["WHERE x = 1"])]
                struct User {}
            ))
            .is_err()
        );
        assert!(
            config_for(quote!(
                #[search_entity(joins = [""])]
                struct User {}
            ))
            .is_err()
        );
        // Prefix alone is not enough: "JOINED" does not start with "JOIN ".
        assert!(
            config_for(quote!(
                #[search_entity(joins = ["JOINED a ON a.id = t.id"])]
                struct User {}
            ))
            .is_err()
        );
    }

    #[test]
    fn bare_distinct_flag_means_true() {
        let config = config_for(quote!(
            #[search_entity(distinct)]
            struct User {}
        ))
        .unwrap();
        assert!(config.distinct);
    }

    #[test]
    fn distinct_accepts_explicit_bool() {
        let config = config_for(quote!(
            #[search_entity(distinct = false)]
            struct User {}
        ))
        .unwrap();
        assert!(!config.distinct);
    }

    #[test]
    fn numeric_limits_parse() {
        let config = config_for(quote!(
            #[search_entity(max_page_size = 500, max_offset = 100_000, timeout_ms = 2500)]
            struct User {}
        ))
        .unwrap();
        assert_eq!(config.max_page_size, 500);
        assert_eq!(config.max_offset, 100_000);
        assert_eq!(config.timeout_ms, 2500);
    }

    #[test]
    fn string_options_parse() {
        let config = config_for(quote!(
            #[search_entity(
                base_where = "u.active = 1",
                fixed_having = "COUNT(*) > 0",
                default_order = "id:asc",
                stable_order = "id:asc",
                column_prefix = "u.",
                column_case = "upper_snake"
            )]
            struct User {}
        ))
        .unwrap();
        assert_eq!(config.base_where.as_deref(), Some("u.active = 1"));
        assert_eq!(config.fixed_having.as_deref(), Some("COUNT(*) > 0"));
        assert_eq!(config.default_order.as_deref(), Some("id:asc"));
        assert_eq!(config.stable_order.as_deref(), Some("id:asc"));
        assert_eq!(config.column_prefix, "u.");
        assert_eq!(config.column_case, "upper_snake");
    }

    #[test]
    fn accepts_all_column_case_values() {
        for case in ["snake", "upper_snake", "verbatim"] {
            let tokens = quote!(
                #[search_entity(column_case = #case)]
                struct User {}
            );
            assert!(config_for(tokens).is_ok(), "column_case {case} rejected");
        }
    }

    #[test]
    fn rejects_unknown_column_case() {
        assert!(
            config_for(quote!(
                #[search_entity(column_case = "camel")]
                struct User {}
            ))
            .is_err()
        );
    }

    #[test]
    fn group_by_is_removed_with_migration_hint() {
        let error = config_for(quote!(
            #[search_entity(group_by = "x")]
            struct User {}
        ))
        .map(|_| ())
        .unwrap_err();
        assert!(error.to_string().contains("removed in v0.4"));
    }

    #[test]
    fn non_search_entity_attributes_are_ignored() {
        let config = config_for(quote!(
            #[derive(Clone)]
            #[serde(rename_all = "camelCase")]
            struct User {}
        ))
        .unwrap();
        assert_eq!(config.from, "user");
    }

    #[test]
    fn multiple_search_entity_attributes_accumulate() {
        let config = config_for(quote!(
            #[search_entity(table_prefix = "app_")]
            #[search_entity(max_page_size = 50)]
            struct User {}
        ))
        .unwrap();
        assert_eq!(config.from, "app_user");
        assert_eq!(config.max_page_size, 50);
    }
}
