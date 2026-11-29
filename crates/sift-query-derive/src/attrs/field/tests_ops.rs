use super::tests::{entity, parse, parse_ok};
use super::{Kind, parse_field};
use quote::quote;
use syn::Field;
use syn::parse::Parser;

#[test]
fn custom_operators_parse() {
    let config = parse_ok(quote!(
        #[search_field(custom_operators = ["soundex", "trgm"])]
        user_name: String
    ));
    assert_eq!(config.custom_operators, vec!["soundex", "trgm"]);
}

#[test]
fn custom_operators_reject_duplicates() {
    assert!(
        parse(quote!(
            #[search_field(custom_operators = ["a", "a"])]
            user_name: String
        ))
        .is_err()
    );
}

#[test]
fn custom_operators_reject_invalid_names() {
    assert!(
        parse(quote!(
            #[search_field(custom_operators = ["bad name"])]
            user_name: String
        ))
        .is_err()
    );
}

#[test]
fn custom_operators_reject_overlong_names() {
    let long = "a".repeat(65);
    let tokens = quote!(
        #[search_field(custom_operators = [#long])]
        user_name: String
    );
    assert!(parse(tokens).is_err());
}

#[test]
fn custom_operators_accept_exactly_64_bytes() {
    let exact = "a".repeat(64);
    let tokens = quote!(
        #[search_field(custom_operators = [#exact])]
        user_name: String
    );
    assert!(parse(tokens).is_ok());
}

#[test]
fn string_operators_require_string_type() {
    for op in [
        "StartWith",
        "EndWith",
        "Contain",
        "OrLike",
        "NotLike",
        "Empty",
        "NotEmpty",
    ] {
        let ident = syn::Ident::new(op, proc_macro2::Span::call_site());
        let tokens = quote!(
            #[search_field(operators = [#ident])]
            age: i64
        );
        assert!(parse(tokens).is_err(), "{op} accepted on i64");
    }
}

#[test]
fn in_list_rejected_for_bytes_and_json() {
    assert!(
        parse(quote!(
            #[search_field(operators = [Eq, InList])]
            blob: Vec<u8>
        ))
        .is_err()
    );
    assert!(parse(quote!(
        #[search_field(operators = [Eq, InList], filterable = true, custom_operators = ["jsonop"])]
        meta: Value
    ))
    .is_err());
}

#[test]
fn json_value_must_not_be_plainly_filterable() {
    assert!(parse(quote!(meta: Value)).is_err());
    let config = parse_ok(quote!(
        #[search_field(filterable = false)]
        meta: Value
    ));
    assert!(!config.filterable);
    // A custom operator also satisfies the JSON escape hatch.
    assert!(
        parse(quote!(
            #[search_field(custom_operators = ["jsonop"])]
            meta: Value
        ))
        .is_ok()
    );
}

#[test]
fn filter_only_type_with_conflicting_explicit_kind_is_rejected() {
    // The FilterOnly<T> type auto-selects the FilterOnly kind; overriding
    // it back to Scalar mismatches the type and must fail.
    assert!(
        parse(quote!(
            #[search_field(kind = Scalar)]
            #[sqlx(skip)]
            computed: FilterOnly<i64>
        ))
        .is_err()
    );
}

#[test]
fn filter_only_kind_requires_filter_only_type() {
    assert!(
        parse(quote!(
            #[search_field(kind = FilterOnly)]
            computed: i64
        ))
        .is_err()
    );
}

#[test]
fn filter_only_field_requires_sqlx_skip_or_default() {
    assert!(
        parse(quote!(
            #[search_field(kind = FilterOnly)]
            computed: FilterOnly<i64>
        ))
        .is_err()
    );
    let config = parse_ok(quote!(
        #[search_field(kind = FilterOnly)]
        #[sqlx(skip)]
        computed: FilterOnly<i64>
    ));
    assert!(matches!(config.kind, Kind::FilterOnly));
    assert_eq!(config.result_alias, None);
    assert!(!config.selectable);
}

#[test]
fn filter_only_type_is_detected_without_explicit_kind() {
    let config = parse_ok(quote!(
        #[sqlx(skip)]
        computed: FilterOnly<i64>
    ));
    assert!(matches!(config.kind, Kind::FilterOnly));
}

#[test]
fn filter_only_cannot_be_selectable() {
    assert!(
        parse(quote!(
            #[search_field(kind = FilterOnly, selectable = true)]
            #[sqlx(skip)]
            computed: FilterOnly<i64>
        ))
        .is_err()
    );
}

#[test]
fn cursor_non_null_requires_sortable_selectable_result_field() {
    assert!(
        parse(quote!(
            #[search_field(cursor_non_null)]
            name: String
        ))
        .is_err()
    );
    assert!(
        parse(quote!(
            #[search_field(cursor_non_null, sortable, selectable = false)]
            name: String
        ))
        .is_err()
    );
}

#[test]
fn computed_ordering_requires_all_three_options() {
    let base = quote!(
        #[search_field(kind = FilterOnly, sortable, sort_from = "name", sort_operator = "Eq")]
        #[sqlx(skip)]
        computed: FilterOnly<i64>
    );
    assert!(parse(base).is_err());
    let complete = quote!(
        #[search_field(
            kind = FilterOnly,
            sortable,
            sort_from = "name",
            sort_operator = "Eq",
            sort_template = "{field} {0}"
        )]
        #[sqlx(skip)]
        computed: FilterOnly<i64>
    );
    let config = parse_ok(complete);
    assert_eq!(config.sort_from.as_deref(), Some("name"));
    assert_eq!(config.sort_operator.as_deref(), Some("Eq"));
    assert_eq!(config.sort_template.as_deref(), Some("{field} {0}"));
}

#[test]
fn computed_ordering_rejected_on_non_sortable_or_non_filter_only() {
    assert!(
        parse(quote!(
            #[search_field(
                kind = FilterOnly,
                sort_from = "name",
                sort_operator = "Eq",
                sort_template = "{field} {0}"
            )]
            #[sqlx(skip)]
            computed: FilterOnly<i64>
        ))
        .is_err()
    );
    assert!(
        parse(quote!(
            #[search_field(
                sortable,
                sort_from = "name",
                sort_operator = "Eq",
                sort_template = "{field} {0}"
            )]
            computed: i64
        ))
        .is_err()
    );
}

#[test]
fn sort_template_requires_both_placeholders() {
    for template in ["{field}", "{0}", "no placeholders"] {
        let tokens = quote!(
            #[search_field(
                kind = FilterOnly,
                sortable,
                sort_from = "name",
                sort_operator = "Eq",
                sort_template = #template
            )]
            #[sqlx(skip)]
            computed: FilterOnly<i64>
        );
        assert!(parse(tokens).is_err(), "template {template:?} accepted");
    }
}

#[test]
fn sort_template_rejects_extra_placeholders() {
    let tokens = quote!(
        #[search_field(
            kind = FilterOnly,
            sortable,
            sort_from = "name",
            sort_operator = "Eq",
            sort_template = "{field} {0} {extra}"
        )]
        #[sqlx(skip)]
        computed: FilterOnly<i64>
    );
    assert!(parse(tokens).is_err());
}

#[test]
fn sort_template_rejects_forbidden_sql() {
    let tokens = quote!(
        #[search_field(
            kind = FilterOnly,
            sortable,
            sort_from = "name",
            sort_operator = "Eq",
            sort_template = "{field}; {0}"
        )]
        #[sqlx(skip)]
        computed: FilterOnly<i64>
    );
    assert!(parse(tokens).is_err());
}

#[test]
fn invalid_public_name_is_rejected() {
    assert!(
        parse(quote!(
            #[search_field(name = "2bad")]
            name: String
        ))
        .is_err()
    );
    assert!(
        parse(quote!(
            #[search_field(name = "has space")]
            name: String
        ))
        .is_err()
    );
}

#[test]
fn public_name_over_64_bytes_is_rejected() {
    let long = format!("a{}", "b".repeat(64));
    let tokens = quote!(
        #[search_field(name = #long)]
        name: String
    );
    assert!(parse(tokens).is_err());
}

#[test]
fn column_rejects_forbidden_sql_tokens() {
    assert!(
        parse(quote!(
            #[search_field(column = "name; DROP")]
            name: String
        ))
        .is_err()
    );
    assert!(
        parse(quote!(
            #[search_field(column = "name -- x")]
            name: String
        ))
        .is_err()
    );
}

#[test]
fn option_wrapped_type_unwraps_for_value_type() {
    let config = parse_ok(quote!(age: Option<i64>));
    assert!(config.value_type.to_string().contains("I64"));
}

#[test]
fn field_index_is_preserved() {
    let field: Field = Field::parse_named.parse2(quote!(name: String)).unwrap();
    let config = parse_field(&field, 7, &entity()).unwrap();
    assert_eq!(config.index, 7);
}

#[test]
fn vec_types_parse() {
    let config = parse_ok(quote!(tags: Vec<String>));
    assert!(config.value_type.to_string().contains("ArrayText"));
    let config = parse_ok(quote!(blob: Vec<u8>));
    assert!(config.value_type.to_string().contains("Bytes"));
}

#[test]
fn unsupported_type_is_rejected() {
    assert!(parse(quote!(count: u32)).is_err());
}

#[test]
fn non_search_field_attributes_are_ignored() {
    let config = parse_ok(quote!(
        #[serde(rename = "x")]
        #[doc = "docs"]
        name: String
    ));
    assert_eq!(config.public_name, "name");
}

#[test]
fn meta_tokens_embed_configuration() {
    let config = parse_ok(quote!(
        #[search_field(name = "userName", sortable)]
        user_name: String
    ));
    let tokens = config.meta_tokens().to_string();
    assert!(tokens.contains("userName"));
    assert!(tokens.contains("user_name"));
    assert!(tokens.contains("sortable : true"));
    assert!(tokens.contains("FieldId"));
}

#[test]
fn string_operator_on_option_string_is_accepted() {
    // Option<String> unwraps to String before the operator/type checks run.
    let config = parse_ok(quote!(
        #[search_field(operators = [Eq, Contain])]
        name: Option<String>
    ));
    assert_eq!(config.operators.len(), 2);
}
