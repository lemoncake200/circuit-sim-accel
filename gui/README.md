# mlsgui (skeleton)

Desktop GUI for the partition flow: load CDL, run latchfind, pick a **target cell**
(analog) and the **latches before / after** it, then generate an AMS setup from
site templates.

```
gui/
  src/lib.rs, session.rs, ams.rs   GUI-independent core (no Tauri types, tested headless)
  src/main.rs                      Tauri shell: 3 commands (env_info, analyze, generate)
  ui/                              plain HTML/CSS/JS, no npm, no bundler
  env/example/                     site adapter: env.json + templates (see env/README.md)
  tests/core.rs                    headless tests on latchfind's test netlists
```

Separate crate on purpose: there is no root workspace, so building or testing the
backend (`latchfind/`) never needs WebKitGTK.

## Why Tauri v1 (and not gpui or Tauri v2)

Target: RHEL 8.1 (glibc 2.28, GTK 3.22.30, WebKitGTK 2.24 as `webkit2gtk3`),
rustc 1.88.0, usually used over remote X / VNC without a GPU.

| option | what it needs on Linux | on RHEL 8.1 |
| --- | --- | --- |
| gpui (Zed) | Vulkan GPU driver (blade-graphics), recent stable Rust | no: no Vulkan on remote X/VNC, Mesa 19 has no software Vulkan (lavapipe), crate tracks newer Rust |
| Tauri v2 | `webkit2gtk-4.1` (libsoup3), rustc >= 1.92 for current 2.x | no: RHEL 8 ships only the 4.0 API (`webkit2gtk3`) |
| **Tauri v1.8** | `webkit2gtk-4.0` >= 2.22, GTK >= 3.22, rustc >= 1.60 | **yes**: all in RHEL 8 AppStream; software rendering works over X11 |

Tauri v1 only gets maintenance fixes upstream. When the company moves to RHEL 9
(which has `webkit2gtk4.1`), moving to Tauri v2 is a contained change: `Cargo.toml`,
`tauri.conf.json` format, and the `invoke` import in `ui/app.js`. The core in
`src/lib.rs` does not change.

## Build and run

System packages (RHEL/Rocky/Alma 8, needs root once):

```
dnf install gcc gcc-c++ make pkgconf-pkg-config webkit2gtk3-devel
```

At run time only the shared libraries are needed (`webkit2gtk3`, `gtk3`), which
are usually already on desktop/VNC hosts.

```
cd gui
cargo +1.88.0 build --locked --release
./target/release/mlsgui                 # uses env/ next to the binary, else env/example
./target/release/mlsgui --env /path/to/company_env
cargo +1.88.0 test --locked             # headless, no display needed
```

No Node/npm and no `tauri-cli`: the `custom-protocol` feature (on by default)
embeds `ui/` into the binary at compile time.

Remote X / VNC: if the window is blank or slow, run with
`WEBKIT_DISABLE_COMPOSITING_MODE=1` (forces software compositing).

## Offline / proxy builds (company)

- `Cargo.lock` is committed and was resolved for rustc 1.88
  (`CARGO_RESOLVER_INCOMPATIBLE_RUST_VERSIONS=fallback cargo +1.88.0 generate-lockfile`).
  Always build with `--locked`.
- crates.io through a proxy: set it in `~/.cargo/config.toml`
  (`[source.crates-io] replace-with = "company"` and `[source.company] registry = "sparse+https://..."`),
  or vendor once with `cargo vendor` on a machine with access and copy `vendor/`.
  Nothing in this repository hard-codes a registry.

## Where the company-specific parts go

| part | location | what to change |
| --- | --- | --- |
| AMS / VCS / PrimeSim setup files | `env/<site>/` (templates + `env.json`) | see `env/README.md`; no Rust changes needed |
| toolchain version, dnf package names | `../ci/env.sh` | used by CI and by hand |
| name rules (supply, nmos/pmos, std cells) | latchfind rules file, entered in the GUI | see `../latchfind/README.md` |

## Skeleton limits (next steps)

- Each Analyze flattens and analyzes the whole netlist. The hierarchy cache from
  latchfind will replace this; the instance list then comes from the hierarchy
  instead of flat device paths.
- Latches are listed globally (filterable). Suggesting the latches that actually
  bound the chosen target (fan-in / fan-out search to the nearest latches) is a
  backend function to add to latchfind, then shown pre-checked here.
- File paths are typed; a native file dialog can be added with Tauri's
  `dialog-open` feature.
