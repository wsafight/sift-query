//! Peak-memory profile for the CPU-side query pipeline.
//!
//! This is not a Criterion benchmark: it measures resident-set growth across
//! warmed steady-state workloads so regressions show up as growth after the
//! allocator has reached its plateau. Run it on target hardware through
//! `scripts/collect-performance-baseline.sh`; the output is machine-readable
//! `key=value` lines suitable for archival and diffing.
//!
//! Units are normalized to bytes across platforms (Linux reports kilobytes
//! through `ru_maxrss`, macOS reports bytes).
use std::hint::black_box;
use std::io;

use sift_query_core::{
    EntityLimits, EntityMeta, FieldId, FieldKind, FieldMeta, Operator, OperatorSet, OrderMeta,
    ParamParser, QueryPlan, QueryPolicy, QueryTarget, RawParams, RowValue, SearchEntity,
    ServerScope, SortOrder, ValueType,
};
use sift_query_sqlx::QueryShapeCache;
use sift_query_sqlx_common::{CsvColumn, RowMap, write_row_batch};
use tokio::io::AsyncWrite;

const ID_OPS: &[Operator] = &[Operator::Eq];
const VALUE_OPS: &[Operator] = &[Operator::Eq, Operator::InList];
const NAME_OPS: &[Operator] = &[Operator::Eq, Operator::StartWith];
static FIELDS: &[FieldMeta] = &[
    FieldMeta {
        id: FieldId(0),
        public_name: "id",
        column: "b.id",
        result_alias: Some("id"),
        value_type: ValueType::I64,
        kind: FieldKind::Scalar,
        filterable: true,
        selectable: true,
        sortable: true,
        operators: OperatorSet(ID_OPS),
    },
    FieldMeta {
        id: FieldId(1),
        public_name: "value",
        column: "b.value",
        result_alias: Some("value"),
        value_type: ValueType::I32,
        kind: FieldKind::Scalar,
        filterable: true,
        selectable: true,
        sortable: false,
        operators: OperatorSet(VALUE_OPS),
    },
    FieldMeta {
        id: FieldId(2),
        public_name: "name",
        column: "b.name",
        result_alias: Some("name"),
        value_type: ValueType::Text,
        kind: FieldKind::Scalar,
        filterable: true,
        selectable: true,
        sortable: false,
        operators: OperatorSet(NAME_OPS),
    },
];
static ORDER: &[OrderMeta] = &[OrderMeta {
    field: FieldId(0),
    direction: SortOrder::Asc,
}];
static META: EntityMeta = EntityMeta {
    entity_name: "MemoryEntity",
    from: "memory_entity b",
    base_where: None,
    fixed_having: None,
    distinct: false,
    fields: FIELDS,
    default_order: ORDER,
    stable_order: ORDER,
    limits: EntityLimits {
        max_page_size: 100,
        max_offset: 20_000,
        timeout_ms: 5_000,
    },
    schema_fingerprint: 42,
};

struct MemoryEntity;

impl SearchEntity for MemoryEntity {
    const META: &'static EntityMeta = &META;
}

const TWENTY_CONDITIONS: &str = concat!(
    "G0.value=0&G1.value=1&G2.value=2&G3.value=3&G4.value=4&",
    "G5.value=5&G6.value=6&G7.value=7&G8.value=8&G9.value=9&",
    "G10.value=10&G11.value=11&G12.value=12&G13.value=13&G14.value=14&",
    "G15.value=15&G16.value=16&G17.value=17&G18.value=18&G19.value=19"
);

/// Peak resident set size in bytes.
///
/// Linux reports the exact high-water mark through `/proc/self/status`
/// (`VmHWM`), which is where target-hardware validation runs. Other platforms
/// fall back to the current RSS sampled through `ps`, which still detects
/// growth across scenarios even though it misses transient peaks.
fn peak_rss_bytes() -> u64 {
    #[cfg(target_os = "linux")]
    {
        if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
            for line in status.lines() {
                if let Some(rest) = line.strip_prefix("VmHWM:") {
                    let kilobytes = rest
                        .split_whitespace()
                        .next()
                        .and_then(|value| value.parse::<u64>().ok())
                        .unwrap_or(0);
                    return kilobytes * 1024;
                }
            }
        }
        return 0;
    }
    #[cfg(not(target_os = "linux"))]
    {
        let output = std::process::Command::new("ps")
            .args(["-o", "rss=", "-p"])
            .arg(std::process::id().to_string())
            .output();
        output
            .ok()
            .and_then(|out| String::from_utf8(out.stdout).ok())
            .and_then(|text| text.trim().parse::<u64>().ok())
            .map_or(0, |kilobytes| kilobytes * 1024)
    }
}

fn report(scenario: &str, iterations: u64, peak_before: u64, peak_after: u64) {
    println!("scenario={scenario}");
    println!("  iterations={iterations}");
    println!("  peak_rss_before_bytes={peak_before}");
    println!("  peak_rss_after_bytes={peak_after}");
    println!(
        "  peak_rss_growth_bytes={}",
        peak_after.saturating_sub(peak_before)
    );
}

fn make_plan(raw: &str) -> QueryPlan<MemoryEntity> {
    let policy = QueryPolicy::default();
    let query = ParamParser::new(&policy)
        .unwrap()
        .parse::<MemoryEntity>(&RawParams::parse(raw).unwrap())
        .unwrap();
    QueryPlan::new(&query, &ServerScope::unrestricted(), QueryTarget::TypedPage).unwrap()
}

/// Parses, plans and renders the twenty-condition query in a loop. Growth
/// after warmup indicates a per-query allocation leak.
fn parse_plan_render_memory() {
    let policy = QueryPolicy::default();
    let scope = ServerScope::<MemoryEntity>::unrestricted();
    let iterations = 100_000u64;
    let warmup = iterations / 10;
    let mut peak_before = 0;
    for iteration in 0..iterations {
        let raw = RawParams::parse(black_box(TWENTY_CONDITIONS)).unwrap();
        let query = ParamParser::new(&policy)
            .unwrap()
            .parse::<MemoryEntity>(&raw)
            .unwrap();
        let plan = QueryPlan::new(&query, &scope, QueryTarget::TypedPage).unwrap();
        black_box(sift_query_sqlx::PgRenderer.render_list(&plan).unwrap());
        if iteration + 1 == warmup {
            peak_before = peak_rss_bytes();
        }
    }
    report(
        "parse_plan_render",
        iterations,
        peak_before,
        peak_rss_bytes(),
    );
}

/// Churns a small template cache with high-cardinality query shapes. Growth
/// after warmup indicates an eviction leak in the LRU cache.
fn template_cache_eviction_memory() {
    let cache = QueryShapeCache::new(16).unwrap();
    let plans = (0..256)
        .map(|bits| {
            let conditions = (0..8)
                .map(|index| format!("G{index}.value={index}"))
                .collect::<Vec<_>>()
                .join("&");
            let mut expr = "G0".to_owned();
            for index in 1..8 {
                expr = format!(
                    "({expr}{}G{index})",
                    if bits & (1 << index) == 0 { "%26" } else { "|" }
                );
            }
            make_plan(&format!("{conditions}&gexpr={expr}"))
        })
        .collect::<Vec<_>>();
    let iterations = 50_000u64;
    let warmup = iterations / 10;
    let mut peak_before = 0;
    for iteration in 0..iterations {
        #[allow(clippy::cast_possible_truncation)]
        let index = iteration as usize % plans.len();
        let plan = &plans[index];
        black_box(cache.render_list(plan).unwrap());
        if iteration + 1 == warmup {
            peak_before = peak_rss_bytes();
        }
    }
    report(
        "template_cache_eviction_capacity16",
        iterations,
        peak_before,
        peak_rss_bytes(),
    );
}

struct Sink;

impl AsyncWrite for Sink {
    fn poll_write(
        self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
        buffer: &[u8],
    ) -> std::task::Poll<io::Result<usize>> {
        std::task::Poll::Ready(Ok(buffer.len()))
    }

    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<io::Result<()>> {
        std::task::Poll::Ready(Ok(()))
    }

    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<io::Result<()>> {
        std::task::Poll::Ready(Ok(()))
    }
}

/// Streams CSV rows into a sink. Growth after warmup indicates that row or
/// line buffers scale with export volume instead of staying bounded.
async fn csv_export_memory() {
    let columns = vec![
        CsvColumn::new("id", "ID"),
        CsvColumn::new("value", "Value"),
        CsvColumn::new("name", "Name"),
    ];
    let row = || {
        let mut map = RowMap::new();
        map.insert("id".to_owned(), RowValue::I64(42));
        map.insert("value".to_owned(), RowValue::I32(7));
        map.insert(
            "name".to_owned(),
            RowValue::Text("alpha,beta\"quoted\nmulti".to_owned()),
        );
        map
    };
    let batch = (0..256).map(|_| row()).collect::<Vec<_>>();
    let iterations = 800u64; // 204800 rows in total
    let warmup = iterations / 10;
    let mut writer = Sink;
    let mut peak_before = 0;
    for iteration in 0..iterations {
        write_row_batch(&mut writer, black_box(&batch), &columns)
            .await
            .unwrap();
        if iteration + 1 == warmup {
            peak_before = peak_rss_bytes();
        }
    }
    report(
        "csv_export_204800_rows",
        iterations,
        peak_before,
        peak_rss_bytes(),
    );
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    println!("platform={}", std::env::consts::OS);
    println!("arch={}", std::env::consts::ARCH);
    println!("peak_rss_at_start_bytes={}", peak_rss_bytes());
    parse_plan_render_memory();
    template_cache_eviction_memory();
    csv_export_memory().await;
    println!("peak_rss_at_end_bytes={}", peak_rss_bytes());
}
