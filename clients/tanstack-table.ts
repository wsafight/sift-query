import { QueryBuilder, type QueryMetadata, type QueryValue } from "./sift-query.ts";

/** Structural subset of `@tanstack/react-table` `ColumnFilter`. */
export interface TanStackColumnFilter {
  id: string;
  value: unknown;
}

/** Structural subset of `@tanstack/react-table` `ColumnSort`. */
export interface TanStackColumnSort {
  id: string;
  desc: boolean;
}

/** Structural subset of `@tanstack/react-table` `PaginationState` (0-based pageIndex). */
export interface TanStackPaginationState {
  pageIndex: number;
  pageSize: number;
}

export interface TanStackTableQueryState {
  columnFilters?: readonly TanStackColumnFilter[];
  sorting?: readonly TanStackColumnSort[];
  pagination?: TanStackPaginationState;
}

export interface TanStackAdapterOptions<F extends string = string> {
  metadata?: QueryMetadata<F>;
  /** Per-column SiftQuery operator override (defaults to `"eq"` for scalars, `"il"` for arrays). */
  operators?: Partial<Record<F, string>>;
  /** Optional explicit field projection (`onlySelect`). */
  onlySelect?: readonly F[];
}

function isQueryValue(value: unknown): value is QueryValue {
  return (
    typeof value === "string" ||
    (typeof value === "number" && Number.isFinite(value)) ||
    typeof value === "boolean"
  );
}

/**
 * Converts TanStack Table state (`columnFilters`, `sorting`, `pagination`) into
 * a validated SiftQuery `QueryBuilder`.
 */
export function tanstackToSiftQuery<F extends string = string>(
  state: TanStackTableQueryState,
  options: TanStackAdapterOptions<F> = {},
): QueryBuilder<F> {
  const builder = new QueryBuilder<F>(options.metadata);

  if (options.onlySelect && options.onlySelect.length > 0) {
    builder.onlySelect(...options.onlySelect);
  }

  for (const filter of state.columnFilters ?? []) {
    if (filter.value === undefined || filter.value === null || filter.value === "") {
      continue;
    }
    const field = filter.id as F;
    const configuredOp = options.operators?.[field];
    if (Array.isArray(filter.value)) {
      const items = filter.value.filter(isQueryValue);
      if (items.length === 0) continue;
      if (configuredOp && configuredOp !== "il") {
        for (const item of items) {
          builder.where(field, item, configuredOp);
        }
      } else {
        builder.whereIn(field, items);
      }
    } else if (isQueryValue(filter.value)) {
      builder.where(field, filter.value, configuredOp ?? "eq");
    } else {
      throw new TypeError(`Unsupported TanStack filter value for column "${filter.id}"`);
    }
  }

  if (state.sorting && state.sorting.length > 0) {
    const orders = state.sorting.map(
      (item) => `${item.id}:${item.desc ? "desc" : "asc"}` as `${F}:${"asc" | "desc"}`,
    );
    builder.orderBy(...orders);
  }

  if (state.pagination) {
    const { pageIndex, pageSize } = state.pagination;
    if (!Number.isInteger(pageIndex) || pageIndex < 0) {
      throw new RangeError("TanStack pagination.pageIndex must be a non-negative integer");
    }
    builder.page(pageIndex + 1).size(pageSize);
  }

  return builder;
}
