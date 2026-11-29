use super::{Kind, operator_tokens, parse_field};
use crate::attrs::EntityConfig;
use quote::quote;
use syn::Field;
use syn::parse::Parser;

pub(super) fn entity() -> EntityConfig {
    EntityConfig {
        from: "user".to_owned(),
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
    }
}

pub(super) fn entity_with(case: &str, prefix: &str) -> EntityConfig {
    let mut config = entity();
    config.column_case = case.to_owned();
    config.column_prefix = prefix.to_owned();
    config
}

pub(super) fn parse(tokens: proc_macro2::TokenStream) -> syn::Result<super::FieldConfig> {
    let field: Field = Field::parse_named
        .parse2(tokens)
        .expect("valid field syntax");
    parse_field(&field, 0, &entity())
}

pub(super) fn parse_ok(tokens: proc_macro2::TokenStream) -> super::FieldConfig {
    parse(tokens).expect("field should parse")
}

#[test]
fn plain_field_defaults() {
    let config = parse_ok(quote!(user_name: String));
    assert_eq!(config.public_name, "user_name");
    assert_eq!(config.column, "user_name");
    assert_eq!(config.result_alias.as_deref(), Some("user_name"));
    assert!(matches!(config.kind, Kind::Scalar));
    assert!(config.filterable);
    assert!(config.selectable);
    assert!(!config.sortable);
    assert!(!config.cursor_non_null);
    assert_eq!(config.operators.len(), 1);
    assert!(config.operators[0].to_string().contains("Eq"));
    assert_eq!(config.codec, None);
    assert_eq!(config.label, None);
    assert_eq!(config.custom_operators, Vec::<String>::new());
    assert_eq!(config.const_ident.to_string(), "USER_NAME");
}

#[test]
fn camel_case_field_names_convert_to_snake_column() {
    let config = parse_ok(quote!(userName: String));
    assert_eq!(config.public_name, "userName");
    assert_eq!(config.column, "user_name");
}

#[test]
fn raw_identifier_prefix_is_stripped() {
    let field: Field = Field::parse_named
        .parse2(quote!(r#type: String))
        .expect("valid field");
    let config = parse_field(&field, 0, &entity()).unwrap();
    assert_eq!(config.public_name, "type");
    assert_eq!(config.column, "type");
    assert_eq!(config.const_ident.to_string(), "TYPE");
}

#[test]
fn column_case_upper_snake() {
    let field: Field = Field::parse_named.parse2(quote!(userName: String)).unwrap();
    let config = parse_field(&field, 0, &entity_with("upper_snake", "")).unwrap();
    assert_eq!(config.column, "USER_NAME");
}

#[test]
fn column_case_verbatim_keeps_name() {
    let field: Field = Field::parse_named.parse2(quote!(userName: String)).unwrap();
    let config = parse_field(&field, 0, &entity_with("verbatim", "")).unwrap();
    assert_eq!(config.column, "userName");
}

#[test]
fn column_prefix_is_prepended() {
    let field: Field = Field::parse_named.parse2(quote!(name: String)).unwrap();
    let config = parse_field(&field, 0, &entity_with("snake", "u.")).unwrap();
    assert_eq!(config.column, "u.name");
}

#[test]
fn name_override_sets_public_name_only() {
    let config = parse_ok(quote!(
        #[search_field(name = "userName")]
        user_name: String
    ));
    assert_eq!(config.public_name, "userName");
    assert_eq!(config.column, "user_name");
}

#[test]
fn column_override_replaces_derived_column() {
    let config = parse_ok(quote!(
        #[search_field(column = "users.display_name")]
        user_name: String
    ));
    assert_eq!(config.column, "users.display_name");
}

#[test]
fn explicit_result_alias_is_used() {
    let config = parse_ok(quote!(
        #[search_field(result_alias = "displayName")]
        user_name: String
    ));
    assert_eq!(config.result_alias.as_deref(), Some("displayName"));
}

#[test]
fn sqlx_rename_supplies_result_alias() {
    let config = parse_ok(quote!(
        #[sqlx(rename = "userName")]
        user_name: String
    ));
    assert_eq!(config.result_alias.as_deref(), Some("userName"));
}

#[test]
fn matching_alias_and_sqlx_rename_is_accepted() {
    let config = parse_ok(quote!(
        #[search_field(result_alias = "userName")]
        #[sqlx(rename = "userName")]
        user_name: String
    ));
    assert_eq!(config.result_alias.as_deref(), Some("userName"));
}

#[test]
fn conflicting_alias_and_sqlx_rename_is_rejected() {
    assert!(
        parse(quote!(
            #[search_field(result_alias = "a")]
            #[sqlx(rename = "b")]
            user_name: String
        ))
        .is_err()
    );
}

#[test]
fn bare_boolean_flags_enable_capabilities() {
    let config = parse_ok(quote!(
        #[search_field(sortable, cursor_non_null)]
        user_name: String
    ));
    assert!(config.sortable);
    assert!(config.cursor_non_null);
}

#[test]
fn boolean_flags_accept_explicit_values() {
    let config = parse_ok(quote!(
        #[search_field(filterable = false, selectable = false, sortable = true)]
        user_name: String
    ));
    assert!(!config.filterable);
    assert!(!config.selectable);
    assert!(config.sortable);
}

#[test]
fn boolean_flags_reject_non_bool_values() {
    assert!(
        parse(quote!(
            #[search_field(sortable = 1)]
            user_name: String
        ))
        .is_err()
    );
}

#[test]
fn kind_variants_parse() {
    for (name, expected) in [
        ("Scalar", Kind::Scalar),
        ("GroupKey", Kind::GroupKey),
        ("Aggregate", Kind::Aggregate),
    ] {
        let ident = syn::Ident::new(name, proc_macro2::Span::call_site());
        let config = parse_ok(quote!(
            #[search_field(kind = #ident)]
            total: i64
        ));
        assert!(
            std::mem::discriminant(&config.kind) == std::mem::discriminant(&expected),
            "kind {name}"
        );
    }
}

#[test]
fn kind_names_are_case_sensitive() {
    assert!(
        parse(quote!(
            #[search_field(kind = scalar)]
            total: i64
        ))
        .is_err()
    );
}

#[test]
fn unknown_field_option_is_rejected() {
    assert!(
        parse(quote!(
            #[search_field(bogus = "x")]
            user_name: String
        ))
        .is_err()
    );
}

#[test]
fn operators_override_default_eq() {
    let config = parse_ok(quote!(
        #[search_field(operators = [Eq, Gt, InList])]
        age: i64
    ));
    assert_eq!(config.operators.len(), 3);
    let joined = config
        .operators
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(" ");
    assert!(joined.contains("Eq"));
    assert!(joined.contains("Gt"));
    assert!(joined.contains("InList"));
}

#[test]
fn operators_preserve_declaration_order() {
    let config = parse_ok(quote!(
        #[search_field(operators = [Ne, Eq])]
        age: i64
    ));
    assert!(config.operators[0].to_string().contains("Ne"));
    assert!(config.operators[1].to_string().contains("Eq"));
}

#[test]
fn operator_names_are_case_sensitive() {
    assert!(
        parse(quote!(
            #[search_field(operators = [eq])]
            age: i64
        ))
        .is_err()
    );
    assert!(
        parse(quote!(
            #[search_field(operators = [EQ])]
            age: i64
        ))
        .is_err()
    );
}

#[test]
fn all_operator_names_accepted() {
    let names = [
        "Eq",
        "Ne",
        "Gt",
        "Ge",
        "Lt",
        "Le",
        "Between",
        "NotBetween",
        "InList",
        "NotIn",
        "IsNull",
        "NotNull",
        "AlwaysTrue",
        "AlwaysFalse",
    ];
    for name in names {
        let ident = syn::Ident::new(name, proc_macro2::Span::call_site());
        let tokens = quote!(
            #[search_field(operators = [#ident])]
            age: i64
        );
        assert!(parse(tokens).is_ok(), "operator {name} rejected");
    }
    let string_ops = [
        "Empty",
        "NotEmpty",
        "StartWith",
        "EndWith",
        "Contain",
        "OrLike",
        "NotLike",
    ];
    for name in string_ops {
        let ident = syn::Ident::new(name, proc_macro2::Span::call_site());
        let tokens = quote!(
            #[search_field(operators = [#ident])]
            title: String
        );
        assert!(parse(tokens).is_ok(), "operator {name} rejected");
    }
}

#[test]
fn qualified_operator_paths_use_last_segment() {
    let config = parse_ok(quote!(
        #[search_field(operators = [ops::Gt])]
        age: i64
    ));
    assert!(config.operators[0].to_string().contains("Gt"));
}

#[test]
fn operator_tokens_unknown_name() {
    assert!(operator_tokens("Nope", proc_macro2::Span::call_site()).is_err());
}

#[test]
fn codec_must_be_valid_and_unique() {
    let config = parse_ok(quote!(
        #[search_field(codec = "json")]
        meta: i64
    ));
    assert_eq!(config.codec.as_deref(), Some("json"));
    assert!(
        parse(quote!(
            #[search_field(codec = "not valid")]
            meta: i64
        ))
        .is_err()
    );
    assert!(
        parse(quote!(
            #[search_field(codec = "a", codec = "b")]
            meta: i64
        ))
        .is_err()
    );
}

#[test]
fn label_must_be_valid_and_unique() {
    let config = parse_ok(quote!(
        #[search_field(label = "title")]
        user_name: String
    ));
    assert_eq!(config.label.as_deref(), Some("title"));
    assert!(
        parse(quote!(
            #[search_field(label = "a", label = "b")]
            user_name: String
        ))
        .is_err()
    );
}

#[test]
fn label_requires_selectable_field() {
    assert!(
        parse(quote!(
            #[search_field(label = "title", selectable = false)]
            user_name: String
        ))
        .is_err()
    );
}
