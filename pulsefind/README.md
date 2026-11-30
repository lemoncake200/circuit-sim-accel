# pulsefind (prototype)

Finds pulse generators and **every latch controlled by the clock tree or by pulses**, and
returns each latch's input and control net names. Transistor-level CDL only, topology only
(no simulation). Built on `latchfind` (same CDL reader, rules file, CCC tables, clock
propagation and latch-core classification).

```
cargo run -- ../latchfind/tests/netlists/cells.cdl my.cdl --top TOP --clock CK --clock WCK
cargo run -- tests/netlists/cells.cdl tests/netlists/latches.cdl --top L_MIXED --clock CK --clock WCK --jsonl
cargo test
```

`--config rules.cfg` takes latchfind's rules file (supply / nmos / pmos / std_cell regexes).

## Flow

1. latchfind pass 1: clock map from the TOP clocks, loops.
2. Pulse detection (`src/pulse.rs`):
   - **pulse generator**: a clock-like stem reaches net R through branches of opposite
     inversion parity, and R's Boolean steady state does not depend on the stem for any
     side-input value. Edge, start and width are counted in stages (unit-delay ordering
     on the CCC truth tables, `src/sim.rs`). Side-input conditions (enable, bias) are kept.
   - **self-timed one-shot**: a loop with an odd cycle that settles for every constant
     input (several delay assignments, inertial) and pulses when a clock input toggles.
   - free-running **oscillator** not reached from a TOP clock.
   - same-parity reconvergence (stretcher), binate logic: reported, not used as roots.
3. Each pulse generator / one-shot / free oscillator output becomes a derived clock root
   (`PULSEk`, `ONESHOTk`, `FREEOSCk`) and latchfind runs again (`analyze_with`), so
   latches clocked by a pulse and its complement are conditioned on that root.
4. Latch I/O (`src/latches.rs`) for every clocked latch core (TransparentLatch,
   ClockedRegenerative, ClockedOther; keepers and unclocked bistables are excluded):
   - **ctrl**: inputs of the core's CCCs that are clocks of the conditioning root, with
     phase relative to it;
   - **input**: nets reached from storage through ctrl-gated pass devices that are driven
     from outside (complete gate output, top port, or undriven), plus gates of
     storage-side devices that are neither storage nor ctrl (C2MOS input);
   - **storage**: the core nets.
   If latchfind could not condition a core but all ctrl-gated pass devices into it
   conduct at the same root value, the latch is reported transparent at that value.

## Output

Text by default; `--jsonl` gives one object per line:

```
{"type":"root","name":"PULSE0","kind":"pulse_generator","net":"PB","source":"WCK","stem":"WCK","stem_stage":0,"confidence":"high","condition":null,"pulses":[{"edge":"rise","level":"0","start_stages":1,"width_stages":3}]}
{"type":"latch","id":0,"class":"TransparentLatch","root":"PULSE0","transparent_when":0,"transparent_during_pulse":true,"ctrl":[{"net":"PB","root":"PULSE0","phase":"+"},{"net":"P","root":"PULSE0","phase":"-"}],"input":["QF"],"input_is_clock":false,"storage":["XL/N1","XL/N2"]}
```

Net names are flat names (top-most name of each net, `inst/net` inside instances).

## Limits

- Pulse width is in stages, not ps; whether a short pulse survives needs W/L or simulation.
- One driver feeding the pass-gate inputs of ~4+ latches merges them into one CCC above
  latchfind's 14-input limit; those latches are lost (85/100 found at 4 per driver,
  23/100 at 8). Fix belongs in latchfind's CCC tabulation.
- Flat only; about 6.8 s for 1,600 latch instances on a buffer tree (slightly superlinear).
- Domino/precharge pulses and loops inside a delay path (Schmitt) are not handled.
