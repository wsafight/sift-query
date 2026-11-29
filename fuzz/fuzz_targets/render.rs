#![no_main]
//! Fuzzes the portable SQL renderers (MySQL and SQLite dialects) over
//! arbitrary request parameters. Beyond crash coverage, the target asserts
//! the central renderer invariant: user-supplied scalar values never appear
//! inline in the generated SQL — they travel exclusively through binds.
use libfuzzer_sys::fuzz_target;
use sift_query_core::*;
use sift_query_sqlx_common::{Dialect, Renderer};

static FIELDS: &[FieldMeta] = &[
    FieldMeta {
        id: FieldId(0),
        public_name: "id",
        column: "t.id",
        result_alias: Some("id"),
        value_type: ValueType::I64,
        kind: FieldKind::Scalar,
        filterable: true,
        selectable: true,
        sortable: true,
        operators: OperatorSet(&[
            Operator::Eq,
            Operator::InList,
            Operator::NotIn,
            Operator::Between,
            Operator::NotBetween,
        ]),
    },
    FieldMeta {
        id: FieldId(1),
        public_name: "name",
        column: "t.name",
        result_alias: Some("name"),
        value_type: ValueType::Text,
        kind: FieldKind::Scalar,
        filterable: true,
        selectable: true,
        sortable: false,
        operators: OperatorSet(&[
            Operator::Eq,
            Operator::StartWith,
            Operator::EndWith,
            Operator::Contain,
            Operator::OrLike,
            Operator::NotLike,
            Operator::Empty,
            Operator::NotEmpty,
        ]),
    },
    FieldMeta {
        id: FieldId(2),
        public_name: "score",
        column: "t.score",
        result_alias: Some("score"),
        value_type: ValueType::I32,
        kind: FieldKind::Scalar,
        filterable: true,
        selectable: true,
        sortable: false,
        operators: OperatorSet(&[Operator::Eq, Operator::Ge, Operator::Le]),
    },
];
static ORDER: &[OrderMeta] = &[OrderMeta {
    field: FieldId(0),
    direction: SortOrder::Asc,
}];
static META: EntityMeta = EntityMeta {
    entity_name: "RenderFuzz",
    from: "items t",
    base_where: None,
    fixed_having: None,
    distinct: false,
    fields: FIELDS,
    default_order: ORDER,
    stable_order: ORDER,
    limits: EntityLimits {
        max_page_size: 100,
        max_offset: 20_000,
        timeout_ms: 5_000,
    },
    schema_fingerprint: 42,
};

pub struct RenderEntity;
impl SearchEntity for RenderEntity {
    const META: &'static EntityMeta = &META;
}

/// Collects every raw parameter value that is long enough to be a meaningful
/// injection probe. Values composed purely of uppercase SQL-keyword characters
/// (like `ORDER BY` or `GROUP BY`) legitimately collide with rendered keyword
/// sequences, so they cannot distinguish an inlining bug from valid SQL and
/// are excluded; short values collide with keywords for the same reason.
fn probe_values(raw: &RawParams) -> Vec<String> {
    raw.entries()
        .iter()
        .map(|(_, value)| value)
        .filter(|value| {
            value.len() >= 8
                && !value
                    .bytes()
                    .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b' ' || byte == b'_')
        })
        .cloned()
        .collect()
}

fuzz_target!(|data: &str| {
    let Ok(raw) = RawParams::parse(data) else {
        return;
    };
    let policy = QueryPolicy::default();
    let Ok(query) = ParamParser::new(&policy)
        .unwrap()
        .parse::<RenderEntity>(&raw)
    else {
        return;
    };
    let scope = ServerScope::unrestricted();
    let probes = probe_values(&raw);
    for target in [QueryTarget::TypedPage, QueryTarget::MapPage] {
        let Ok(plan) = QueryPlan::new(&query, &scope, target) else {
            continue;
        };
        for dialect in [Dialect::MySql, Dialect::Sqlite] {
            let renderer = Renderer::new(dialect);
            if let Ok(rendered) = renderer.render_list(&plan) {
                assert!(
                    !rendered.sql.contains('\0'),
                    "rendered SQL contains a NUL byte"
                );
                for probe in &probes {
                    assert!(
                        !rendered.sql.contains(probe.as_str()),
                        "user value {probe:?} inlined into SQL: {}",
                        rendered.sql
                    );
                }
            }
            if let Ok(rendered) = renderer.render_count(&plan) {
                for probe in &probes {
                    assert!(
                        !rendered.sql.contains(probe.as_str()),
                        "user value {probe:?} inlined into count SQL: {}",
                        rendered.sql
                    );
                }
            }
        }
    }
});
