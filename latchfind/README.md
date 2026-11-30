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
blackbox = ARRAY_.*|ANA_.*         # not flattened: cell arrays, analog macros
```

Black-boxed instances are not flattened; their ports are tied to a hub by influence-only
edges (PLL reachability passes through, no loops, no clock propagation).

Model patterns set P/N directly; structural inference still runs on every device, types
devices no pattern covers, and reports disagreements (`model_mismatch`). A `V*` net that is no
device's bulk but drives a gate is treated as an analog signal (VREF, VCTRL), not a supply.
Standard-cell instances are recorded with their type (future: precomputed summaries and
function cross-checks).

Netlist dialect (`src/cdl.rs`; follows the SPICE subset of the earlier circuit-kb project):

- `$` starts a comment that runs to the end of the line; `*` full-line comments; `+` continuation.
- Bus ports `A<3:0>` expand to ordered bits `A<3> .. A<0>` (also in instance node lists).
- An `X` line with `Rt=` is a metal strap / EM resistor, not an instance: `Rt >= 10T` is
  open, smaller is a short and the two nets merge (other spellings still resolve by name).
  A subckt made only of `Rt` straps (EM selector) keeps only its lowest-`Rt` closed strap.
  Ordinary `R` elements stay finite resistors.
- A MOS with drain == source is a MOS capacitor (recorded as a cap gate-to-drain).
- A capacitor makes a net analog only when the net can float (loop filter, dynamic node);
  a cap on a restored logic net (latch node, clock line) does not cut loops.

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
6. Clock propagation from TOP clocks with root + phase. Through each CCC, all known-phase
   clocks of the same root switch together (CK with CKB) and the other inputs take every value
   (an inverter-driven EN/ENB pair stays complementary). An output is clock-like when it is
   driven to different values at root 0 and 1 for some input setting: a tri-state driver with
   CK as data and a separate enable is a gated clock (phase known); a mux with CK as select is
   clock-like with unknown phase. Rule: a clock-like input that gives a clock-like
   output makes the output clock-like, through any logic up to storage (the latch is the
   boundary). Precharged / domino nodes pulse with the clock, so they are clock-like too and
   are flagged `dynamic` (as are tri-state clock drivers) since they float and are
   margin-critical; oscillators reachable from a TOP clock
   become generated roots (PLL); autonomous clocked state loops become divider roots.
7. Storage SCCs are split into latch cores by clock-phase conditioning and classified:
   TransparentLatch (with transparent phase), ClockedRegenerative, Keeper, UnclockedBistable.

Engine notes:

- Static-driver cut: a pass device leaving the output of a complete static gate (INV, NAND,
  AOI, ...) does not merge CCCs; the driver acts as a source of the far CCC (unidirectional
  assumption). Without it, one driver feeding many TG latches merged them into one CCC.
- CCC shape cache: tables are computed once per unique CCC shape; `--cache FILE` keeps them
  across runs, so only changed cells are evaluated again.
- Loop window checks are memoized by window shape (identical latches simulate once).
- Output: `--latches out.jsonl` gives one record per clocked latch: `ctrl` (net, root,
  inverted), `data`, `storage`, `out`, `class`, `transparent_when`, `samples_clock`, `divider`.

Limits: flat only (no hierarchical summaries / cache yet), CCC tables are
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
