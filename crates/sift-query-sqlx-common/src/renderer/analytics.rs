use std::fmt::Write;

use sift_query_core::{FieldKind, QueryPlan, ScalarValue, SearchEntity, ValueType};

use super::{PlanFingerprint, RenderError, RenderedQuery, Renderer, State};

impl Renderer {
    /// Renders a bounded, server-declared facet query for portable SQL backends
    /// (MySQL 8.0+ / MariaDB / SQLite 3.25+).
    pub fn render_facet_with_options<E: SearchEntity>(
        &self,
        plan: &QueryPlan<E>,
        field_id: sift_query_core::FieldId,
        limit: u32,
        include_null: bool,
        exclude_self_filter: bool,
    ) -> Result<RenderedQuery, RenderError> {
        let field = plan
            .meta
            .field(field_id)
            .ok_or(RenderError::UnknownField(field_id.0))?;
        plan.validate_field_access([field_id])
            .map_err(|error| RenderError::InvalidCondition(error.to_string()))?;
        if plan.meta.is_grouped() {
            return Err(RenderError::InvalidCondition(
                "facets require a row-phase entity".to_owned(),
            ));
        }
        let mut state = State::default();
        let mut sql = String::with_capacity(160);
        let key_alias = self.dialect.quote("sq_key");
        let count_alias = self.dialect.quote("sq_count");
        let total_alias = self.dialect.quote("sq_total");
        if plan.distinct {
            write!(
                sql,
                "SELECT sq_facet AS {key_alias}, COUNT(*) AS {count_alias}, SUM(COUNT(*)) OVER () AS {total_alias} FROM (SELECT DISTINCT {}, {} AS sq_facet FROM {}",
                self.projection(plan, false)?,
                field.column,
                plan.meta.from
            )
            .expect("String write");
            let filter_start = sql.len();
            self.filters_excluding(
                plan,
                &mut state,
                &mut sql,
                false,
                exclude_self_filter.then_some(field_id),
            )?;
            if !include_null {
                if sql.len() > filter_start {
                    sql.push_str(" AND ");
                } else {
                    sql.push_str(" WHERE ");
                }
                write!(sql, "{} IS NOT NULL", field.column).expect("String write");
            }
            let limit_ph = state.bind(ScalarValue::I64(i64::from(limit)));
            write!(
                sql,
                ") sq_facet_source GROUP BY sq_facet ORDER BY COUNT(*) DESC, sq_facet ASC LIMIT {limit_ph}"
            )
            .expect("String write");
            return Ok(state.finish(sql, plan.policy_fingerprint_seed()));
        }
        write!(
            sql,
            "SELECT {} AS {key_alias}, COUNT(*) AS {count_alias}, SUM(COUNT(*)) OVER () AS {total_alias} FROM {}",
            field.column, plan.meta.from
        )
        .expect("String write");
        let filter_start = sql.len();
        self.filters_excluding(
            plan,
            &mut state,
            &mut sql,
            false,
            exclude_self_filter.then_some(field_id),
        )?;
        if !include_null {
            if sql.len() > filter_start {
                sql.push_str(" AND ");
            } else {
                sql.push_str(" WHERE ");
            }
            write!(sql, "{} IS NOT NULL", field.column).expect("String write");
        }
        let limit_ph = state.bind(ScalarValue::I64(i64::from(limit)));
        write!(
            sql,
            " GROUP BY {} ORDER BY COUNT(*) DESC, {} ASC LIMIT {limit_ph}",
            field.column, field.column
        )
        .expect("String write");
        Ok(state.finish(sql, plan.policy_fingerprint_seed()))
    }

    /// Renders a bounded numeric bucket aggregation for portable SQL backends.
    pub fn render_numeric_bucket<E: SearchEntity>(
        &self,
        plan: &QueryPlan<E>,
        request: &sift_query_core::NumericBucketRequest<E>,
    ) -> Result<RenderedQuery, RenderError> {
        let field_id = request.field_id();
        plan.validate_field_access([field_id])
            .map_err(|error| RenderError::InvalidCondition(error.to_string()))?;
        let field = plan
            .meta
            .field(field_id)
            .ok_or(RenderError::UnknownField(field_id.0))?;
        if !field.selectable || field.kind == FieldKind::FilterOnly {
            return Err(RenderError::InvalidCondition(
                "bucket field must be selectable".to_owned(),
            ));
        }
        if !matches!(
            field.value_type,
            ValueType::I32 | ValueType::I64 | ValueType::F32 | ValueType::F64
        ) || request
            .boundaries()
            .iter()
            .any(|value| value.value_type() != field.value_type)
        {
            return Err(RenderError::InvalidCondition(
                "numeric buckets require matching numeric boundaries".to_owned(),
            ));
        }
        let mut state = State::default();
        let mut sql = String::with_capacity(192);
        let bucket_alias = self.dialect.quote("sq_bucket");
        let count_alias = self.dialect.quote("sq_count");
        let null_ph = state.bind(ScalarValue::Text("null".to_owned()));
        write!(
            sql,
            "SELECT CASE WHEN {} IS NULL THEN {null_ph}",
            field.column
        )
        .expect("String write");
        for (index, boundary) in request.boundaries().iter().enumerate() {
            let bound_ph = state.bind(boundary.clone());
            let label_ph = state.bind(ScalarValue::Text(sift_query_core::numeric_bucket_label(
                request.boundaries(),
                index,
            )));
            write!(sql, " WHEN {} < {bound_ph} THEN {label_ph}", field.column)
                .expect("String write");
        }
        let last_label_ph = state.bind(ScalarValue::Text(sift_query_core::numeric_bucket_label(
            request.boundaries(),
            request.boundaries().len(),
        )));
        write!(
            sql,
            " ELSE {last_label_ph} END AS {bucket_alias}, COUNT(*) AS {count_alias} FROM {}",
            plan.meta.from
        )
        .expect("String write");
        self.filters(plan, &mut state, &mut sql, false)?;
        write!(
            sql,
            " GROUP BY {bucket_alias} ORDER BY MIN({}) IS NULL ASC, MIN({}) ASC",
            field.column, field.column
        )
        .expect("String write");
        Ok(state.finish(sql, plan.policy_fingerprint_seed()))
    }
}
