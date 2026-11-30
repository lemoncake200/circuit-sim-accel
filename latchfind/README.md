# latchfind (feasibility prototype)

Topology-only recognition of latches and the clock tree from a transistor-level CDL netlist.
No simulation, no name heuristics. The only name rule is `cdl::is_supply_name` (`V*` = supply);
TOP clock nets are passed with `--clock`.

```
cargo run -- tests/netlists/cells.cdl tests/netlists/t_pll_fb.cdl --top TOP --clock CK
cargo test
```

Pipeline (see module docs in `src/circuit.rs`, `src/analysis.rs`):

1. P/N polarity from topology: same bulk = same type; complementary pairs (same gate,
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
exhaustive (<= 14 inputs), window check <= 12 inputs / 10 loop nets. MSRV 1.88, std only.
