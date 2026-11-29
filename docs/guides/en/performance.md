# Performance

This English guide summarizes the [complete Chinese contract](../../14-PERFORMANCE-BASELINE.md). Switch the page language to Chinese to read the full specification.

## Collect a reproducible baseline

The repository includes a script that records toolchain, host information and Git revision, then runs Criterion CPU benchmarks:

```bash
bash scripts/collect-performance-baseline.sh /tmp/sift-query-baselines
```

The report includes parsing, planning and SQL rendering. It does not measure network latency, pool waits or database execution. Cache capacity, warm hits, cold starts and eviction-heavy workloads should be measured together.

## Database workload

When `DATABASE_URL` points to a disposable PostgreSQL database, the same script also runs the PostgreSQL workload. It creates and removes a dedicated `sift_benchmark` schema and refuses to overwrite an existing schema.

The workload compares separate/parallel/snapshot execution, window count, offset and cursor paging, streams and EXPLAIN ANALYZE with buffers. Unexpected termination may leave the benchmark schema for an administrator to clean up.

## Interpret results

Existing timings are local reproduction samples, not throughput or latency guarantees. Record samples, warmup, data size/distribution, indexes, concurrency, query mix and database version. Compare implementations under the same inputs; do not combine unrelated machines or runtime moments.

## Peak memory profile

The same script runs `memory_profile`, a resident-set (RSS) profile rather than a Criterion benchmark. It warms up parse/plan/render loops, high-cardinality template-cache eviction, and batched CSV export, then measures steady-state peak growth. After warmup `peak_rss_growth_bytes` should stay at or near zero; visible growth indicates a per-request leak, a cache-eviction leak, or buffers that scale with export volume.

Linux reads the exact high-water mark from `/proc/self/status` (`VmHWM`); other platforms fall back to a current-RSS `ps` sample that still detects growth across scenarios but misses transient peaks. Archive `memory_profile.txt` on target hardware and diff it scenario by scenario against the previous release archive.

Target-hardware concurrency, cancellation, fault injection and supported-version coverage still need deployment checks. SiftQuery never creates or changes indexes as part of normal querying.
