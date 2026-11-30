# circuit-sim-accel

MLS (CDL -> Verilog models) based partitioning to speed up DRAM full-chip analog simulation.

## Layout

| dir | what |
| --- | --- |
| `latchfind/` | backend: topology-only latch / clock-tree recognition (std + regex) |
| `amsplan/` | target cell + boundary latches -> analog region, boundary, AMS setup files (library + CLI) |
| `gui/` | desktop GUI (Tauri v1) over amsplan |
| `ci/` | build/test scripts used by GitHub Actions; `ci/env.sh` holds all env-specific values |

Each crate is built on its own (no root workspace), so the backend never needs GUI libraries.

## CI

`.github/workflows/ci.yml` runs on every push to `main` and every pull request:

- **backend**: every crate except `gui/`, built and tested with rustc 1.88.0 (`ci/crates.sh backend`).
  New crates are picked up automatically by their `Cargo.toml`.
- **el8**: in a `rockylinux:8` container (glibc 2.28, same as RHEL 8): build + test all crates,
  `gui/` fmt + clippy, release build, a headless GUI smoke test under Xvfb, and the packaged
  and `amsplan` binaries as the `mlsgui-el8-x86_64` artifact (Actions run page, kept 30 days).

The same scripts run by hand on a company machine: `ci/crates.sh all`, `ci/gui-smoke.sh gui/target/release/mlsgui`.
Toolchain version and package names: `ci/env.sh`.
