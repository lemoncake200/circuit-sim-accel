# Environment directories (site adapter for AMS setup generation)

Everything that depends on the simulator installation or company flow is kept
here, outside the Rust code. To adapt mlsgui to a site, copy `example/` to a new
directory (for example `company/`, kept out of this repository if it holds
internal paths), edit it, and start the GUI with `mlsgui --env DIR` or
`MLSGUI_ENV=DIR`.

## Layout

```
DIR/
  env.json          name, site variables, list of templates to render
  templates/*.tmpl  text files with {{VARIABLE}} placeholders
```

`env.json`:

| key | meaning |
| --- | --- |
| `name` | label shown in the GUI header |
| `vars` | site variables (tool paths, license, model dirs), usable in templates |
| `templates[].src` | template path, relative to DIR |
| `templates[].dst` | output path, relative to the chosen output directory |
| `templates[].executable` | `true` to chmod 755 the output (scripts) |

## Variables available in templates

Site variables from `vars`, plus these from the user's choice (these win on a
name clash):

| variable | value |
| --- | --- |
| `TOP` | top subckt name ("" = top-level elements) |
| `NETLISTS` | CDL paths, space separated |
| `CLOCKS` | TOP clock nets, space separated |
| `TARGET` | instance path of the target cell (analog), `/` separated |
| `LATCHES_BEFORE` / `LATCHES_AFTER` | latch ids, space separated |
| `LATCH_NETS_BEFORE` / `LATCH_NETS_AFTER` | storage nets of those latches, space separated |

An unknown `{{NAME}}` in a template is an error at generation time, so typos
show up immediately. `plan.json` (the full, environment-neutral choice) is
always written next to the rendered files; a site script can read it instead of
using templates.

## What the company adapter needs to fill in

1. `vcsAD.init.tmpl`: the real PrimeSim AMS / FAS cosim init syntax
   (engine selection, which instances run SPICE, interface elements).
2. `run_ams.sh.tmpl`: the real VCS elab and run commands, module/env setup.
3. `vars`: tool and model paths. Hierarchy separator or instance naming
   conversions (CDL `XA/XB` to Verilog `top.XA.XB`) can be done in the script
   for now; if it is needed often it becomes a variable here.
