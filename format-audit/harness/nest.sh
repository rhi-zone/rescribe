#!/usr/bin/env bash
# nest.sh <seed> <fmt>...
P=$(cd "$(dirname "$0")" && pwd); S=${SCRATCH:?set SCRATCH to an empty directory}; PY=${PYTHON:-python3}; seed=$1; shift; export CARGO_TARGET_DIR=$S/vtarget
for f in "$@"; do (d=$S/v/$f; mkdir -p $d/src; cp $P/src/*.rs $d/src/; cp $P/Cargo.lock $d/; cd $d && ONLY=$f $PY $P/gen.py && sed -i "s/^name=\"probe\"/name=\"probe-$f\"/" Cargo.toml && timeout 400 cargo build --release --offline >$d/ir-build.log 2>&1 || { echo "$f BUILD FAILED"; grep -E '^error' -A6 $d/ir-build.log | head -12; exit; }; (ulimit -v 6000000; timeout 40 $S/vtarget/release/probe-$f $f nest 2>&1 | grep nest | sed "s|^|$f |")) & done; wait
