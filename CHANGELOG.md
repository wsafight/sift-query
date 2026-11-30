# Changelog

## 0.4.0 — 2026-11-30

### Added

- **PostgreSQL planner & estimated count strategies**: added `CountStrategy::Planned` (uses PostgreSQL `EXPLAIN (FORMAT JSON)` `Plan Rows` without executing `COUNT(*)`) and `CountStrategy::Estimated { threshold }` (uses exact `COUNT(*)` when estimated rows are at or below `threshold`, otherwise returns the planner estimate).
- **Bidirectional, filter-bound cursor pagination**:
  - Added `CursorDirection` (`Forward` / `Backward`) and v2 signed cursor framing (`CursorCodec::encode_with_options`, `CursorCodec::decode_with_filter`) that binds a deterministic 64-bit `PredicateArena::fingerprint()` into issued cursor tokens. Changing query filters while reusing a previous cursor is now rejected before touching the database; legacy v1 tokens remain decodable.
  - Added `prev_cursor` and `has_prev` fields (with `CursorPage::with_prev`) across PostgreSQL, MySQL/MariaDB, and SQLite (`search_cursor`, `search_map_cursor`, `search_as_cursor`), plus `QueryBuilder::cursor_first` and `QueryBuilder::cursor_before`.
- **Portable MySQL / SQLite facets & numeric buckets**: added `facets` (including disjunctive `excluding_self_filter()` while preserving `base_where` and `ServerScope`) and `numeric_buckets` on `MySqlSiftQuery` and `SqliteSiftQuery` via `sift-query-sqlx-common`.
- **Time-series bucket gap filling**: added `TimeBucketRequest::with_fill_missing(start, end)` and `apply_fill_missing` (under `chrono`, capped at 1,000 buckets) to fill missing zero-count buckets across `hour`/`day`/`week`/`month` ranges while preserving explicit `"null"` buckets.
- **Bounded two-query relation preloading**: added `RelationEnricher`, `RelationLoader`, `RelationCardinality` (`BelongsTo` / `HasMany { max_items_per_key }`), and `MissingRelationPolicy` in `sift-query-sqlx-common` (re-exported by `sift-query`) for bounded batch preloading without distorting `COUNT(*)` or cursor pagination.
- **Google AIP-160 filter parser (`aip160` feature)**: added `sift_query::aip160::parse::<E>(input, &policy)` supporting a bounded AIP-160 subset (`=`, `!=`, `<`, `<=`, `>`, `>=`, `:`, `AND`/implicit conjunction, `OR`, `NOT`/`-`, grouping, and quoted literals) validated through `ParamParser`.
- **`utoipa` OpenAPI 3.1 integration (`utoipa` feature)**: added `metadata::utoipa_parameters`, `metadata::utoipa_request_body`, and `metadata::apply_to_operation` for direct Swagger/OpenAPI integration.
- **TypeScript `@sift-query/client` package & adapters**: upgraded `clients/package.json` with npm exports and `sift-query-gen` CLI bin, and added zero-dependency TanStack Table (`clients/tanstack-table.ts`) and Refine DataProvider (`clients/refine.ts`) adapters.

## 0.3.1 — 2026-11-30

### Added

- **Zero-downtime cursor key rotation**: `CursorCodec::with_keys` and `CursorCodec::with_fallback_key` accept up to 8 verification-only fallback keys while signing new cursors with the primary key.
- **PostgreSQL `StatementTimeoutMode::PoolDefault`**: `PgExecutionPolicy::with_statement_timeout_mode` allows delegating `statement_timeout` to the connection pool's session default, eliminating 2 round-trips (`SET` / `RESET statement_timeout`) per query.
- **MySQL / SQLite window count**: `MySqlExecutionPolicy::with_window_count(true)` and `SqliteExecutionPolicy::with_window_count(true)` use `COUNT(*) OVER()` to return rows and total count in a single round-trip on eligible queries (automatically falling back to `COUNT(*)` on empty pages), integrated with `TemplateCache`.
- **Security CI**: added a scheduled and push-triggered `cargo-audit` workflow (`.github/workflows/security.yml`).

### Performance

- **SQL rendering, cache & parser**: switched PostgreSQL predicate rendering to single-buffer writes, eliminated redundant allocations on template-cache lookups, and added borrowed control-parameter handling with a fast path for flat (non-grouped) queries in `ParamParser` (`parse_plan_render_20_conditions`: -17.3%).

### Changed

- **Security dependency floor**: raised the workspace minimum `actix-web` version from `4.11.0` to `4.20.0` and updated vulnerable transitive dependencies.
- **Documentation site**: served English at the root path `/` and Chinese under `/zh/`, with automatic redirects for legacy `/en/*` paths.

## 0.3.0 — 2026-11-30

### Breaking Changes

- **1.0-gate API stability**: completed public enum exhaustiveness audit, marked all user-constructible configuration structs (`QueryLimits`, `ParamNames`, `ScopeLimits`, `ScanPolicy`, `CsvExportPolicy`, `NdjsonExportPolicy`, `SearchParamConfig`, `PgExecutionPolicy`, `MySqlExecutionPolicy`, `SqliteExecutionPolicy`) as `#[non_exhaustive]` with `with_*` builder setters, and marked all engine output/report structs (`Page`, `CursorPage`, `SummaryValue`, `BucketEntry`, `BucketResult`, `FacetBucket`, `FacetResult`, `FacetPage`, `FacetResultSet`, `QueryObservation`, `PublicError`, `ParamDiagnostic`, `SchemaColumnReport`, `SchemaValidationReport`, `SchemaValidationError`, `QueryDiagnosticReport`, `DiagnosticStage`, `IndexAdvice`, `ShapeCacheStats`, `DecodeError`) as `#[non_exhaustive]` with explicit `::new(...)` constructors where needed.

### Added

- **MySQL/MariaDB fault matrix**: 11 integration tests covering list/cluster query timeouts, scan and export budget deadlines, mid-flight stream cancellation with connection release, typed/map decode mismatches, fractional decimal summary rejection, missing-table errors, and pool survival after every cancellation path. Wired into CI for both MySQL 8.4 and MariaDB 11.4.
- **Peak memory profile**: `memory_profile` bench in `sift-query-sqlx` measures resident-set growth for parse/plan/render loops, high-cardinality template-cache eviction, and batched CSV export after warmup. Integrated into `scripts/collect-performance-baseline.sh` and documented in the performance guide.
- **`metrics` feature**: opt-in `MetricsObserver` in `sift-query-sqlx-common` (re-exported by all backends and the umbrella crate) exports `sift_query_operations_total`, `sift_query_slow_operations_total`, `sift_query_duration_seconds`, and `sift_query_rows_returned` through the `metrics` facade with bounded `entity`/`operation`/`outcome` labels. Compatible with Prometheus, OpenTelemetry, and StatsD recorders.
- **Renderer fuzz target**: new `render` fuzz target asserts the central renderer invariant (user values never inlined into generated SQL) across MySQL and SQLite dialects; added to the scheduled fuzz matrix.
- **Portable instance-owned template cache**: `MySqlSiftQuery` and `SqliteSiftQuery` (`PortableExecutor`) now each own an isolated bounded SQL template cache (capacity 512) with `clear_shape_cache()`, preventing cross-instance eviction.

### Changed

- **Feature additivity**: made the umbrella `web` surface and `metrics` feature strictly additive (`sift-query-sqlx-common?/metrics`), so enabling `metrics` alone does not pull in `sqlx-common`.

### Fixed

- **SQL rendering**: parameterized PostgreSQL time-bucket timezones (`AT TIME ZONE $N`) with a strict ASCII allowlist in `TimeBucketRequest`, and unified single-pass `Operator::Custom` placeholder scanning and template-cache bind ordering across PostgreSQL and portable backends.
- **PostgreSQL execution & diagnostics**: resolved configured partitions in `PgSiftQuery::diagnose`, reused a single connection/timeout setup across `validate_schema` and `diagnose`, derived `PgSiftQuery::new` defaults from `PgExecutionPolicy::default()`, and made `ParallelBestEffort` fall back to `SequentialBestEffort` when `max_connections < 2`.

## 0.2.0 — 2026-11-26

### Breaking Changes

- Unified shared backend types (`Page`, `CursorPage`, `RowMap`, `SummaryValue`, `ScanPolicy`, `TimeoutStage`, `QueryObservation`, `QueryObserver`, `ExtensionError`, `LabelEnricher`, `PageEnricher`, `TypedPageEnricher`, `CsvColumn`, `CsvExportPolicy`, `ExportLimiter`, and web extractors) in `sift-query-sqlx-common` and re-exported them directly from `sift-query` and `sift-query-sqlx`, removing duplicate backend-prefixed aliases such as `MySqlPage`, `SqliteScanPolicy`, and `mysql_web`.
- Simplified `sift-query` feature flags by removing redundant `mysql-*` and `sqlite-*` combination features (`axum`, `actix-web`, `poem`, `chrono`, `decimal`, `json`, `serde`, and `uuid` now automatically propagate to any enabled backend).
- Changed `ScanPolicy::validate` to return `Result<Self, ParamError>` and marked `TimeoutStage` as `#[non_exhaustive]`.

### Fixes & Improvements

- **Core**: Enforced expanded query complexity budgets across nested boolean groups, fixed `ServerScope` + `OR` semantics, and tightened cursor and bucket validation.
- **SQL rendering**: Fixed cursor `NULL` bind leaks, `ORDER BY` null-ordering alignment, and `LIKE` escaping drift across PostgreSQL, MySQL/MariaDB, and SQLite.
- **PostgreSQL**: Preserved original query errors when statement timeout reset fails, enforced field-access policies on buckets and facets, and respected scan row/time budgets under RLS.
- **Deduplication**: Shared CSV export and web extractor implementations across all three sqlx backends via `sift-query-sqlx-common`.
- **Docs**: Added a bilingual Astro documentation site.

## 0.1.0 — 2026-10-11

- PostgreSQL typed and dynamic read-only queries, projections, grouping and summaries.
- Strict parameter budgets, server scopes, signed keyset cursors and optional snapshot execution.
- Parameter filters, registered HTTP operators, reusable mappings and lossless RPC encoding.
- Temporal/list codecs, named pools and routing from trusted context.
- Bounded scan/CSV, web adapters, page/label enrichment and observations.
- Bounded SQL template cache that always rebuilds current bind values.
- Opt-in typed PostgreSQL full-text/JSONB, bigint/text arrays, int8range and inet/cidr queries.
- Optional pg_trgm, ltree and PostGIS filters, explicit capability checks and bound similarity ordering.
- Public metadata/OpenAPI fragments, bounded RSQL subset and trusted transaction-local RLS with scan/CSV support.
- Explicit non-null cursor-key assertions enable index range seeks without weakening nullable-key ordering.
- Backend isolation/package checks, property tests and five scheduled fuzz targets; exact JSON number RPC regression fixed.
- Source modules grouped by responsibility with unchanged public import paths; shared checked budgets, ASCII name validation and lazy TTL/LRU cache algorithms.
- Added PostgreSQL `validate_schema` startup/CI checks backed by `EXPLAIN`, trusted-context `ScopeProvider` authorization entry points across all execution backends, and bounded PostgreSQL facets over server-declared read-model fields.
- Independent MySQL/MariaDB and SQLite backends with typed/map queries, summaries, cursor pages, bounded scans, CSV export and web adapters.
- Field access policies, server-declared EXISTS predicates, DISTINCT/facet semantics, metadata-based TypeScript query builders, schema result-type checks, query diagnostics and time/numeric buckets.
- Entity validation caches, precomputed codec bindings, portable SQL template caches, reduced parser/rendering allocations and reusable CSV buffers.
- Release archives and registry installation verified after PostgreSQL, MySQL, MariaDB and SQLite CI checks.

All eight workspace library crates are available on crates.io at 0.1.0. The public API is pre-1.0.
