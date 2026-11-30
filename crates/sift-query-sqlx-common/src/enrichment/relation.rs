//! Bounded two-query relation preloading (belongs-to / has-many) implemented
//! as a [`PageEnricher`]. Unlike ORM joins, preloading runs after the primary
//! page query so `COUNT(*)`, `LIMIT`/`OFFSET`, and cursor pagination semantics
//! are never distorted by one-to-many fan-out.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use sift_query_core::{ConfigError, RowValue};

use crate::{EnrichContext, ExtensionError, ExtensionFuture, Page, PageEnricher, RowMap};

/// Controls whether a relation attaches a single related record or a bounded list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum RelationCardinality {
    /// Attaches at most one related value (e.g. parent / foreign-key lookup).
    BelongsTo,
    /// Attaches a bounded list of related values (`RowValue::List`).
    HasMany { max_items_per_key: usize },
}

/// Controls behavior when the loader does not return a related value for a key.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum MissingRelationPolicy {
    /// Writes `RowValue::Null` (for `BelongsTo`) or an empty `RowValue::List` (for `HasMany`).
    #[default]
    DefaultEmpty,
    /// Leaves the target field omitted from the row.
    KeepUnset,
    /// Fails the page enrichment with an [`ExtensionError`].
    Error,
}

/// Batch loader for related records keyed by parent key string.
pub trait RelationLoader: Send + Sync {
    fn load_many(
        &self,
        relation: &'static str,
        keys: Vec<String>,
        context: EnrichContext,
    ) -> ExtensionFuture<BTreeMap<String, Vec<RowValue>>>;
}

/// Bounded batch relation preloader that attaches related records to `Page<RowMap>`.
#[derive(Clone)]
pub struct RelationEnricher {
    relation_name: &'static str,
    key_field: String,
    target_field: String,
    cardinality: RelationCardinality,
    missing_policy: MissingRelationPolicy,
    max_keys: usize,
    timeout: Duration,
    loader: Arc<dyn RelationLoader>,
}

impl std::fmt::Debug for RelationEnricher {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RelationEnricher")
            .field("relation_name", &self.relation_name)
            .field("key_field", &self.key_field)
            .field("target_field", &self.target_field)
            .field("cardinality", &self.cardinality)
            .field("max_keys", &self.max_keys)
            .finish_non_exhaustive()
    }
}

impl RelationEnricher {
    pub fn new<L: RelationLoader + 'static>(
        relation_name: &'static str,
        key_field: impl Into<String>,
        target_field: impl Into<String>,
        cardinality: RelationCardinality,
        loader: L,
    ) -> Result<Self, ConfigError> {
        let key_field = key_field.into();
        let target_field = target_field.into();
        if relation_name.is_empty() || key_field.is_empty() || target_field.is_empty() {
            return Err(ConfigError::Invalid(
                "relation_name, key_field, and target_field must be non-empty".to_owned(),
            ));
        }
        if matches!(
            cardinality,
            RelationCardinality::HasMany {
                max_items_per_key: 0
            }
        ) {
            return Err(ConfigError::Invalid(
                "max_items_per_key must be greater than zero".to_owned(),
            ));
        }
        Ok(Self {
            relation_name,
            key_field,
            target_field,
            cardinality,
            missing_policy: MissingRelationPolicy::DefaultEmpty,
            max_keys: 500,
            timeout: Duration::from_secs(3),
            loader: Arc::new(loader),
        })
    }

    pub fn with_max_keys(mut self, max_keys: usize) -> Result<Self, ConfigError> {
        if max_keys == 0 || max_keys > 10_000 {
            return Err(ConfigError::Invalid(
                "relation max_keys must be between 1 and 10000".to_owned(),
            ));
        }
        self.max_keys = max_keys;
        Ok(self)
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Result<Self, ConfigError> {
        if timeout.is_zero() {
            return Err(ConfigError::Invalid(
                "relation timeout must be greater than zero".to_owned(),
            ));
        }
        self.timeout = timeout;
        Ok(self)
    }

    #[must_use]
    pub const fn with_missing_policy(mut self, policy: MissingRelationPolicy) -> Self {
        self.missing_policy = policy;
        self
    }
}

impl PageEnricher for RelationEnricher {
    fn enrich(
        &self,
        mut page: Page<RowMap>,
        context: EnrichContext,
    ) -> ExtensionFuture<Page<RowMap>> {
        let this = self.clone();
        Box::pin(async move {
            let mut unique_keys = BTreeSet::new();
            let mut row_keys: Vec<Option<String>> = Vec::with_capacity(page.data.len());
            for row in &page.data {
                let key = row
                    .get(&this.key_field)
                    .filter(|value| !matches!(value, RowValue::Null))
                    .map(RowValue::to_external_text);
                if let Some(ref k) = key {
                    unique_keys.insert(k.clone());
                }
                row_keys.push(key);
            }
            if unique_keys.len() > this.max_keys {
                return Err(ExtensionError::RelationKeyLimit(this.max_keys));
            }
            let loaded = if unique_keys.is_empty() {
                BTreeMap::new()
            } else {
                let keys = unique_keys.into_iter().collect();
                tokio::time::timeout(
                    this.timeout,
                    this.loader.load_many(this.relation_name, keys, context),
                )
                .await
                .map_err(|_| ExtensionError::LabelTimeout)??
            };
            for (row, key) in page.data.iter_mut().zip(row_keys) {
                let Some(key) = key else {
                    apply_missing(
                        row,
                        &this.target_field,
                        this.cardinality,
                        this.missing_policy,
                    )?;
                    continue;
                };
                match loaded.get(&key) {
                    Some(items) => match this.cardinality {
                        RelationCardinality::BelongsTo => {
                            if let Some(first) = items.first() {
                                row.insert(this.target_field.clone(), first.clone());
                            } else {
                                apply_missing(
                                    row,
                                    &this.target_field,
                                    this.cardinality,
                                    this.missing_policy,
                                )?;
                            }
                        }
                        RelationCardinality::HasMany { max_items_per_key } => {
                            if items.len() > max_items_per_key {
                                return Err(ExtensionError::RelationItemLimit(max_items_per_key));
                            }
                            row.insert(this.target_field.clone(), RowValue::List(items.clone()));
                        }
                    },
                    None => {
                        apply_missing(
                            row,
                            &this.target_field,
                            this.cardinality,
                            this.missing_policy,
                        )?;
                    }
                }
            }
            Ok(page)
        })
    }
}

fn apply_missing(
    row: &mut RowMap,
    target_field: &str,
    cardinality: RelationCardinality,
    policy: MissingRelationPolicy,
) -> Result<(), ExtensionError> {
    match policy {
        MissingRelationPolicy::DefaultEmpty => {
            let value = match cardinality {
                RelationCardinality::BelongsTo => RowValue::Null,
                RelationCardinality::HasMany { .. } => RowValue::List(Vec::new()),
            };
            row.insert(target_field.to_owned(), value);
            Ok(())
        }
        MissingRelationPolicy::KeepUnset => Ok(()),
        MissingRelationPolicy::Error => Err(ExtensionError::rejected(
            "relation_enricher",
            format!("missing related record for field {target_field}"),
        )),
    }
}
