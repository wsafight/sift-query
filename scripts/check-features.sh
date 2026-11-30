#!/usr/bin/env bash
set -euo pipefail

cargo clippy -p sift-query-core --all-targets --no-default-features -- -D warnings
cargo check -p sift-query --no-default-features
cargo test -p sift-query --no-default-features --doc
for feature in postgres-search postgres-types metadata rsql aip160 utoipa rls pg-trgm ltree postgis postgres,metadata postgres,aip160,utoipa; do
  cargo clippy -p sift-query --lib --no-default-features --features "$feature" -- -D warnings
done
