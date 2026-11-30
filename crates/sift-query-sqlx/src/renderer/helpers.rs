use std::fmt::Write;

use sift_query_core::{
    FieldId, FieldKind, PagingMode, QueryPlan, ScalarValue, SearchEntity, SortOrder, TypedList,
    ValueType,
};

use super::{
    PgBindValue, QueryShapeId, RenderError, RenderedPgQuery, render_arena_into, render_cursor,
    types,
};

pub(super) fn is_time_value_type(value_type: ValueType) -> bool {
    match value_type {
        #[cfg(feature = "chrono")]
        ValueType::Date | ValueType::DateTime | ValueType::Timestamp => true,
        _ => false,
    }
}

pub(super) fn render_order<E: SearchEntity>(
    plan: &QueryPlan<E>,
    state: &mut RenderState,
    sql: &mut String,
) -> Result<(), RenderError> {
    let effective_order = plan.effective_order();
    if effective_order.is_empty() {
        return Ok(());
    }
    sql.push_str(" ORDER BY ");
    for (index, order) in effective_order.iter().enumerate() {
        if index > 0 {
            sql.push_str(", ");
        }
        let field = plan
            .meta
            .field(order.field)
            .ok_or(RenderError::UnknownField(order.field.0))?;
        if let Some(config) = E::condition_order(order.field) {
            let value = plan
                .condition_order_value(order.field)
                .map_err(|error| RenderError::InvalidCondition(error.to_string()))?
                .ok_or_else(|| RenderError::InvalidCondition("missing order input".to_owned()))?;
            let placeholder = format!(
                "{}::{}",
                state.bind(value.clone()),
                types::bind_type(value.value_type())?
            );
            sql.push_str(
                &config
                    .expression
                    .template()
                    .replace("{field}", field.column)
                    .replace("{0}", &placeholder),
            );
        } else {
            sql.push_str(field.column);
        }
        sql.push_str(match (order.direction, order.nulls) {
            (SortOrder::Asc, sift_query_core::NullOrder::Last) => " ASC NULLS LAST",
            (SortOrder::Asc, sift_query_core::NullOrder::First) => " ASC NULLS FIRST",
            (SortOrder::Desc, sift_query_core::NullOrder::Last) => " DESC NULLS LAST",
            (SortOrder::Desc, sift_query_core::NullOrder::First) => " DESC NULLS FIRST",
        });
    }
    Ok(())
}

#[derive(Default)]
pub(super) struct RenderState {
    binds: Vec<PgBindValue>,
}

impl RenderState {
    pub(super) fn bind(&mut self, value: ScalarValue) -> String {
        self.binds.push(PgBindValue::Scalar(value));
        format!("${}", self.binds.len())
    }

    pub(super) fn write_bind(&mut self, value: ScalarValue, out: &mut String) {
        self.binds.push(PgBindValue::Scalar(value));
        write!(out, "${}", self.binds.len()).expect("writing to String cannot fail");
    }

    pub(super) fn write_bind_array(&mut self, value: TypedList, out: &mut String) {
        self.binds.push(PgBindValue::Array(value));
        write!(out, "${}", self.binds.len()).expect("writing to String cannot fail");
    }

    pub(super) fn finish(self, sql: String, schema_fingerprint: u64) -> RenderedPgQuery {
        RenderedPgQuery {
            shape_id: QueryShapeId(super::hash_shape(schema_fingerprint, &sql)),
            sql: sql.into(),
            binds: self.binds,
        }
    }
}

pub(super) fn render_projection<E: SearchEntity>(
    plan: &QueryPlan<E>,
    aliases: bool,
) -> Result<String, RenderError> {
    let mut output = String::with_capacity(plan.projection.len() * 48);
    for (index, field_id) in plan.projection.iter().enumerate() {
        if index > 0 {
            output.push_str(", ");
        }
        let field = plan
            .meta
            .field(*field_id)
            .ok_or(RenderError::UnknownField(field_id.0))?;
        output.push_str(field.column);
        if aliases {
            let alias = plan
                .projection_aliases
                .as_ref()
                .and_then(|aliases| aliases.get(index).copied())
                .or(field.result_alias)
                .ok_or_else(|| RenderError::MissingAlias(field.public_name.to_owned()))?;
            write!(output, " AS {}", quote_ident(alias)).expect("writing to String cannot fail");
        }
    }
    if output.is_empty() {
        return Err(RenderError::InvalidCondition("empty projection".to_owned()));
    }
    Ok(output)
}

pub(super) fn render_filters<E: SearchEntity>(
    plan: &QueryPlan<E>,
    state: &mut RenderState,
    sql: &mut String,
    include_cursor: bool,
) -> Result<(), RenderError> {
    render_filters_excluding(plan, state, sql, include_cursor, None)
}

pub(super) fn render_filters_excluding<E: SearchEntity>(
    plan: &QueryPlan<E>,
    state: &mut RenderState,
    sql: &mut String,
    include_cursor: bool,
    exclude_field: Option<FieldId>,
) -> Result<(), RenderError> {
    let mut wrote = false;
    let push_prefix = |sql: &mut String, wrote: &mut bool| {
        if *wrote {
            sql.push_str(" AND ");
        } else {
            sql.push_str(" WHERE ");
            *wrote = true;
        }
    };
    if let Some(base) = plan.meta.base_where {
        push_prefix(sql, &mut wrote);
        sql.push_str(base);
    }
    if plan.server_predicate.root().is_some() {
        push_prefix(sql, &mut wrote);
        render_arena_into(plan.meta, &plan.server_predicate, state, sql)?;
    }
    let filtered_row;
    let row_predicate = if let Some(field) = exclude_field {
        filtered_row = plan.row_predicate.without_field(field);
        &filtered_row
    } else {
        &plan.row_predicate
    };
    if row_predicate.root().is_some() {
        push_prefix(sql, &mut wrote);
        render_arena_into(plan.meta, row_predicate, state, sql)?;
    }
    if include_cursor && let PagingMode::Cursor(Some(cursor)) = &plan.paging.mode {
        let rendered = render_cursor(plan, cursor.values(), state)?;
        push_prefix(sql, &mut wrote);
        sql.push_str(&rendered);
    }
    Ok(())
}

pub(super) fn render_group_by<E: SearchEntity>(plan: &QueryPlan<E>, sql: &mut String) {
    for (index, field) in plan
        .meta
        .fields
        .iter()
        .filter(|field| field.kind == FieldKind::GroupKey)
        .enumerate()
    {
        if index == 0 {
            sql.push_str(" GROUP BY ");
        } else {
            sql.push_str(", ");
        }
        sql.push_str(field.column);
    }
}

pub(super) fn sql_buffer<E: SearchEntity>(plan: &QueryPlan<E>) -> String {
    let nodes = plan.server_predicate.nodes().len()
        + plan.row_predicate.nodes().len()
        + plan.server_group_predicate.nodes().len()
        + plan.group_predicate.nodes().len();
    String::with_capacity(
        128 + plan.meta.from.len()
            + plan.projection.len() * 48
            + nodes * 48
            + plan.order.len() * 40,
    )
}

pub(super) fn render_having<E: SearchEntity>(
    plan: &QueryPlan<E>,
    state: &mut RenderState,
    sql: &mut String,
) -> Result<(), RenderError> {
    let mut wrote = false;
    let push_prefix = |sql: &mut String, wrote: &mut bool| {
        if *wrote {
            sql.push_str(" AND ");
        } else {
            sql.push_str(" HAVING ");
            *wrote = true;
        }
    };
    if let Some(fixed) = plan.meta.fixed_having {
        push_prefix(sql, &mut wrote);
        sql.push_str(fixed);
    }
    if plan.server_group_predicate.root().is_some() {
        push_prefix(sql, &mut wrote);
        render_arena_into(plan.meta, &plan.server_group_predicate, state, sql)?;
    }
    if plan.group_predicate.root().is_some() {
        push_prefix(sql, &mut wrote);
        render_arena_into(plan.meta, &plan.group_predicate, state, sql)?;
    }
    Ok(())
}

pub(super) fn quote_ident(input: &str) -> String {
    format!("\"{}\"", input.replace('"', "\"\""))
}
