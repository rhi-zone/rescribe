#!/usr/bin/env bash
# vb.sh <seed> <fmt>... : verify, then show the start of each report
P=$(cd "$(dirname "$0")" && pwd); S=${SCRATCH:?set SCRATCH to an empty directory}
timeout 580 $P/verify.sh "$@" | grep -v '^fmt'; seed=$1; shift
for f in "$@"; do echo "=== $f"; grep -v '^$' $S/out-$seed/$f/$f.md 2>/dev/null | head -${LINES_EACH:-22} | cut -c1-330; done; date
