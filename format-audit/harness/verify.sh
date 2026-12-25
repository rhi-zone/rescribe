#!/usr/bin/env bash
# verify.sh <seed> <fmt>... : build a one-format probe for each, run harness + the crate's own tests
P=$(cd "$(dirname "$0")" && pwd); S=${SCRATCH:?set SCRATCH to an empty directory}; PY=${PYTHON:-python3}; seed=$1; shift
export CARGO_TARGET_DIR=$S/vtarget
one(){ f=$1; d=$S/v/$f; mkdir -p $d/src; cp $P/src/main.rs $P/src/ir.rs $d/src/; cp $P/Cargo.lock $P/../../rust-toolchain.toml $d/ 2>/dev/null; crate=$(awk -v f=$f '$1==f{print $2}' $P/formats.txt)
 (cd $d && ONLY=$f $PY $P/gen.py && sed -i "s/^name=\"probe\"/name=\"probe-$f\"/" Cargo.toml)
 o=$S/out-$seed/$f; mkdir -p $o
 if ! (cd $d && timeout 400 cargo build --release --offline) >$o/build.log 2>&1; then echo "$f BUILD FAILED"; grep -E '^error' -A6 $o/build.log | head -30; return; fi
 PROBE=$CARGO_TARGET_DIR/release/probe-$f timeout 200 $PY $P/check.py $seed $o $f 2>&1 | grep -v '^$'
 (cd $P/../.. && timeout 400 cargo test -q --offline --no-fail-fast -p $crate --all-features) >$o/test.log 2>&1; echo "$f own tests exit $? : $(grep -E '^test result' $o/test.log | awk '{p+=$4;f+=$6}END{print p" passed "f" failed"}')"; grep -E '^    [a-z_:0-9]+$|^error' $o/test.log | sort -u | head -15; }
for f in "$@"; do one $f & done; wait
