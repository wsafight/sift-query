use sift_query_core::{
    CursorDirection, CursorValue, PagingMode, ParamError, QueryInput, QueryPlan, QueryTarget,
    SearchEntity, SearchProjection, ServerScope,
};
use sqlx::{FromRow, postgres::PgRow};

use super::search::cursor_page_size;
use super::{fetch_maps, fetch_typed, prepare};
use crate::cache::RenderRequest;
use crate::{CursorPage, Page, PgSearchError, PgSiftQuery, RowMap, TimeoutStage};

impl PgSiftQuery {
    /// Executes a cursor page with one bounded list query. The query must use
    /// the cursor paging mode (`cursor=` for the first page); no COUNT or
    /// summary query is issued.
    pub async fn search_cursor<E>(
        &self,
        query: impl QueryInput<E>,
        scope: &ServerScope<E>,
    ) -> Result<CursorPage<E>, PgSearchError>
    where
        E: SearchEntity + Send + Unpin + for<'row> FromRow<'row, PgRow>,
    {
        self.observe::<E, _>(
            "search_cursor",
            async {
                let mut plan =
                    self.resolve_plan(query, scope, QueryTarget::TypedPage, "search_cursor")?;
                let size = cursor_page_size(&mut plan)?;
                if plan.force_empty || size == 0 {
                    return Ok(CursorPage::empty());
                }
                let partition = self.extensions.resolve_partition(&plan, "search_cursor")?;
                let rendered = prepare(self.render::<E>(
                    &plan,
                    "search_cursor",
                    "list",
                    partition.as_deref(),
                    RenderRequest::List,
                )?)?;
                let deadline = self.deadline::<E>();
                let connection = self.acquire(deadline).await?;
                let backward = plan.is_backward_cursor();
                let had_cursor = matches!(plan.paging.mode, PagingMode::Cursor(Some(_)));
                let (_, mut data) = fetch_typed::<E>(
                    connection,
                    rendered,
                    deadline,
                    TimeoutStage::ListQuery,
                    self.execution.statement_timeout_mode,
                )
                .await?;
                let overflow = data.len() > size as usize;
                if overflow {
                    data.truncate(size as usize);
                }
                if backward {
                    data.reverse();
                }
                let (has_more, has_prev) = if backward {
                    (!data.is_empty(), overflow)
                } else {
                    (overflow, had_cursor && !data.is_empty())
                };
                let next_cursor = if has_more {
                    self.entity_cursor_with_direction(&plan, data.last(), CursorDirection::Forward)?
                } else {
                    None
                };
                let prev_cursor = if has_prev {
                    self.entity_cursor_with_direction(
                        &plan,
                        data.first(),
                        CursorDirection::Backward,
                    )?
                } else {
                    None
                };
                Ok(CursorPage::new(data, next_cursor, has_more).with_prev(prev_cursor, has_prev))
            },
            |page| page.data.len(),
        )
        .await
    }

    /// Dynamic map equivalent of [`Self::search_cursor`].
    pub async fn search_map_cursor<E>(
        &self,
        query: impl QueryInput<E>,
        scope: &ServerScope<E>,
    ) -> Result<CursorPage<RowMap>, PgSearchError>
    where
        E: SearchEntity,
    {
        self.observe::<E, _>(
            "search_map_cursor",
            async {
                let mut plan =
                    self.resolve_plan(query, scope, QueryTarget::MapPage, "search_map_cursor")?;
                let size = cursor_page_size(&mut plan)?;
                if plan.force_empty || size == 0 {
                    return Ok(CursorPage::empty());
                }
                let partition = self
                    .extensions
                    .resolve_partition(&plan, "search_map_cursor")?;
                let rendered = prepare(self.render::<E>(
                    &plan,
                    "search_map_cursor",
                    "list",
                    partition.as_deref(),
                    RenderRequest::List,
                )?)?;
                let deadline = self.deadline::<E>();
                let connection = self.acquire(deadline).await?;
                let backward = plan.is_backward_cursor();
                let had_cursor = matches!(plan.paging.mode, PagingMode::Cursor(Some(_)));
                let (_, mut data) = fetch_maps(
                    connection,
                    rendered,
                    &plan,
                    deadline,
                    self.execution.statement_timeout_mode,
                )
                .await?;
                let overflow = data.len() > size as usize;
                if overflow {
                    data.truncate(size as usize);
                }
                if backward {
                    data.reverse();
                }
                let (has_more, has_prev) = if backward {
                    (!data.is_empty(), overflow)
                } else {
                    (overflow, had_cursor && !data.is_empty())
                };
                // Derive tokens from database rows before any formatting or
                // result filter can remove them.
                let next_cursor = if has_more {
                    self.map_cursor_with_direction(&plan, data.last(), CursorDirection::Forward)?
                } else {
                    None
                };
                let prev_cursor = if has_prev {
                    self.map_cursor_with_direction(&plan, data.first(), CursorDirection::Backward)?
                } else {
                    None
                };
                self.format_map_rows::<E>(&mut data)?;
                self.extensions
                    .filter_rows::<E>("search_map_cursor", &mut data)?;
                let page = self
                    .extensions
                    .enrich_page(
                        E::META.entity_name,
                        "search_map_cursor",
                        Page::new(data, -1, Vec::new(), next_cursor.clone()),
                    )
                    .await?;
                Ok(CursorPage::new(page.data, next_cursor, has_more)
                    .with_prev(prev_cursor, has_prev))
            },
            |page| page.data.len(),
        )
        .await
    }
    pub(crate) fn entity_cursor<E: SearchEntity>(
        &self,
        plan: &QueryPlan<E>,
        row: Option<&E>,
    ) -> Result<Option<String>, PgSearchError> {
        self.entity_cursor_with_direction(plan, row, CursorDirection::Forward)
    }

    pub(crate) fn entity_cursor_with_direction<E: SearchEntity>(
        &self,
        plan: &QueryPlan<E>,
        row: Option<&E>,
        direction: CursorDirection,
    ) -> Result<Option<String>, PgSearchError> {
        if !matches!(plan.paging.mode, PagingMode::Cursor(_)) || plan.paging.size == 0 {
            return Ok(None);
        }
        let Some(row) = row else {
            return Ok(None);
        };
        let codec = self
            .policy
            .cursor_codec()
            .ok_or_else(|| ParamError::InvalidValue {
                field: self.policy.names().cursor.clone(),
                reason: "cursor pagination is not configured".to_owned(),
            })?;
        let values = plan
            .order
            .iter()
            .map(|order| {
                row.cursor_value(order.field)
                    .ok_or_else(|| ParamError::InvalidValue {
                        field: self.policy.names().cursor.clone(),
                        reason: "entity cannot extract a cursor ordering value".to_owned(),
                    })
            })
            .collect::<Result<Vec<_>, _>>()?;
        codec
            .encode_with_options::<E>(
                &plan.order,
                &values,
                direction,
                Some(plan.filter_fingerprint()),
            )
            .map(Some)
            .map_err(PgSearchError::Param)
    }

    pub(crate) fn map_cursor<E: SearchEntity>(
        &self,
        plan: &QueryPlan<E>,
        row: Option<&RowMap>,
    ) -> Result<Option<String>, PgSearchError> {
        self.map_cursor_with_direction(plan, row, CursorDirection::Forward)
    }

    pub(crate) fn map_cursor_with_direction<E: SearchEntity>(
        &self,
        plan: &QueryPlan<E>,
        row: Option<&RowMap>,
        direction: CursorDirection,
    ) -> Result<Option<String>, PgSearchError> {
        if !matches!(plan.paging.mode, PagingMode::Cursor(_)) || plan.paging.size == 0 {
            return Ok(None);
        }
        let Some(row) = row else {
            return Ok(None);
        };
        let codec = self
            .policy
            .cursor_codec()
            .ok_or_else(|| ParamError::InvalidValue {
                field: self.policy.names().cursor.clone(),
                reason: "cursor pagination is not configured".to_owned(),
            })?;
        let values = plan
            .order
            .iter()
            .map(|order| {
                let field = E::META
                    .field(order.field)
                    .ok_or_else(|| ParamError::UnknownField(format!("#{}", order.field.0)))?;
                let value = row
                    .get(field.public_name)
                    .ok_or_else(|| ParamError::InvalidValue {
                        field: self.policy.names().cursor.clone(),
                        reason: format!("cursor field {} is not projected", field.public_name),
                    })?;
                CursorValue::from_row_value(value)
            })
            .collect::<Result<Vec<_>, _>>()?;
        codec
            .encode_with_options::<E>(
                &plan.order,
                &values,
                direction,
                Some(plan.filter_fingerprint()),
            )
            .map(Some)
            .map_err(PgSearchError::Param)
    }

    pub(crate) fn projection_cursor<E, P>(
        &self,
        plan: &QueryPlan<E>,
        row: Option<&P>,
    ) -> Result<Option<String>, PgSearchError>
    where
        E: SearchEntity,
        P: SearchProjection<E>,
    {
        self.projection_cursor_with_direction(plan, row, CursorDirection::Forward)
    }

    pub(crate) fn projection_cursor_with_direction<E, P>(
        &self,
        plan: &QueryPlan<E>,
        row: Option<&P>,
        direction: CursorDirection,
    ) -> Result<Option<String>, PgSearchError>
    where
        E: SearchEntity,
        P: SearchProjection<E>,
    {
        if !matches!(plan.paging.mode, PagingMode::Cursor(_)) || plan.paging.size == 0 {
            return Ok(None);
        }
        let Some(row) = row else {
            return Ok(None);
        };
        let codec = self
            .policy
            .cursor_codec()
            .ok_or_else(|| ParamError::InvalidValue {
                field: self.policy.names().cursor.clone(),
                reason: "cursor pagination is not configured".to_owned(),
            })?;
        let values = plan
            .order
            .iter()
            .map(|order| {
                row.cursor_value(order.field)
                    .ok_or_else(|| ParamError::InvalidValue {
                        field: self.policy.names().cursor.clone(),
                        reason: "projection cannot extract a cursor ordering value".to_owned(),
                    })
            })
            .collect::<Result<Vec<_>, _>>()?;
        codec
            .encode_with_options::<E>(
                &plan.order,
                &values,
                direction,
                Some(plan.filter_fingerprint()),
            )
            .map(Some)
            .map_err(PgSearchError::Param)
    }
}
#[cfg(test)]
mod tests;
