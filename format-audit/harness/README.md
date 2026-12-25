# Harness

Black-box checks of the format crates. Each script takes a seed and format names, and builds one small program per format.
It needs bash and Python 3, and Pandoc for the comparisons. `SCRATCH` is a directory for builds and reports, outside the
repository.

- `verify.sh <seed> <format>...`: crashes, time, lost text, round trips, streaming against whole input, spans and Pandoc,
  then the crate's own tests. Reports are in `$SCRATCH/out-<seed>/<format>/`.
- `vb.sh`: the same, and prints the start of each report. `LINES_EACH` sets how many lines.
- `ir.sh <seed> <format>...`: text that looks like the format's markup, written from the IR and read back.
- `nest.sh <seed> <format>...`: output size and time as nesting grows. Prints only problems.
