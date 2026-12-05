# amsplan

트랜지스터 레벨 CDL과 사용자가 고른 **target cell**, **경계 latch**로 analog 영역(SPICE로 돌릴 부분, 나머지는 MLS Verilog)을
계산하고 AMS setup 파일을 만듭니다. GUI 의존성 없는 라이브러리 + CLI이고, 데스크톱 GUI(`../gui`)는 이 crate 위의 얇은 창입니다.

```
cargo +1.88.0 build --locked --release
A="--netlist cells.cdl --netlist top.cdl --top TOP --clock CK --clock WCK"
amsplan analyze   $A                                        # instance, latch, clock root
amsplan suggest   $A --target XBANK/XSA0                    # 앞/뒤의 가장 가까운 latch
amsplan partition $A --target XBANK/XSA0 --before auto --after auto
amsplan generate  $A --target XBANK/XSA0 --before L12 --after auto \
                     --env env/example --out run_sa0
```

출력은 stdout의 JSON입니다 (`generate`는 파일도 쓰고 경고는 stderr). `--rules FILE`은 latchfind의 rules 파일입니다. 정의 없는 cell이 있으면
분석 전에 멈추고 목록과 규칙 초안을 출력합니다 (`latchfind --check`와 같음, `--allow-undefined`면 black box로 읽고 계속).
`--latch-side analog`는 고른 latch도 SPICE로 돌립니다.

## 영역을 정하는 방법 (구조만 사용, 이름 사용 안 함)

- **가장 가까운 latch** (추천): net 그래프를 target 입력에서 뒤로, 출력에서 앞으로 따라가 경로마다 처음 만나는 latch. clock 성격 net과
  black box에서 멈추고 target 안으로 다시 들어가지 않습니다.
- **영역**: 고른 앞 latch → target → 고른 뒤 latch 신호 경로 위의 모든 net. 이 경로로 들어오는 곁가지 logic은 digital로 남습니다.
  더 먼 latch를 고르면 그 사이 단이 영역에 들어옵니다 ("latches inside"로 보고).
- **latch 쪽**: 기본(`mls`)은 고른 latch cell이 digital로 남아 그 cell의 port에서 자릅니다. `analog`이면 latch도 SPICE.
- **analog instance**: AMS는 instance 단위로 바꾸므로 영역의 소자를 포함한 cell로 올리고 가장 바깥 instance만 남깁니다.
- **경계 net**: analog 소자와 digital 소자(또는 TOP port)가 함께 닿는 supply 아닌 net. 방향은 가장 가까운 driver(pull-up / pull-down
  stack, 필요하면 pass gate 너머)로 정하므로 analog cell 안의 pass gate는 driver로 치지 않습니다. clock은 항상 MLS에서 들어옵니다.
- **supply**: analog 소자의 supply net과 latchfind의 rail high / low.

테스트: `tests/plan.rs`가 `tests/netlists/pipeline.cdl`과 black box 예제(`tests/netlists/blackbox.cdl`)로 위 규칙을 하나씩 확인합니다.
600k MOS(20k DFF 단)에서 analyze + partition + generate가 약 6초이고 거의 전부 latchfind 분석 시간입니다.

## 출력

`generate`는 `plan.json`, `partition.json`, `setup.json`, `analog.cdl`(analog master와 하위 계층 원문)과 환경 디렉터리의 템플릿을 씁니다.
템플릿 데이터와 실제 흐름(예: PrimeSim AMS, FAS cosim, VCS elab)에 맞추는 체크리스트는 [env/README.md](env/README.md)에 있습니다.
예제 템플릿은 `VERIFY` 표시가 된 자리표시자입니다.

## mlsweb (브라우저 모드)

`mlsgui`와 같은 화면(`../gui/ui/`)과 명령을 일반 브라우저로 씁니다. Tauri 창을 띄울 수 없는 RHEL 7(WebKitGTK 2.20)용 **임시 방편**입니다
(RHEL 7 지원이 필요 없어지면 삭제, 주 GUI는 `mlsgui`). std만 써서 glibc 외 시스템 라이브러리가 필요 없습니다.

```
cargo +1.88.0 build --locked --release      # target/release/mlsweb도 같이 생김
mlsweb --env /path/to/site_env [--port 8080] [--open]
mlsweb: open this URL in a browser on this machine (Ctrl-C to stop):
  http://127.0.0.1:41733/#t=3f9c...
```

- 127.0.0.1에서만 받습니다. 공유 서버의 다른 사용자도 127.0.0.1에 접속할 수 있으므로 모든 명령에 시작 때 터미널에만 출력되는 token이
  필요합니다. token은 URL fragment(`#` 뒤)라 요청 줄이나 서버 로그에 가지 않습니다. `Host`가 `127.0.0.1:PORT` / `localhost:PORT`가 아니면 거부합니다.
- 브라우저는 같은 머신(VNC 데스크톱 등)에서 엽니다. 다른 PC에서는 `ssh -L 8080:127.0.0.1:8080 server`로 접속해 `mlsweb --port 8080` 후 출력된 URL을 엽니다.
- `generate`의 출력 디렉터리와 CDL 경로는 **mlsweb이 도는 머신**의 경로입니다.
- 화면 JS / CSS는 Firefox 60 ESR(RHEL 7.6 기본)에서 되는 기능만 씁니다 (`?.`, `??`, flex `gap` 없음). 확인은 Chromium으로만 했습니다.
- 명령은 `app::App`의 메서드이고 Tauri 셸(`../gui/src/main.rs`)도 같은 것을 부릅니다. 테스트: `tests/mlsweb.rs` (analyze → suggest → partition → generate, token / Host 거부).

## 모듈

| 모듈 | 역할 |
| --- | --- |
| `session` | latchfind를 한 번 실행하고 회로 + 리포트, latch 목록, net -> 소자 핀을 보관 |
| `region` | 추천, 영역, analog instance, 경계 방향, supply |
| `cdlindex` | `analog.cdl`을 위한 subckt 블록 원문 |
| `ams` | env 로딩, Verilog 이름 규칙, 템플릿 데이터, 파일 생성 |
| `template` | 작은 템플릿 언어 |
| `app` | GUI 명령 5개 (`env_info`, `analyze`, `suggest`, `partition`, `generate`); `mlsgui`와 `mlsweb`이 공유 |

## 알려진 한계 / 다음 단계

- `analyze`마다 전체 netlist를 flatten하고 분석합니다; latchfind의 계층 cache가 이를 대체할 예정입니다.
- 예제의 interface threshold는 방향별로 한 세트입니다; supply domain별 규칙은 사이트 템플릿에서
  정합니다 (데이터는 이미 있습니다).
- black box(`blackbox = ...`)는 flatten되지 않아 내용을 배치할 수 없습니다: 탐색은 port에서 멈추고(influence-only 간선 건너뜀), 영역에 닿는
  black box는 경고하며, black box 안의 target은 거부합니다.
- top cell에 직접 놓인 소자는 instance 단위로 바꿀 수 없어 보고만 하고 digital로 남습니다.
