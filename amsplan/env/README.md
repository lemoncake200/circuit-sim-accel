# Environment directories (site adapter for the AMS setup)

Everything that depends on the simulator installation or the company flow lives
in an environment directory, not in the Rust code. To adapt the output to a site:

1. Copy `example/` to a new directory, for example `company/`. Keep it out of
   this repository if it holds internal paths or options.
2. Edit `env.json` and the templates (checklist below).
3. Use it: `amsplan generate ... --env company/`, or start the GUI with
   `mlsgui --env company/` (or `MLSGUI_ENV=company/`, or put it next to the
   `mlsgui` binary as `env/`).

No Rust change is needed for any of the items below.

## Layout

```
DIR/
  env.json          naming rules, supply voltages, site variables, template list
  templates/*.tmpl  text files rendered with the data listed below
```

## env.json

| key | meaning |
| --- | --- |
| `name` | label shown in the GUI header and in generated files |
| `verilog.top_path` | where the CDL top sits in the Verilog testbench, e.g. `tb.dut` |
| `verilog.separator` | Verilog hierarchy separator, normally `.` |
| `verilog.bus` | `["<>", "[]"]` turns CDL `D<3>` into Verilog `D[3]`; `[]` keeps names |
| `verilog.escape` | write non-identifier names as Verilog escaped names (`\X-1 `) |
| `supply_volts` | voltage per supply net, by flat name (`XA/VINT`) or local name (`VDD`) |
| `analog_netlist` | file name of the extracted analog CDL (default `analog.cdl`) |
| `vars` | free site variables (tool commands, options, thresholds), used in templates |
| `templates[]` | `src` (relative to DIR), `dst` (relative to the output dir), `executable` |

A supply without a voltage renders as `UNSET` and produces a warning.

## Files always written (independent of the env)

| file | content |
| --- | --- |
| `plan.json` | the choice: target, latches before/after, latch side |
| `partition.json` | analog instances, boundary nets with direction, supplies, warnings |
| `setup.json` | exactly the data the templates see (handy for writing templates or scripts) |
| `analog.cdl` | the masters of the analog instances and everything below them, copied verbatim from the input CDL |

## Template language

```
{{NAME}}                 a value
{{#LIST}} ... {{/LIST}}  repeat for each item; item fields by name; {{.}} = the item itself
{{^LIST}} ... {{/LIST}}  only when LIST is empty or missing
{{! comment }}           dropped
```

A tag alone on its line leaves no blank line. An unknown `{{NAME}}` is an error
at generation time, so typos show up immediately.

## Data available to templates

Every `vars` entry, plus (these win on a name clash):

| name | value |
| --- | --- |
| `ENV_NAME` | `name` from env.json |
| `TOP`, `NETLISTS`, `CLOCKS` | the analysis inputs (space separated) |
| `NETLIST_LIST` | list of `{path}` |
| `TARGET`, `TARGET_V` | target instance, CDL path and Verilog path |
| `LATCHES_BEFORE`, `LATCHES_AFTER`, `LATCHES_INSIDE`, `LATCH_SIDE` | the latch choice (`mls` or `analog`) |
| `ANALOG_NETLIST` | file name of the analog CDL |
| `ANALOG_INSTS` | list of `{path, vpath, master, inputs, outputs, inouts, supplies, ports}` |
| `ANALOG_MASTERS` | list of `{name, inputs, outputs, inouts, supplies}` (directions merged over instances) |
| `PORTS` | every port of every analog instance: `{inst, vinst, master, port, net, vnet, dir, crossing}` |
| `BOUNDARY` | every boundary net: `{net, vnet, dir, clock, latch, top_port, insts}` |
| `D2A`, `A2D`, `BIDIR`, `UNDRIVEN` | `BOUNDARY` split by direction |
| `SUPPLIES` | `{net, vnet, rail, high, low, volt}`; `rail` is `high`/`low` from topology |
| `WARNINGS` | list of strings |

Directions: `dir` of a boundary net is `input` (driven by MLS, read by analog:
d2a), `output` (driven by analog: a2d) or `inout`. `dir` of a port is relative
to that instance (`input`, `output`, `inout`, `supply_high`, `supply_low`,
`supply`); `crossing` says whether the port net crosses to MLS (`d2a`, `a2d`,
`bidir`) or stays analog (``).

## Checklist for the company adapter

Each item is marked `VERIFY` in the example templates.

1. `vcsAD.init.tmpl`
   - analog engine line (`AMS_CHOOSE` in `vars`): PrimeSim with FAS cosim as the company uses it;
   - how instances are switched to SPICE (`use_spice -inst ...` in the example);
   - `port_dir` syntax, or remove it if the flow takes directions from elsewhere;
   - interface elements (`d2a` / `a2d`): keywords, thresholds and rise/fall
     times; per supply domain if needed (each boundary net lists its analog
     instances; `PORTS` gives the instance's supplies);
   - a rule for bidirectional nets (`BIDIR`), if any appear.
2. `analog_top.sp.tmpl`: model library includes, options, and how supplies are
   brought in (voltage sources in the example).
3. `run_ams.sh.tmpl`: module/env setup, `vlogan` and `vcs` commands, the MLS
   Verilog file list (`MLS_FILELIST`), testbench top (`TB_TOP`), `simv` options.
4. `env.json`: `verilog.top_path` and naming rules so that `vpath` matches the
   MLS Verilog hierarchy exactly; `supply_volts` for every supply.
5. Generate once on a small block, open `setup.json` next to the rendered files,
   and compare with a hand-made working setup.
