//! Verifies that `MetricsObserver` emits facade metrics for completed
//! observations using a recording test sink, without any external service.
#![cfg(feature = "metrics")]
extern crate sift_query_core as sift_query;

use metrics::{
    Counter, Gauge, Histogram, Key, KeyName, Metadata, Recorder, SharedString, Unit,
};
use metrics::{CounterFn, GaugeFn, HistogramFn};
use sift_query_core::{RawParams, ServerScope};
use sift_query_derive::SearchEntity;
use sift_query_sqlite::{MetricsObserver, SqliteSiftQuery};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Debug, sqlx::FromRow, SearchEntity)]
#[search_entity(from = "items", default_order = "id:asc", stable_order = "id:asc")]
struct Item {
    #[search_field(column = "id", sortable)]
    id: i64,
}

#[derive(Debug, Default)]
struct NoopGaugeFn;
impl GaugeFn for NoopGaugeFn {
    fn increment(&self, _: f64) {}
    fn decrement(&self, _: f64) {}
    fn set(&self, _: f64) {}
}

#[derive(Clone, Debug, Default)]
struct Sink {
    counters: Arc<AtomicU64>,
    durations: Arc<Mutex<Vec<f64>>>,
    keys: Arc<Mutex<Vec<String>>>,
}

impl Recorder for Sink {
    fn describe_counter(&self, _: KeyName, _: Option<Unit>, _: SharedString) {}
    fn describe_gauge(&self, _: KeyName, _: Option<Unit>, _: SharedString) {}
    fn describe_histogram(&self, _: KeyName, _: Option<Unit>, _: SharedString) {}
    fn register_counter(&self, key: &Key, _: &Metadata<'_>) -> Counter {
        self.keys.lock().unwrap().push(key.to_string());
        let counters = Arc::clone(&self.counters);
        Counter::from_arc(Arc::new(CounterMove(counters)))
    }
    fn register_gauge(&self, _: &Key, _: &Metadata<'_>) -> Gauge {
        Gauge::from_arc(Arc::new(NoopGaugeFn))
    }
    fn register_histogram(&self, key: &Key, _: &Metadata<'_>) -> Histogram {
        self.keys.lock().unwrap().push(key.to_string());
        let durations = Arc::clone(&self.durations);
        Histogram::from_arc(Arc::new(HistogramMove(durations)))
    }
}

#[derive(Debug)]
struct CounterMove(Arc<AtomicU64>);
impl CounterFn for CounterMove {
    fn increment(&self, value: u64) {
        self.0.fetch_add(value, Ordering::Relaxed);
    }
    fn absolute(&self, value: u64) {
        self.0.store(value, Ordering::Relaxed);
    }
}

#[derive(Debug)]
struct HistogramMove(Arc<Mutex<Vec<f64>>>);
impl HistogramFn for HistogramMove {
    fn record(&self, value: f64) {
        self.0.lock().unwrap().push(value);
    }
}

#[tokio::test]
async fn metrics_observer_records_operations_durations_and_outcomes() {
    let sink = Sink::default();
    let recorded = sink.clone();
    // This test binary is the only recorder consumer in its process, so a
    // global recorder is safe here; `set_global_recorder` fails if another
    // test ever joins this binary and would need thread-local scoping.
    metrics::set_global_recorder(sink).expect("global recorder must install once");
    let pool = sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap();
    sqlx::query("CREATE TABLE items (id INTEGER NOT NULL)")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO items (id) VALUES (1), (2)")
        .execute(&pool)
        .await
        .unwrap();
    let search = SqliteSiftQuery::new(pool)
        .with_query_observer(MetricsObserver)
        .with_slow_query_threshold(std::time::Duration::from_nanos(1));
    let query = search
        .parse::<Item>(&RawParams::parse("").unwrap())
        .unwrap();
    let page = search
        .search(&query, &ServerScope::unrestricted())
        .await
        .unwrap();
    assert_eq!(page.total_count, 2);
    // A parameter failure is observed with a distinct outcome label.
    assert!(
        search
            .search::<Item>(
                &RawParams::parse("size=99999").unwrap(),
                &ServerScope::unrestricted()
            )
            .await
            .is_err()
    );

    let keys = recorded.keys.lock().unwrap().clone();
    assert!(
        keys.iter()
            .any(|key| key.contains("sift_query_operations_total")),
        "{keys:?}"
    );
    assert!(
        keys.iter()
            .any(|key| key.contains("sift_query_duration_seconds")),
        "{keys:?}"
    );
    assert!(
        keys.iter()
            .any(|key| key.contains("sift_query_rows_returned")),
        "{keys:?}"
    );
    assert!(recorded.counters.load(Ordering::Relaxed) >= 2);
    assert!(recorded.durations.lock().unwrap().len() >= 2);
}
