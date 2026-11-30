use std::fmt::Write;

use sift_query_core::{AggregateFn, FieldId, QueryPlan, QueryTarget, SearchEntity};

use super::{PlanFingerprint, RenderError, RenderedQuery, Renderer, State, supports_aggregate};
use crate::template::{RenderRequest, render_cached};

#[allow(clippy::trivially_copy_pass_by_ref)]
impl Renderer {
    pub fn render_sum<E: SearchEntity>(
        &self,
        plan: &QueryPlan<E>,
        field_id: FieldId,
    ) -> Result<RenderedQuery, RenderError> {
        render_cached(*self, plan, RenderRequest::Sum(field_id), || {
            self.render_sum_uncached(plan, field_id)
        })
    }

    pub(crate) fn render_sum_cached<E: SearchEntity>(
        &self,
        cache: &crate::template::TemplateCache,
        plan: &QueryPlan<E>,
        field_id: FieldId,
    ) -> Result<RenderedQuery, RenderError> {
        crate::template::render_cached_in(cache, *self, plan, RenderRequest::Sum(field_id), || {
            self.render_sum_uncached(plan, field_id)
        })
    }

    fn render_sum_uncached<E: SearchEntity>(
        &self,
        plan: &QueryPlan<E>,
        field_id: FieldId,
    ) -> Result<RenderedQuery, RenderError> {
        if plan.target != QueryTarget::Sum {
            return Err(RenderError::WrongTarget);
        }
        plan.validate_field_access([field_id])
            .map_err(|error| RenderError::InvalidCondition(error.to_string()))?;
        let field = plan
            .meta
            .field(field_id)
            .ok_or(RenderError::UnknownField(field_id.0))?;
        if !supports_aggregate(AggregateFn::Sum, field.value_type) {
            return Err(RenderError::InvalidCondition(
                "summary field type does not support SUM".to_owned(),
            ));
        }

        let mut state = State::default();
        let mut sql = String::with_capacity(160);
        let sum_alias = self.dialect.quote("sq_sum");
        let needs_subquery = plan.meta.is_grouped() || plan.distinct;
        if needs_subquery {
            write!(sql, "SELECT SUM({sum_alias}) AS {sum_alias} FROM (SELECT ")
                .expect("String write");
            if plan.distinct {
                if !plan.projection.contains(&field_id) {
                    return Err(RenderError::InvalidCondition(
                        "DISTINCT sum requires the summarized field in the final projection"
                            .to_owned(),
                    ));
                }
                sql.push_str("DISTINCT ");
                for (index, projected_id) in plan.projection.iter().enumerate() {
                    if index > 0 {
                        sql.push_str(", ");
                    }
                    let projected = plan
                        .meta
                        .field(*projected_id)
                        .ok_or(RenderError::UnknownField(projected_id.0))?;
                    let alias = self.dialect.quote(&format!("sq_projection_{index}"));
                    write!(sql, "{} AS {alias}", projected.column).expect("String write");
                }
                write!(sql, ", {} AS {sum_alias}", field.column).expect("String write");
            } else {
                write!(sql, "{} AS {sum_alias}", field.column).expect("String write");
            }
            write!(sql, " FROM {}", plan.meta.from).expect("String write");
            self.filters(plan, &mut state, &mut sql, false)?;
            self.group_by(plan, &mut sql);
            self.having(plan, &mut state, &mut sql)?;
            sql.push_str(") sq_sum_source");
        } else {
            write!(
                sql,
                "SELECT SUM({}) AS {sum_alias} FROM {}",
                field.column, plan.meta.from
            )
            .expect("String write");
            self.filters(plan, &mut state, &mut sql, false)?;
        }
        Ok(state.finish(sql, plan.policy_fingerprint_seed()))
    }
}
