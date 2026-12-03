# Environment-specific values for CI and local builds, in one place.
# Company adaptation: change these (or export them before calling the scripts).

# Rust toolchain used everywhere (company: rustc 1.88.0). Keep in sync with
# `rust-version` in each Cargo.toml.
: "${RUST_VERSION:=1.88.0}"

# Crates that need system GUI libraries (WebKitGTK 4.0 / GTK 3); built only
# where those are installed.
: "${GUI_CRATES:=gui}"

# RHEL/Rocky/Alma 8 packages for building the GUI crate (dnf names).
# webkit2gtk3-devel provides the webkit2gtk-4.0 API that Tauri v1 needs and pulls
# in gtk3-devel and libsoup-devel. RHEL 9+ would also have webkit2gtk4.1 (Tauri v2).
# findutils: the minimal rockylinux:8 image has no `find` (full RHEL installs do).
: "${EL8_BUILD_PACKAGES:=findutils gcc gcc-c++ make pkgconf-pkg-config webkit2gtk3-devel}"
# Only for the headless smoke test.
: "${EL8_SMOKE_PACKAGES:=xorg-x11-server-Xvfb dejavu-sans-fonts}"

# RHEL 7.6 compatible build (ci/el7.sh): CentOS 7.6.1810 image, packages from
# vault.centos.org (CentOS 7 is end of life, its mirrorlist is gone).
# Only the backend crates and mlsweb; the Tauri GUI needs WebKitGTK >= 2.24 and
# RHEL 7.6 ships 2.20.5 (see gui/README.md).
: "${EL7_IMAGE:=centos:7.6.1810}"
: "${EL7_VAULT_RELEASE:=7.6.1810}"
: "${EL7_BUILD_PACKAGES:=gcc binutils findutils}"
# Highest glibc symbol version the release binaries may need (RHEL 7 = 2.17).
: "${EL7_MAX_GLIBC:=2.17}"

export RUST_VERSION GUI_CRATES EL8_BUILD_PACKAGES EL8_SMOKE_PACKAGES
export EL7_IMAGE EL7_VAULT_RELEASE EL7_BUILD_PACKAGES EL7_MAX_GLIBC
