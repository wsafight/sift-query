import {
  QueryBuilder,
  search,
  type QueryMetadata,
  type QueryValue,
  type SearchRequestOptions,
} from "./sift-query.ts";

/** Structural subset of `@refinedev/core` `LogicalFilter`. */
export interface RefineLogicalFilter {
  field: string;
  operator:
    | "eq"
    | "ne"
    | "lt"
    | "lte"
    | "gt"
    | "gte"
    | "in"
    | "nin"
    | "contains"
    | "startswith"
    | "endswith"
    | "null"
    | "nnull"
    | "between";
  value: unknown;
}

/** Structural subset of `@refinedev/core` `CrudSort`. */
export interface RefineCrudSort {
  field: string;
  order: "asc" | "desc";
}

/** Structural subset of `@refinedev/core` `Pagination`. */
export interface RefinePagination {
  current?: number;
  pageSize?: number;
  mode?: "server" | "client" | "off";
}

export interface RefineGetListParams {
  resource: string;
  pagination?: RefinePagination;
  sorters?: readonly RefineCrudSort[];
  filters?: readonly RefineLogicalFilter[];
}

export interface RefinePageResponse<T = Record<string, unknown>> {
  data: T[];
  total_count: number;
}

export interface RefineDataProviderOptions {
  apiUrl: string;
  requestOptions?: SearchRequestOptions;
  /** Optional custom resource-to-endpoint mapper (defaults to `${apiUrl}/${resource}`). */
  resourcePath?: (resource: string) => string;
}

const REFINE_TO_SIFT_OP: Record<RefineLogicalFilter["operator"], string> = {
  eq: "eq",
  ne: "ne",
  lt: "lt",
  lte: "le",
  gt: "gt",
  gte: "ge",
  in: "il",
  nin: "ni",
  contains: "ct",
  startswith: "sw",
  endswith: "ew",
  null: "nl",
  nnull: "nn",
  between: "bt",
};

function isQueryValue(value: unknown): value is QueryValue {
  return (
    typeof value === "string" ||
    (typeof value === "number" && Number.isFinite(value)) ||
    typeof value === "boolean"
  );
}

/**
 * Translates Refine `getList` filters, sorters, and pagination into a
 * SiftQuery `QueryBuilder`.
 */
export function refineToSiftQuery<F extends string = string>(
  params: Omit<RefineGetListParams, "resource">,
  metadata?: QueryMetadata<F>,
): QueryBuilder<F> {
  const builder = new QueryBuilder<F>(metadata);

  for (const filter of params.filters ?? []) {
    const field = filter.field as F;
    const siftOp = REFINE_TO_SIFT_OP[filter.operator];
    if (!siftOp) {
      throw new TypeError(`Unsupported Refine operator: ${String(filter.operator)}`);
    }
    if (siftOp === "nl" || siftOp === "nn") {
      builder.where(field, "", siftOp);
      continue;
    }
    if (siftOp === "il" || siftOp === "ni" || siftOp === "bt") {
      if (!Array.isArray(filter.value)) {
        throw new TypeError(`Refine operator "${filter.operator}" requires an array value`);
      }
      const values = filter.value.filter(isQueryValue);
      if (values.length === 0) continue;
      if (siftOp === "il") {
        builder.whereIn(field, values);
      } else {
        for (const value of values) {
          builder.where(field, value, siftOp);
        }
      }
      continue;
    }
    if (filter.value === undefined || filter.value === null) {
      continue;
    }
    if (!isQueryValue(filter.value)) {
      throw new TypeError(`Unsupported Refine filter value for field "${filter.field}"`);
    }
    builder.where(field, filter.value, siftOp);
  }

  if (params.sorters && params.sorters.length > 0) {
    const orders = params.sorters.map(
      (sorter) => `${sorter.field}:${sorter.order}` as `${F}:${"asc" | "desc"}`,
    );
    builder.orderBy(...orders);
  }

  if (params.pagination && params.pagination.mode !== "off") {
    if (params.pagination.current !== undefined) {
      builder.page(params.pagination.current);
    }
    if (params.pagination.pageSize !== undefined) {
      builder.size(params.pagination.pageSize);
    }
  }

  return builder;
}

/**
 * Creates a read-only Refine-compatible DataProvider backed by SiftQuery endpoints.
 */
export function createRefineDataProvider(options: RefineDataProviderOptions) {
  const base = options.apiUrl.replace(/\/+$/, "");
  return {
    getApiUrl: () => base,
    async getList<T = Record<string, unknown>>(
      params: RefineGetListParams,
    ): Promise<{ data: T[]; total: number }> {
      const builder = refineToSiftQuery(params);
      const endpoint = options.resourcePath
        ? options.resourcePath(params.resource)
        : `${base}/${params.resource}`;
      const response = await search(endpoint, builder.toEntries(), options.requestOptions);
      if (!response.ok) {
        throw new Error(`SiftQuery request failed with status ${response.status}`);
      }
      const page = (await response.json()) as RefinePageResponse<T>;
      return {
        data: page.data,
        total: page.total_count,
      };
    },
  };
}
