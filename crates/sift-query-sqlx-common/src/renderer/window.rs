use std::fmt::Write;

use sift_query_core::{PagingMode, QueryPlan, QueryTarget, ScalarValue, SearchEntity};

use super::{PlanFingerprint, RenderError, RenderedQuery, Renderer, State};
use crate::template::{RenderRequest, TemplateCache, render_cached, render_cached_in};

#[allow(clippy::trivially_copy_pass_by_ref, clippy::unused_self)]
impl Renderer {
    #[must_use]
    pub fn supports_window_count<E: SearchEntity>(&self, plan: &QueryPlan<E>) -> bool {
        !plan.distinct
            && !plan.meta.is_grouped()
            && plan.paging.size > 0
            && !matches!(plan.paging.mode, PagingMode::Cursor(_))
            && matches!(
                plan.target,
                QueryTarget::TypedPage | QueryTarget::MapPage | QueryTarget::StaticPage
            )
    }

    pub fn render_window_list<E: SearchEntity>(
        &self,
        plan: &QueryPlan<E>,
    ) -> Result<RenderedQuery, RenderError> {
        if !self.supports_window_count(plan) {
            return Err(RenderError::WrongTarget);
        }
        render_cached(*self, plan, RenderRequest::Window, || {
            self.render_window_list_uncached(plan)
        })
    }

    pub(crate) fn render_window_list_cached<E: SearchEntity>(
        &self,
        cache: &TemplateCache,
        plan: &QueryPlan<E>,
    ) -> Result<RenderedQuery, RenderError> {
        if !self.supports_window_count(plan) {
            return Err(RenderError::WrongTarget);
        }
        render_cached_in(cache, *self, plan, RenderRequest::Window, || {
            self.render_window_list_uncached(plan)
        })
    }

    fn render_window_list_uncached<E: SearchEntity>(
        &self,
        plan: &QueryPlan<E>,
    ) -> Result<RenderedQuery, RenderError> {
        let mut state = State::default();
        let mut sql = String::with_capacity(160);
        sql.push_str("SELECT ");
        sql.push_str(&self.projection(plan, true)?);
        sql.push_str(", COUNT(*) OVER() AS sq_count");
        write!(sql, " FROM {}", plan.meta.from).expect("String write");
        self.filters(plan, &mut state, &mut sql, false)?;
        self.order(plan, &mut state, &mut sql)?;
        let limit = state.bind(ScalarValue::I64(i64::from(plan.paging.size)));
        let offset = state.bind(ScalarValue::I64(
            i64::try_from(plan.paging.offset)
                .map_err(|_| RenderError::InvalidCondition("offset overflow".to_owned()))?,
        ));
        write!(sql, " LIMIT {limit} OFFSET {offset}").expect("String write");
        Ok(state.finish(sql, plan.policy_fingerprint_seed()))
    }
}
