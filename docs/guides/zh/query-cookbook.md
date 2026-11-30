# 查询示例

以下示例使用[快速开始](quick-start.md)中的 `User` 实体。把字符串交给 `RawParams::parse`，再用 `search.parse::<User>` 校验。真实 URL 中的值需要百分号编码。

## 按允许的运算符筛选

| 需求 | 查询字符串 |
| --- | --- |
| 名称等于 Alice | `name=Alice` |
| 名称以 A 开头 | `name=A&name-op=sw` |
| ID 属于 1 或 3 | `id=1&id=3&id-op=il` |

省略 `-op` 时使用等值比较。列表运算符依赖重复字段键，不能先把原始输入转换成 `HashMap<String, String>`。未知字段、未允许的运算符和非法值都会报错。

## 排序和分页

```text
name=A&name-op=sw&sort=id&order=desc&page=1&size=10
```

只有声明 `sortable` 的字段可用于排序。`page` 从 1 开始。实体的稳定排序参与最终排序，计算出的 offset 仍受预算约束。页码与 offset 的冲突规则见[参数协议](../../02-PROTOCOL.md)。

## 动态投影

```text
name=A&name-op=sw&onlySelect=id,name&size=10
```

动态 `RowMap` 结果使用 `search_map`。类型化 `search` 返回完整实体，动态投影不能让必需的类型化字段缺失。仅允许返回可投影且获授权的字段。

## 是否需要总数

普通 `search` 返回结果和总数。在 PostgreSQL 上，可通过 `CountStrategy::Planned`（直接读取计划器估算行数，不执行 `COUNT(*)`）或 `CountStrategy::Estimated { threshold }`（不超过阈值时精确计数，超过时返回估算值）避免大表全扫。只需要行时可选 `search_list`。`search_cursor`、`search_map_cursor` 提供无需 `COUNT` 的双向（`next_cursor` / `prev_cursor`）、绑定过滤条件的 keyset 分页；配置签名后，用返回的 token 连续翻页，不用于任意跳转到某个页码。

## 显式扩展实体能力

入门实体没有允许 `Contain`、范围运算符或按 name 排序。应先在服务端声明能力，再接受相应请求。逻辑分组、聚合、HAVING、DISTINCT 和签名游标的要求见[查询语义](../../03-QUERY-SEMANTICS.md)。

## 跨表关联查询

实体的 `from` 子句是服务端声明的 SQL，因此可以包含 JOIN。字段通过限定名引用关联表列：

```rust
#[derive(Debug, sqlx::FromRow, SearchEntity)]
#[search_entity(
    from = "users u JOIN orders o ON o.user_id = u.id",
    default_order = "id:asc",
    stable_order = "id:asc"
)]
struct UserOrder {
    #[search_field(column = "u.id", sortable, operators = [Eq, InList])]
    id: i64,
    #[search_field(column = "u.city", operators = [Eq, InList])]
    city: String,
    #[search_field(column = "o.total", operators = [Eq, Ge, Le])]
    order_total: i64,
}
```

客户端对关联后的读模型筛选、排序、分页，方式与单表实体完全一致。JOIN 结构、表名、列名始终由服务端拥有，请求无法影响。

**一对多扇出（fan-out）。** 当 JOIN 放大行数（一个用户、多个订单）时，行、`COUNT` 和分页都作用于*连接后的行集*——上例中两个用户会报告三行。如果需要按用户分页，应直接查询用户实体并对订单使用服务端声明的 `EXISTS`/`NOT EXISTS` 谓词，或通过 `RelationEnricher`（`BelongsTo` / `HasMany { max_items_per_key }`）进行有界双查询关联预加载，抑或改用分组实体建模。除非确认去重投影语义符合需求，否则不要用 `DISTINCT` 掩盖扇出。

## 声明计算列

`column` 是服务端声明的 SQL 表达式，因此拼接、大小写转换、算术等派生值可以像普通列一样被筛选、选择和排序：

```rust
#[search_field(
    column = "u.first || ' ' || u.last",
    operators = [Eq, StartWith, Contain]
)]
full_name: String,
```

表达式原样嵌入 `SELECT`、`WHERE`（值仍走绑定参数）、`GROUP BY` 和 `ORDER BY`；编译期会校验禁用 SQL 令牌（`;`、注释、`$`），但语义正确性由服务端负责——PostgreSQL 可用 `validate_schema` 在启动时检查。如果实体需要在多个后端渲染，优先使用可移植 SQL（`||` 适用于 PostgreSQL 和 SQLite；MySQL 需要 `CONCAT`）。
