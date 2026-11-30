# circuit-sim-accel

MLS(CDL을 Verilog 모델로 변환한 것) 기반 분할로 DRAM full-chip 아날로그 시뮬레이션을 빠르게 하기 위한 저장소입니다.

## 구성

| 디렉터리 | 내용 |
| --- | --- |
| `latchfind/` | 백엔드: 토폴로지만으로 latch / clock tree 인식 (std + regex) |
| `pulsefind/` | latchfind 위에서 pulse generator와 clock/pulse로 제어되는 latch의 입력/제어 net 추출 |
| `amsplan/` | target cell + 경계 latch로부터 analog 영역, 경계, AMS setup 파일 생성 (라이브러리 + CLI) |
| `gui/` | amsplan 위의 데스크톱 GUI (Tauri v1) |
| `skillview/` | latchfind / pulsefind 결과를 Virtuoso에서 검토: review 파일 생성(Rust) + 회로도를 열고 하이라이트하는 SKILL 패키지 |
| `ci/` | GitHub Actions가 쓰는 build/test 스크립트; 환경에 따라 달라지는 값은 모두 `ci/env.sh`에 있음 |

각 crate는 따로 빌드합니다(루트 workspace 없음). 그래서 백엔드는 GUI 라이브러리가 필요 없습니다.

문서는 한국어로 작성합니다. 코드, 옵션, 파일 이름은 원문 그대로 둡니다.

사내 적용: 사내 LLM용 작업 가이드는 [docs/inhouse-llm-guide.md](docs/inhouse-llm-guide.md), 문제 보고는
[docs/issue-guide.md](docs/issue-guide.md) (GitHub 이슈 양식도 같은 형식)를 보세요.

## CI

`.github/workflows/ci.yml`은 `main`에 대한 모든 push와 모든 pull request에서 실행됩니다.

- **backend**: `gui/`를 제외한 모든 crate를 rustc 1.88.0으로 빌드하고 테스트합니다 (`ci/crates.sh backend`).
  새 crate는 `Cargo.toml`이 있으면 자동으로 포함됩니다.
- **el8**: `rockylinux:8` 컨테이너(RHEL 8과 같은 glibc 2.28)에서 모든 crate 빌드 + 테스트,
  `gui/` fmt + clippy, release 빌드, Xvfb에서 headless GUI smoke test를 하고, 패키징한
  `mlsgui`, `amsplan`, `skillview` 바이너리와 SKILL 패키지(`skill/`)를 `mlsgui-el8-x86_64` artifact로 올립니다 (Actions 실행 페이지, 30일 보관).

같은 스크립트를 회사 머신에서 직접 실행할 수 있습니다: `ci/crates.sh all`, `ci/gui-smoke.sh gui/target/release/mlsgui`.
툴체인 버전과 패키지 이름: `ci/env.sh`.
