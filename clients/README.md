# TypeScript client generation

SiftQuery servers can publish a versioned, public description of each entity
with `sift_query::metadata::describe::<E>()` (feature `metadata`). The
description carries field names, value types, operators, capabilities, paging
budgets, and schema/policy fingerprints — never internal SQL.

`generate-client.mjs` turns that JSON document into a typed TypeScript
client:

```bash
# On the server side (any convenient delivery: CLI output, build artifact, or
# a CI-frozen snapshot — the format is stable at version 1):
#   println!("{}", sift_query::metadata::describe::<User>(&policy)?)

node generate-client.mjs user.describe.json User --out src/generated/user.client.ts
```

The generated module must sit next to a copy of `sift-query.ts` (the runtime),
and exports:

- `UserField` — union of public field names
- `UserValues` / `UserOperators` — per-field value and operator types
- `createUserQuery()` — a metadata-checked `QueryBuilder` subclass whose
  `where` is typed per field
- `assertUserFresh(description)` — startup drift check comparing
  schema/policy fingerprints against a freshly fetched describe document

The builder validates operators, selectability, and budgets on the client
before a request is ever sent, then emits exactly the `RawParams` wire
protocol (including `whereMany()` for multi-value operators such as `bt` and
`il`/`ni`), so GET/POST transport selection in `sift-query.ts` applies
unchanged.

## Package exports & frontend adapters

`clients/package.json` exposes `@sift-query/client` with the `sift-query-gen`
CLI binary and zero-dependency frontend adapters:

- `@sift-query/client` (`sift-query.ts`): `QueryBuilder`, `encodeRawParams`,
  and GET/POST transport helpers.
- `@sift-query/client/tanstack-table` (`tanstack-table.ts`):
  `tanstackToSiftQuery` converts TanStack Table column filters, sorting, and
  0-based pagination into a `QueryBuilder`.
- `@sift-query/client/refine` (`refine.ts`): `refineToSiftQuery` and
  `createRefineDataProvider` adapt Refine `CrudFilters`, `CrudSorting`, and
  pagination modes to SiftQuery endpoints.

## Fixture regeneration

The test fixture `fixtures/user.describe.json` is generated from the real
Rust metadata output, not hand-written. Regenerate it after metadata format
changes with:

```bash
SIFT_WRITE_DESCRIBE_FIXTURE=1 cargo test -p sift-query-core --features metadata \
  --test ecosystem write_typescript_fixture -- --ignored
```

## Verifying

```bash
node --test sift-query.test.ts generate-client.test.mjs adapters.test.ts
```

The generator test compiles and executes a freshly generated client against
the runtime in a temporary directory, checks rejection of malformed describe
documents, and verifies CLI/library output parity.

## Drift workflow

Regenerate clients whenever the server schema or query policy changes. For
runtime safety, fetch the describe document at application startup (or embed
it in the deployment) and call `assertUserFresh`; a mismatch means the client
was generated against a different contract and must be regenerated before
use.
