# mlsgui

분할 흐름을 위한 데스크톱 GUI입니다. [`amsplan`](../amsplan) 위의 얇은 창입니다.

1. CDL + TOP clock(+ 선택 사항인 latchfind rules 파일)을 불러와 분석합니다.
2. **target cell**을 고르면 그 앞 / 뒤의 가장 가까운 latch가 추천되어 미리 체크됩니다
   (자유롭게 바꿀 수 있고, latch를 analog로 돌릴지도 고를 수 있습니다).
3. **analog 영역**이 바로바로 갱신됩니다: SPICE instance, 방향(d2a / a2d)이 붙은 경계 net,
   supply, 경고.
4. 사이트 환경 디렉터리를 통해 출력 디렉터리에 AMS setup을 **생성**합니다
   (`../amsplan/env/README.md` 참고).

```
gui/
  src/main.rs     Tauri 셸: env_info, analyze, suggest, partition, generate -> amsplan::app
  ui/             순수 HTML/CSS/JS, npm 없음, bundler 없음 (mlsweb도 같은 파일을 씀; Firefox 60 ESR 기준)
```

화면 없이 같은 흐름을 쓰려면 `amsplan` CLI를 사용합니다.

## Tauri v1을 고른 이유 (gpui, Tauri v2가 아닌)

대상: RHEL 8.1 (glibc 2.28, GTK 3.22.30, `webkit2gtk3`인 WebKitGTK 2.24),
rustc 1.88.0, 주로 GPU 없이 remote X / VNC로 사용.

| 선택지 | Linux에서 필요한 것 | RHEL 8.1에서 |
| --- | --- | --- |
| gpui (Zed) | Vulkan GPU 드라이버 (blade-graphics), 최신 stable Rust | 불가: remote X/VNC에 Vulkan 없음, Mesa 19에는 소프트웨어 Vulkan(lavapipe) 없음, crate가 더 새로운 Rust를 따라감 |
| Tauri v2 | `webkit2gtk-4.1` (libsoup3), 현재 2.x는 rustc >= 1.92 | 불가: RHEL 8은 4.0 API(`webkit2gtk3`)만 제공 |
| **Tauri v1.8** | `webkit2gtk-4.0` >= 2.22, `javascriptcoregtk-4.0` >= 2.24, GTK >= 3.20, rustc >= 1.60 | **가능**: 모두 RHEL 8 AppStream에 있음; X11에서 소프트웨어 렌더링 동작 |

### RHEL 7.6: Tauri 창은 불가, 브라우저 모드 사용

RHEL 7.6의 WebKitGTK는 `webkitgtk4-2.20.5`입니다. wry 0.24가 `webkit2gtk` 2.22 이상,
`javascriptcore-rs-sys` 0.4가 `javascriptcoregtk-4.0` 2.24 이상을 pkg-config로 요구하므로 빌드 단계에서
멈추고, 다른 곳에서 빌드한 바이너리도 실행되지 않습니다 (RHEL 7.7은 2.22.7이라 역시 불가, 7.9는 2.28.2).
Tauri v1의 더 옛 버전으로 내리는 것은 유지보수가 끝난 webkit 바인딩에 묶이는 일이라 하지 않았습니다.

RHEL 8.1로 완전히 옮길 때까지의 **임시 방편**으로, 같은 `ui/`를 `mlsweb`(`../amsplan`의 바이너리)이 127.0.0.1의 HTTP로 서비스하고, RHEL 7.6의
Firefox ESR로 엽니다. `ui/app.js`는 `window.__TAURI__`가 없으면 자동으로 HTTP로 호출합니다.
사용법: [../amsplan/README.md](../amsplan/README.md#mlsweb-브라우저-모드).

Tauri v1은 upstream에서 유지보수 수정만 받습니다. 회사가 RHEL 9(`webkit2gtk4.1` 있음)로
옮기면 Tauri v2로의 전환은 범위가 정해진 작업입니다: `Cargo.toml`, `tauri.conf.json` 형식,
`ui/app.js`의 `invoke` import. `amsplan`은 바뀌지 않습니다.

## 빌드와 실행

시스템 패키지 (RHEL/Rocky/Alma 8, root 권한 한 번 필요):

```
dnf install gcc gcc-c++ make pkgconf-pkg-config webkit2gtk3-devel
```

실행할 때는 공유 라이브러리(`webkit2gtk3`, `gtk3`)만 있으면 되고, 데스크톱/VNC 호스트에는
보통 이미 설치되어 있습니다.

```
cd gui
cargo +1.88.0 build --locked --release
./target/release/mlsgui                 # 바이너리 옆의 env/를 쓰고, 없으면 ../amsplan/env/example
./target/release/mlsgui --env /path/to/company_env
```

로직 테스트는 `../amsplan`에 있습니다 (headless).

Node/npm과 `tauri-cli`가 필요 없습니다: 기본으로 켜진 `custom-protocol` feature가
컴파일할 때 `ui/`를 바이너리에 넣습니다.

Remote X / VNC: 창이 비어 있거나 느리면 `WEBKIT_DISABLE_COMPOSITING_MODE=1`로
실행합니다 (소프트웨어 compositing 강제).

## 오프라인 / 프록시 빌드 (회사)

- `Cargo.lock`은 커밋되어 있고 rustc 1.88 기준으로 resolve되었습니다
  (`CARGO_RESOLVER_INCOMPATIBLE_RUST_VERSIONS=fallback cargo +1.88.0 generate-lockfile`).
  항상 `--locked`로 빌드합니다.
- 프록시를 통한 crates.io: `~/.cargo/config.toml`에 설정합니다
  (`[source.crates-io] replace-with = "company"`와 `[source.company] registry = "sparse+https://..."`),
  또는 접근 가능한 머신에서 `cargo vendor`로 한 번 vendor한 뒤 `vendor/`를 복사합니다.
  이 저장소에는 registry가 하드코딩되어 있지 않습니다.

## 회사별 부분의 위치

| 부분 | 위치 | 바꿀 것 |
| --- | --- | --- |
| AMS / VCS / PrimeSim setup 파일 | `../amsplan/env/<site>/` (템플릿 + `env.json`) | `../amsplan/env/README.md` 참고; Rust 수정 불필요 |
| 툴체인 버전, dnf 패키지 이름 | `../ci/env.sh` | CI와 수동 빌드에서 사용 |
| 이름 규칙 (supply, nmos/pmos, std cell, blackbox) | latchfind rules 파일, GUI에서 입력 | `../latchfind/README.md` 참고 |

## 한계

- 목록은 최대 2000행까지 표시합니다; 큰 칩에서는 필터를 쓰세요.
- 파일 경로는 직접 입력합니다; Tauri의 `dialog-open` feature로 네이티브 파일 대화상자를
  추가할 수 있습니다.
