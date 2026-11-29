//! Operational metrics export through the `metrics` facade.
//!
//! [`MetricsObserver`] turns every completed query observation into facade
//! calls on the `metrics` crate, so applications can expose `SiftQuery` through
//! any recorder they already run (Prometheus via `metrics-exporter-prometheus`,
//! OpenTelemetry via `metrics-opentelemetry`, `StatsD`, and others) without
//! `SiftQuery` depending on a specific telemetry pipeline.
//!
//! ```toml
//! sift-query-sqlx-common = { version = "0.2", features = ["metrics"] }
//! metrics = "0.24"
//! ```
//!
//! ```ignore
//! use sift_query_sqlx_common::MetricsObserver;
//! let search = MySqlSiftQuery::new(pool).with_query_observer(MetricsObserver);
//! ```
//!
//! ## Exported series
//!
//! All series carry the labels `entity`, `operation`, and `outcome` unless
//! noted. Label values come from server-declared entity names and fixed
//! operation/outcome vocabularies — never from request parameters — so
//! cardinality is bounded by the application schema.
//!
//! | series | kind | labels |
//! |---|---|---|
//! | `sift_query_operations_total` | counter | entity, operation, outcome |
//! | `sift_query_slow_operations_total` | counter | entity, operation |
//! | `sift_query_duration_seconds` | histogram | entity, operation, outcome |
//! | `sift_query_rows_returned` | histogram | entity, operation, outcome |
use crate::observe::{QueryObservation, QueryObserver};

/// A [`QueryObserver`] that exports every completed query observation through
/// the `metrics` facade.
///
/// The observer is cheap to clone into several executors; it is a unit struct
/// because the facade holds the global recorder.
#[derive(Debug, Clone, Copy, Default)]
pub struct MetricsObserver;

impl QueryObserver for MetricsObserver {
    fn completed(&self, observation: &QueryObservation) {
        let labels = [
            ("entity", observation.entity),
            ("operation", observation.operation),
            ("outcome", observation.outcome),
        ];
        metrics::counter!("sift_query_operations_total", &labels).increment(1);
        metrics::histogram!("sift_query_duration_seconds", &labels)
            .record(observation.duration.as_secs_f64());
        #[allow(clippy::cast_precision_loss)]
        let rows_returned = observation.rows_returned as f64;
        metrics::histogram!("sift_query_rows_returned", &labels).record(rows_returned);
        if observation.slow {
            metrics::counter!(
                "sift_query_slow_operations_total",
                "entity" => observation.entity,
                "operation" => observation.operation,
            )
            .increment(1);
        }
    }
}
