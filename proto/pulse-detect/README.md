# pulse-detect (feasibility prototype)

Topology-only detection of pulse generators in a transistor-level CDL netlist: chops,
edge detectors, clock-delayed window pulses, self-timed one-shots, and (as contrast)
same-parity stretchers, storage loops and gated oscillators. No simulation, no name
heuristics. The only name rule is `V*` = supply (a `V*` net that is no bulk but drives a
gate is demoted to a signal, same as `latchfind`). TOP clock names are given on the CLI.

```
cat tests/netlists/cells.cdl tests/netlists/cases.cdl > /tmp/all.cdl
cargo run -- /tmp/all.cdl CHOP_RISE CK
cargo test
```

Standalone crate (not a workspace member), std only, MSRV 1.88. The CDL reader, P/N
inference and CCC tables here are throwaway copies; the detector is meant to move onto
`latchfind`'s netlist core.

## Rules

1. **Open-loop pulse generator.** A clock-like stem `s` reaches net `R` through two or
   more branches with opposite inversion parity, and `R`'s Boolean steady state does not
   depend on `s` for any side-input value (`f(s=0) == f(s=1)`). Edge (rise / fall / both),
   start offset and width come from unit-delay ordering of the extracted Boolean graph,
   so they are in *stages*, not picoseconds. Width < 3 stages is reported as low
   confidence (possible incidental hazard). Side inputs whose value enables the pulse
   (enable, bias nets) are reported.
2. **Same-parity reconvergence** with different branch lengths: edge-asymmetric delay
   (stretcher / duty-cycle modifier), not a pulse generator.
3. **Loops (SCC).** Even cycles only: storage. Has an odd cycle and fails to settle for
   some constant input under every delay assignment tried: oscillator (a new clock root).
   Has an odd cycle, always settles, and emits a pulse when a clock-like input toggles:
   self-timed one-shot.

"Unit-delay ordering" is Boolean evaluation on CCC truth tables with one delay unit per
CCC and inertial cancellation, not circuit simulation. It is only used to order events.

## Limits

- Pulse width in time, and whether a short pulse survives, needs W/L-based delay
  estimates or simulation (stage counts only here).
- Flat, and O(stems x nets) because of dense per-stem vectors: about 2.7 s for 26k nets.
  A production version should use sparse local cones and per-subckt cached summaries.
- Ratioed / analog CCCs evaluate to X; >12-input CCCs are opaque.
