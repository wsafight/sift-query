//! PostgreSQL execution configuration and query entry points.
use std::sync::Arc;
use std::time::Duration;

use sift_query_core::{
    ConfigError, FieldRef, GroupScope, ParamError, ParamParser, QueryBuilder, QueryInput,
    QueryPlan, QueryPolicy, QueryTarget, RawParams, SearchEntity, SearchOptions, ServerScope,
    SummableKind,
};
use sqlx::postgres::{PgPool, PgRow};
use sqlx::{Decode, FromRow, Postgres, Type};
use tokio::sync::Semaphore;
use tokio::time::{Instant, timeout_at};

use crate::cache::RenderRequest;
use crate::execution::io::{fetch_cluster, fetch_maps, fetch_sum, fetch_typed, prepare};
use crate::{
    CountStrategy, ExecutionStrategy, PartitionResolver, PgRenderer, PgSearchError, PgSumType,
    RenderedPgQuery, ResultFilter, ShapeCacheStats, SqlInterceptor, StatementTimeoutMode,
    TimeoutStage,
};

mod aggregate;
mod config;
pub(crate) mod cursor_page;
pub(crate) mod external;
pub(crate) mod io;
mod prepare;
pub(crate) mod projection;
mod search;
pub(crate) mod strategy;
pub(crate) mod stream;
pub(crate) mod window;

pub use sift_query_sqlx_common::{CursorPage, Page, RowMap, SummaryValue};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct PgExecutionPolicy {
    pub timeout: Duration,
    pub strategy: ExecutionStrategy,
    pub count_strategy: CountStrategy,
    pub statement_timeout_mode: StatementTimeoutMode,
    pub max_parallel_queries: usize,
    /// Number of SQL templates retained by the optional shape cache. Zero disables it.
    pub shape_cache_capacity: usize,
}

impl Default for PgExecutionPolicy {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(5),
            strategy: ExecutionStrategy::SequentialBestEffort,
            count_strategy: CountStrategy::Separate,
            statement_timeout_mode: StatementTimeoutMode::PerQuery,
            max_parallel_queries: 16,
            shape_cache_capacity: 0,
        }
    }
}

impl PgExecutionPolicy {
    /// Builder-style setters keep the struct `#[non_exhaustive]` constructible:
    /// chain them on `Self::default()` instead of using struct literal syntax,
    /// which is unavailable outside the defining crate.
    #[must_use]
    pub fn with_timeout(self, timeout: Duration) -> Self {
        Self { timeout, ..self }
    }

    #[must_use]
    pub fn with_strategy(self, strategy: ExecutionStrategy) -> Self {
        Self { strategy, ..self }
    }

    #[must_use]
    pub fn with_count_strategy(self, count_strategy: CountStrategy) -> Self {
        Self {
            count_strategy,
            ..self
        }
    }

    #[must_use]
    pub fn with_statement_timeout_mode(self, statement_timeout_mode: StatementTimeoutMode) -> Self {
        Self {
            statement_timeout_mode,
            ..self
        }
    }

    #[must_use]
    pub fn with_max_parallel_queries(self, max_parallel_queries: usize) -> Self {
        Self {
            max_parallel_queries,
            ..self
        }
    }

    #[must_use]
    pub fn with_shape_cache_capacity(self, shape_cache_capacity: usize) -> Self {
        Self {
            shape_cache_capacity,
            ..self
        }
    }
}

#[derive(Debug, Clone)]
pub struct PgSiftQuery {
    pool: PgPool,
    pub(crate) policy: QueryPolicy,
    pub(crate) execution: PgExecutionPolicy,
    pub(crate) renderer: PgRenderer,
    pub(crate) parallel_gate: Arc<Semaphore>,
    pub(crate) scan_gate: Arc<Semaphore>,
    pub(crate) scan_wait_gate: Arc<Semaphore>,
    shape_cache: Option<Arc<crate::QueryShapeCache>>,
    pub(crate) extensions: crate::enrichment::PgExtensions,
    pub(crate) observers: crate::observe::Observers,
}
