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
        { id: "ignored", value: "" },
      ],
      sorting: [
        { id: "createdAt", desc: true },
        { id: "id", desc: false },
      ],
      pagination: { pageIndex: 2, pageSize: 25 },
    },
    {
      operators: { name: "ct" },
      onlySelect: ["id", "name", "status"],
    },
  );

  assert.equal(
    query.toQueryString(),
    "onlySelect=id%2Cname%2Cstatus&name=alice&name-op=ct&status=active&status=pending&status-op=il&orderBy=createdAt%3Adesc%2Cid%3Aasc&page=3&size=25",
  );
});

test("refineToSiftQuery maps Refine operators, sorters, and pagination", () => {
  const query = refineToSiftQuery({
    filters: [
      { field: "name", operator: "contains", value: "bob" },
      { field: "age", operator: "gte", value: 18 },
      { field: "role", operator: "in", value: ["admin", "ops"] },
      { field: "deletedAt", operator: "null", value: true },
    ],
    sorters: [{ field: "id", order: "desc" }],
    pagination: { current: 2, pageSize: 20 },
  });

  assert.equal(
    query.toQueryString(),
    "name=bob&name-op=ct&age=18&age-op=ge&role=admin&role=ops&role-op=il&deletedAt=&deletedAt-op=nl&orderBy=id%3Adesc&page=2&size=20",
  );
});

test("createRefineDataProvider fetches and adapts SiftQuery Page response", async () => {
  let requestedUrl = "";
  const provider = createRefineDataProvider({
    apiUrl: "https://api.example.com/v1/",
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
    "https://api.example.com/v1/users?name=a&name-op=sw&orderBy=id%3Aasc&page=1&size=10",
  );
  assert.deepEqual(result, {
    data: [{ id: 1, name: "alice" }],
    total: 42,
  });
});
