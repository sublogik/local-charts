#!/usr/bin/env bash
# Run the desktop link server against a synthetic market for the Android tests.
set -euo pipefail
top="$(cd "$(dirname "$0")/../.." && pwd)"
dir="${1:?a scratch folder}"
mkdir -p "$dir"
dir="$(cd "$dir" && pwd)"
cd "$top"
# A Wednesday morning in New York, so that every test market trades.
export LC_LAB_RUN=1 LC_LAB_NOW="${LC_LAB_NOW:-1797435060000}"
export DEGENVIEW_NO_KEYCHAIN=1 DEGENVIEW_DATA_DIR="$dir/profile" DEGENVIEW_CACHE_DIR="$dir/cache"
unset LOCAL_CHARTS_TEST_REAL_GATEWAY
exec cargo test --locked --target-dir "$dir/build" -p local-charts --features share-desktop --lib link::tests::lab::lab -- --ignored --exact --nocapture
