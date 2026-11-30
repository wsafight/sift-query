# Ecosystem

This English guide summarizes the [complete Chinese contract](../../13-ECOSYSTEM.md). Switch the page language to Chinese to read the full specification.

## Safe metadata and OpenAPI

Enable `metadata` and call `metadata::describe::<E>(&policy)` for public field names, value types, operators, limits and fingerprints. The description excludes table names, column expressions, aliases and fixed SQL predicates.

`metadata::openapi::<E>(&policy)` creates OpenAPI 3.1 parameter/request-body fragments for an application to include in its own paths. Enable `utoipa` to use `metadata::utoipa_parameters`, `metadata::utoipa_request_body`, and `metadata::apply_to_operation` directly with `utoipa` Swagger/OpenAPI builders. It does not discover database schemas or serve a complete OpenAPI service. Metadata, RSQL, AIP-160, and `utoipa` are available without a database driver.

## Bounded RSQL and Google AIP-160

Enable `rsql` to parse a bounded RSQL subset into the same `UserQuery<E>`. Supported comparisons include `==`, `!=`, `=gt=`, `=ge=`, `=lt=`, `=le=`, `=in=` and `=out=`. Semicolons mean AND, commas mean OR, and parentheses change grouping.

Enable `aip160` and call `sift_query::aip160::parse::<E>(input, &policy)` to parse a bounded Google AIP-160 filter subset (`=`, `!=`, `<`, `<=`, `>`, `>=`, `:`, `AND`/implicit conjunction, `OR`, `NOT`/`-`, grouping, and quoted literals) validated through `ParamParser`.

Fields, operators, codecs, expression depth and phase rules remain governed by the existing query policy. Unsupported operations, wildcards, empty lists and invalid fields are errors. This is not a full OData service.

## Trusted PostgreSQL RLS context

Enable `rls`, declare allowed setting keys and roles with `RlsConfig`, and construct contexts from authenticated identity. The managed RLS entry points use a read-only transaction with bound transaction-local settings. `finish()` rolls back local state before returning the connection; error, cancellation or unfinished drop closes it.

RLS adds intentional transaction cost and does not replace `ServerScope`. Application migrations own tables, RLS policies, roles and grants. Use a role constrained by RLS, rather than a superuser or BYPASSRLS role.

## TypeScript client, generator & frontend adapters

`@sift-query/client` (`clients/`) ships the `sift-query.ts` runtime, the `sift-query-gen` CLI (`clients/generate-client.mjs`) that turns a describe document into a typed TypeScript client with per-field value/operator types and startup fingerprint drift checks, and zero-dependency adapters for **TanStack Table** (`clients/tanstack-table.ts`) and **Refine** (`clients/refine.ts`). See [clients/README.md](../../../clients/README.md) for usage and the drift workflow.

## Streams and caller-owned transactions

RLS scan/CSV entry points retain row, deadline and concurrency budgets. `context.apply_to(&mut transaction)` supports caller-owned transactions, whose success/failure/cancellation cleanup remains the application's responsibility. Use separate transactions for separate authorization contexts.
