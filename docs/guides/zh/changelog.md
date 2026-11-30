# 变更记录

## 0.4.0 — 2026-11-30

### 新增

- **PostgreSQL 计划器与估算计数策略**：新增 `CountStrategy::Planned`（通过 PostgreSQL `EXPLAIN (FORMAT JSON)` 读取 `Plan Rows`，不执行 `COUNT(*)`）与 `CountStrategy::Estimated { threshold }`（估算行数不超过 `threshold` 时执行精确 `COUNT(*)`，超过时返回计划器估算值）。
- **双向、绑定过滤指纹的游标分页**：
  - 新增 `CursorDirection`（`Forward` / `Backward`）及 v2 签名游标格式（`CursorCodec::encode_with_options`、`CursorCodec::decode_with_filter`），在游标中绑定确定性的 64 位 `PredicateArena::fingerprint()`。变更筛选条件并复用旧游标会在访问数据库前即被拒绝；历史 v1 游标仍可兼容解码。
  - 在 PostgreSQL、MySQL/MariaDB 与 SQLite 后端的 `CursorPage`（`search_cursor`、`search_map_cursor`、`search_as_cursor`）新增 `prev_cursor` 与 `has_prev`（提供 `CursorPage::with_prev`），并新增 `QueryBuilder::cursor_first` 与 `QueryBuilder::cursor_before`。
- **MySQL / SQLite 便携分面与数值分桶**：通过 `sift-query-sqlx-common` 为 `MySqlSiftQuery` 与 `SqliteSiftQuery` 新增 `facets`（支持 `excluding_self_filter()` 析取分面，同时保留 `base_where` 与 `ServerScope`）与 `numeric_buckets`。
- **时间序列分桶缺口补零**：在 `chrono` feature 下新增 `TimeBucketRequest::with_fill_missing(start, end)` 与 `apply_fill_missing`（上限 1,000 桶），覆盖 `hour`/`day`/`week`/`month` 粒度并保留显式 `"null"` 桶。
- **有界双查询关联预加载**：在 `sift-query-sqlx-common` 新增并由 `sift-query` 重导出 `RelationEnricher`、`RelationLoader`、`RelationCardinality`（`BelongsTo` / `HasMany { max_items_per_key }`）与 `MissingRelationPolicy`，在不扭曲 `COUNT(*)` 与游标分页的前提下完成批量关联预加载。
- **Google AIP-160 过滤解析器（`aip160` feature）**：新增 `sift_query::aip160::parse::<E>(input, &policy)`，支持有界 AIP-160 子集（`=`、`!=`、`<`、`<=`、`>`、`>=`、`:`、`AND`/隐式与、`OR`、`NOT`/`-`、括号分组与引号字面量），经由 `ParamParser` 统一校验。
- **`utoipa` OpenAPI 3.1 集成（`utoipa` feature）**：新增 `metadata::utoipa_parameters`、`metadata::utoipa_request_body` 与 `metadata::apply_to_operation`，可直接接入 Swagger/OpenAPI 文档生成。
- **TypeScript `@sift-query/client` 与前端适配器**：完善 `clients/package.json` 的 npm 导出与 `sift-query-gen` CLI，并新增零依赖 TanStack Table（`clients/tanstack-table.ts`）与 Refine DataProvider（`clients/refine.ts`）适配器。

## 0.3.1 — 2026-11-30

### 新增

- **游标零停机密钥轮换**：`CursorCodec::with_keys` 与 `CursorCodec::with_fallback_key` 支持配置最多 8 个仅用于验签的历史回退密钥，新游标始终使用主密钥签名。
- **PostgreSQL `StatementTimeoutMode::PoolDefault`**：新增 `PgExecutionPolicy::with_statement_timeout_mode`，支持将 `statement_timeout` 委托给连接池会话默认值，跳过每查询的 `SET` / `RESET statement_timeout`，每查询减少 2 次数据库 RTT。
- **MySQL / SQLite 窗口计数**：`MySqlExecutionPolicy::with_window_count(true)` 与 `SqliteExecutionPolicy::with_window_count(true)` 在符合条件的分页查询上使用 `COUNT(*) OVER()` 单次往返返回列表与总数（越界空页自动回退 `COUNT(*)`），并接入 `TemplateCache`。
- **安全 CI**：新增 `.github/workflows/security.yml`，在推送与定时任务中自动运行 `cargo-audit`。

### 性能优化

- **SQL 渲染、缓存与解析器**：PostgreSQL 谓词渲染改为单缓冲区直写，消除模板缓存查询的多余分配，并在 `ParamParser` 中借用控制参数且为无分组查询提供快路径（`parse_plan_render_20_conditions` 耗时下降 17.3%）。

### 变更

- **安全依赖下限**：将 workspace 中 `actix-web` 最低版本从 `4.11.0` 提升至 `4.20.0`，并升级存在已知漏洞的传递依赖。
- **文档站路由**：英文文档直接部署在根路径 `/`，中文文档部署在 `/zh/`，旧 `/en/*` 链接自动重定向。

## 0.3.0 — 2026-11-30

### 破坏性变更

- **1.0 API 稳定性门禁**：完成公开枚举穷尽性审计；为所有用户可构造的配置结构体（`QueryLimits`、`ParamNames`、`ScopeLimits`、`ScanPolicy`、`CsvExportPolicy`、`NdjsonExportPolicy`、`SearchParamConfig`、`PgExecutionPolicy`、`MySqlExecutionPolicy`、`SqliteExecutionPolicy`）添加 `#[non_exhaustive]` 与 `with_*` builder；为所有引擎输出/报告结构体（`Page`、`CursorPage`、`SummaryValue`、`BucketEntry`、`BucketResult`、`FacetBucket`、`FacetResult`、`FacetPage`、`FacetResultSet`、`QueryObservation`、`PublicError`、`ParamDiagnostic`、`SchemaColumnReport`、`SchemaValidationReport`、`SchemaValidationError`、`QueryDiagnosticReport`、`DiagnosticStage`、`IndexAdvice`、`ShapeCacheStats`、`DecodeError`）添加 `#[non_exhaustive]` 与显式 `::new(...)` 构造器。

### 新增

- **MySQL/MariaDB 故障矩阵**：新增 11 项集成测试，覆盖列表/聚合查询超时、扫描与导出预算截止时间、流中途取消与连接回收、类型化/Map 解码不匹配、小数摘要拒绝、缺表错误以及各类取消路径后的连接池存活，并接入 MySQL 8.4 与 MariaDB 11.4 CI。
- **峰值内存画像**：在 `sift-query-sqlx` 中新增 `memory_profile` 基准测试，衡量预热后 parse/plan/render 循环、高基数模板缓存驱逐与分块 CSV 导出的常驻内存增长。
- **`metrics` 指标观测**：在 `sift-query-sqlx-common` 中新增可选 `MetricsObserver`（各后端与伞包统一重导出），通过 `metrics` facade 导出受控标签的操作计数、慢查询计数、耗时直方图与返回行数。
- **渲染器 Fuzz 目标**：新增 `render` fuzz 目标，在 MySQL 与 SQLite 方言下持续断言核心渲染不变量（用户输入永不内联到生成的 SQL）。
- **便携后端实例级模板缓存**：`MySqlSiftQuery` 与 `SqliteSiftQuery` 改为各自持有独立的实例级有界模板缓存（容量 512），并提供 `clear_shape_cache()`。

### 变更

- **Feature 纯加性**：伞包 `web` 导出面与 `metrics` feature 改为纯加性（`sift-query-sqlx-common?/metrics`），避免单独启用时隐式拉入无关后端依赖。

### 修复

- **SQL 渲染**：PostgreSQL 时间分桶时区改为参数化绑定（`AT TIME ZONE $N`）并收紧 `TimeBucketRequest` 为严格 ASCII 白名单；统一 PostgreSQL 与便携后端的 `Operator::Custom` 单遍占位符扫描与模板缓存绑定顺序。
- **PostgreSQL 执行与诊断**：`PgSiftQuery::diagnose` 接入 `PartitionResolver`；`validate_schema` 与 `diagnose` 复用单条连接与单次超时配置；`PgSiftQuery::new` 统一从 `PgExecutionPolicy::default()` 派生默认值；`ParallelBestEffort` 在连接池 `max_connections < 2` 时自动降级为顺序执行。

## 0.2.0 — 2026-11-26

### 破坏性变更

- 在 `sift-query-sqlx-common` 中统一跨后端共享类型（`Page`、`CursorPage`、`RowMap`、`SummaryValue`、`ScanPolicy`、`TimeoutStage`、`QueryObservation`、`QueryObserver`、`ExtensionError`、`LabelEnricher`、`PageEnricher`、`TypedPageEnricher`、`CsvColumn`、`CsvExportPolicy`、`ExportLimiter` 及 Web 提取器），并由 `sift-query` 与 `sift-query-sqlx` 直接重导出；移除 `MySqlPage`、`SqliteScanPolicy`、`mysql_web` 等冗余的后端前缀别名。
- 简化 `sift-query` 的 feature 矩阵：移除冗余的 `mysql-*` / `sqlite-*` 组合 feature；`axum`、`actix-web`、`poem`、`chrono`、`decimal`、`json`、`serde`、`uuid` 现在会自动透传到已启用的任意后端。
- 将 `ScanPolicy::validate` 的返回错误类型统一为 `Result<Self, ParamError>`，并为 `TimeoutStage` 标记 `#[non_exhaustive]`。

### 修复与改进

- **Core**：为嵌套布尔分组强制执行展开后的查询复杂度预算，修复 `ServerScope` 与 `OR` 组合语义，并收紧 cursor 与分桶校验。
- **SQL 渲染**：统一修复 PostgreSQL、MySQL/MariaDB 与 SQLite 上的 cursor `NULL` 绑定泄漏、`ORDER BY` 空值排序对齐以及 `LIKE` 转义漂移。
- **PostgreSQL**：当 statement timeout 复位失败时保留原始查询错误，为分桶与 Facet 强制执行字段访问策略，并让 RLS 扫描遵守行数与时间预算。
- **代码去重**：通过 `sift-query-sqlx-common` 在三个 sqlx 后端间共享 CSV 导出与 Web 提取器实现。
- **文档**：新增中英文双语 Astro 文档站点。

## 0.1.0 — 2026-10-11

- PostgreSQL 类型化与动态只读查询、投影、分组与聚合摘要。
- 严格参数预算、服务端 Scope、签名 keyset cursor 与可选快照执行。
- 参数过滤器、已注册 HTTP 运算符、可复用映射与无损 RPC 编码。
- 时间/列表 Codec、命名连接池与基于可信上下文的连接池路由。
- 有界扫描/CSV 导出、Web 适配器、Page/Label 增强与查询观测。
- 有界 SQL 模板缓存，始终按当前请求值重新绑定参数。
- 可选的 PostgreSQL 原生全文检索/JSONB、`bigint`/`text` 数组、`int8range` 与 `inet`/`cidr` 查询。
- 可选的 `pg_trgm`、`ltree` 与 PostGIS 过滤器、显式能力检查与绑定相似度排序。
- 安全元数据/OpenAPI 片段、有预算的 RSQL 子集与可信事务内 RLS（含扫描与 CSV 支持）。
- 显式 `cursor_non_null` 断言支持索引范围扫描，同时不削弱可空键排序语义。
- 独立的 MySQL/MariaDB 与 SQLite 后端，支持类型化/Map 查询、摘要、游标分页、有界扫描、CSV 导出与 Web 适配器。
- 字段级访问策略、服务端声明的 `EXISTS`、DISTINCT/Facet 语义、基于元数据的 TypeScript 查询构建器、Schema 结果类型校验、查询诊断与时间/数值分桶。

全部 8 个工作区库 crate 均已发布到 crates.io。当前公开 API 为 pre-1.0。
