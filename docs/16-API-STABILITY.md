# API 稳定化与 1.0 门禁

本文件定义从 pre-1.0（当前 0.2.x）走向 1.0 的稳定化合同。它不承诺 1.0 的时间表；它定义在宣布 1.0 之前必须完成的审计项、必须满足的 SemVer 解释规则，以及每个 crate 的稳定层级。

发生冲突时，本文件只约束**未来的变更**，不回溯修改 0.x 已发布行为。

## 1. SemVer 解释规则（1.0 起生效）

对 1.0 之后的 sift-query workspace：

1. **破坏性变更**包括：删除或重命名任何公开项；收窄公开函数签名；为公开枚举增加变体（除非 `#[non_exhaustive]`）；为用户可构造的公开结构体增加字段（除非 `#[non_exhaustive]` 或存在私有字段）；改变已文档化的语义（含 SQL 语义、错误分类、编码格式）；提高 MSRV 超过一个 Rust minor 版本；移除 feature 或改变其默认启用集。
2. **非破坏性变更**包括：新增公开项；为 `#[non_exhaustive]` 枚举增加变体；放宽 trait bound；性能改进；bug 修复（除非修复改变了已文档化且被测试钉住的行为——此时按破坏性变更处理并进入 minor 的 breaking 小节）。
3. **错误文本不是 API**。`Display` 输出可以自由改进；错误枚举的**变体结构和字段**是 API。测试必须匹配变体而非文本。
4. **wire 协议是独立合同**。`RawParams` 参数语法、`describe()` JSON 格式（version 字段）、cursor token 格式属于跨语言合同，按独立版本演化：`describe` 格式变更必须递增 `version` 并保持旧版本可读至少一个 minor 周期。
5. **MSRV 提升**允许在 minor 版本中进行，但每次最多跟随一个稳定的 Rust minor，且必须在 CHANGELOG 单独声明。CI 的 msrv job 是门禁。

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

- [ ] 所有公开错误枚举（`ParamError`、`ConfigError`、`PlanError`、`SearchError`、`RenderError`、`PoolRouteError`、`ExtensionError` 等）逐一决定：`#[non_exhaustive]`，或在文档中声明为封闭集合。当前状态：core/sqlx/common 的错误枚举已部分标注；决定必须一致。
- [ ] 所有可能增长的语义枚举（`ValueType`、`Operator`、`FieldKind`、`AggregateFn`、`TimeBucketUnit`、`Dialect`、`BackendKind` 等）做出同样决定。封闭集合必须在文档中列出"有意不再增长"的理由。
- [ ] 决定写入 `04-RUST-API.md`；审计结果（逐枚举表格）归档在发布证据中。

### 3.2 构造面审计

- [ ] 用户可构造的全公开字段配置结构体（`QueryLimits`、`ParamNames`、`ScanPolicy`、`CsvExportPolicy`、`NdjsonExportPolicy`、`PgExecutionPolicy`、`*ExecutionPolicy` 等）逐一决定：冻结字段集合（之后新增配置项走 builder/独立类型），或改私有字段 + builder。
- [ ] `QueryPolicy` 及类似 policy 类型已使用私有字段 + builder 方法，确认无遗漏的公开字段泄漏。

### 3.3 类型别名与泄漏审计

- [ ] `RowMap` 等公开类型别名若泄漏第三方类型（如 `indexmap::IndexMap`），决定：固定依赖的 major 版本兼容承诺，或换成 newtype/关联类型。
- [ ] 公开 API 中出现的所有第三方类型列出清单（`sqlx` 错误类型、`chrono`/`rust_decimal`/`uuid`/`serde_json` 值类型等）；每个都要声明该依赖升级时的 SemVer 策略。feature 门控的第三方类型在 feature 文档中声明。

### 3.4 语义钉扎

- [ ] 对以下行为确认有测试钉住且文档写明，之后不得无声改变：COUNT 与 fan-out 语义、cursor 签名/验证规则、LIKE 转义表（三方言）、NULL 排序规则、scan/导出预算的拒绝顺序、`describe` 输出格式。
- [ ] `docs/07` 一致性矩阵与 `03-QUERY-SEMANTICS.md` 中的 MUST 条款逐条有对应测试。

### 3.5 废弃与清理

- [ ] 0.x 期间标记 `#[deprecated]` 的项全部移除或解除标注；发布前 grep 证据归档。
- [ ] `pub use` 伞面检查：`sift-query` 不重复导出同义项的多个冲突别名（0.2.0 已移除后端前缀别名，确认无新增漂移）。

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
