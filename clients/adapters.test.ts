import assert from "node:assert/strict";
import test from "node:test";
import { tanstackToSiftQuery } from "./tanstack-table.ts";
import { createRefineDataProvider, refineToSiftQuery } from "./refine.ts";

test("tanstackToSiftQuery maps filters, arrays, sorting, and 0-based pagination", () => {
  const query = tanstackToSiftQuery(
    {
      columnFilters: [
        { id: "name", value: "alice" },
        { id: "status", value: ["active", "pending"] },
        { id: "price", value: [10, 50] },
        { id: "ignored", value: "" },
        { id: "ignoredNull", value: null },
        { id: "ignoredUndef", value: undefined },
        { id: "emptyArr", value: [] },
      ],
      sorting: [
        { id: "createdAt", desc: true },
        { id: "id", desc: false },
      ],
      pagination: { pageIndex: 2, pageSize: 25 },
    },
    {
      operators: { name: "ct", price: "bt" },
      onlySelect: ["id", "name", "status"],
    },
  );

  // Notice `price-op=bt` is emitted ONCE, not duplicated per array element.
  assert.equal(
    query.toQueryString(),
    "onlySelect=id%2Cname%2Cstatus&name=alice&name-op=ct&status=active&status=pending&status-op=il&price=10&price=50&price-op=bt&orderBy=createdAt%3Adesc%2Cid%3Aasc&page=3&size=25",
  );
});

test("tanstackToSiftQuery rejects invalid values, negative pageIndex, and unknown metadata fields", () => {
  assert.throws(
    () => tanstackToSiftQuery({ columnFilters: [{ id: "name", value: { nested: true } }] }),
    TypeError,
  );
  assert.throws(
    () => tanstackToSiftQuery({ pagination: { pageIndex: -1, pageSize: 10 } }),
    RangeError,
  );
  assert.throws(
    () => tanstackToSiftQuery({ pagination: { pageIndex: 1.5, pageSize: 10 } }),
    RangeError,
  );
  assert.throws(
    () =>
      tanstackToSiftQuery(
        { columnFilters: [{ id: "secret", value: "x" }] },
        { metadata: { fields: { name: { filterable: true, operators: ["eq"] } } } },
      ),
    RangeError,
  );
});

test("refineToSiftQuery maps all Refine operators including single-op multi-value operators", () => {
  const query = refineToSiftQuery({
    filters: [
      { field: "name", operator: "contains", value: "bob" },
      { field: "age", operator: "gte", value: 18 },
      { field: "score", operator: "between", value: [10, 90] },
      { field: "role", operator: "in", value: ["admin", "ops"] },
      { field: "tag", operator: "nin", value: ["spam", "bot"] },
      { field: "code", operator: "endswith", value: "99" },
      { field: "deletedAt", operator: "null", value: true },
      { field: "verifiedAt", operator: "nnull", value: true },
      { field: "emptyIn", operator: "in", value: [] },
    ],
    sorters: [{ field: "id", order: "desc" }],
    pagination: { current: 2, pageSize: 20 },
  });

  assert.equal(
    query.toQueryString(),
    "name=bob&name-op=ct&age=18&age-op=ge&score=10&score=90&score-op=bt&role=admin&role=ops&role-op=il&tag=spam&tag=bot&tag-op=ni&code=99&code-op=ew&deletedAt=&deletedAt-op=nl&verifiedAt=&verifiedAt-op=nn&orderBy=id%3Adesc&page=2&size=20",
  );
});

test("refineToSiftQuery handles pagination modes and rejects invalid operator/values", () => {
  const noPage = refineToSiftQuery({
    filters: [{ field: "status", operator: "ne", value: "archived" }],
    pagination: { mode: "off", current: 1, pageSize: 50 },
  });
  assert.equal(noPage.toQueryString(), "status=archived&status-op=ne");

  assert.throws(
    () =>
      refineToSiftQuery({
        filters: [{ field: "id", operator: "in", value: "not-an-array" }],
      }),
    TypeError,
  );
  assert.throws(
    () =>
      refineToSiftQuery({
        filters: [{ field: "id", operator: "between", value: 42 }],
      }),
    TypeError,
  );
  assert.throws(
    () =>
      refineToSiftQuery({
        filters: [{ field: "id", operator: "eq", value: { bad: 1 } }],
      }),
    TypeError,
  );
  assert.throws(
    () =>
      refineToSiftQuery({
        // @ts-expect-error testing runtime rejection of unsupported operator
        filters: [{ field: "id", operator: "regex", value: ".*" }],
      }),
    TypeError,
  );
});

test("createRefineDataProvider fetches, supports custom resourcePath, and surfaces HTTP errors", async () => {
  let requestedUrl = "";
  const provider = createRefineDataProvider({
    apiUrl: "https://api.example.com/v1/",
    resourcePath: (resource) => `https://api.example.com/custom/${resource}/search`,
    requestOptions: {
      fetcher: async (input) => {
        requestedUrl = String(input);
        return new Response(
          JSON.stringify({
            data: [{ id: 1, name: "alice" }],
            total_count: 42,
            summaries: [],
            next_cursor: null,
          }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      },
    },
  });

  const result = await provider.getList<{ id: number; name: string }>({
    resource: "users",
    filters: [{ field: "name", operator: "startswith", value: "a" }],
    sorters: [{ field: "id", order: "asc" }],
    pagination: { current: 1, pageSize: 10 },
  });

  assert.equal(
    requestedUrl,
    "https://api.example.com/custom/users/search?name=a&name-op=sw&orderBy=id%3Aasc&page=1&size=10",
  );
  assert.deepEqual(result, {
    data: [{ id: 1, name: "alice" }],
    total: 42,
  });

  const failingProvider = createRefineDataProvider({
    apiUrl: "https://api.example.com/v1",
    requestOptions: {
      fetcher: async () => new Response("bad request", { status: 400 }),
    },
  });
  await assert.rejects(
    () => failingProvider.getList({ resource: "users" }),
    /SiftQuery request failed with status 400/,
  );
});
