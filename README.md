English | [简体中文](README.zh-CN.md)

# SiftQuery

[![CI](https://github.com/wsafight/sift-query/actions/workflows/ci.yml/badge.svg)](https://github.com/wsafight/sift-query/actions/workflows/ci.yml)
[![Crates.io](https://img.shields.io/crates/v/sift-query.svg)](https://crates.io/crates/sift-query)
[![Docs.rs](https://docs.rs/sift-query/badge.svg)](https://docs.rs/sift-query)
[![MSRV](https://img.shields.io/badge/rustc-1.95%2B-orange.svg)](Cargo.toml)
[![License](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)

SiftQuery is a typed, parameter-driven, read-only query library for Rust and SQLx. Your application declares allowed fields, operators, projections, and server-owned scopes; SiftQuery validates request parameters, enforces query budgets, and renders parameterized SQL across PostgreSQL, MySQL/MariaDB, and SQLite.

## Why SiftQuery

- **Declared boundaries**: Derive `SearchEntity` to define fields, operator whitelists, projections, and stable ordering. Invalid parameters are rejected before touching the database.
- **Server-owned authorization**: Supply `ServerScope` (or implement `ScopeProvider`) from trusted identity and authorization context. Client filters never bypass server scopes or inject raw SQL, table names, or column names.
- **Three isolated database backends**: PostgreSQL, MySQL/MariaDB, and SQLite live in separate crates and Cargo features. `sift-query-core` does not depend on `sqlx`, and choosing one backend does not pull in other database drivers.
- **Production query pipeline**: Typed rows and dynamic maps, `SUM`/`AVG`/`MIN`/`MAX` summaries, bidirectional filter-bound signed keyset cursors (with key rotation), bounded scans and CSV/NDJSON exports, field access policies, server-declared `EXISTS`/`NOT EXISTS`, portable facets (including disjunctive facets) and numeric buckets across all three backends, time-series bucket gap filling, bounded two-query relation preloading (`RelationEnricher`), web extractors (`axum`, `actix-web`, `poem`), codecs, label enrichment, observers/`metrics`, and a bounded SQL template cache that always rebinds current values.
- **Protocol, OpenAPI & PostgreSQL capabilities**: Opt-in bounded RSQL and Google AIP-160 filter parsers, safe metadata & `utoipa` OpenAPI 3.1 integration, `@sift-query/client` TypeScript runtime/generator with TanStack Table & Refine adapters, plus PostgreSQL planner/estimated `COUNT` (`CountStrategy::Planned`/`Estimated`), full-text search, JSONB, native array/range/network types, `pg_trgm`, `ltree`, PostGIS, `validate_schema::<E>()`, query diagnostics, and transaction-local RLS.

## Installation

Version **0.4.0** is published on [crates.io](https://crates.io/crates/sift-query) (MSRV **Rust 1.95.0**, SQLx **0.9**, pre-1.0 API).

```toml
[dependencies]
sift-query = { version = "0.4.0", default-features = false, features = ["postgres", "serde"] }
sqlx = { version = "0.9", default-features = false, features = ["postgres", "runtime-tokio", "macros"] }
```

Disable default features and replace `postgres` with `mysql` or `sqlite` to select another backend. Integration features (`axum`, `actix-web`, `poem`, `chrono`, `decimal`, `json`, `serde`, `uuid`) automatically apply to any enabled backend.

## Quick Example

```rust
use sift_query::{RawParams, SearchEntity, ServerScope, SqliteSiftQuery};

#[derive(Debug, sqlx::FromRow, SearchEntity)]
#[search_entity(from = "users", default_order = "id:asc", stable_order = "id:asc")]
struct User {
    #[search_field(sortable, cursor_non_null, operators = [Eq, InList])]
    id: i64,
    #[search_field(operators = [Eq, StartWith])]
    name: String,
}

// Parse URL params: name=A&name-op=sw&size=10
let raw = RawParams::parse("name=A&name-op=sw&size=10")?;
let query = search.parse::<User>(&raw)?;
let page = search.search(&query, &ServerScope::unrestricted()).await?;
```

## Documentation

- **Documentation site (EN / 中文)**: See [site/README.md](site/README.md) for local preview and GitHub Pages deployment.
- **Getting started**: [Overview](docs/guides/en/overview.md) · [When to choose SiftQuery](docs/guides/en/when-to-choose.md) · [Installation](docs/guides/en/installation.md) · [Quick start](docs/guides/en/quick-start.md) · [Choose a backend](docs/guides/en/backend-selection.md)
- **Reference**: [API docs on docs.rs](https://docs.rs/sift-query) · [Rust API Guide](docs/guides/en/api.md) · [Changelog](CHANGELOG.md) · [Security](SECURITY.md)
- **中文文档**: [README.zh-CN.md](README.zh-CN.md) · [文档索引](docs/README.md)

## License

Licensed under the [Apache-2.0](LICENSE) license.
