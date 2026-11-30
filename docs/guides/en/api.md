# Api

This English guide summarizes the [complete Chinese contract](../../04-RUST-API.md). Switch the page language to Chinese to read the full specification.

## Entity declarations

Derive `SearchEntity` to define static query metadata and `sqlx::FromRow` to decode rows. Entity attributes declare the FROM source, stable/default ordering and trusted fixed predicates. Field attributes define public names, database expressions, allowed operators, filter/select/sort capabilities, roles, codecs and labels.

Use the [complete SQLite quick start](quick-start.md) as a runnable declaration. Mapping SQL and identifiers are server-owned; request parameters use only public field names.

## Query input

`RawParams` preserves raw parameter semantics. `search.parse::<E>` returns a typed `UserQuery<E>` after policy validation. `QueryBuilder<E>` constructs the same query model programmatically. Typed field references prevent arbitrary field names from entering Rust-built queries.

## Scope and authorization

`ServerScope<E>` carries trusted row authorization; `GroupScope<E>` handles aggregate constraints. Applications can implement `ScopeProvider<C, E>` and use authorized execution entry points to derive a scope from trusted context. PostgreSQL, MySQL and SQLite expose authorized search/map/count entry points.

`FieldAccessPolicy` restricts field use and selection. Scope intersection narrows access. An unrestricted scope is appropriate only when the application intends unrestricted access.

## Execution entry points

| Intent | Entry point |
| --- | --- |
| Typed page and count | `search` |
| Dynamic map page | `search_map` |
| Page with summaries | `search_with`, `search_map_with` |
| Rows without count | `search_list` |
| Count only | `count` |
| Cursor page without count (bidirectional, filter-bound) | `search_cursor`, `search_map_cursor` |
| Facets (incl. disjunctive) & numeric buckets | `facets`, `numeric_buckets` |
| Bounded two-query relation preloading | `RelationEnricher` |
| Caller-owned connection | `search_on`, `search_map_on` |
| Bounded map scan | `scan_map_stream` |

Check [backend selection](backend-selection.md) for native and PostgreSQL-specific APIs, including static projections, schema validation, time-bucket gap filling (`TimeBucketRequest::with_fill_missing`), and diagnostics. The generated [docs.rs API](https://docs.rs/sift-query) is the reference for exact signatures and feature gates.

## Configuration and errors

`QueryPolicy` configures parsing and planning budgets, codecs, signed cursor key rotation (`CursorCodec::with_keys` / `with_fallback_key`) with v2 filter-fingerprint binding (`CursorCodec::encode_with_options` / `decode_with_filter`), and registered operators. User-constructible configuration structs (`QueryLimits`, `ParamNames`, `ScopeLimits`, `ScanPolicy`, `CsvExportPolicy`, `NdjsonExportPolicy`, `SearchParamConfig`, and backend `*ExecutionPolicy` types) are `#[non_exhaustive]` and built via `Type::default().with_*()` setters. Backend execution policy controls timeouts, PostgreSQL `StatementTimeoutMode` (`PerQuery` or `PoolDefault`), execution strategies (with `ParallelBestEffort` automatically falling back to sequential when a pool has fewer than two connections), count strategies (`CountStrategy::Exact`, `WindowWhenPossible`, `Planned`, `Estimated { threshold }` on PostgreSQL; `with_window_count(true)` on MySQL/SQLite), and template cache capacity. Parsing, planning, database, budget and cancellation errors remain distinguishable. Do not expose private SQL or bind data through public HTTP errors.
