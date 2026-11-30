# Status

This English guide summarizes the [complete Chinese contract](../../06-STATUS.md). Switch the page language to Chinese to read the full specification.

## Released version

Version 0.4.0 is available for all eight library crates. The release and source tag are [v0.4.0](https://github.com/wsafight/sift-query/releases/tag/v0.4.0). Rust 1.95.0+ (MSRV) and SQLx 0.9 are the current toolchain contract; API stability is pre-1.0.

## Implemented capabilities

The core supports strict parameter parsing, declared operators, grouped conditions, row/group scopes, field access, ordering, projection and budgets. Execution across PostgreSQL, MySQL/MariaDB, and SQLite includes typed/map pages, summaries, bidirectional filter-bound signed keyset cursors (with key rotation), portable facets (including disjunctive facets) and numeric buckets, bounded two-query relation preloading (`RelationEnricher`), bounded scans/CSV/NDJSON, codecs, labels, observers/`metrics`, and caller-owned connections.

PostgreSQL additionally supports schema/result-type validation, planner and estimated count strategies (`CountStrategy::Planned`/`Estimated`), time-bucket gap filling, EXPLAIN diagnostics, explicit execution strategies, optional native values/search/extensions and trusted RLS transactions. Safe metadata, `utoipa` OpenAPI 3.1 integration, bounded RSQL and Google AIP-160 parsers, and `@sift-query/client` (with TanStack Table and Refine adapters) connect the query contract to application clients.

Shared caches, precomputed validation/codec bindings and allocation reductions are implemented. SQL caches still bind current values and never retain result data.

## Release evidence

Release CI passed PostgreSQL 17, MySQL 8.4, MariaDB 11.4, SQLite and TypeScript checks. Registry archives and independent installations were verified. Read [release evidence](release.md) and [the changelog](../../../CHANGELOG.md).

## Completed validation since 0.2.0

The MySQL/MariaDB cancellation and output-failure matrix is complete: 11 integration tests cover list/cluster timeouts, scan/export budget deadlines, mid-flight stream cancellation with connection release, typed/map decode mismatches, fractional decimal summary rejection, missing-table errors, and pool survival after every cancellation path, running in CI against both MySQL 8.4 and MariaDB 11.4. A steady-state memory profile (`memory_profile`) shows zero RSS growth after warmup across parse/render loops, high-cardinality template-cache eviction, and batched CSV export, and is archived by the baseline script.

## Remaining validation

Target-hardware load validation, concurrency/fault-injection checks, and archived production benchmark reports remain deployment work. The current published release does not promise general availability stability.

Chinese specifications include detailed historical implementation notes; release evidence supersedes earlier statements that remote CI or publication had not yet happened.
