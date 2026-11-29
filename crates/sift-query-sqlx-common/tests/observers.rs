extern crate sift_query_core as sift_query;

use futures_util::StreamExt;
use sift_query_sqlx_common::{
    Observers, QueryObservation, QueryObserver, SearchError, TimeoutStage,
};
use std::sync::{Arc, Mutex};
use std::time::Duration;

type Records = Arc<Mutex<Vec<(String, &'static str, usize, bool)>>>;

struct Recorder {
    records: Records,
}

impl QueryObserver for Recorder {
    fn completed(&self, observation: &QueryObservation) {
        self.records.lock().unwrap().push((
            observation.outcome.to_owned(),
            observation.operation,
            observation.rows_returned,
            observation.slow,
        ));
    }
}

fn observers_with(records: &Records) -> Observers {
    Observers::default().with_query_observer(Recorder {
        records: Arc::clone(records),
    })
}

fn take(records: &Records) -> Vec<(String, &'static str, usize, bool)> {
    std::mem::take(&mut *records.lock().unwrap())
}

#[tokio::test]
async fn successful_observations_report_rows_and_success() {
    let records = Records::default();
    let observers = observers_with(&records);
    let rows = observers
        .observe(
            "entity",
            "list",
            async { Ok::<_, SearchError>(vec![1, 2, 3]) },
            Vec::len,
        )
        .await
        .unwrap();
    assert_eq!(rows, vec![1, 2, 3]);
    let observed = take(&records);
    assert_eq!(observed.len(), 1);
    assert_eq!(observed[0].0, "success");
    assert_eq!(observed[0].1, "list");
    assert_eq!(observed[0].2, 3);
    assert!(!observed[0].3, "no slow threshold configured");
}

#[tokio::test]
async fn error_variants_map_to_stable_outcome_classes() {
    let cases: Vec<(SearchError, &'static str)> = vec![
        (SearchError::Bind("x".to_owned()), "parameter"),
        (SearchError::Timeout(TimeoutStage::Scan), "timeout"),
        (
            SearchError::Decode {
                column: "c".to_owned(),
                reason: "r".to_owned(),
            },
            "decode",
        ),
        (SearchError::ScanLimitExceeded { max_rows: 1 }, "budget"),
        (SearchError::ScanQueueFull, "budget"),
    ];
    for (error, expected) in cases {
        let records = Records::default();
        let observers = observers_with(&records);
        let result = observers
            .observe(
                "entity",
                "scan",
                async move { Err::<Vec<u8>, _>(error) },
                Vec::len,
            )
            .await;
        assert!(result.is_err());
        let observed = take(&records);
        assert_eq!(observed.len(), 1);
        assert_eq!(observed[0].0, expected, "outcome class");
        assert_eq!(observed[0].2, 0, "no rows on failure");
    }
}

#[tokio::test]
async fn slow_thresholds_marks_observations_slow() {
    let records = Records::default();
    let observers = observers_with(&records).with_slow_query_threshold(Duration::from_millis(0));
    observers
        .observe(
            "entity",
            "list",
            async {
                tokio::task::yield_now().await;
                Ok::<_, SearchError>(Vec::<u8>::new())
            },
            Vec::len,
        )
        .await
        .unwrap();
    let observed = take(&records);
    assert!(observed[0].3, "zero threshold means everything is slow");

    let records = Records::default();
    let observers = observers_with(&records).with_slow_query_threshold(Duration::from_secs(3600));
    observers
        .observe(
            "entity",
            "list",
            async { Ok::<_, SearchError>(Vec::<u8>::new()) },
            Vec::len,
        )
        .await
        .unwrap();
    assert!(!take(&records)[0].3, "one hour threshold never trips");
}

#[tokio::test]
async fn entity_specific_thresholds_apply_per_entity() {
    use sift_query_derive::SearchEntity;

    #[derive(Debug, SearchEntity)]
    #[search_entity(stable_order = "id:asc")]
    struct Watched {
        #[search_field(sortable, operators = [Eq])]
        #[allow(dead_code)]
        id: i64,
    }

    let records = Records::default();
    let observers = observers_with(&records)
        .with_entity_slow_query_threshold::<Watched>(Duration::from_millis(0));
    observers
        .observe(
            "Watched",
            "list",
            async { Ok::<_, SearchError>(Vec::<u8>::new()) },
            Vec::len,
        )
        .await
        .unwrap();
    observers
        .observe(
            "Other",
            "list",
            async { Ok::<_, SearchError>(Vec::<u8>::new()) },
            Vec::len,
        )
        .await
        .unwrap();
    let observed = take(&records);
    assert_eq!(observed.len(), 2);
    assert!(
        observed[0].3,
        "entity threshold trips for the matching entity"
    );
    assert!(!observed[1].3, "no threshold for other entities");
}

#[tokio::test]
async fn observe_stream_counts_rows_and_marks_completion() {
    let records = Records::default();
    let observers = observers_with(&records);
    let stream = observers
        .observe_stream("entity", "scan", || {
            Ok::<_, SearchError>(Box::pin(futures_util::stream::iter(vec![
                Ok::<u8, SearchError>(1),
                Ok(2),
                Ok(3),
            ])))
        })
        .unwrap();
    let collected: Vec<_> = stream.collect().await;
    assert_eq!(collected.len(), 3);
    // Dropping the collected stream end completes the guard.
    drop(collected);
    let observed = take(&records);
    assert_eq!(observed.len(), 1);
    assert_eq!(observed[0].0, "success");
    assert_eq!(observed[0].2, 3);
}

#[tokio::test]
async fn observe_stream_records_stream_errors() {
    let records = Records::default();
    let observers = observers_with(&records);
    let stream = observers
        .observe_stream("entity", "scan", || {
            Ok::<_, SearchError>(Box::pin(futures_util::stream::iter(vec![
                Ok::<u8, SearchError>(1),
                Err(SearchError::ScanQueueFull),
            ])))
        })
        .unwrap();
    let collected: Vec<_> = stream.collect().await;
    assert_eq!(collected.len(), 2);
    drop(collected);
    let observed = take(&records);
    assert_eq!(observed[0].0, "budget");
    assert_eq!(observed[0].2, 1, "only the successful row counts");
}

#[test]
fn observe_stream_reports_build_failures() {
    let records = Records::default();
    let observers = observers_with(&records);
    let result =
        observers.observe_stream::<u8>("entity", "scan", || Err(SearchError::ScanQueueFull));
    assert!(result.is_err());
    let observed = take(&records);
    assert_eq!(observed.len(), 1);
    assert_eq!(observed[0].0, "budget");
}

struct Panicking;
impl QueryObserver for Panicking {
    fn completed(&self, _: &QueryObservation) {
        panic!("observer blew up");
    }
}

#[tokio::test]
async fn panicking_observers_do_not_poison_the_caller() {
    let observers = Observers::default().with_query_observer(Panicking);
    let result = observers
        .observe(
            "entity",
            "list",
            async { Ok::<_, SearchError>(vec![1]) },
            Vec::len,
        )
        .await;
    assert_eq!(result.unwrap(), vec![1], "observer panics are swallowed");
}

#[test]
fn begin_guards_can_be_driven_manually() {
    let records = Records::default();
    let observers = observers_with(&records);
    {
        let mut guard = observers.begin("entity", "count");
        guard.set_rows(7);
        guard.set_outcome("success");
    }
    let observed = take(&records);
    assert_eq!(observed.len(), 1);
    assert_eq!(observed[0].0, "success");
    assert_eq!(observed[0].2, 7);
}

#[test]
fn uncompleted_guards_report_cancelled() {
    let records = Records::default();
    let observers = observers_with(&records);
    drop(observers.begin("entity", "count"));
    assert_eq!(take(&records)[0].0, "cancelled");
}
