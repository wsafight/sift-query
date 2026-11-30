use sift_query_core::{
    BucketEntry, BucketResult, FacetBucket, FacetRequest, FacetResult, FieldKind,
    NumericBucketRequest, ParamError, QueryInput, QueryTarget, RowValue, SearchEntity, ServerScope,
    ValueType,
};
use sqlx::Database;
use tokio::time::timeout_at;

use super::PortableExecutor;
use crate::{Backend, SearchError, TimeoutStage};

impl<B: Backend> PortableExecutor<B>
where
    for<'c> &'c mut <B::Database as Database>::Connection:
        sqlx::Executor<'c, Database = B::Database>,
    <B::Database as Database>::Arguments: sqlx::IntoArguments<B::Database>,
{
    /// Executes bounded server-declared facets using the same filters,
    /// field-access policy, and authorization scope as the source query.
    pub async fn facets<E: SearchEntity>(
        &self,
        query: impl QueryInput<E>,
        scope: &ServerScope<E>,
        requests: &[FacetRequest],
    ) -> Result<Vec<FacetResult>, SearchError> {
        self.observers
            .observe(
                E::META.entity_name,
                "facets",
                async {
                    if requests.len() > 8 {
                        return Err(ParamError::TooComplex("facet count").into());
                    }
                    if requests.is_empty() {
                        return Ok(Vec::new());
                    }
                    let plan = self.plan(query, scope, QueryTarget::Count)?;
                    if plan.meta.is_grouped() {
                        return Err(ParamError::InvalidValue {
                            field: "facet".to_owned(),
                            reason: "facets require a non-grouped read model".to_owned(),
                        }
                        .into());
                    }
                    let mut rendered_list = Vec::with_capacity(requests.len());
                    for request in requests {
                        if request.schema_fingerprint() != plan.meta.schema_fingerprint {
                            return Err(ParamError::UnknownField(
                                "facet entity schema mismatch".to_owned(),
                            )
                            .into());
                        }
                        if request.limit() == 0 || request.limit() > 1_000 {
                            return Err(ParamError::InvalidValue {
                                field: "facet.limit".to_owned(),
                                reason: "facet limit must be between 1 and 1000".to_owned(),
                            }
                            .into());
                        }
                        let field = plan.meta.field(request.field_id()).ok_or_else(|| {
                            ParamError::UnknownField(format!("#{}", request.field_id().0))
                        })?;
                        plan.validate_field_access([request.field_id()])?;
                        if !field.selectable
                            || !field.sortable
                            || field.kind == FieldKind::FilterOnly
                        {
                            return Err(ParamError::InvalidValue {
                                field: field.public_name.to_owned(),
                                reason: "facet field must be selectable and sortable".to_owned(),
                            }
                            .into());
                        }
                        if !field.value_type.supports_cursor() {
                            return Err(ParamError::InvalidValue {
                                field: field.public_name.to_owned(),
                                reason: "facet field type is not orderable".to_owned(),
                            }
                            .into());
                        }
                        let rendered = self.renderer.render_facet_with_options(
                            &plan,
                            request.field_id(),
                            request.limit(),
                            request.includes_null(),
                            request.excludes_self_filter(),
                        )?;
                        rendered_list.push((rendered, field.public_name, field.value_type));
                    }
                    if plan.force_empty {
                        return Ok(rendered_list
                            .into_iter()
                            .map(|(_, field_name, _)| FacetResult::empty(field_name))
                            .collect());
                    }
                    let deadline = self.deadline::<E>();
                    let mut conn = timeout_at(deadline, self.pool.acquire())
                        .await
                        .map_err(|_| SearchError::Timeout(TimeoutStage::PoolAcquire))??;
                    let mut output = Vec::with_capacity(rendered_list.len());
                    for (rendered, field_name, value_type) in rendered_list {
                        let args = B::arguments(&rendered.binds)?;
                        let rows = timeout_at(
                            deadline,
                            sqlx::query_with::<B::Database, _>(
                                sqlx::AssertSqlSafe(rendered.sql),
                                args,
                            )
                            .fetch_all(&mut *conn),
                        )
                        .await
                        .map_err(|_| SearchError::Timeout(TimeoutStage::ClusterQuery))??;
                        let mut buckets = Vec::with_capacity(rows.len());
                        let mut represented = 0_i64;
                        let mut total = 0_i64;
                        for row in &rows {
                            let value = B::decode(row, "sq_key", value_type)?;
                            let count = decode_i64::<B>(row, "sq_count")?;
                            total = decode_i64::<B>(row, "sq_total")?;
                            represented = represented.saturating_add(count);
                            buckets.push(FacetBucket::new(value, count));
                        }
                        output.push(FacetResult::new(
                            field_name,
                            buckets,
                            total.saturating_sub(represented).max(0),
                        ));
                    }
                    Ok(output)
                },
                |results| results.iter().map(|r| r.buckets.len()).sum(),
            )
            .await
    }

    /// Executes bounded numeric bucket aggregations using the same filters,
    /// field-access policy, and authorization scope as the source query.
    pub async fn numeric_buckets<E: SearchEntity>(
        &self,
        query: impl QueryInput<E>,
        scope: &ServerScope<E>,
        requests: &[NumericBucketRequest<E>],
    ) -> Result<Vec<BucketResult>, SearchError> {
        self.observers
            .observe(
                E::META.entity_name,
                "numeric_buckets",
                async {
                    if requests.len() > 8 {
                        return Err(ParamError::TooComplex("bucket count").into());
                    }
                    if requests.is_empty() {
                        return Ok(Vec::new());
                    }
                    let plan = self.plan(query, scope, QueryTarget::Count)?;
                    let mut rendered_list = Vec::with_capacity(requests.len());
                    for request in requests {
                        if request.schema_fingerprint() != E::META.schema_fingerprint {
                            return Err(ParamError::UnknownField(
                                "bucket entity schema mismatch".to_owned(),
                            )
                            .into());
                        }
                        let field = E::META.field(request.field_id()).ok_or_else(|| {
                            ParamError::UnknownField(format!("#{}", request.field_id().0))
                        })?;
                        plan.validate_field_access([request.field_id()])?;
                        let rendered = self.renderer.render_numeric_bucket(&plan, request)?;
                        rendered_list.push((rendered, field.public_name));
                    }
                    if plan.force_empty {
                        return Ok(rendered_list
                            .into_iter()
                            .map(|(_, field_name)| BucketResult::new(field_name, Vec::new()))
                            .collect());
                    }
                    let deadline = self.deadline::<E>();
                    let mut conn = timeout_at(deadline, self.pool.acquire())
                        .await
                        .map_err(|_| SearchError::Timeout(TimeoutStage::PoolAcquire))??;
                    let mut output = Vec::with_capacity(rendered_list.len());
                    for (rendered, field_name) in rendered_list {
                        let args = B::arguments(&rendered.binds)?;
                        let rows = timeout_at(
                            deadline,
                            sqlx::query_with::<B::Database, _>(
                                sqlx::AssertSqlSafe(rendered.sql),
                                args,
                            )
                            .fetch_all(&mut *conn),
                        )
                        .await
                        .map_err(|_| SearchError::Timeout(TimeoutStage::ClusterQuery))??;
                        let mut buckets = Vec::with_capacity(rows.len());
                        for row in &rows {
                            let label = match B::decode(row, "sq_bucket", ValueType::Text)? {
                                RowValue::Text(text) => text,
                                RowValue::Null => "null".to_owned(),
                                other => other.to_external_text(),
                            };
                            let count = decode_i64::<B>(row, "sq_count")?;
                            buckets.push(BucketEntry::new(label, count));
                        }
                        output.push(BucketResult::new(field_name, buckets));
                    }
                    Ok(output)
                },
                |results| results.iter().map(|r| r.buckets.len()).sum(),
            )
            .await
    }
}

fn decode_i64<B: Backend>(
    row: &<B::Database as Database>::Row,
    column: &str,
) -> Result<i64, SearchError> {
    match B::decode_summary(row, column, ValueType::I64)? {
        RowValue::I64(value) => Ok(value),
        RowValue::I32(value) => Ok(i64::from(value)),
        #[cfg(feature = "decimal")]
        RowValue::Decimal(value) => {
            value
                .to_string()
                .parse::<i64>()
                .map_err(|_| SearchError::Decode {
                    column: column.to_owned(),
                    reason: "could not be converted to i64".to_owned(),
                })
        }
        RowValue::Null => Ok(0),
        other => Err(SearchError::Decode {
            column: column.to_owned(),
            reason: format!("expected integer count, got {other:?}"),
        }),
    }
}
