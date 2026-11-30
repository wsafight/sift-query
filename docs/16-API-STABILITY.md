# API 稳定化与 1.0 门禁

本文件定义从 pre-1.0（当前 0.2.x）走向 1.0 的稳定化合同。它不承诺 1.0 的时间表；它定义在宣布 1.0 之前必须完成的审计项、必须满足的 SemVer 解释规则，以及每个 crate 的稳定层级。

发生冲突时，本文件只约束**未来的变更**，不回溯修改 0.x 已发布行为。

## 1. SemVer 解释规则（1.0 起生效）

对 1.0 之后的 sift-query workspace：

1. **破坏性变更**包括：删除或重命名任何公开项；收窄公开函数签名；为公开枚举增加变体（除非 `#[non_exhaustive]`）；为用户可构造的公开结构体增加字段（除非 `#[non_exhaustive]` 或存在私有字段）；改变已文档化的语义（含 SQL 语义、错误分类、编码格式）；提高 MSRV 超过一个 Rust minor 版本；移除 feature 或改变其默认启用集。
2. **非破坏性变更**包括：新增公开项；为 `#[non_exhaustive]` 枚举增加变体；放宽 trait bound；性能改进；bug 修复（除非修复改变了已文档化且被测试钉住的行为——此时按破坏性变更处理并进入 minor 的 breaking 小节）。
3. **错误文本不是 API**。`Display` 输出可以自由改进；错误枚举的**变体结构和字段**是 API。测试必须匹配变体而非文本。
4. **wire 协议是独立合同**。`RawParams` 参数语法、`describe()` JSON 格式（version 字段）、cursor token 格式属于跨语言合同，按独立版本演化：`describe` 格式变更必须递增 `version` 并保持旧版本可读至少一个 minor 周期。
5. **feature 必须可加**。启用额外 feature（含后端组合）不得移除、重命名或改变任何已有公开项的含义与签名；umbrella 的共享 web 面通过 `PublicErrorMapping` trait 泛型化保证（0.2.x 修复：`public_error`/`public_error_diagnostic` 曾随 `postgres` feature 改变签名）。`crates/sift-query/tests/web_additivity.rs` 在 feature 矩阵下钉住此合同。
6. **MSRV 提升**允许在 minor 版本中进行，但每次最多跟随一个稳定的 Rust minor，且必须在 CHANGELOG 单独声明。CI 的 msrv job 是门禁。

## 2. Crate 稳定层级

| crate | 层级 | 说明 |
| --- | --- | --- |
| `sift-query` | ** facade（完全稳定）** | re-export 伞面；其 API 面 = 各后端稳定面的并集 |
| `sift-query-core` | **稳定** | 协议、语义、策略、元数据的核心合同 |
| `sift-query-derive` | **稳定（宏面）** | derive 宏的 attribute 语法；展开代码不属于 API |
| `sift-query-algorithm` | **稳定** | 独立算法 crate，可按独立节奏版本化 |
| `sift-query-sqlx-common` | **稳定（受限）** | 便携渲染/执行共享层；标注 `#[doc(hidden)]` 或 `__private` 的项除外 |
| `sift-query-sqlx` | **稳定** | PostgreSQL 后端 |
| `sift-query-mysql` | **稳定** | MySQL/MariaDB 后端 |
| `sift-query-sqlite` | **稳定** | SQLite 后端 |

明确排除在稳定面之外：标注 `#[doc(hidden)]` 的项；`template_shape`、宏展开产物所需的 `pub` 但文档标记为内部的辅助项；fuzz crate、examples、benches、tests。

## 3. 1.0 门禁清单

宣布 1.0 之前，以下每一项必须完成并留有证据：

### 3.1 枚举穷尽性审计

- [x] 所有公开错误枚举（`ParamError`、`ConfigError`、`PlanError`、`SearchError`、`RenderError`、`PoolRouteError`、`ExtensionError` 等）逐一决定：`#[non_exhaustive]`，或在文档中声明为封闭集合。当前状态：core/sqlx/common 的错误枚举已部分标注；决定必须一致。——已完成（0.2.x 工作期间）：全部错误枚举统一标注 `#[non_exhaustive]`，决定与逐枚举表格见 `04-RUST-API.md` 附录 A。
- [x] 所有可能增长的语义枚举（`ValueType`、`Operator`、`FieldKind`、`AggregateFn`、`TimeBucketUnit`、`Dialect`、`BackendKind` 等）做出同样决定。封闭集合必须在文档中列出"有意不再增长"的理由。——已完成：逐枚举决定及封闭理由见 `04-RUST-API.md` 附录 A。
- [x] 决定写入 `04-RUST-API.md`；审计结果（逐枚举表格）归档在发布证据中。——已写入 `04-RUST-API.md` 附录 A（2026-11-29）。

执行要点：

- 错误枚举（`ParamError`/`ConfigError`/`PlanError`/`SearchError`/`PgSearchError`/`RenderError`/两处 `PoolRouteError`/`ExtensionError`/`TimeoutStage`）一律 `#[non_exhaustive]`：新增失败分类不得在 minor 版本中破坏下游 match。
- 值与类型枚举（`ScalarValue`/`RowValue`/`ValueType`/`Operator`）保持 `#[non_exhaustive]`：列类型与运算符是产品的增长轴，协议语法独立钉扎。
- 增长型语义枚举（`TimeBucketUnit`/`BucketRequest`/`Dialect`/`BackendKind`/`ExecutionStrategy`/`SnapshotIsolation`/`CountStrategy`/`StatementTimeoutMode`/`SchemaValidationTarget`）标注 `#[non_exhaustive]`：后端与策略是 1.0 后预期的 minor 增长面。
- 协议形状枚举（`FieldKind`/`AggregateFn`/`Projection`/`PagingMode`/`QueryTarget`/`PredicateNode`）**有意封闭**：它们是 wire 协议与求值阶段的分类学，新增变体必然改变语义合同，按破坏性变更处理；`AggregateFn` 已有 `Custom` 逃生舱。
- 引擎内部的穷举 match 保持编译错误哨兵作用：为封闭枚举新增变体时，编译器强制审计每一处求值/渲染点。`#[non_exhaustive]` 枚举在消费侧必须 fail-closed（渲染器对未知 bucket 种类返回错误而非静默忽略；路由错误转换对未知变体映射为拒绝）。

### 3.2 构造面审计

- [x] 用户可构造的全公开字段配置结构体（`QueryLimits`、`ParamNames`、`ScanPolicy`、`CsvExportPolicy`、`NdjsonExportPolicy`、`PgExecutionPolicy`、`*ExecutionPolicy` 等）逐一决定：冻结字段集合（之后新增配置项走 builder/独立类型），或改私有字段 + builder。——已完成（0.2.x）：六个配置结构体全部标注 `#[non_exhaustive]`，并提供逐字段 `with_*` builder 方法（链在 `::default()` 上），1.0 后新增配置字段可在 minor 版本中完成而不破坏下游构造代码。MySQL/SQLite 便携后端的 `*ExecutionPolicy` 由同一 facade 宏生成，采用同一合同。字段保持公开可读；`#[non_exhaustive]` 只禁止外部字面量构造。
- [x] `QueryPolicy` 及类似 policy 类型已使用私有字段 + builder 方法，确认无遗漏的公开字段泄漏。——已确认：`QueryPolicy` 全私有字段。其余公开结构体按三类处理并写入 `04-RUST-API.md` 附录 B：(a) 配置面已 `#[non_exhaustive]` + builder；(b) 结果/报告面（`Page`、`BucketEntry`、`FacetResult`、`QueryObservation`、诊断/schema 报告等）是引擎输出，用户不得用字面量构造（仅在测试中可构造），新增输出字段时同步标注 `#[non_exhaustive]`——1.0 前完成该转换是门禁项；(c) 宏展开产物元数据（`FieldMeta`/`EntityMeta`/`OrderMeta` 等）由 derive 宏构造，宏与 core 同版本锁步发布，视为封闭内部合同。

### 3.3 类型别名与泄漏审计

- [x] `RowMap` 等公开类型别名若泄漏第三方类型（如 `indexmap::IndexMap`），决定：固定依赖的 major 版本兼容承诺，或换成 newtype/关联类型。——已完成（2026-11-30）：**保留别名**（保序迭代是产品合同），依赖跨 major 升级按破坏性变更处理。完整第三方类型清单与逐依赖 SemVer 策略见 `04-RUST-API.md` 附录 C。
- [x] 公开 API 中出现的所有第三方类型列出清单（`sqlx` 错误类型、`chrono`/`rust_decimal`/`uuid`/`serde_json` 值类型等）；每个都要声明该依赖升级时的 SemVer 策略。feature 门控的第三方类型在 feature 文档中声明。——已完成：`04-RUST-API.md` 附录 C（含 sqlx/tokio/框架/值类型/metrics 全覆盖）。

### 3.4 语义钉扎

- [x] 对以下行为确认有测试钉住且文档写明，之后不得无声改变：COUNT 与 fan-out 语义（`sift-query-sqlite/tests/joins.rs`、`sift-query-sqlx-common/tests/renderer.rs`）、cursor 签名/验证规则（`sift-query-core/tests/cursor_codec/*`）、LIKE 转义表（三方言：`sift-query-sqlx-common/tests/renderer.rs`、`sift-query-sqlx/tests/sql_edge_render.rs`、`sift-query-sqlite/tests/template_cache_repro.rs`）、NULL 排序规则（`sift-query-core/tests/parsing/ordering.rs`、`sift-query-sqlx/src/renderer/cursor/tests.rs`、`sift-query-sqlite/tests/paging.rs`）、scan/导出预算的拒绝顺序（`sift-query-sqlx-common/tests/{export,ndjson}.rs`、`sift-query-sqlite/tests/scan_export.rs`、`sift-query-mysql/tests/fault_matrix.rs`）、`describe` 输出格式（`sift-query-core/tests/ecosystem.rs`、`clients/sift-query.test.ts`）。
- [x] `docs/07` 一致性矩阵与 `03-QUERY-SEMANTICS.md` 中的 MUST 条款逐条有对应测试。——已在 core/common/sqlite/mysql/postgres 测试套件与 `docs/07-BEAN-SEARCHER-CONFORMANCE.md` 中核对覆盖。

### 3.5 废弃与清理

- [x] 0.x 期间标记 `#[deprecated]` 的项全部移除或解除标注；发布前 grep 证据归档。——2026-11-30 grep 证据：workspace 全部 src 中零 `#[deprecated]` 项；`template_shape` 已补 `#[doc(hidden)]`（与第 2 节排除条款一致）。
- [x] `pub use` 伞面检查：`sift-query` 不重复导出同义项的多个冲突别名（0.2.0 已移除后端前缀别名，确认无新增漂移）。——2026-11-30 核对 `crates/sift-query/src/lib.rs`：共享类型统一由 `sift-query-sqlx-common` 单点导出，`web` 面与 `metrics` 为纯加性特征，后端特有类型以明确前缀区分，无冲突别名；`crates/sift-query/tests/web_additivity.rs` 在 feature 矩阵下持续校验。

### 3.6 验证证据

- [ ] 全部 CI 矩阵通过（含三数据库服务、MSRV、feature 组合、TS 客户端）。
- [ ] 性能基线归档包含 `core_pipeline`、`memory_profile`、（有 DATABASE_URL 时）`postgres_workload`；`memory_profile` 热身后零增长。
- [ ] fuzz 定时任务在宣布前最近两次运行无新 artifact。

## 4. 版本节奏

- 0.x 期间：破坏性变更允许于 minor（0.x.0），必须在 CHANGELOG 单独 breaking 小节声明；patch（0.x.y）只允许修复。
- 1.0 宣布后：严格 SemVer；workspace 内 8 个 crate 保持同一版本号同步发布（当前实践延续），避免交叉版本组合矩阵。
- 每个 minor 发布在 GitHub Release 附：CHANGELOG 节选、CI 证据链接、性能归档链接。

## 5. 实验性 API 的孵化器规则

新能力（如未来的关联展开、新的客户端生成器）在 1.0 后若尚未稳定，必须：

1. 以独立 feature 门控，feature 名或文档中标注 `unstable`；
2. 不参与 umbrella crate 的默认 feature 集；
3. 在其文档头部声明"该 feature 的 API 可以在 minor 版本中破坏"；
4. 稳定化时走第 3 节审计的子集并移除 unstable 标注。
