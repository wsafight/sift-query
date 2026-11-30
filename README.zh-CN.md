[English](README.md) | 简体中文

# SiftQuery

[![CI](https://github.com/wsafight/sift-query/actions/workflows/ci.yml/badge.svg)](https://github.com/wsafight/sift-query/actions/workflows/ci.yml)
[![Crates.io](https://img.shields.io/crates/v/sift-query.svg)](https://crates.io/crates/sift-query)
[![Docs.rs](https://docs.rs/sift-query/badge.svg)](https://docs.rs/sift-query)
[![MSRV](https://img.shields.io/badge/rustc-1.95%2B-orange.svg)](Cargo.toml)
[![License](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)

SiftQuery 是面向 Rust 与 SQLx 的类型化、参数驱动只读查询库。应用声明允许查询的字段、运算符、投影和服务端 Scope；SiftQuery 负责请求参数校验、查询预算控制，并在 PostgreSQL、MySQL/MariaDB 和 SQLite 上生成严格参数化的 SQL。

## 为什么选择 SiftQuery

- **声明式边界**：通过 `#[derive(SearchEntity)]` 声明字段、运算符白名单、投影与稳定排序；非法参数在触及数据库前即被拒绝。
- **服务端掌控权限**：由可信身份与授权上下文构造 `ServerScope`（或实现 `ScopeProvider`）。客户端过滤条件无法绕过服务端 Scope，也不能注入原始 SQL、表名或列名。
- **三后端彻底隔离**：PostgreSQL、MySQL/MariaDB、SQLite 位于独立 crate 与 Cargo feature 中；`sift-query-core` 不依赖 `sqlx`，启用某一后端不会拉入其他数据库驱动。
- **生产级查询流水线**：类型化结果与动态 `RowMap`、`SUM`/`AVG`/`MIN`/`MAX` 汇总、双向绑定过滤条件的签名 keyset cursor（支持零停机密钥轮换）、有界扫描与 CSV/NDJSON 导出、字段级访问策略、服务端声明的 `EXISTS`/`NOT EXISTS`、全三后端通用的 Facet（含互斥分面）与数值分桶、时间序列分桶缺口补零、有界双查询关联预加载（`RelationEnricher`）、Web 提取器（`axum`/`actix-web`/`poem`）、Codec、Label 增强、观测与 `metrics` 指标，以及按当前请求重新绑定值的有界 SQL 模板缓存。
- **协议、OpenAPI 与 PostgreSQL 扩展能力**：按需启用有界 RSQL 与 Google AIP-160 过滤解析器、安全元数据与 `utoipa` OpenAPI 3.1 集成、`@sift-query/client` TypeScript 运行时/代码生成器（含 TanStack Table 与 Refine 适配器），以及 PostgreSQL 计划器/估算计数（`CountStrategy::Planned`/`Estimated`）、全文检索、JSONB、原生数组/范围/网络类型、`pg_trgm`、`ltree`、PostGIS、基于 `EXPLAIN` 的 `validate_schema::<E>()`、查询诊断与事务内 RLS。

## 安装

当前 **0.4.0** 已发布至 [crates.io](https://crates.io/crates/sift-query)（最低 Rust 版本 **1.95.0**，SQLx **0.9**，pre-1.0 API）。

```toml
[dependencies]
sift-query = { version = "0.4.0", default-features = false, features = ["postgres", "serde"] }
sqlx = { version = "0.9", default-features = false, features = ["postgres", "runtime-tokio", "macros"] }
```

关闭默认 feature 并将 `postgres` 替换为 `mysql` 或 `sqlite` 即可切换后端。集成 feature（`axum`、`actix-web`、`poem`、`chrono`、`decimal`、`json`、`serde`、`uuid`、`metrics`）会自动透传到已启用的任意后端。

## 快速示例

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

// 解析 URL 参数：name=A&name-op=sw&size=10
let raw = RawParams::parse("name=A&name-op=sw&size=10")?;
let query = search.parse::<User>(&raw)?;
let page = search.search(&query, &ServerScope::unrestricted()).await?;
```

## 文档

- **文档站点（EN / 中文）**：本地预览与 GitHub Pages 部署见 [site/README.zh-CN.md](site/README.zh-CN.md)
- **快速上手**：[安装指南](docs/guides/zh/installation.md) · [快速开始](docs/guides/zh/quick-start.md) · [数据库选择](docs/guides/zh/backend-selection.md) · [何时选择 SiftQuery](docs/guides/zh/when-to-choose.md) · [查询示例](docs/guides/zh/query-cookbook.md)
- **参考与规范**：[docs.rs API 文档](https://docs.rs/sift-query) · [文档索引](docs/README.md) · [Rust API 规范](docs/04-RUST-API.md) · [变更记录](CHANGELOG.md) · [安全策略](SECURITY.md)

## 许可证

基于 [Apache-2.0](LICENSE) 许可证发布。
