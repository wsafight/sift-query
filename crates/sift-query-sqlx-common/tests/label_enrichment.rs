extern crate sift_query_core as sift_query;

use sift_query::RowValue;
use sift_query_derive::SearchEntity;
use sift_query_sqlx_common::{
    DictionaryLabelLoader, EnrichContext, ExtensionError, ExtensionFuture, Extensions, Label,
    LabelEnricher, LabelFailurePolicy, LabelLoader, MissingLabelPolicy, Page, PageEnricher, RowMap,
};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

fn row(pairs: &[(&str, RowValue)]) -> RowMap {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_owned(), value.clone()))
        .collect()
}

fn page(data: Vec<RowMap>) -> Page<RowMap> {
    Page {
        data,
        total_count: 0,
        summaries: Vec::new(),
        next_cursor: None,
    }
}

fn context() -> EnrichContext {
    EnrichContext {
        entity_name: "entity",
        operation: "list",
    }
}

fn loader() -> DictionaryLabelLoader {
    DictionaryLabelLoader::default().with_labels(
        "status_dict",
        [
            ("1".to_owned(), "Active".to_owned()),
            ("2".to_owned(), "Archived".to_owned()),
        ],
    )
}

#[tokio::test]
async fn labels_are_attached_to_matching_rows() {
    let enricher = LabelEnricher::new()
        .bind("status", "status_dict")
        .with_loader(loader());
    let input = page(vec![
        row(&[("status", RowValue::I64(1))]),
        row(&[("status", RowValue::I64(2))]),
    ]);
    let output = enricher.enrich(input, context()).await.unwrap();
    assert_eq!(
        output.data[0].get("statusLabel"),
        Some(&RowValue::Text("Active".to_owned()))
    );
    assert_eq!(
        output.data[1].get("statusLabel"),
        Some(&RowValue::Text("Archived".to_owned()))
    );
}

#[tokio::test]
async fn empty_pages_never_invoke_loaders() {
    struct CountingLoader(std::sync::Arc<AtomicUsize>);
    impl LabelLoader for CountingLoader {
        fn supports(&self, _: &str) -> bool {
            true
        }
        fn load(&self, _: &str, _: Vec<String>) -> ExtensionFuture<Vec<Label>> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Ok(Vec::new()) })
        }
    }
    let calls = std::sync::Arc::new(AtomicUsize::new(0));
    let enricher = LabelEnricher::new()
        .bind("status", "status_dict")
        .with_loader(CountingLoader(std::sync::Arc::clone(&calls)));
    let output = enricher.enrich(page(Vec::new()), context()).await.unwrap();
    assert_eq!(
        output.data,
        [] as [indexmap::map::IndexMap<std::string::String, sift_query::RowValue>; 0]
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0, "empty pages skip loaders");
}

#[tokio::test]
async fn missing_ids_follow_the_missing_label_policy() {
    let input_rows = || vec![row(&[("status", RowValue::I64(99))])];

    let omit = LabelEnricher::new()
        .bind("status", "status_dict")
        .with_loader(loader());
    let output = omit.enrich(page(input_rows()), context()).await.unwrap();
    assert!(
        !output.data[0].contains_key("statusLabel"),
        "omit leaves no key"
    );

    let null = LabelEnricher::new()
        .bind("status", "status_dict")
        .with_loader(loader())
        .with_missing_policy(MissingLabelPolicy::Null);
    let output = null.enrich(page(input_rows()), context()).await.unwrap();
    assert_eq!(output.data[0].get("statusLabel"), Some(&RowValue::Null));

    let error = LabelEnricher::new()
        .bind("status", "status_dict")
        .with_loader(loader())
        .with_missing_policy(MissingLabelPolicy::Error);
    assert!(matches!(
        error.enrich(page(input_rows()), context()).await,
        Err(ExtensionError::Rejected { .. })
    ));
}

#[tokio::test]
async fn loader_failures_fail_closed_unless_keep_rows_is_configured() {
    struct Broken;
    impl LabelLoader for Broken {
        fn supports(&self, _: &str) -> bool {
            true
        }
        fn load(&self, _: &str, _: Vec<String>) -> ExtensionFuture<Vec<Label>> {
            Box::pin(async { Err(ExtensionError::rejected("label", "database down")) })
        }
    }
    let input = || page(vec![row(&[("status", RowValue::I64(1))])]);
    let strict = LabelEnricher::new()
        .bind("status", "status_dict")
        .with_loader(Broken);
    assert!(strict.enrich(input(), context()).await.is_err());

    let lenient = LabelEnricher::new()
        .bind("status", "status_dict")
        .with_loader(Broken)
        .with_failure_policy(LabelFailurePolicy::KeepRows);
    let output = lenient.enrich(input(), context()).await.unwrap();
    assert!(
        !output.data[0].contains_key("statusLabel"),
        "rows survive without labels"
    );
}

#[tokio::test]
async fn non_textual_and_missing_source_values_are_skipped() {
    let enricher = LabelEnricher::new()
        .bind("status", "status_dict")
        .with_loader(loader());
    let input = page(vec![
        row(&[("status", RowValue::Null)]),
        row(&[("status", RowValue::Bool(true))]),
        row(&[]),
    ]);
    let output = enricher.enrich(input, context()).await.unwrap();
    for row in &output.data {
        assert!(!row.contains_key("statusLabel"));
    }
    // Textual and integer ids both resolve through the dictionary.
    let input = page(vec![row(&[("status", RowValue::Text("1".to_owned()))])]);
    let output = enricher.enrich(input, context()).await.unwrap();
    assert_eq!(
        output.data[0].get("statusLabel"),
        Some(&RowValue::Text("Active".to_owned()))
    );
}

#[tokio::test]
async fn duplicate_source_bindings_are_rejected() {
    let enricher = LabelEnricher::new()
        .bind("status", "a")
        .bind("status", "b")
        .with_loader(loader());
    assert!(matches!(
        enricher
            .enrich(page(vec![row(&[("status", RowValue::I64(1))])]), context())
            .await,
        Err(ExtensionError::Rejected { message, .. }) if message.contains("duplicate")
    ));
}

#[tokio::test]
async fn missing_or_ambiguous_loaders_are_rejected() {
    let input = || page(vec![row(&[("status", RowValue::I64(1))])]);
    let none = LabelEnricher::new().bind("status", "status_dict");
    assert!(matches!(
        none.enrich(input(), context()).await,
        Err(ExtensionError::Rejected { message, .. }) if message.contains("missing or ambiguous")
    ));
    let ambiguous = LabelEnricher::new()
        .bind("status", "status_dict")
        .with_loader(loader())
        .with_loader(loader());
    assert!(matches!(
        ambiguous.enrich(input(), context()).await,
        Err(ExtensionError::Rejected { message, .. }) if message.contains("missing or ambiguous")
    ));
}

#[tokio::test]
async fn loaders_must_not_return_duplicate_or_unrequested_ids() {
    struct Bad;
    impl LabelLoader for Bad {
        fn supports(&self, _: &str) -> bool {
            true
        }
        fn load(&self, _: &str, _: Vec<String>) -> ExtensionFuture<Vec<Label>> {
            Box::pin(async {
                Ok(vec![
                    Label {
                        id: "1".to_owned(),
                        label: "ok".to_owned(),
                    },
                    Label {
                        id: "1".to_owned(),
                        label: "dupe".to_owned(),
                    },
                ])
            })
        }
    }
    let enricher = LabelEnricher::new()
        .bind("status", "status_dict")
        .with_loader(Bad);
    assert!(matches!(
        enricher
            .enrich(page(vec![row(&[("status", RowValue::I64(1))])]), context())
            .await,
        Err(ExtensionError::Rejected { message, .. }) if message.contains("duplicate or unrequested")
    ));

    {
        struct Unrequested;
        impl LabelLoader for Unrequested {
            fn supports(&self, _: &str) -> bool {
                true
            }
            fn load(&self, _: &str, _: Vec<String>) -> ExtensionFuture<Vec<Label>> {
                Box::pin(async {
                    Ok(vec![
                        Label {
                            id: "1".to_owned(),
                            label: "ok".to_owned(),
                        },
                        Label {
                            id: "999".to_owned(),
                            label: "extra".to_owned(),
                        },
                    ])
                })
            }
        }
        let enricher = LabelEnricher::new()
            .bind("status", "status_dict")
            .with_loader(Unrequested);
        assert!(
            enricher
                .enrich(page(vec![row(&[("status", RowValue::I64(1))])]), context())
                .await
                .is_err()
        );
    }
}

#[tokio::test]
async fn id_budget_is_enforced_across_all_bindings() {
    let enricher = LabelEnricher::new()
        .bind("status", "status_dict")
        .with_loader(loader())
        .with_budget(1, Duration::from_secs(2));
    let input = page(vec![
        row(&[("status", RowValue::I64(1))]),
        row(&[("status", RowValue::I64(2))]),
    ]);
    assert!(matches!(
        enricher.enrich(input, context()).await,
        Err(ExtensionError::LabelIdLimit(1))
    ));
}

#[tokio::test]
async fn label_targets_must_not_collide_with_existing_columns() {
    let enricher = LabelEnricher::new()
        .bind("status", "status_dict")
        .with_loader(loader());
    let input = page(vec![row(&[
        ("status", RowValue::I64(1)),
        ("statusLabel", RowValue::Text("occupied".to_owned())),
    ])]);
    assert!(matches!(
        enricher.enrich(input, context()).await,
        Err(ExtensionError::Rejected { message, .. }) if message.contains("already exists")
    ));
}

#[test]
fn budget_configuration_validation() {
    assert!(LabelEnricher::new().with_concurrency(0).is_err());
    assert!(LabelEnricher::new().with_concurrency(1024).is_ok());
    assert!(LabelEnricher::new().with_concurrency(1025).is_err());
    assert!(
        LabelEnricher::new()
            .with_cache(0, Duration::from_secs(1))
            .is_err()
    );
    assert!(LabelEnricher::new().with_cache(1, Duration::ZERO).is_err());
    assert!(
        LabelEnricher::new()
            .with_cache(16_384, Duration::from_secs(1))
            .is_ok()
    );
    assert!(
        LabelEnricher::new()
            .with_cache(16_385, Duration::from_secs(1))
            .is_err()
    );
}

#[tokio::test]
async fn cached_labels_skip_the_loader_on_repeat_lookups() {
    struct Counting {
        calls: std::sync::Arc<AtomicUsize>,
    }
    impl LabelLoader for Counting {
        fn supports(&self, key: &str) -> bool {
            key == "status_dict"
        }
        fn load(&self, _: &str, ids: Vec<String>) -> ExtensionFuture<Vec<Label>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let labels = ids
                .into_iter()
                .map(|id| Label {
                    id: id.clone(),
                    label: format!("L{id}"),
                })
                .collect();
            Box::pin(async move { Ok(labels) })
        }
    }
    let calls = std::sync::Arc::new(AtomicUsize::new(0));
    let enricher = LabelEnricher::new()
        .bind("status", "status_dict")
        .with_loader(Counting {
            calls: std::sync::Arc::clone(&calls),
        })
        .with_cache(64, Duration::from_secs(60))
        .unwrap();
    let input = || page(vec![row(&[("status", RowValue::I64(1))])]);
    let first = enricher.enrich(input(), context()).await.unwrap();
    assert_eq!(
        first.data[0].get("statusLabel"),
        Some(&RowValue::Text("L1".to_owned()))
    );
    // Second run: the label must come from cache with identical output.
    let second = enricher.enrich(input(), context()).await.unwrap();
    assert_eq!(first.data, second.data);
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "the second lookup must hit the cache"
    );
}

#[test]
fn from_entity_builds_bindings_from_derived_metadata() {
    #[derive(Debug, SearchEntity)]
    #[search_entity(stable_order = "id:asc")]
    struct Labeled {
        #[search_field(sortable, operators = [Eq], label = "status_dict")]
        #[allow(dead_code)]
        id: i64,
    }
    let _enricher = LabelEnricher::new().from_entity::<Labeled>();
    // Construction exercises the derive binding fold; behavior is covered by
    // the dictionary tests above.
}

#[tokio::test]
async fn extensions_pipeline_preserves_page_invariants() {
    // An enricher that drops rows violates the invariant and is rejected.
    struct Shrinking;
    impl PageEnricher for Shrinking {
        fn enrich(
            &self,
            mut page: Page<RowMap>,
            _: EnrichContext,
        ) -> ExtensionFuture<Page<RowMap>> {
            page.data.pop();
            Box::pin(async move { Ok(page) })
        }
    }
    let mut extensions = Extensions::default();
    extensions.push_page_enricher(Shrinking);
    let result = extensions
        .enrich_page(
            "entity",
            "list",
            page(vec![row(&[("id", RowValue::I64(1))])]),
        )
        .await;
    assert!(matches!(
        result,
        Err(ExtensionError::Rejected {
            extension: "page_enricher",
            ..
        })
    ));

    // Metadata mutations are equally rejected.
    {
        struct CountInflating;
        impl PageEnricher for CountInflating {
            fn enrich(
                &self,
                mut page: Page<RowMap>,
                _: EnrichContext,
            ) -> ExtensionFuture<Page<RowMap>> {
                page.total_count += 1;
                Box::pin(async move { Ok(page) })
            }
        }
        let mut extensions = Extensions::default();
        extensions.push_page_enricher(CountInflating);
        assert!(
            extensions
                .enrich_page(
                    "entity",
                    "list",
                    page(vec![row(&[("id", RowValue::I64(1))])])
                )
                .await
                .is_err()
        );
    }

    // A pass-through label enricher composes cleanly and preserves metadata.
    let mut extensions = Extensions::default();
    assert_eq!(extensions.page_enricher_count(), 0);
    extensions.push_page_enricher(
        LabelEnricher::new()
            .bind("status", "status_dict")
            .with_loader(loader()),
    );
    assert_eq!(extensions.page_enricher_count(), 1);
    let mut input = page(vec![row(&[("status", RowValue::I64(1))])]);
    input.total_count = 5;
    input.next_cursor = Some("cursor".to_owned());
    let output = extensions
        .enrich_page("entity", "list", input)
        .await
        .unwrap();
    assert_eq!(output.total_count, 5);
    assert_eq!(output.next_cursor.as_deref(), Some("cursor"));
    assert_eq!(output.data.len(), 1);
    assert_eq!(
        output.data[0].get("statusLabel"),
        Some(&RowValue::Text("Active".to_owned()))
    );
}
