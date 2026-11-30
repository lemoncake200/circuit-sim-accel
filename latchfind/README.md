# latchfind (feasibility prototype)

Topology-only recognition of latches and the clock tree from a transistor-level CDL netlist.
No simulation and no name *heuristics*: names are interpreted only through user-given regex
rules in a config file (`src/config.rs`); TOP clock nets are passed with `--clock`.

```
cargo run -- tests/netlists/cells.cdl tests/netlists/t_pll_fb.cdl --top TOP --clock CK
cargo run -- tests/netlists/t_models.cdl --top TOP --config tests/netlists/rules.cfg --clock CK
cargo test
```

Rules file (full-match regexes, repeated keys accumulate; a glob `SG_INV*` is written `SG_INV.*`):

```
supply = V.*                       # default if omitted
nmos   = nch_.*                    # MOS model names
pmos   = pch_.*
std_cell.INV   = SG_INV.*|C_INV.*  # standard gates by type (subckt names)
std_cell.NAND2 = SG_ND2.*
```

Model patterns set P/N directly; structural inference still runs on every device, types
devices no pattern covers, and reports disagreements (`model_mismatch`). A `V*` net that is no
device's bulk but drives a gate is treated as an analog signal (VREF, VCTRL), not a supply.
Standard-cell instances are recorded with their type (future: precomputed summaries and
function cross-checks).

Pipeline (see module docs in `src/circuit.rs`, `src/analysis.rs`):

1. P/N polarity from model rules when given, else from topology: same bulk = same type; complementary pairs (same gate,
   different supply rails) = opposite types (union-find with parity). Absolute orientation
   (which class is P) by W/L vote; it only affects the reported phase, never loop parity.
2. Rail value (high/low) of each `V*` net from the polarity of devices using it.
3. Channel-connected components (CCC) and switch-level evaluation with ratioed strengths (W/L).
4. Per-CCC truth tables -> signed net graph (pos / neg / binate / weak / opaque).
5. Coarse SCCs on logic edges (edges out of analog nodes are cut: RC node, cap, diode, opaque CCC),
   inversion parity, and an exact window check (all inputs x all initial states):
   Comb (false loop, level shifter) / Memory / Oscillates.
6. Clock propagation from TOP clocks with root + phase; oscillators reachable from a TOP clock
   become generated roots (PLL); autonomous clocked state loops become divider roots.
7. Storage SCCs are split into latch cores by clock-phase conditioning and classified:
   TransparentLatch (with transparent phase), ClockedRegenerative, Keeper, UnclockedBistable.

Limits of the prototype: flat only (no hierarchical summaries / cache yet), CCC tables are
exhaustive (<= 14 inputs), window check <= 12 inputs / 10 loop nets. MSRV 1.88; one dependency (`regex`, MSRV 1.65).

## Performance (flat, release build, this container)

Generated shift register (`benches/gen_shiftreg.py N`: N x (DFF + INV + NAND2), 30 MOS per block):

| N blocks | MOS | time | latches found |
| --- | --- | --- | --- |
| 1,000 | 30k | 0.22 s | 1,999 |
| 10,000 | 300k | 2.3 s | 19,999 |
| 50,000 | 1.5M | 13.4 s | 99,999 |

Roughly linear. (The one "missing" latch per run is the first master, whose `d0` input is
undriven in the generator, so it has no data input and is reported as ClockedOther.)
Full chip will not be run flat: the plan is per-master summaries keyed by content hash, so cost
scales with the number of *unique* subckts and changed cells only.
