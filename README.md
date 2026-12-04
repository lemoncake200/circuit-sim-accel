# circuit-sim-accel

MLS(CDL을 Verilog 모델로 변환한 것) 기반 분할로 DRAM full-chip 아날로그 시뮬레이션을 빠르게 하기 위한 저장소입니다.

## 구성

| 디렉터리 | 내용 |
| --- | --- |
| `latchfind/` | 백엔드: 토폴로지만으로 latch / clock tree 인식 (std + regex) |
| `pulsefind/` | latchfind 위에서 pulse generator와 clock/pulse로 제어되는 latch의 입력/제어 net 추출 |
| `amsplan/` | target cell + 경계 latch로부터 analog 영역, 경계, AMS setup 파일 생성 (라이브러리 + CLI + 브라우저 모드 `mlsweb`) |
| `gui/` | amsplan 위의 데스크톱 GUI (Tauri v1, RHEL 8 이상). RHEL 7에서는 같은 화면을 `mlsweb`으로 브라우저에서 씀 |
| `skillview/` | latchfind / pulsefind 결과를 Virtuoso에서 검토: review 파일 생성(Rust) + 회로도를 열고 하이라이트하는 SKILL 패키지 |
| `ci/` | GitHub Actions가 쓰는 build/test 스크립트; 환경에 따라 달라지는 값은 모두 `ci/env.sh`에 있음 |

각 crate는 따로 빌드합니다(루트 workspace 없음). 그래서 백엔드는 GUI 라이브러리가 필요 없습니다.

문서는 한국어로 작성합니다. 코드, 옵션, 파일 이름은 원문 그대로 둡니다.

**무엇을 찾지 않거나 찾을 수 없는지**는 [탐지 범위와 한계](#탐지-범위와-한계)에 회로 종류별로 정리했습니다.

사용 환경에 맞추기: 로컬 LLM용 작업 가이드는 [docs/llm-guide.md](docs/llm-guide.md), 문제 보고는
[docs/issue-guide.md](docs/issue-guide.md)를 보세요. GitHub에 접근할 수 없는 환경에서도 손으로 옮겨 적을 수
있도록 이슈는 20줄 이하의 짧은 형식입니다 (GitHub 이슈 양식도 같은 형식).

## 사용법

전체 흐름: **latchfind**로 clock tree와 latch를 찾고 → (필요하면) **pulsefind**로 pulse로 제어되는 latch까지
찾고 → **skillview + SKILL**로 Virtuoso 회로도에서 확인하고 → **amsplan / GUI**로 target cell을 골라
AMS setup을 만듭니다. 아래 예제는 저장소 안의 시험 netlist로 그대로 돌아갑니다
(`latchfind/tests/netlists/cells.cdl` + `amsplan/tests/netlists/pipeline.cdl`).

### 1. 설치와 빌드 (rustc 1.88, 오프라인 가능)

- **바로 쓰기**: GitHub의 [Releases](https://github.com/lemoncake200/circuit-sim-accel/releases) 페이지에서
  `latest`(main의 최신 commit, push마다 교체) 또는 `v*` 태그 release의 파일 세 개를 받습니다. 파일 이름에 대상 OS가 있습니다.
  - `mls-rhel8-x86_64.tar.gz`: RHEL 8 이상용. `mlsgui`, `latchfind`, `pulsefind`, `amsplan`, `mlsweb`, `skillview`, SKILL 패키지 `skill/`, 예제 환경 `env/`.
  - `mls-rhel7-x86_64.tar.gz`: RHEL 7.6용 (임시). `latchfind`, `pulsefind`, `amsplan`, `mlsweb`, `skillview`, `skill/`, `env/`. Tauri 창(`mlsgui`)은 없음.
  - `mls-source.tar.gz`: 같은 commit의 소스 전체 (`git archive`). crate는 vendor하지 않았고 빌드할 때
    crates.io 프록시로 받습니다 (`--locked`).

  압축을 풀면 같은 이름의 디렉터리(`mls-rhel8-x86_64/` 등)가 생기고, 그 안의 `VERSION`에 commit이 있습니다
  (이슈의 `V:` 줄에 앞 7자를 씁니다). 같은 파일이 Actions 실행 페이지의 artifact로도 30일 남습니다.
- **직접 빌드**: crate 디렉터리마다 빌드하고, 바이너리는 `<crate>/target/release/<crate>`에 생깁니다.

```
ci/crates.sh backend                                        # 저장소 루트에서: gui 빼고 전부 build + test
ci/crates.sh backend release                                # 같은 일을 --release로: 테스트가 빠르고 release 바이너리도 같이 생김
(cd latchfind && cargo +1.88.0 build --locked --release)    # pulsefind, amsplan, skillview도 같음
(cd gui && cargo +1.88.0 build --locked --release)          # GUI: dnf install webkit2gtk3-devel 필요
```

- rustup이 없고 rustc 1.88만 있으면 `+1.88.0`을 빼고 실행합니다. 항상 `--locked`를 씁니다.
- crates.io는 `~/.cargo/config.toml`의 프록시로 받거나, 인터넷 되는 곳에서 crate마다 `cargo vendor`한
  `vendor/`를 복사합니다 (자세히: [gui/README.md](gui/README.md)). `latchfind`는 의존성이 `regex` 하나입니다.

#### RHEL 7.6에서 쓰기

> **임시 지원**입니다. 주 대상은 RHEL 8이므로 주 GUI는 Tauri 창(`mlsgui`)이고,
> 아래의 `mlsweb`과 CI `el7` job은 RHEL 7 지원이 필요 없어질 때까지만 둡니다. 7.6 전용 기능은 더 늘리지 않습니다.
> 그때 `amsplan/src/bin/mlsweb.rs`, `amsplan/tests/mlsweb.rs`, `ci/el7.sh`, CI `el7` job,
> `ci/env.sh`의 `EL7_*`, 이 절을 지우면 됩니다 (`amsplan::app`과 `ui/`는 Tauri가 계속 씀).

| 구성 요소 | RHEL 7.6 | 근거 |
| --- | --- | --- |
| `latchfind`, `pulsefind`, `amsplan`, `skillview` (CLI) | 가능. 단, **glibc 2.17에서 빌드한 바이너리**만 | CI `el7` job: CentOS 7.6.1810 (glibc 2.17, gcc 4.8.5)에서 rustc 1.88.0으로 build + test, release 바이너리의 glibc symbol 버전 검사 |
| `mlsweb` (GUI 화면을 브라우저로) | 가능 | 같은 `el7` job에서 build + HTTP 테스트. 화면은 Chromium으로만 확인했고 RHEL 7.6의 Firefox ESR에서는 아직 확인 안 함 |
| `mlsgui` (Tauri 창) | **불가** | Tauri v1.8이 WebKitGTK(`javascriptcoregtk-4.0`) 2.24 이상을 요구하는데 RHEL 7.6은 `webkitgtk4-2.20.5` (7.7은 2.22.7, 7.9는 2.28.2) |
| SKILL 패키지 (`skillview/skill`) | 영향 없음 | Virtuoso 안에서 실행. Virtuoso IC23.1 자체의 RHEL 7 지원 여부는 Cadence 지원 표 기준 |
| Python 스크립트 (`*/benches/gen_*.py`) | Python 3.6 이상 필요 | RHEL 7.6 기본 `python`은 2.7. 따로 설치한 Python 3으로 실행. 정적 분석(vermin)으로만 확인 |

- **RHEL 8에서 빌드한 바이너리(`mls-rhel8-x86_64`)는 RHEL 7에서 실행되지 않습니다** (`GLIBC_2.18 not found` 같은
  오류). GitHub Actions의 `mls-rhel7-x86_64` artifact를 쓰거나 RHEL 7.6에서 직접 빌드합니다.
  glibc는 하위 호환이므로 `mls-rhel7` 빌드는 RHEL 8에서도 돌아갈 것입니다 (원칙상 그렇고, CI에서 RHEL 8로 돌려 보지는 않았습니다).
- RHEL 7.6에서 직접 빌드: rustup + rustc 1.88.0은 glibc 2.17에서 동작하고(CI에서 7.6 컨테이너 안에서 실행),
  링커로 `gcc`만 있으면 됩니다 (`yum install gcc`). 저장소 루트에서 `ci/crates.sh backend` 후
  crate마다 `cargo +1.88.0 build --locked --release`. GUI 대신 `amsplan` crate의 `mlsweb`을 씁니다.
- RHEL 7.6의 오래된 CA 목록 때문에 rustup / crates.io 프록시의 HTTPS가 실패하면 그 프록시의 CA를
  `/etc/pki/ca-trust/source/anchors/`에 넣고 `update-ca-trust`를 실행합니다 (CI에서는 crate를 밖에서 받고
  컨테이너 안에서 offline으로 빌드해서 이 문제를 피했습니다).
- docker가 있는 머신에서 같은 검사를 그대로 돌리려면 `ci/el7.sh` (CentOS 7.6.1810 이미지, `ci/env.sh`의 `EL7_*`).

아래 예제에서 `$N`은 netlist와 공통 옵션입니다. 같은 netlist, `--top`, `--config`를 모든 도구에 똑같이
줍니다. CDL 파일은 여러 개를 줄 수 있습니다 (cell library + top).

```
cp latchfind/tests/netlists/cells.cdl amsplan/tests/netlists/pipeline.cdl .   # 시험용 예제
echo 'supply = V.*' > rules.cfg
N="cells.cdl pipeline.cdl --top TOP --config rules.cfg"
```

### 2. 이름 규칙 파일 (`--config` / `--rules`)

이름을 해석하는 유일한 곳입니다. 전체 일치 regex이며, 같은 키를 반복하면 누적됩니다 (glob `SG_INV*`는 `SG_INV.*`).

```
supply   = V.*                     # supply net (생략하면 V.*)
nmos     = nch_.*                  # MOS model 이름 -> N / P (없으면 구조로 추론). X 줄 MOS에도 쓰임 (아래)
pmos     = pch_.*
res      = rppoly.*|rm.*            # 정의 안 된 master의 X 줄(노드 2~3개)을 저항으로
cap      = cmim.*|cfmom.*           # ... 커패시터로
std_cell.INV = SG_INV.*|C_INV.*    # 종류별 standard gate (subckt 이름)
blackbox = ARRAY_.*|ANA_.*         # flatten하지 않음: cell array, analog macro
open     = PLL_.*|DLL_.*           # --hier / --cone에서 항상 펼침 (아래 참고)
short:t1,t3 = RSW.*                # custom cell: 이 pin들을 한 net으로 (나머지 pin은 연결 없음)
cut      = DUMMY_.*                # custom cell: 아무 데도 연결하지 않음
switch   = EM.*                    # custom cell(pin 2개): R / Rt / res / resistance가 10T 이상이면 open, 아니면 short
switch:1,3 = EMSEL.*               # ... 이 두 pin 사이 (pin 이름 또는 1부터 센 위치)
```

- `blackbox`: 내용을 보지 않고 port끼리 도달 관계만 남깁니다. amsplan의 영역 탐색도 여기서 멈춥니다.
- `short` / `cut` / `switch`: 정의가 없거나 내용을 믿을 수 없는 cell(저항 스위치, metal option 등)을 사용자가 정합니다.
  맞는 master의 모든 instance에 적용하고, 정의가 있어도 내용은 쓰지 않습니다. pin은 master의 port 이름이나 instance 줄의
  위치(1부터)입니다. 정의 없는 master는 이름이 없으므로 위치로 씁니다. pin 목록이 없으면 `short`는 모든 pin을 묶고
  `switch`는 pin이 정확히 2개여야 합니다. `switch`의 저항은 instance 줄의 값, 없으면 master의 parameter 기본값입니다.
  적용하지 못한 instance(없는 pin, 저항 없음)는 그대로 두고 경고합니다.

#### 정의 없는 cell: 먼저 묻습니다

`.SUBCKT` 정의도 규칙도 없는 master가 top 아래에 하나라도 있으면 latchfind / pulsefind / amsplan(GUI, mlsweb 포함)은
**분석 전에 멈추고** 목록과 규칙 파일 초안을 보여 줍니다 (종료 코드 3). 내용을 모르는 cell을 추측해서 읽으면 clock이 끊기거나
엉뚱하게 이어져 latch를 조용히 놓칠 수 있기 때문입니다 (이전에는 빈 cell로 읽어 그 cell을 지나는 연결이 끊겼습니다).

```
latchfind $N --check        # 목록과 초안만 출력 (남은 것이 없으면 종료 코드 0)
```

목록에는 master마다 instance 줄 수, pin 수, parameter 이름, 첫 instance 줄이 나오고, 이어서 cell마다
`# blackbox = ..`, `# short:1,2 = ..`, `# switch:1,2 = ..`, `# cut = ..`(pin 2~3개면 `# res` / `# cap`도) 주석 줄이 나옵니다.
cell마다 맞는 줄 하나의 주석을 풀어 `--config` 파일에 넣거나, 정의가 든 netlist를 추가하면 됩니다.
`--allow-undefined`를 주면 멈추지 않고 남은 cell을 모두 black box로 읽습니다 (clock이 들어가면 구동원 없는 출력이
`BBOX_<net>` root가 되고 그 뒤 latch는 review `blackbox_clock`인 저신뢰 후보). GUI에서는 같은 목록이 Analyze 아래에
나오고 "black box로 읽기" 체크박스가 `--allow-undefined`입니다.
- `open`: 선택 사항. 항상 펼칠 subckt. `--hier`는 clock이 닿는 PLL(링 VCO)을 이름 규칙 없이 찾지만(합성 테스트 t_pll_sub로 확인), 소자 256개가 넘으면서 clock loop가 지나가는 cell이 경계 메모(`boundary_loop`)로 남으면 여기에 넣어 펼칩니다.

### 3. latchfind: clock tree와 latch 찾기

```
latchfind $N --clock CK                                   # loop / clock 리포트 (텍스트)
latchfind $N --clock CK --latches latches.jsonl           # latch 레코드 (JSON Lines)
latchfind $N --clock CK_t:CK_c --clock WCK --latches -    # 차동 clock 쌍, 여러 TOP clock, stdout
latchfind $N --clock CK --latches latches.jsonl --hier --cache chip.cache --timing   # full chip 권장
```

| 옵션 | 뜻 |
| --- | --- |
| `--clock NET` | TOP clock net (반복 가능). `CK_t:CK_c`는 차동 쌍 (root 하나, `CK_c`는 반전) |
| `--check` | netlist만 읽고 정의도 규칙도 없는 master 목록과 규칙 파일 초안을 출력하고 끝냄 (위 참고) |
| `--allow-undefined` | 정의도 규칙도 없는 master를 black box로 읽고 계속 (기본은 멈춤; pulsefind도 같음) |
| `--latches FILE` | clock되는 latch마다 한 줄: `ctrl`(net, root, inverted), `data`, `storage`, `out`, `class`, `transparent_when`, `review` |
| `--all` | `--latches`에 clock 없는 bistable(SR latch)도 포함 |
| `--report` | loop / clock 리포트 출력 (`--latches`가 없으면 기본). `(mode: ...)` 표시는 정적 입력(POL/mode pin)에 따라 one-shot과 latch가 바뀌는 loop |
| `--clock-ends N` | root마다 clock이 latch에 닿지 못하고 멈춘 net을 stderr에 `[clock-end]`로 출력 (root에서 가까운 것부터 N개, 기본 5, 0 = 끔). 이유: 정의 안 된 / 연결이 맞지 않는 cell로 들어감(`unresolved`), black box로 들어감, 읽는 소자가 없음, 읽는 gate의 출력이 clock-like가 아님(analog buffer, data와 섞이는 logic 등). root를 잘못 골랐는지, 어느 cell이 clock tree를 끊는지 볼 때 사용. `--hier`에서는 (master, 문맥)마다 처음 찾은 instance 경로로 한 번 출력 |
| `--hier` | subckt마다 자기 층만 만들어 clock 문맥별로 한 번 분석하고 instance마다 재사용 (펼치지 않음, port를 통해 clock / latch graph는 이어짐). **full chip은 이 모드를 권장**. `--clock`은 top cell의 net. 시험 netlist와 red-team 사례 전부에서 full flatten과 같은 결과 |
| `--cone` | clock이 닿는 instance만 펼침. 반복 블록 안까지 clock이 들어가면 거의 전부 펼쳐 메모리가 큼 (MOS 수억 개 규모에서 수십~100 GB 이상); `--hier` 사용 |
| `--cache FILE` | CCC 진리표 cache. 다음 실행에 같은 FILE을 주면 바뀐 cell만 다시 계산 (증분 갱신). `--hier` / `--cone`과 함께면 `FILE.cone`에 cell 요약도 저장 |
| (경고) | `[warn] N oscillating loop(s) not reached from --clock`: 주어진 clock에서 닿지 않는 발진 loop(링 발진기, 다른 핀 기준의 PLL VCO 등) 목록. clock root로 쓰지 않으므로, clock 원천이면 그 net 하나를 `--clock`에 추가. `--hier`에서는 clock이 닿지 않는 cell 안은 분석하지 않아 그 안의 발진기는 목록에 없음 |
| `--timing` | 단계별 시간, RSS(현재/peak, MB), `[summary]` / `[hier]` 진행 줄(10초마다 현재 cell, 2초 넘는 cell 요약과 5초 넘는 cell 분석은 따로 한 줄, 소자 20만 개 이상이거나 닫힌 child가 2만 개 이상인 계층은 패스마다 분석 시작 전에 이름·크기 한 줄) 또는 `[cone]` 라운드별 진행(메모리 부족으로 죽어도 직전 라운드까지 남음), `[cache]` 줄을 stderr에 출력. `--hier`는 끝에 `[hier] steps:`(flatten / build / analyze / opens / children / finish 단계별 합계 시간)와 자기 시간이 가장 긴 계층 12개(`[hier] own time`: 소자, net, 닫힌 child, flatten 횟수, 라운드)를 출력 (이슈에 첨부) |

netlist는 여러 파일로 줄 수 있고 `.INCLUDE` / `.INC`는 읽는 파일 기준 상대 경로로 한 번씩 읽습니다. UTF-8이 아닌 바이트,
`PARAM:` 뒤 parameter, MOS `M=`(W에 곱함)을 처리합니다. 다음은 멈추지 않고 `[netlist] warning:` 한 줄(개수와 예 하나)을 남깁니다:
port 수가 다른 instance(black box로 읽음, pin은 위치 순서), 같은 이름의 subckt 중복(뒤의 정의 사용), 대소문자만 다른
subckt 이름(이름이 하나뿐이면 그것으로 연결), 자기 자신을 포함하는 재귀 instance(제거), `.ENDS` 누락. 정의되지 않은 subckt는
경고가 아니라 위의 "정의 없는 cell" 목록으로 멈춥니다.
`XM1 d g s b pmos_model l=..`처럼 `X`로 시작하는 MOS 줄(nettran 형식)은 노드가 4개이고 master가 정의된 subckt가 아니며
`nmos` / `pmos` 규칙 중 하나에만 맞으면 MOS로 읽고, 몇 개를 그렇게 읽었는지 경고 한 줄로 알립니다. 같은 방식으로 `res` / `cap`
규칙에 맞는 `X` 줄(노드 2개, 또는 3번째가 substrate인 3개)은 앞의 두 노드 사이 저항 / 커패시터로 읽습니다. 규칙이 없으면 이런
`X` 줄의 master도 정의 없는 cell 목록에 올라 실행이 멈춥니다. `--hier`가 라운드 한도(64)에 닿은 계층이 있으면 이름과 함께
항상 경고합니다.

출력 예 (`--latches`, 한 줄):

```
{"class":"TransparentLatch","root":"CK","transparent_when":1,"ctrl":[{"net":"ckb","root":"CK","inverted":1},{"net":"ckbuf","root":"CK","inverted":0}],"data":["DIN0"],"storage":["XL0/n1","XL0/n2"],"out":["q0"],"samples_clock":false,"divider":false,"review":[]}
```

`review`가 비어 있지 않으면 사람이 확인할 latch입니다 (사유 코드는 [latchfind/README.md](latchfind/README.md)).

### 4. pulsefind: pulse로 제어되는 latch까지

```
pulsefind $N --clock CK --clock WCK                  # 텍스트
pulsefind $N --clock CK --clock WCK --jsonl > pulses.jsonl
pulsefind $N --clock CK --all-findings               # latch를 제어하지 않는 pulse, 기타 검출 결과도 (탐색 범위도 넓힘)
pulsefind $N --clock CK --data-depth 0               # clock net에서 만든 pulse만 (data net 출발 pulse 제외)
pulsefind $N --clock CK --clock WCK --hier --timing > pulses.jsonl   # full chip (JSONL)
```

| 옵션 | 뜻 |
| --- | --- |
| `--hier` | latchfind `--hier` 위에서 계층마다 pulse를 찾음 (full chip용, flatten 하지 않음). `--clock`은 top cell의 net |
| (기본) latch 제어 pulse만 | latch 제어 입력(loop CCC 소자의 gate, loop 위 자식 cell의 입력)으로 이어지는 net에서만 pulse를 찾음. 계층을 넘어 위/아래로 이어 봄. latch D 입력에만 닿는 pulse(glitch)는 찾지 않음. `--all-findings`면 전부 찾음 |
| `--hier-open-all` | clock이 닿지 않는 작은 cell도 펼침 (data에서 만든 pulse, 예: ATD) |
| `--data-depth N` | data net 출발 pulse를 찾는 깊이 (기본 16, 0 = clock net 출발만) |
| `--data-budget N` | 계층(또는 flat 전체)마다 data net 출발 재수렴 검사 횟수 상한 (기본 20000, 0 = 무제한). 다 쓰면 남은 data stem은 건너뛰고 `[pulsefind] warning:`에 계층 이름과 건너뛴 수를 출력 (그 계층의 data pulse가 빠질 수 있음). clock net 출발 탐색은 제한하지 않음. 합성 full chip에서는 latch 제어 pulse만 찾을 때 이 상한에 닿지 않음 |
| `--timing` | 끝에 latchfind `--hier`와 같은 `[hier] steps:` 줄(+ `level hook` = 계층별 pulse 탐색 시간)과 계층별 자기 시간 |

latch마다 `ctrl`(net, root, phase), `input`, `storage`, `out`, `review` 태그를 줍니다. `--hier` 없이 실행하면 전체를
flatten합니다 (작은 블록용). clock이 닿지 않는 free oscillator(`FREEOSCk`)는 latchfind로는 root가 되지 않으니 pulsefind 결과에서
확인합니다 (`--hier`에서는 `--hier-open-all`이 필요하고, clock이 전혀 닿지 않는 cell 안의 것은 찾지 않음). 자세히: [pulsefind/README.md](pulsefind/README.md).

### 5. skillview + SKILL: Virtuoso에서 하이라이트

```
skillview $N --latches latches.jsonl --pulses pulses.jsonl --clock CK -o review.tsv
```

```
;; Virtuoso CIW, top 회로도를 열어 둔 상태에서
csaSkillDir = "/path/to/skillview/skill"
load(strcat(csaSkillDir "/csaInit.il"))
csaLoad("review.tsv")
csaList("latch")    csaFind("CK")    csaNext()    csaNextCell()    csaClear()
csaForm()           ; 목록 + 버튼 form
```

storage / ctrl / data / out net과 clock tree가 역할별 색으로 표시됩니다. lib/view 이름, CDL과 회로도의
이름 차이(`XI0` ↔ `I0`, `A<3>` ↔ `A[3]`), 하이라이트 layer는 `skillview/skill/csaConfig.il`에서만 바꿉니다.
SKILL 쪽은 Virtuoso 없이 작성되어 실제 Virtuoso에서의 확인이 필요합니다 ([skillview/README.md](skillview/README.md)).

Virtuoso 안에서 한 번에 돌리려면 `csaFlowForm()`: A) 회로도에서 CDL export 또는 CDL 파일 지정, B) pulsefind
`--hier` + `skillview --margins`를 백그라운드로 실행, C) latch의 data 입력 × clock/pulse ctrl net 목록(margin point
파일)을 읽어 회로도에서 확인, D) 사용자 probe 생성 procedure(`csaProbeFn`)에 넘김. 자세히:
[skillview/README.md](skillview/README.md#virtuoso-흐름-a-netlist--b-분석--c-margin-point--d-probe).

### 6. amsplan: target cell → analog 영역 → AMS setup

```
A="--netlist cells.cdl --netlist pipeline.cdl --top TOP --clock CK --rules rules.cfg"
amsplan analyze   $A                                         # instance, latch(L0, L1 ...), clock root
amsplan suggest   $A --target XT                             # 앞/뒤의 가장 가까운 latch
amsplan partition $A --target XT --before auto --after auto  # analog instance, 경계 net(d2a/a2d), supply
amsplan generate  $A --target XT --before auto --after auto --env site_env --out run_xt
```

- `--before` / `--after`: latch id(`analyze`의 `L*`) 또는 `auto`(가장 가까운 것). 반복 가능. 더 먼 latch를
  고르면 그 사이 단이 analog로 들어옵니다. `--latch-side analog`면 고른 latch도 SPICE로.
- `generate` 출력: `plan.json`, `partition.json`, `setup.json`, `analog.cdl`과 환경 디렉터리의 템플릿
  (예제: `partition.txt`, `analog_top.sp`, `vcsAD.init`, `run_ams.sh`).
- 환경 디렉터리: `amsplan/env/example/`을 복사해 PrimeSim / VCS / FAS 설정을 채웁니다 (`VERIFY` 표시).
  체크리스트: [amsplan/env/README.md](amsplan/env/README.md).

### 7. GUI (mlsgui)

```
mlsgui --env /path/to/site_env      # 또는 MLSGUI_ENV=..., 또는 바이너리 옆 env/
```

1) CDL, TOP clock, rules 파일을 넣고 Analyze → 2) target instance를 고르면 앞/뒤 latch가 추천되어 체크됨
→ 3) analog 영역과 경계 net이 바로 갱신 → 4) 출력 디렉터리를 넣고 Generate. remote X / VNC에서 창이
비면 `WEBKIT_DISABLE_COMPOSITING_MODE=1 mlsgui`. 자세히: [gui/README.md](gui/README.md).

RHEL 7 (Tauri 창 불가) 또는 WebKitGTK가 없는 머신에서는 같은 화면을 브라우저로 씁니다:

```
mlsweb --env /path/to/site_env      # 출력된 http://127.0.0.1:PORT/#t=... 를 같은 머신의 Firefox에서 엶
```

`mlsweb`은 127.0.0.1에서만 받고, 터미널에만 출력되는 token(`#t=...`)이 없으면 명령을 거부합니다
(공유 서버의 다른 사용자가 대신 파일을 쓰지 못하게). 자세히: [amsplan/README.md](amsplan/README.md#mlsweb-브라우저-모드).

### 8. 문제 보고 (이슈)

GitHub에 접근할 수 없는 환경에서도 손으로 옮겨 적을 수 있게, 이슈는 **20줄 이하**의 한 글자 키 형식
(`T` 도구와 증상, `C` 명령, `G` 실제 결과, `W` 기대 결과, `N` 합성 netlist ...)으로 씁니다.
형식과 예: [docs/issue-guide.md](docs/issue-guide.md). 밖에서 GitHub "New issue" → "문제 보고"에 옮겨 적습니다.
로컬 LLM도 같은 형식으로 만듭니다 ([docs/llm-guide.md](docs/llm-guide.md)).

## 탐지 범위와 한계

모든 판정은 CDL 토폴로지만으로 합니다 (시뮬레이션 없음). 아래 항목은 2026-12-03 main에서
확인했습니다. **실제 칩 netlist로 확인한 항목은 하나도 없습니다.** 근거 표시:

- `테스트`: 저장소의 자동 테스트(이름 표시)가 이 동작을 검사함
- `합성`: 작은 합성 netlist를 직접 돌려 확인함 (재현 netlist는 해당 테스트나 이슈에 있음)
- `코드`: 코드만 읽고 판단함, 돌려 보지 않음

결과 구분:

| 구분 | 뜻 |
| --- | --- |
| **찾지 않음** | 목표 범위 밖이라 일부러 latch / clock tree / pulse로 보고하지 않음 (설계상) |
| **찾을 수 없음** | 토폴로지만으로는 판단할 수 없거나 지금 방법으로는 원리상 안 됨 |
| **놓침 (버그)** | 찾아야 하는데 지금은 놓침. 고칠 대상 |
| **찾지만 불확실** | latch로 보고하지만 일부 필드(root, phase, class, input)를 그대로 믿으면 안 됨 |
| **저신뢰 후보** | 확실히 판정할 수는 없지만 빠뜨리지 않으려고 latch 레코드로 내보내고 `review`에 이유 코드를 붙임 |

**latch로 보고하는 기준**: 저장 loop(window 검사 결과 Memory)이고, loop를 이루는 CCC의 gate 입력 중
loop 밖의 net에 clock 성격 신호가 있는 것입니다. clock 성격 신호는 `--clock`의 TOP clock에서 전파된 것과,
pulsefind가 만든 파생 root(`PULSEk`, `ONESHOTk`, `FREEOSCk`), loop 안에서 만든 OSC / DIV root입니다.
clock 성격은 어떤 logic이든 통과하지만 **storage(latch)에서 멈춥니다** (분주기 / 카운터만 DIV root로 이어짐).
그래서 data용 latch라도 gated clock(ICG, `NAND(CK, EN)` 뒤 inverter, enable 있는 tri-state clock driver)이나
pulse로 열리고 닫히면 그 root의 latch로 찾습니다 (테스트 `gated_and_muxed_clocks`, 합성). gate 조건(EN 값)은 보지 않습니다.

**알려진 누락은 후보로 남김**: 원리상 확정할 수 없는 구조라도 clock이 닿는 것은 버리지 않고 저신뢰 후보로 내보냅니다.
후보에서 빠지면 그런 latch가 있다는 것 자체를 알아차리기 어렵기 때문입니다. 후보는 `review`의 코드로 구분합니다.

| review 코드 | 대상 | 근거 |
| --- | --- | --- |
| `opaque_ccc` | 입력이 많아 표로 계산하지 못하는(opaque) CCC 안의 cross-coupled 쌍. 쌍을 이루는 두 net이 서로의 gate를 구동하고, 쌍에 clock이 gate에 걸린 소자가 연결되면 `TransparentLatch` 또는 `ClockedRegenerative`로 냄. data는 쌍에 channel로 닿는 clock 아닌 net(최대 64개) | redteam `mux16_into_latch`, `blsa_8cells`, `lio_shared_4sa` |
| `keeper_half_latch` | clock으로 precharge / evaluate되고 keeper가 잡는 dynamic 노드(domino keeper). latch는 아니지만 evaluate 동안 입력이 유지돼야 하므로 class `KeeperHalfLatch`로 냄 | redteam `domino_keeper_then_latch` |
| `unclassified_odd_loop` | clock이 닿는 홀수 loop인데 너무 커서 pulse인지 발진인지 확인하지 못함. pulsefind가 `ODDLOOPk` root를 만들고 그것이 제어하는 latch에 붙임 | 코드 |
| `blackbox_clock` | `blackbox =` cell에 clock이 들어가고, 그 cell의 다른 pin에 연결된 net이 cell 말고는 구동원이 없으면 그 net을 `BBOX_<net>` root로 봄 (PLL / DLL 출력). 진짜 clock이면 그 net을 `--clock`에 주는 것이 정확함 | redteam `blackboxed_pll` |
| `ac_coupled_clock` | clock net(또는 clock이 걸린 CCC의 net)에서 capacitor로 결합된 노드가 MOS나 black box로 구동되지 않으면 `ACPULSE_<net>` root로 봄 (RC 미분기 edge detector) | redteam `rc_differentiator` |

`--hier`에서도 같은 코드가 붙습니다. R / C만 있는 작은 cell은 signal port가 있으면 펼칩니다 (cap이 따로 cell이어도 결합을 봄).

### 찾지 않음 (설계상)

| 회로 | 결과 | 근거 |
| --- | --- | --- |
| clock이 없는 bistable: NAND / NOR SR latch, cross-coupled inverter, clock이 안 걸린 level shifter | latch로 찾지 않음. latchfind `--all`일 때만 `UnclockedBistable`로 나옴. `--hier --all`은 flat `--all`보다 적게 나옴 (clock이 닿지 않는 cell은 분석하지 않고, clock이 닿지 않는 loop가 지나는 자식 cell은 펼치지 않음) | 테스트 `sr_latch_unclocked`, 합성 |
| clock이 저장 loop의 **읽는 쪽에만** 있는 keeper / bistable (예: loop 출력 Q가 `NAND(Q, CK)`로 들어가고, 쓰기는 clock 없이 data로) | latch로 찾지 않음 (`--all`이면 `UnclockedBistable`). 분할 기준이 "analog 입력을 구동하는 latch"이므로 쓰기가 clock / pulse로 제어되지 않는 loop는 경계가 아님 | 합성 |
| clock / pulse가 걸리지 않은 약한 keeper loop | `Keeper`로 분류하고 `--all`이어도 출력하지 않음. clock이 걸린 keeper는 저신뢰 후보(`keeper_half_latch`) | 테스트 `domino_keeper_is_not_a_latch` |
| level shifter와 latch의 구별 | 구조로는 구별할 수 없음. clock / pulse가 안 걸린 LS는 위의 clock 없는 bistable로 빠짐. clock이 걸린 LS는 IN / INB가 같은 root의 clock이고(게이트 없이 seed에서 입력 1개짜리 단만 거침) 전파된 위상대로 묶었을 때 상태를 갖는 입력 조합이 없으면 Comb로 보고 clock이 통과함 (차동 TOP clock 쌍, 따로 버퍼링한 IN / INB, LS가 별도 cell, clock gate 뒤 LS; flat / `--hier` 같음). gated clock 입력은 상수로 머물 수 있어 묶지 않으므로, 두 입력이 각각 따로 gate되면 LS가 storage로 남아 clock이 멈출 수 있음 | 테스트 `level_shifter_is_transparent_for_clock`, `level_shifter_passes_clock`, 합성 |
| clock / pulse가 아닌 신호(정적 enable, mode pin, 레지스터 출력)로만 열리고 닫히는 latch | latch로 찾지 않음 (clock tree에 연결되지 않음) | 코드 |
| 다른 storage를 지난 신호로 제어되는 latch (latch 출력으로 만든 enable) | clock 성격이 storage에서 멈추므로 clock 없는 latch가 되어 찾지 않음. pulsefind가 그 data net에서 pulse generator를 찾으면 그 root(`from_data_net`)로 찾음. 예외: clock이 닿지 않는 저장 단이 같은 clock 값에서 함께 precharge되는 출력을 내면(StrongARM 출력 뒤의 SR latch) 그 출력을 dynamic clock으로 보고 SR latch를 찾음 | redteam `saff_strongarm_sr`, 테스트 `pulse_from_data_net_clocks_a_latch` |
| latch의 D 입력에만 닿는 pulse (glitch, ATD가 data로만 쓰이는 경우) | pulsefind 기본 출력에 없음 (latch 제어 입력으로 이어지는 pulse만). `--all-findings`로 전부 봄 | 코드 (`summary::ctrl_reach`) |
| `blackbox =` 규칙에 맞는 cell 안 | 분석하지 않고 clock도 통과하지 않음. black box가 만드는 clock(PLL 출력 등)은 그 net을 `--clock`에 주는 것이 정확함. 주지 않으면 clock 입력이 있는 black box의 구동원 없는 출력 net을 `BBOX_<net>` root로 보고 저신뢰 후보(`blackbox_clock`)로 냄 | redteam `blackboxed_pll` / `blackboxed_pll_declared` |
| TOP clock에서 닿지 않는 발진기(enable이 pin에서 오는 timer ring)가 clock하는 latch | latchfind: 경고(`[warn] N oscillating loop(s) not reached`)만 하고 root로 쓰지 않음 (그 net을 `--clock`에 추가). pulsefind flat: `FREEOSCk` root로 찾음. pulsefind `--hier`: 작은 cell로 된 ring은 `--hier-open-all`일 때만 찾고, clock이 전혀 닿지 않는 cell 안의 ring은 찾지 않음 | 합성 (redteam `C_RING11`), 테스트 `free_oscillator_is_listed` |
| `--hier`에서 clock이 닿지 않는 cell | 분석하지 않음 (그 안의 latch, data pulse, 발진기 모두 없음). data pulse는 flat 실행으로만 | 코드 |

### 찾을 수 없음 (구조적 한계)

| 회로 | 결과 | 근거 |
| --- | --- | --- |
| 입력이 14개를 넘는 CCC (넓은 pass mux 뒤 latch, bit line에 cell이 여러 개 붙은 sense amp, column select로 LIO를 공유하는 SA) | CCC가 opaque가 되어 loop를 계산할 수 없음. 안의 cross-coupled 쌍을 구조로만 찾아 저신뢰 후보(`opaque_ccc`)로 냄. 쌍이 아닌 저장 구조(단일 keeper 등)는 놓침. `--hier`에서 cell array를 별도 cell(상자)로 두면 bit line CCC가 작아져 SA를 일반 latch로 찾음 | redteam `mux16_into_latch`, `blsa_8cells`, `lio_shared_4sa`, pulsefind README `gen_dram.py` |
| window 입력 13~24개인 loop | 전수 대신 512개 vector로 샘플링. 짝수 loop는 기억 증거를 찾으면 일반 latch로 보고하고(review 코드 없음), 못 찾으면 storage가 아닌 것으로 보아 **latch로 보고하지 않음** (`--report`에 `(sampled: no memory found)`). 홀수 loop는 샘플링 결과를 믿지 않고 판정 불가(Undetermined)로 둠 (아래 행). TOP clock이 닿는 홀수 loop는 카운터(clock되는 storage)로 볼 수 있고 그때 `sampled_loop`가 붙음 | 테스트 `wide_window_latch_found_by_sampling`, 코드 |
| window 입력 24개 초과, loop net 10개 초과, 또는 loop에 opaque CCC | 판정 불가(Undetermined). 짝수 / 혼합 parity면 storage로 보고 `undetermined_loop`. 홀수면 발진기 후보이고, TOP clock이 닿으면 카운터로 볼 수 있음. pulsefind에서는 clock이 닿는 이런 홀수 loop가 `ODDLOOPk` root가 되어 뒤 latch에 `unclassified_odd_loop`가 붙음 | 코드 |
| capacitor 결합 (AC coupling, RC 미분기 pulse) | logic edge가 없으므로 결합 노드를 `ACPULSE_<net>` root로 보고 저신뢰 후보(`ac_coupled_clock`)로 냄. pulse 폭과 극성은 알 수 없음 | redteam `rc_differentiator` |
| R + C 노드(RC 지연)가 들어간 ring oscillator | analog 노드에서 loop를 끊으므로 발진기로 보지 않음. clock이 ring을 따라 그냥 전파되어 뒤 latch는 찾지만 root가 OSC가 아니라 TOP clock(`CK`) | 합성 |
| `supply =` 규칙(기본 `V*`)에 맞는 이름의 신호 (VCO 제어 전압 `VCTRL`, 이름이 `V`로 시작하는 port / 내부 net) | 예외 없이 supply로 읽음(구조로 신호로 바꾸지 않음). 그 net을 지나는 clock / data는 끊기고, 그 net이 storage나 입력인 latch는 놓침. supply의 high/low는 P/N의 source·bulk로 쓰인 쪽으로 정하고, 그런 쓰임이 없는 supply(gate에만 쓰인 VBIAS, VREF, VCTRL)에 gate가 묶인 MOS는 on/off를 가정하지 않음(값 모름): 합성 예제에서는 그 소자를 지나는 clock / pulse가 멈춤. 그런 net은 경고 한 줄(`supply net(s) drive MOS gates, but no source / bulk use decides ...`)에 나열 | redteam `diff_ring_vco`, `diff_receiver`, `cml_divider`, `dcc_integrator`, `port_named_vout`, `lowercase_v_internal`, pulsefind CSCHOP |
| pulse 폭 | ps가 아니라 단(stage) 수. 짧은 pulse가 살아남는지는 알 수 없음 | pulsefind README |
| domino / precharge 노드로 만든 pulse, 지연 경로 안의 loop(Schmitt), RC 같은 analog 지연으로 만든 pulse | pulse로 판정하지 않음 | pulsefind README |
| side 입력이 6개를 넘거나 side logic CCC 입력이 4개를 넘는 pulse 경로 | 열거하지 못하고 `size_limited` | pulsefind README |

### 놓침 (확인된 버그, 수정 예정)

현재 열린 항목 없음 (`--hier` jam latch 누락, clock 경로 level shifter에서 clock이 멈추는 문제는 수정됨).

### 찾지만 불확실

| 회로 | 결과 | 근거 |
| --- | --- | --- |
| clock 경로에 극성이 다른 입력에 따라 바뀌는 logic (XOR polarity select, XOR 주파수 체배기, CK를 select로 쓰는 mux) | latch는 찾지만 ctrl의 `inverted: null`, class `ClockedOther`(TG latch라도), `root: null`, `transparent_when: null` | 합성 (redteam `xor_polarity_select`, `frequency_doubler`) |
| ctrl net에 root가 여러 개 (CK / WCK mux) | `ClockedOther`, `root: null`, `inverted: null` | 테스트 `latch_on_multi_root_ctrl` (latchfind, pulsefind) |
| 위 두 경우(root가 여럿이거나 phase를 모름)의 precharge / tri-state 노드 | dynamic 노드 판정을 하지 않아 ctrl에 `dynamic_ctrl`이 붙지 않고, 동적 latch(`DynamicLatch`)도 찾지 않음. dynamic 판정은 root 하나, phase를 아는 clock에서만 함 | 코드 (`analysis.rs`) |
| set / reset이 clock이나 pulse로 gate된 NAND / NOR SR latch | `ClockedRegenerative`로 찾음. ctrl은 gate된 `SN` / `RN` net(그 root), input은 gate NAND의 data 입력. latchfind와 pulsefind `--hier`의 record `root`는 null, pulsefind flat은 ctrl의 root 이름 | 합성, 테스트 `pulse_gated_set_reset` |
| cross-coupled PMOS의 W/L이 입력 NMOS의 W/L보다 2배 이상 큰 level shifter (switch-level 강도 비교는 W/L만 보고 이동도는 보지 않음) | 쓰기가 keeper를 못 이기는 것으로 계산되어 입력이 clock이어도 LS를 latch(`ClockedOther`, data는 비거나 gate의 data 입력)로 **잘못 보고**하고 clock은 거기서 멈춤. NMOS가 더 강한 보통의 LS는 위 규칙으로 Comb가 되어 clock이 통과 | 합성 |
| clock gate된 write로 쓰는 jam latch (NMOS 직렬 CK + D → cross-coupled inverter; inverter가 자식 cell이어도) | flat / `--hier` 모두 `TransparentLatch`로 찾음 | 테스트 `jam_latch_on_cell_keeper` (형제 형태 5종 포함) |
| 분주기 flop (D가 자기 QB) | 찾음. `divider: true`, data / input은 자기 loop의 되먹임 net(QB 쪽) | 합성 (`t_divider`) |
| 동적 TSPC 분주기 (charge로 상태 유지, 단마다 따로 cell이어도) | 분주기로 보고 DIV root를 만들고, precharge 단을 동적 latch(`DynamicLatch`, `divider: true`)로 찾음 | redteam `tspc_divider`, 테스트 `hier_split_matches_full` (`tspc_ff`) |
| clock 경로에서 pulse 아닌 발진(TOP clock이 닿는 ring)이 clock하는 latch | `OSCk` root로 찾음. ring에 XOR가 있어도 flat / `--hier` 모두 찾음 (`--cone`은 XOR나 opaque CCC로만 닫히는 ring을 못 봄) | 합성 |
| `--hier`: clock이 닿는 loop가 소자 65,536개를 넘는 cell을 지남 | 그 cell을 펼치지 않고 stderr에 `boundary_loop` 메모. 발진기면 뒤 latch의 root가 OSC 대신 TOP clock, 저장 loop면 그 latch를 놓칠 수 있음 | 코드 (`LOOP_OPEN_LIMIT`) |
| `--hier`: 소자 256개를 넘는 cell과 경계에서 clock이 걸린 CCC가 갈림 | 펼치지 않고 stderr에 `boundary_ccc` 메모. 그 경계에 걸친 latch를 놓칠 수 있음 | 코드 |
| 자식 cell 안에서 만든 root 이름 | `--hier`는 `XA/XB/OSC3`처럼 instance 경로가 붙고 번호도 층마다 매김. flat과 이름이 다름 | latchfind README |
| pulse gate된 SR latch가 큰 cell(소자 256개 초과) 안 / 밖에 있는 경우 | pulse 생성기와 SR이 같은 층, 생성기만 큰 cell 안, SR만 큰 cell 안, 둘 다 따로 큰 cell 안의 4가지 모양에서 `--hier`도 flat과 같은 latch를 찾음. 다른 모양은 확인하지 않음 | 합성 |

review 코드 `phase_unknown`, `mode_dependent`, `narrow_pulse`는 PR #53에서 없앴습니다. phase를 모르는 것은
ctrl의 `inverted: null`로만, pulse 조건과 폭은 pulsefind의 `root` record로만 나옵니다.

### `--hier` 경계 검사 (분할 변형)

같은 트랜지스터를 다른 cell 경계로 다시 묶은 변형에서 `--hier`가 원래 netlist의 flat 결과와 같은지
검사합니다 (`redteam/src/split.rs`, `cargo run --release --bin split`). 경계는 8가지입니다. gate(CCC)마다 cell,
트랜지스터마다 cell, 저장 loop마다 cell, 저장 loop 안의 gate까지 2단 cell, CCC를 반으로 나눔, 무작위 2단 묶음 3종입니다.
대상은 redteam case, latchfind / pulsefind 테스트 netlist, clock 경로 계열(`clockpath.cdl`)입니다. 차동 / 단일 clock,
LS cell, 분주, LS inline, phase mux, ICG, 지연 pulse, gate 뒤 LS를 포함합니다.

2026-12-03 결과는 123개 원본 × 8 = 984회입니다. black box를 쓰는 case 2개(`blackboxed_pll`, `blackboxed_pll_declared`)는
black box cell을 다시 묶을 수 없어 뺐습니다. 나머지에서 latch / data / ctrl / pulsefind latch가 flat과 다른 것은 10회(원본 7개)입니다.
테스트 `hier_split_matches_full`은 3가지 경계(gate별, loop 2단, 무작위 1)를 매번 돌립니다. 남은 차이는 아래와 같습니다.

| 경우 | 결과 | 근거 |
| --- | --- | --- |
| 트랜지스터 하나씩 cell | jam latch의 data가 D 대신 stack 중간 node로 나옴 | 분할 `dev` (테스트 밖) |
| 비동기 reset 있는 분주기가 혼자 cell | latch는 같고 review에 `undetermined_loop`가 붙음 | 테스트 (`div2_async_reset`, `glitch_free_clock_switch`) |
| Johnson 분주기 출력 둘로 만든 pulse(`J0 & !J1`) | flat 결과부터 net 순서에 따라 바뀜 (DIV root의 위상 기준 net) | 테스트 (`quadrature_pulse`) |
| clock이 없는 ring을 트랜지스터 하나씩 cell로 나눔 (pulsefind) | `--hier --hier-open-all`이 그 ring(`FREEOSCk`)과 그것이 clock하는 latch를 못 찾음. gate 단위 이상으로 묶으면 찾음 | 분할 `dev` (`ring11_free`, `ring_big_delay_cell`, `t_cone_loops`) |
| latch의 `out` | 출력을 읽는 gate가 형제 cell 안이면 `out`이 그 cell의 출력 port net이 됨 (flat은 cell 안의 net). 약 80회 | 분할 (테스트는 `out`을 비교하지 않음) |

이 검사로 고친 것:

- latch의 ctrl net을 부모 층의 gate가 만들 때(pulse gate된 SR latch가 따로 cell) `--hier`가 data를 비우던 문제.
  이제 부모 gate의 clock 아닌 입력을 data로 넣습니다 (flat과 같은 규칙).
- CML 분주기가 cell 안에 있고 그 clock의 보수(CKB)를 cell 밖에서 만들 때 분주 clock(OSC / DIV root)과 뒤 latch를 놓치던 문제.
  clock이 걸린 홀수 ring은 root별로 따로 고정했을 때도 상태를 유지하는지 보고 분주기로 판정합니다.
- TSPC flop의 각 단이 따로 cell일 때 동적 latch(`DynamicLatch`)를 놓치던 문제 (precharge 값을 port로 넘김).

### CDL 읽기 (netlist 문법)

latchfind / pulsefind / amsplan이 같은 reader(`latchfind/src/cdl.rs`)를 씁니다. 2026-12-04에 실제 CDL에 나올 만한
문법을 합성 netlist로 점검했습니다. 같은 회로를 다른 문법으로 쓴 파일들이 기준 파일과 같은 latch 목록을 내는지
flat과 `--hier` 모두 검사합니다 (테스트 `same_circuit_in_other_syntax`, `tests/netlists/dialect/`). 자세한 문법은
[latchfind/README.md](latchfind/README.md).

| 문법 | 결과 | 근거 |
| --- | --- | --- |
| `+` 이어지는 줄(사이에 주석 / 빈 줄), `*` 주석, `$` 주석(`$[pch]`, `$X=`), 탭, 대소문자 섞인 지시어, `.ENDS 이름`, `.END`, CRLF, UTF-8 BOM | 정상 | 테스트 `same_circuit_in_other_syntax` |
| 이름 안의 `$` (`net$1`) | 정상. **이전에는** `$`부터 주석으로 잘라 net이 잘못 합쳐지거나 master를 못 찾음 | 같은 테스트 (`names.cdl`) |
| `/INV` (`/`와 master를 붙여 씀) | 정상. **이전에는** master `/INV`를 못 찾아 그 instance를 비워 둠 (경고는 있었음) | 같은 테스트 |
| `W='2*wp'`, `W=wp`, `W={k*wn}`, `W = 1u`, `.PARAM`, subckt parameter 기본값 | 계산함. **이전에는** 식을 숫자로 못 읽어 W=1(1 m)로 두거나 `2*wp`를 2로 읽음 (경고 없음). jam latch처럼 강도 비교로 정하는 회로 판정이 바뀔 수 있었음 | 같은 테스트 (`params.cdl`), 단위 테스트 `numbers_and_expressions` |
| `$PINS` (pin 이름으로 연결) | 정상. **이전에는** 주석으로 버려 pin 수 불일치로 instance를 비워 둠 | 같은 테스트 (`pins.cdl`) |
| 노드 `0` | ground(global, supply). **이전에는** cell마다 따로인 이름 없는 신호 net | 같은 테스트 (`ground.cdl`) |
| supply가 아닌 `.GLOBAL` net을 cell 안에서 port 없이 씀 (global clock) | 계층을 따라 port로 넘김. **이전에는** `--hier`에서 연결이 끊겨 그 clock의 latch를 **전부 놓침** (flat은 정상) | 테스트 `global_clock_inside_cells` |
| 저항값이 10T 이상인 저항, 저항 같은 parameter(`R`, `Rt`, `res`, `resistance`)가 10T 이상인 `X` instance (`R1 a b 10T`, `R=1e13`, `'2*rbig'`, `XEM a b EMSW R=10T`, pin 3개인 `XEM a b c EMSEL Rt=20T`) | open(연결 없음)으로 버리고 개수를 경고. cell 이름은 보지 않고 pin 수와 상관없음. `X` 줄의 `Rt=` strap과 같은 기준. 10T 미만이면 이전처럼 (`R`은 저항, pin 2~3개 `Rt`는 short, 그 밖의 `X`는 보통 instance). **이전에는** `R` 줄은 값과 상관없이 연결, pin 3개 이상 instance의 `R=`는 무시, pin 4개 이상의 `Rt=` 줄은 형식 오류 | 테스트 `same_circuit_in_other_syntax` (`open_res.cdl`), 단위 테스트 `resistor_of_10t_is_open` |
| `Rt` strap만으로 된 cell(EM / metal option)에 닫힌 strap이 여러 개 (내부 node를 지나는 사슬, 독립 strap 두 개) | 모두 short. port 3개 이상을 한 net으로 묶는 strap만 selector의 선택 안 된 입력으로 보고 open (`Rt`가 같아 정할 수 없으면 닫고 경고). **이전에는** 가장 작은 strap 하나만 남겨 사슬 / 두 번째 strap이 끊기고, 그 길의 clock과 latch를 **놓침** | 테스트 `straps_and_clamps_on_clock_path` |
| MOS bulk인데 `supply =` 규칙에 맞지 않는 net (`GND`, shield / dummy supply) | 경고 한 줄 (bulk 개수 순 5개). 신호로 읽히므로 실제 supply이면 그 위 gate가 rail을 잃고 clock이 조용히 멈춤. **이전에는** 경고 없음 | 테스트 `bulk_net_outside_supply_rule_is_warned` |
| 한 cell에 clock buffer와 VDD-VSS 사이 큰 clamp NMOS(power clamp, dummy)가 같이 있음 | 두 supply 사이 소자는 rail 값(어느 쪽이 high) 추정에 쓰지 않음 (bulk만 셈). **이전에는** `--hier`가 그 cell에서 VDD를 low로 읽어 clock이 멈추고 뒤 latch를 **놓침** (flat은 정상) | 테스트 `straps_and_clamps_on_clock_path` |
| `X` 줄의 `M=` (병렬 instance) | 그 아래 MOS의 W에 곱함. **이전에는** 무시 | 단위 테스트 `instance_multiplier_scales_devices` |
| instance 줄의 parameter 값 (`XI1 a y INV WN=0.2u WP=0.35u`, 부모 parameter로 준 식 `WN=kw` 포함) | 적용함. 그 값으로 크기가 바뀌는 master는 값마다 변형(`INV wn=2e-7 wp=3.5e-7`)을 만들어 flat은 그 크기로 펼치고 `--hier`는 변형마다 한 번 분석. 크기를 바꾸지 않는 값과 master가 선언하지 않은 key(`GEOMOD` 등)는 무시. 몇 개를 적용했는지 경고 한 줄. 이름 규칙(`std_cell`, `blackbox`, `open`)과 amsplan 출력은 원래 master 이름. **이전에는** 적용하지 않아 master 기본 크기로 분석: keeper / write 강도 비교가 틀려 jam latch가 `ClockedOther`(root / phase 없음)로 나옴 | 테스트 `instance_parameters_size_the_keeper`, 단위 테스트 `instance_parameters_size_a_variant` |
| 계산할 수 없는 크기, `W` 없는 MOS (`nfin`만 있으면 `nfin × nf`) | 1(또는 fin 수)로 읽고 경고. 그 소자가 낀 강도 비교는 믿을 수 없음 | 같은 테스트 |
| `D`, `Q`, `L`, `V`, `I`, `E`~`H` 등 다른 소자, `.LIB`, `.CONNECT` 등 지시어 | 읽지 않음. 종류별 개수와 예를 경고 (`.MODEL`, `.OPTION`, `.TEMP`, `.END`는 경고 없음) | 같은 테스트 (`ignored.cdl`) |
| 형식이 틀린 줄 (노드가 모자란 `M` / `R` / `C`, master 없는 `X`) | 건너뛰고 경고. **이전에는** 한 줄 때문에 전체 실행이 실패 | 단위 테스트 `unread_input_is_warned` |
| 정의 없는 master (`XS a b c RSW`, `.SUBCKT RSW`가 어디에도 없음) | 분석 전에 멈추고 목록 + 규칙 초안 출력. `short` / `cut` / `switch` / `blackbox` / `res` / `cap` 규칙이나 `--allow-undefined`(black box)로 진행. **이전에는** 빈 cell로 읽어(경고만) 그 cell을 지나는 clock이 끊기고 뒤의 latch를 목록에도 없이 놓침 (이슈 #61의 저항 스위치) | 테스트 `custom_cells.rs` |
| 중첩 `.SUBCKT` 정의 | 지원하지 않음. 앞 subckt를 닫고(경고), 짝 없는 `.ENDS`도 경고 | 같은 테스트 |
| `.INCLUDE` 경로의 `$VAR` / `${VAR}` / `~` | 환경 변수로 펼침. 없는 변수는 경고하고 건너뜀 | 단위 테스트 `include_with_env_var` |
| net 이름 대소문자 (`VDD`와 `vdd`) | 다른 net으로 봄 (Virtuoso 회로도처럼 구분) | 코드 |
| iterated instance (`XI0<3:0>`를 펼치지 않은 채로 씀), bus 반복(`<*2>A`), 간격 있는 bus(`A<0:6:2>`) | 펼치지 않음. pin 수가 안 맞으면 경고하고 black box로 읽음 | 코드 |
| amsplan의 analog netlist 추출 (`analog.cdl`) | 위 주석 / `/INV` / `$PINS` / 대소문자 master / `.INCLUDE` / 비 UTF-8을 같은 규칙으로 처리. **이전에는** `+` 앞의 주석 줄에서 이어지는 줄을 놓치고, master 대소문자가 다르면 하위 subckt를 빠뜨림 | 테스트 `cdlindex::dialect` |

실제 칩 CDL로는 이 점검을 하지 않았습니다. 실제 netlist에서는 실행 시작의 `[netlist] warning:` 줄을 먼저 보십시오.
읽지 못한 것은 모두 거기에 개수와 예가 나옵니다.

### 성능 관련 (결과와 별개)

- 분주 cell(`DIV2`처럼 loop가 cell 안)로 이어진 카운터는 단마다 round 한 번입니다 (12단에서 11 round). 합성 확인.
- 같은 master가 instance마다 다른 clock 문맥을 받으면 문맥 수만큼 분석합니다 (stress의 decoder master 하나가 200 instance에 432 문맥).
- 층 하나는 펼칠 자식이 생길 때마다 통째로 다시 flatten / build합니다.
- pulsefind `--data-budget`(기본 20000)에 닿은 층은 data pulse가 빠질 수 있습니다 (`[pulsefind] warning:`에 층 이름).
- 실제 full chip의 시간 / RSS는 합성 netlist 측정에서 추정한 것입니다. 자세히: [latchfind/README.md](latchfind/README.md).

## CI

`.github/workflows/ci.yml`은 `main`에 대한 모든 push와 모든 pull request에서 실행됩니다.

- **backend**: `gui/`를 제외한 모든 crate를 rustc 1.88.0으로 빌드하고 테스트합니다 (`ci/crates.sh backend`).
  debug assertion과 overflow 검사를 켠 채로 테스트하는 유일한 job이며, 테스트가 빨리 끝나도록 `opt-level=1`로 빌드합니다.
  새 crate는 `Cargo.toml`이 있으면 자동으로 포함됩니다.
- **el8**: `rockylinux:8` 컨테이너(RHEL 8과 같은 glibc 2.28)에서 모든 crate를 release로 빌드 + 테스트하고
  (`ci/crates.sh all release`, 테스트한 바이너리를 그대로 패키징), `gui/` fmt + clippy, Xvfb에서 headless GUI smoke test를 하고, 패키징한
  `mlsgui`, `latchfind`, `pulsefind`, `amsplan`, `mlsweb`, `skillview` 바이너리와 SKILL 패키지(`skill/`)를 `mls-rhel8-x86_64` artifact로 올립니다 (Actions 실행 페이지, 30일 보관).
- **el7**: CentOS 7.6.1810 컨테이너(RHEL 7.6과 같은 glibc 2.17, gcc 4.8.5; 패키지는 vault.centos.org의 7.6 저장소만)에서
  `gui/`를 뺀 모든 crate를 release로 빌드 + 테스트, release 바이너리가 `GLIBC_2.17`보다 새로운 symbol을 요구하지 않는지 검사,
  `latchfind`, `pulsefind`, `amsplan`, `mlsweb`, `skillview`와 SKILL 패키지를 `mls-rhel7-x86_64` artifact로 올립니다.
  GitHub의 JavaScript action은 CentOS 7 컨테이너 안에서 돌지 않으므로 host에서 `ci/el7.sh`가 `docker run`을 합니다.
- **release**: 위 세 job이 통과하면 두 패키지와 소스(`mls-source.tar.gz`)를 GitHub Release로 올립니다. `main` push마다 `latest` release를
  지우고 그 commit으로 다시 만들고, `v*` 태그를 push하면(`git tag v0.2.0 && git push origin v0.2.0`) 그 이름의
  고정 release를 만듭니다. pull request에서는 실행하지 않습니다.

`dnf`/`yum` 설치는 미러 오류에 대비해 3번까지 다시 시도합니다. Rocky 8 job은 mirrorlist 대신 Rocky CDN(`dl.rockylinux.org`)을 씁니다 (mirrorlist가 느린 미러를 주면 3분 넘게 걸렸음). 같은 branch에 새 commit이 올라오면 이전 실행은 취소됩니다.

같은 스크립트를 대상 머신에서 직접 실행할 수 있습니다: `ci/crates.sh all`, `ci/gui-smoke.sh gui/target/release/mlsgui`.
툴체인 버전과 패키지 이름: `ci/env.sh`.
