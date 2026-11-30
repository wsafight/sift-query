# Query cookbook

These examples use the `User` entity from the [quick start](quick-start.md). Submit the string to `RawParams::parse`, then `search.parse::<User>`. Values in real URLs must be percent-encoded.

## Filter by an allowed operator

| Intent | Query string |
| --- | --- |
| Exact name | `name=Alice` |
| Literal name prefix | `name=A&name-op=sw` |
| One of two IDs | `id=1&id=3&id-op=il` |

Omitting `-op` selects equality. Repeated field keys are retained, which is required for list operators; do not convert the raw input into a `HashMap<String, String>` first. Unknown fields, disallowed operators and invalid values are errors.

## Sort and page

```text
name=A&name-op=sw&sort=id&order=desc&page=1&size=10
```

Only fields declared sortable can be used for ordering. `page` begins at 1. SiftQuery applies the stable order from entity metadata and checks the calculated offset against policy limits. Page-number and offset inputs have explicit conflict rules; see [Parameter protocol](protocol.md).

## Request a dynamic projection

```text
name=A&name-op=sw&onlySelect=id,name&size=10
```

Use `search_map` for a dynamic `RowMap` result. Typed `search` returns the complete entity; a dynamic projection cannot turn a required typed field into an omitted field. Only selectable, authorized fields can be returned.

## Decide whether to count

A normal `search` returns page data and total count. On PostgreSQL, `CountStrategy::Planned` (planner estimate without `COUNT(*)`) and `CountStrategy::Estimated { threshold }` (exact `COUNT(*)` up to `threshold`, planner estimate above) avoid full scans on large tables. Use `search_list` when you only need rows. Cursor entry points such as `search_cursor` and `search_map_cursor` provide bidirectional (`next_cursor` / `prev_cursor`), filter-bound keyset paging without `COUNT`; configure cursor signing and use the returned token for sequential navigation rather than arbitrary page-number jumps.

## Extend the entity deliberately

The quick-start entity does not allow `Contain`, range operators or sorting by name. Add those capabilities on the server before accepting such parameters. For grouped conditions, aggregates, `HAVING`, DISTINCT and signed-cursor requirements, read [Query semantics](semantics.md).

## Query across joined tables

An entity's `from` clause is server-declared SQL, so it may join tables. Fields reference joined columns through their qualified names:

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

Clients filter, sort, and paginate the joined read model exactly like a single-table entity. Keep the join server-owned: the request can never influence join structure, table names, or column names.

**One-to-many fan-out.** When the join multiplies rows (one user, several orders), rows, `COUNT`, and pagination operate on the *joined* row set — the example above reports three rows for two users. If you need per-user pagination instead, either query the user entity directly with a server-declared `EXISTS`/`NOT EXISTS` predicate on orders, preload related rows in a bounded second query via `RelationEnricher` (`BelongsTo` / `HasMany { max_items_per_key }`), or model the read side as a grouped entity. Do not paper over fan-out with `DISTINCT` unless the distinct projection semantics are what you actually want.

## Declare computed columns

A `column` is a server-declared SQL expression, so derived values such as concatenations, casing, or arithmetic can be filtered, selected, and sorted like ordinary columns:

```rust
#[search_field(
    column = "u.first || ' ' || u.last",
    operators = [Eq, StartWith, Contain]
)]
full_name: String,
```

The expression is embedded verbatim into `SELECT`, `WHERE` (through binds for values), `GROUP BY` and `ORDER BY`; it is validated at compile time against forbidden SQL tokens (`;`, comments, `$`) but its semantic correctness is the server's responsibility — `validate_schema` on PostgreSQL can check it at startup. Prefer portable SQL if the entity must render on more than one backend (`||` works on PostgreSQL and SQLite; MySQL needs `CONCAT`).
