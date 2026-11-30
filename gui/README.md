# mlsgui

Desktop GUI for the partition flow, a thin window over [`amsplan`](../amsplan):

1. load CDL + TOP clocks (+ optional latchfind rules file) and analyze;
2. pick a **target cell**; the nearest latches before / after it are suggested
   and pre-checked (change them freely, or choose whether they run analog);
3. the **analog region** updates live: SPICE instances, boundary nets with
   direction (d2a / a2d), supplies, warnings;
4. **generate** the AMS setup into an output directory through the site
   environment directory (see `../amsplan/env/README.md`).

```
gui/
  src/main.rs     Tauri shell: env_info, analyze, suggest, partition, generate -> amsplan
  ui/             plain HTML/CSS/JS, no npm, no bundler
```

The same flow without a display: the `amsplan` CLI.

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
`tauri.conf.json` format, and the `invoke` import in `ui/app.js`. `amsplan`
does not change.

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
./target/release/mlsgui                 # uses env/ next to the binary, else ../amsplan/env/example
./target/release/mlsgui --env /path/to/company_env
```

Tests of the logic live in `../amsplan` (headless).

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
| AMS / VCS / PrimeSim setup files | `../amsplan/env/<site>/` (templates + `env.json`) | see `../amsplan/env/README.md`; no Rust changes needed |
| toolchain version, dnf package names | `../ci/env.sh` | used by CI and by hand |
| name rules (supply, nmos/pmos, std cells) | latchfind rules file, entered in the GUI | see `../latchfind/README.md` |

## Limits

- Lists show at most 2000 rows; use the filters on big chips.
- File paths are typed; a native file dialog can be added with Tauri's
  `dialog-open` feature.
