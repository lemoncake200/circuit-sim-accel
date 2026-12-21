# mlsgui

분할 흐름을 위한 데스크톱 GUI입니다. [`amsplan`](../amsplan) 위의 얇은 창입니다.

1. CDL, TOP clock, (선택) rules 파일을 불러와 분석합니다.
2. **target cell**을 고르면 앞 / 뒤의 가장 가까운 latch가 추천되어 체크됩니다 (바꿀 수 있고, latch를 analog로 돌릴지도 고름).
3. **analog 영역**이 바로 갱신됩니다: SPICE instance, 방향(d2a / a2d)이 붙은 경계 net, supply, 경고.
4. 사이트 환경 디렉터리로 출력 디렉터리에 AMS setup을 **생성**합니다 (`../amsplan/env/README.md`).

```
gui/
  src/main.rs     Tauri 셸: env_info, analyze, suggest, partition, generate -> amsplan::app
  ui/             순수 HTML/CSS/JS, npm 없음, bundler 없음 (mlsweb도 같은 파일을 씀; Firefox 60 ESR 기준)
```

화면 없이 같은 흐름을 쓰려면 `amsplan` CLI를 사용합니다.

## Tauri v1을 고른 이유 (gpui, Tauri v2가 아닌)

대상: RHEL 8 (8.1 기준: glibc 2.28, GTK 3.22.30, `webkit2gtk3`인 WebKitGTK 2.24),
rustc 1.88.0, 주로 GPU 없이 remote X / VNC로 사용.

| 선택지 | Linux에서 필요한 것 | RHEL 8.1에서 |
| --- | --- | --- |
| gpui (Zed) | Vulkan GPU 드라이버 (blade-graphics), 최신 stable Rust | 불가: remote X/VNC에 Vulkan 없음, Mesa 19에는 소프트웨어 Vulkan(lavapipe) 없음, crate가 더 새로운 Rust를 따라감 |
| Tauri v2 | `webkit2gtk-4.1` (libsoup3), 현재 2.x는 rustc >= 1.92 | 불가: RHEL 8은 4.0 API(`webkit2gtk3`)만 제공 |
| **Tauri v1.8** | `webkit2gtk-4.0` >= 2.22, `javascriptcoregtk-4.0` >= 2.24, GTK >= 3.20, rustc >= 1.60 | **가능**: 모두 RHEL 8 AppStream에 있음; X11에서 소프트웨어 렌더링 동작 |

### RHEL 7.6: Tauri 창은 불가, 브라우저 모드 사용

RHEL 7.6의 WebKitGTK는 `webkitgtk4-2.20.5`인데 wry 0.24는 `webkit2gtk` 2.22 이상, `javascriptcore-rs-sys` 0.4는 `javascriptcoregtk-4.0`
2.24 이상을 요구하므로 빌드도, 다른 곳에서 빌드한 바이너리 실행도 안 됩니다 (7.7은 2.22.7이라 불가, 7.9는 2.28.2). 유지보수가 끝난 webkit
바인딩에 묶이는 더 옛 Tauri v1으로 내리지는 않았습니다.

RHEL 7 지원이 필요한 동안의 **임시 방편**으로 `mlsweb`(`../amsplan`)이 같은 `ui/`를 127.0.0.1 HTTP로 서비스하고 Firefox ESR로 엽니다.
`ui/app.js`는 `window.__TAURI__`가 없으면 HTTP로 호출합니다. 사용법: [../amsplan/README.md](../amsplan/README.md#mlsweb-브라우저-모드).

Tauri v1은 유지보수 수정만 받습니다. 대상이 RHEL 9(`webkit2gtk4.1`)로 바뀌면 Tauri v2 전환은 `Cargo.toml`, `tauri.conf.json` 형식,
`ui/app.js`의 `invoke` import만 바꾸면 됩니다 (`amsplan`은 그대로).

## 빌드와 실행

시스템 패키지 (RHEL/Rocky/Alma 8, root 권한 한 번 필요):

```
dnf install gcc gcc-c++ make pkgconf-pkg-config webkit2gtk3-devel
```

실행에는 공유 라이브러리(`webkit2gtk3`, `gtk3`)만 있으면 됩니다 (데스크톱 / VNC 호스트에는 보통 있음).

```
cd gui
cargo +1.88.0 build --locked --release
./target/release/mlsgui                 # 바이너리 옆의 env/를 쓰고, 없으면 ../amsplan/env/example
./target/release/mlsgui --env /path/to/site_env
```

- 로직 테스트는 `../amsplan`에 있습니다 (headless).
- Node / npm과 `tauri-cli`는 필요 없습니다 (`custom-protocol` feature가 `ui/`를 바이너리에 넣음).
- remote X / VNC에서 창이 비거나 느리면 `WEBKIT_DISABLE_COMPOSITING_MODE=1`로 실행합니다.

## 오프라인 / 프록시 빌드

- `Cargo.lock`은 rustc 1.88 기준으로 resolve되어 커밋되어 있습니다 (`CARGO_RESOLVER_INCOMPATIBLE_RUST_VERSIONS=fallback cargo +1.88.0 generate-lockfile`). 항상 `--locked`.
- 프록시: `~/.cargo/config.toml`에 `[source.crates-io] replace-with = "mirror"`와 `[source.mirror] registry = "sparse+https://..."`,
  또는 접근 가능한 머신에서 `ci/vendor.sh all`(GUI 포함, 약 900 MB: 대부분 Windows용 crate)로 만든 `vendor/`와 `.cargo/`를 복사합니다.
  저장소에 registry를 하드코딩하지 않았습니다.

## 사이트별 부분의 위치

| 부분 | 위치 | 바꿀 것 |
| --- | --- | --- |
| AMS / VCS / PrimeSim setup 파일 | `../amsplan/env/<site>/` (템플릿 + `env.json`) | `../amsplan/env/README.md` 참고; Rust 수정 불필요 |
| 툴체인 버전, dnf 패키지 이름 | `../ci/env.sh` | CI와 수동 빌드에서 사용 |
| 이름 규칙 (supply, nmos/pmos, std cell, blackbox) | latchfind rules 파일, GUI에서 입력 | `../latchfind/README.md` 참고 |

## 한계

- 목록은 최대 2000행까지 표시합니다; 큰 칩에서는 필터를 쓰세요.
- 파일 경로는 직접 입력합니다; Tauri의 `dialog-open` feature로 네이티브 파일 대화상자를
  추가할 수 있습니다.
