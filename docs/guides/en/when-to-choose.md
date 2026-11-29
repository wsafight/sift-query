# When to choose SiftQuery

An honest comparison with the common alternatives for building list/search
read APIs in Rust. The goal is not to claim SiftQuery is universally better —
it is to make the trade-off explicit so you can rule it in or out quickly.

## The short version

Choose SiftQuery when all of these hold:

1. Clients need **flexible filtering, sorting, and projection** over list/search endpoints — more than fixed query parameters, less than arbitrary SQL.
2. You want **compile-time declared boundaries**: which fields exist, which operators each allows, what the client may select or sort, enforced before SQL ever renders.
3. **Authorization must be server-owned**: client input can never carry SQL, table/column names, or scope decisions.
4. You are already on **SQLx** (or happy to be), on PostgreSQL, MySQL/MariaDB, or SQLite.

Choose something else when you need writes, migrations, relations-as-objects, or a full application framework.

## Against the alternatives

### Raw SQLx / hand-rolled query builders

Hand-rolling means you re-implement, per endpoint: parameter validation, operator whitelists, LIKE escaping per dialect, cursor pagination (correct null-ordering, tie-breaking, signed tokens), COUNT/window strategies, scan budgets, and CSV injection protection. Each of these is individually easy and collectively a steady source of subtle production bugs — the project changelog is a record of how many edge cases exist even in a mature implementation. SiftQuery is that accumulated correctness, shared across endpoints and tested against three real databases.

Keep hand-rolling when your endpoints are fixed-parameter and simple; the declaration overhead of an entity is not worth it for `SELECT * WHERE id = $1`.

### SeaORM / Diesel (ORMs)

ORMs answer "map my database to Rust objects and let me write queries in Rust." SiftQuery answers "let an untrusted HTTP client drive a bounded query safely." These are different problems:

- ORM query composition happens in **server code**. Exposing it to clients means building your own parameter language, validation, and injection protection on top — the same work as hand-rolling, plus ORM learning curve.
- ORMs manage writes, migrations, relations, and unit-of-work, which SiftQuery deliberately never will. Many applications use both: an ORM for writes and internal queries, SiftQuery for client-facing read endpoints.

If your read endpoints are effectively internal (admin tools with trusted users, fixed filters), an ORM alone is fine.

### Bean Searcher (Java)

Bean Searcher is the product reference. SiftQuery implements the corresponding parameter-driven model with explicit intentional differences: strict rejection instead of permissive fallback, compile-time instead of reflection-time mapping, trusted-context routing, and no client-supplied SQL fragments. Read the [conformance matrix](conformance.md) before assuming behavioral parity; if you are porting a Bean Searcher API, the matrix tells you exactly what carries over.

### PostgREST / Hasura (database-as-API)

These expose the database schema directly as an API with its own authorization model. SiftQuery is the inverse: a library inside your application, where entities are a curated read model decoupled from table layout, authorization stays in your server code, and deployment is just your Rust service. Choose PostgREST/Hasura when you want zero application code and accept schema-coupled APIs; choose SiftQuery when the API is a product surface you control.

### GraphQL

GraphQL gives clients a typed, composable query language with a large ecosystem — and a correspondingly large server surface: complexity limiting, depth limiting, persisted operations, N+1 management, and caching all become your problem. SiftQuery is deliberately much smaller: one read model per entity, flat list semantics, bounded everything. If your consumers genuinely need graph-shaped composition across many types, GraphQL is the right tool; if they need powerful filtering over lists, GraphQL is usually far more machinery than the problem requires.

## What SiftQuery costs you

- One `SearchEntity` declaration per exposed read model, maintained as the schema evolves.
- Read-only: writes, migrations, and schema management stay entirely with you.
- Pre-1.0 API: breaking changes are still possible between minor versions, though each is documented in the changelog.
- Query shapes are bounded by design. If a client genuinely needs server-undeclared flexibility (arbitrary joins, ad-hoc aggregations), SiftQuery will refuse — that refusal is the feature, but it is a constraint you accept.

## Evidence to evaluate

Before adopting, you can independently verify:

- The fault matrix and conformance tests run against real PostgreSQL, MySQL, MariaDB, and SQLite services in CI (`--ignored` integration tests; see `ci.yml`).
- Fuzz targets run on a schedule against parsers and renderers.
- The performance baseline script (`scripts/collect-performance-baseline.sh`) reproduces parse/plan/render timings and a PostgreSQL workload on your own hardware, including a steady-state memory profile.
