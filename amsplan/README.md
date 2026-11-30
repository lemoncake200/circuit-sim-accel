# amsplan

From a transistor-level CDL and the user's choice of a **target cell** and
**boundary latches**, compute the analog region (what runs in SPICE, the rest
stays MLS Verilog) and generate the AMS setup files.

Library + CLI, no GUI dependencies. The desktop GUI (`../gui`) is a thin window
over this crate; the CLI runs the same flow on servers without a display.

```
cargo +1.88.0 build --locked --release
A="--netlist cells.cdl --netlist top.cdl --top TOP --clock CK --clock WCK"
amsplan analyze   $A                                        # instances, latches, clock roots
amsplan suggest   $A --target XBANK/XSA0                    # nearest latches before/after
amsplan partition $A --target XBANK/XSA0 --before auto --after auto
amsplan generate  $A --target XBANK/XSA0 --before L12 --after auto \
                     --env env/example --out run_sa0
```

All output is JSON on stdout (`generate` also writes files and prints warnings
on stderr). `--rules FILE` passes latchfind's rule file (supply / nmos / pmos /
std_cell regexes). `--latch-side analog` runs the chosen latches in SPICE too.

## How the region is defined (structural only, no names)

- **Nearest latches** (suggestion): walk latchfind's net graph backward from the
  target's inputs and forward from its outputs; the first latch met on each path
  is suggested. Walks stop at clock-like nets and black boxes and never
  re-enter the target.
- **Region**: the target plus every net on a signal path from a chosen
  before-latch to the target and from the target to a chosen after-latch.
  Side logic feeding those paths from elsewhere stays digital. Choosing a latch
  further away pulls the stages in between into the region (reported as
  "latches inside").
- **Latch side**: by default (`mls`) the chosen latches' cells stay digital, so
  the cut is at their cell ports. With `analog` they run in SPICE as well.
- **Analog instances**: every device of the region is lifted to the cell that
  contains it, since AMS swaps whole instances. Outermost instances only.
- **Boundary nets**: non-supply nets touched by analog and digital devices (or a
  TOP port). Direction comes from the nearest drivers (pull-up / pull-down
  stacks, through pass gates if needed), so a pass gate inside the analog cell
  does not count as a driver of its input. Clocks always enter from MLS.
- **Supplies**: supply nets of the analog devices, with rail high/low from
  latchfind (PMOS-bulk side = high).

Tests: `tests/plan.rs` on a small pipeline (`tests/netlists/pipeline.cdl`)
checks each rule above. Scale: 600k MOS (20k DFF stages) analyze + partition +
generate in about 6 s, almost all of it latchfind's analysis.

## Output

`generate` writes `plan.json`, `partition.json`, `setup.json`, `analog.cdl`
(analog masters copied verbatim with their sub-hierarchy) and every template of
the environment directory. See [env/README.md](env/README.md) for the template
data and the checklist to adapt the example to the company flow (PrimeSim AMS,
FAS cosim, VCS elab). The example templates are placeholders marked `VERIFY`.

## Modules

| module | role |
| --- | --- |
| `session` | run latchfind once, keep circuit + report, latch list, net -> device pins |
| `region` | suggestion, region, analog instances, boundary directions, supplies |
| `cdlindex` | verbatim subckt blocks for `analog.cdl` |
| `ams` | env loading, Verilog naming, template data, file generation |
| `template` | the small template language |

## Known limits / next steps

- Each `analyze` flattens and analyzes the whole netlist; latchfind's hierarchy
  cache will replace this.
- Interface thresholds are one set per direction in the example; per supply
  domain rules belong in the site templates (data is there).
- Black boxes (latchfind's `blackbox = ...` rule) are not flattened, so their
  contents cannot be placed: walks stop at their ports (influence-only edges are
  skipped), a black box touching the region is reported as a warning, and a
  target inside one is refused.
- Devices placed directly in the top cell cannot be switched per instance; they
  are reported and stay digital.
