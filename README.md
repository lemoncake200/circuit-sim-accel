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

**무엇을 찾지 않거나 찾을 수 없는지**는 [탐지 규칙과 한계](#탐지-규칙과-한계)에 회로 종류별로 정리했습니다.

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
nmos     = nch_.*                  # MOS model 이름 -> N / P (필수: P / N은 이 규칙으로만 정함). X 줄 MOS에도 쓰임 (아래)
pmos     = pch_.*
res      = rppoly.*|rm.*            # 정의 안 된 master의 X 줄(노드 2~3개)을 저항으로
cap      = cmim.*|cfmom.*           # ... 커패시터로
std_cell.INV = SG_INV.*|C_INV.*    # 종류별 standard gate (subckt 이름)
blackbox = ARRAY_.*|ANA_.*         # flatten하지 않음: cell array, analog macro
open     = PLL_.*|DLL_.*           # --hier / --cone에서 항상 펼침 (아래 참고)
cell NAND2X = (A B Y VDD VSS) Y = !(A & B)   # 정의 없는 cell: pin을 줄 순서대로 쓰고 출력 = boolean 식
cell EFUSE  = short                # 모든 pin을 한 net으로
cell RSW    = (T1 T2 T3) short T1 T3   # 이 pin들만 한 net으로 (나머지 pin은 연결 없음)
cell DUMMY_.* = open               # 아무 데도 연결하지 않음
open_10t  = FUSEBOX/R.*            # 10T 이상 소자: open (CELL/소자 이름, CELL은 그 줄이 있는 subckt, 밖이면 (top))
short_10t = OPT/XR1                # ... short (처음 두 node를 한 net으로)
rail_high = VBN|VREF.*             # supply의 high / low를 직접 지정 (원래 이름). gate에만 쓰인 bias 등
rail_low  = VBBN                   # R2로 정하지 못하는 supply용. 둘 다 맞으면 값 모름
```

- `blackbox`: 내용을 보지 않고 port끼리 도달 관계만 남깁니다. amsplan의 영역 탐색도 여기서 멈춥니다.
- `cell 이름 = ...`: 정의가 없거나 내용을 믿을 수 없는 cell(저항 스위치, metal option, 빠진 gate 등)이 무엇인지 사용자가
  직접 씁니다. 도구가 정해 둔 모양(template)은 없고, 다음 셋 중 하나입니다 (2026-12-05 사용자 결정).
  - **boolean 식**: `(P1 P2 ..) OUT = 식; OUT2 = 식`. 괄호 안에 instance 줄의 node 순서대로 pin 이름을 모두 쓰고(개수가 줄과
    같아야 함), 출력 pin마다 식을 씁니다. 연산자는 `!` / `~` not, `&` / `*` and, `|` / `+` or, `^` xor, `0`, `1`, 괄호이고
    우선순위는 not > and > xor > or 입니다. 식에 자기 출력을 넣어도 됩니다 (예: `Q = D & E | Q & !E`, latch).
    식은 도구 안에서 같은 세기의 complementary CMOS(출력마다 gate 하나, 필요하면 입력 / 출력 inverter)로 바뀌어
    다른 cell과 똑같이 분석됩니다. 식에 쓰지 않은 pin(supply pin 포함)은 연결하지 않습니다.
  - **open**: 아무 데도 연결하지 않음.
  - **short**: pin 목록이 없으면 모든 pin, 있으면 그 pin들(이름 또는 1부터 센 위치)을 한 net으로. 나머지는 연결하지 않음.

  맞는 master의 모든 instance에 적용하고, 정의가 있어도 내용은 쓰지 않습니다. pin 수가 다른 instance는 그대로 두고
  경고합니다. 저항 parameter가 10T 이상인 instance는 cell 규칙이 아니라 `open_10t` / `short_10t`로 정합니다 (아래).
  이전의 `short:..` / `cut` / `switch` 규칙은 없어졌고, 쓰면 무엇으로 바꿀지 알려 주는 오류가 납니다.

#### 정의 없는 cell, 규칙에 맞지 않는 MOS model: 먼저 묻습니다

`.SUBCKT` 정의도 규칙도 없는 master, `nmos` / `pmos` 어느 규칙에도 맞지 않는 MOS model, 또는 규칙 없는 10T 이상 소자(아래)가 top 아래에 하나라도 있으면 latchfind / pulsefind / amsplan(GUI, mlsweb 포함)은
**분석 전에 멈추고** 목록과 규칙 파일 초안을 보여 줍니다 (종료 코드 3). 내용을 모르는 cell을 추측해서 읽으면 clock이 끊기거나
엉뚱하게 이어져 latch를 조용히 놓칠 수 있기 때문입니다 (이전에는 빈 cell로 읽어 그 cell을 지나는 연결이 끊겼습니다).

```
latchfind $N --check        # 목록과 초안만 출력 (남은 것이 없으면 종료 코드 0)
```

목록에는 master마다 instance 줄 수, pin 수, parameter 이름, 첫 instance 줄이 나오고, 이어서 cell마다
`# cell 이름 = (P1 .. Pn) OUT = ...`, `# cell 이름 = open`, `# cell 이름 = short` 주석 줄이 나옵니다.
cell마다 한 줄을 골라(식이면 pin 이름과 식을 채워) 주석을 풀고 `--config` 파일에 넣거나, 정의가 든 netlist를 추가하면 됩니다.
10T 이상 소자는 `CELL/소자`마다 `open_10t` / `short_10t` 초안이 나옵니다.
규칙에 맞지 않는 MOS model은 model마다 device 줄 수와 `# nmos = ..` / `# pmos = ..` 초안이 나옵니다. P / N은 model 규칙으로만
정하고 크기나 연결로 추측하지 않습니다.
`--allow-undefined`를 주면 멈추지 않고 남은 cell을 모두 black box로, 규칙에 맞지 않는 MOS는 on / off를 모르는 소자(X)로 읽습니다 (clock이 들어가면 구동원 없는 출력이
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
| `--report` | loop / clock 리포트 출력 (`--latches`가 없으면 기본). loop마다 parity와 `PASS`(clock이 입력으로만 지나감) / `UNDECIDED`(R8) / `DIVIDER` / `OSC` 표시 |
| `--clock-ends N` | root마다 clock이 latch에 닿지 못하고 멈춘 net을 stderr에 `[clock-end]`로 출력 (root에서 가까운 것부터 N개, 기본 5, 0 = 끔). 이유: 정의 안 된 / 연결이 맞지 않는 cell로 들어감(`unresolved`), black box로 들어감, 읽는 소자가 없음, 읽는 gate의 출력이 clock-like가 아님(analog buffer, data와 섞이는 logic 등). root를 잘못 골랐는지, 어느 cell이 clock tree를 끊는지 볼 때 사용. `--hier`에서는 (master, 문맥)마다 처음 찾은 instance 경로로 한 번 출력 |
| `--hier` | subckt마다 자기 층만 만들어 clock 문맥별로 한 번 분석하고 instance마다 재사용 (펼치지 않음, port를 통해 clock / latch graph는 이어짐). **full chip은 이 모드를 권장**. `--clock`은 top cell의 net. 시험 netlist와 red-team 사례 전부에서 full flatten과 같은 결과 |
| `--cone` | clock이 닿는 instance만 펼침. 반복 블록 안까지 clock이 들어가면 거의 전부 펼쳐 메모리가 큼 (MOS 수억 개 규모에서 수십~100 GB 이상); `--hier` 사용 |
| `--cache FILE` | CCC 진리표 cache. 다음 실행에 같은 FILE을 주면 바뀐 cell만 다시 계산 (증분 갱신). `--hier` / `--cone`과 함께면 `FILE.cone`에 cell 요약도 저장 |
| (경고) | `[warn] N oscillating loop(s)`: 발진하는 loop(링 발진기, PLL VCO 등) 목록. 발진기는 clock root로 쓰지 않으므로(R4), clock 원천이면 그 net 하나를 `--clock`에 추가. `--hier`에서는 clock이 닿지 않는 cell 안은 분석하지 않아 그 안의 발진기는 목록에 없음 |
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

## 탐지 규칙과 한계

모든 판정은 CDL 토폴로지만으로 합니다 (시뮬레이션 없음). 판정 규칙은 아래 R1~R8뿐이고(2026-12-04 정리), 이름이나 소자
크기로 추측하는 규칙은 없습니다. **실제 칩 netlist로 확인한 항목은 하나도 없습니다.** 근거 표시:

- `테스트`: 저장소의 자동 테스트(이름 표시)가 이 동작을 검사함
- `합성`: 작은 합성 netlist를 직접 돌려 확인함 (재현 netlist는 해당 테스트나 이슈에 있음)
- `코드`: 코드만 읽고 판단함, 돌려 보지 않음

### 규칙 (R1~R8)

| 규칙 | 내용 |
| --- | --- |
| R1 읽기 | 원래 이름(net을 만든 곳의 이름: TOP의 port와 net, cell 안에서 만든 net, `.GLOBAL`)이 `supply =`(기본 `V.*`)에 맞는 net과 node `0`은 예외 없이 supply. cell port 이름은 따지지 않음 (`--hier`도 같음: 모든 instance에서 supply에 연결된 port만 supply). P / N은 `nmos` / `pmos` model 규칙으로만 정함. 정의 없는 cell, 규칙에 맞지 않는 MOS model은 분석 전에 멈추고 묻습니다 (위). 정의 없는 cell은 사용자가 `cell` 규칙으로 boolean 식 / open / short를 직접 씀 (도구가 모양을 고르지 않음). 10T 이상 값의 소자도 멈추고 묻습니다 (`open_10t` / `short_10t`). TOP port는 외부 입력 |
| R2 rail | `rail_high` / `rail_low` 규칙이 원래 이름에 맞으면 그 값 (사용자 지정이 먼저, 둘 다 맞으면 값 모름). 그 밖에는 supply가 PMOS bulk에만 쓰이면 high, NMOS bulk에만 쓰이면 low, 둘 다이면 값 모름. 어느 bulk에도 쓰이지 않으면 PMOS source / drain에만 쓰이면 high, NMOS source / drain에만 쓰이면 low, 둘 다이거나 gate에만 쓰이면 값 모름 (channel 양 끝이 모두 supply인 MOS(clamp, power switch)는 세지 않음). `--hier`도 cell 밖 연결까지 합친 전체 netlist 기준으로 같은 값을 씀. 값 모름 supply가 gate / source / drain에 닿는 MOS는 X로 읽고, 그런 supply를 경고 한 줄(`supply net(s) are used by MOS, but neither their MOS bulks nor their MOS sources say ...`)에 나열. 경고에 나온 net이 bias / 기준 전압이면 `rail_high` / `rail_low`로 값을 주면 됨 (2026-12-04 사용자 결정: 도구가 추측하지 않고 사용자가 지정) |
| R3 소자 | 모든 MOS는 같은 세기의 switch (W / L / 배수 등 크기는 쓰지 않음). 10T 미만 저항은 도선, capacitor는 무시. 값은 0 / 1 / X / Z이고, 서로 다른 값이 싸우면 X (어느 쪽이 이기는지 정하지 않음). 완전한 static gate 출력에서 나가는 pass 소자는 그 출력에서 끊음 |
| R4 loop | net graph의 SCC가 loop. 짝수 cycle이 있으면 저장 후보. 홀수 loop가 clock 없이 돌거나 clock을 넣어도 안정되지 않으면 발진기: 경고만 하고 새 root로 쓰지 않음 (그 net을 `--clock`에 주면 root). 예외(2026-12-04 결정, recall 우선): pulsefind는 TOP clock이 닿지 않는 자유 발진기를 `FREEOSCk` root로 쓰고 그 latch에 `free_oscillator` review 코드를 붙여 저신뢰 후보로 냄 |
| R5 clock | `--clock`에서 시작. gate / loop마다 한 root의 clock 입력을 함께 움직이고 나머지 입력은 가능한 모든 값으로 고정했을 때, 출력이 0과 1을 오가면 그 root의 clock. 입력이 그 root의 clock뿐이면(아래 `src`) X(싸움, 발진)도 오가는 것으로 봄. clock은 저장 구조에서도 멈추지 않음. `--clock` net은 다른 clock이 같은 net을 구동해도(양방향 pad) 그 root로 고정 |
| R6 latch | clock이 들어가는 저장 후보 loop가 latch이고 그 clock이 ctrl. loop는 들어오는 clock(같은 loop의 다른 부분에서 오는 clock 포함)을 0과 1로 고정했을 때 남는 loop로 더 나눔 (위상 모르는 clock은 inverter / buffer로만 이어진 것끼리 함께 고정). 예외: 입력이 한 root의 clock뿐이고 출력이 같은 주기로 따라가면 pass 단(level shifter, SR pulse 생성기)이라 latch가 아니고 clock이 지나감. 출력이 2 / 3 / 4 주기마다 반복하면 분주기: latch이면서 그 loop가 새 root `DIVn`. data = clock 아닌 입력, 없으면 ctrl을 구동하는 gate의 clock 아닌 입력. loop 없는 node가 한 clock 위상에서 떠 있고 다른 위상에서 data를 따르면 동적 latch |
| R7 pulse (pulsefind) | 극성이 다른 경로가 다시 만나는 곳(reconvergence), 스스로 reset하는 홀수 loop(one-shot). latch를 제어할 때만 보고 |
| R8 판정 불가 | 입력 14개 초과 CCC(표를 만들지 않음), 고정 입력 12개 초과 또는 net 64개 초과 loop, black box, X 소자: clock은 위상 모름으로 통과시키고 latch에는 review 코드 |

**"한 root의 clock뿐"의 뜻 (`src`)**: clock마다 root에서 오는 길에 다른 입력(enable, data)이 처음 섞인 net을 기억합니다
(섞인 적이 없으면 root 자신). 입력의 `src`가 모두 같으면 함께 움직여도 잃는 것이 없으므로 "clock뿐"으로 봅니다. 그래서
gated clock `NAND(CK, EN)`과 그 반전이 들어가는 level shifter는 pass이고 clock이 지나가지만, `NAND(CK, D)`와
`NAND(CK, !D)`로 set / reset하는 교과서형 gated D latch는 두 입력의 `src`가 달라 latch입니다. root가 여럿인 clock(CK / DIV
mux 출력)도 같은 규칙입니다. `--hier`는 cell 경계에서 `src`를 넘겨 flat과 같게 판정합니다 (테스트 `pulse_gated_set_reset`,
`level_shifter_passes_clock`, redteam `clock_path_family_*`).

### review 코드 (저신뢰 후보)

원리상 확정할 수 없는 구조라도 clock이 닿는 것은 버리지 않고 latch 레코드로 내보내고 `review`에 이유를 붙입니다.

| 코드 | 대상 | 근거 |
| --- | --- | --- |
| `undecided_loop` | R8로 시뮬레이션하지 않은 loop의 latch (넓은 pass mux가 latch와 한 CCC, 고정 입력이 많은 loop). class `ClockedOther`, 위상 모름 | 테스트 `wide_loop_is_a_latch_for_review`, redteam `mux16_into_latch` |
| `opaque_ccc` | 표가 없는 CCC 안의 cross-coupled 쌍에 clock이 gate에 걸린 소자가 붙음 (구조로만 찾음) | redteam `blsa_8cells`, `lio_shared_4sa` |
| `dynamic_storage` | 되먹임 loop 없이 charge로 값을 갖는 동적 latch (TG / C2MOS 동적 latch, TSPC 단) | redteam `tspc_divider` |
| `samples_clock` | data 입력이 다른 root의 clock (clock을 data로 받는 위상 검출기, CDC) | 테스트 `clock_as_latch_data` |
| `blackbox_clock` | clock이 들어가는 black box의 구동원 없는 출력(`BBOX_<net>` root)이 ctrl. 진짜 clock이면 그 net을 `--clock`에 주는 것이 정확함 | redteam `blackboxed_pll` |

pulsefind는 여기에 `from_data_net`, `size_limited`, `unclassified_odd_loop`, `free_oscillator`, `possible_glitch`를
더합니다 ([pulsefind/README.md](pulsefind/README.md)). 없앤 코드: `keeper_half_latch`, `ac_coupled_clock`, `dynamic_ctrl`,
`sampled_loop`, `undetermined_loop` (2026-12-04, 크기 비교 / capacitor / 샘플링 규칙을 없애면서).

### 찾지 않음 (설계상)

| 회로 | 결과 | 근거 |
| --- | --- | --- |
| clock이 들어가지 않는 bistable: NAND / NOR SR latch, cross-coupled inverter, clock이 안 걸린 level shifter | latch로 찾지 않음. latchfind `--all`일 때만 `UnclockedBistable`로 나옴. `--hier --all`은 clock이 닿지 않는 cell을 분석하지 않아 flat보다 적게 나옴 | 테스트 `sr_latch_unclocked` |
| level shifter와 latch의 구별 | 구별하지 않음. clock이 입력으로만 들어가는 LS는 R6 예외로 pass, 그 밖은 latch 후보 (위상 모름) | 테스트 `level_shifter_is_transparent_for_clock`, `level_shifter_passes_clock` |
| clock / pulse가 아닌 신호(정적 enable, mode pin)로만 열리고 닫히는 latch | 찾지 않음 | 코드 |
| 같은 root의 clock이 data와 ctrl에 함께 들어가는 위상 검출기 | 같은 root는 함께 움직이므로 출력이 일정: 출력은 clock이 아니고 loop는 `ClockedOther` | 테스트 `clock_as_latch_data` |
| latch의 D 입력에만 닿는 pulse | pulsefind 기본 출력에 없음 (`--all-findings`로 봄) | 코드 (`summary::ctrl_reach`) |
| `blackbox =` cell 안 | 분석하지 않음. clock 입력이 있으면 구동원 없는 출력이 `BBOX_<net>` root (`blackbox_clock`) | redteam `blackboxed_pll` / `blackboxed_pll_declared` |
| 발진기(ring, VCO)가 만드는 clock | R4: root로 쓰지 않고 `[warn] N oscillating loop(s)` 경고에 나열. 그 net을 `--clock`에 주면 그 root의 latch로 찾음. clock 입력만 있는 loop가 발진하면(CK로 켜지는 burst ring) 발진을 X로 보아 CK가 위상 모름으로 지나감. pulsefind flat은 TOP clock이 닿지 않는 발진기를 `FREEOSCk` root로 씀 | 테스트 `pll_generated_clock`, `free_oscillator_is_listed`, redteam `burst_ring_big_cell` |
| `--hier`에서 clock이 닿지 않는 cell | 분석하지 않음 (그 안의 latch, data pulse, 발진기 모두 없음) | 코드 |

### 찾을 수 없음 (규칙상 한계)

| 회로 | 결과 | 근거 |
| --- | --- | --- |
| 크기(ratio)로 동작하는 회로: 약한 keeper를 이기는 write, ratioed one-shot(CK NMOS가 keeper / reset PMOS를 이겨야 함), Schmitt trigger | 싸움은 X(R3). latch는 찾지만 위상(`transparent_when`)은 모름. ratio로 pulse를 만드는 one-shot은 pulse가 나오지 않아 그 뒤 latch를 놓치고, 지연 경로의 Schmitt는 극성을 몰라 pulse로 보지 않음(latch는 CK의 latch로 찾음) | redteam `bus_holder`, `gio_bus_keeper`, `oneshot_xor_reset`, `schmitt_delay_chop`, 테스트 `jam_latch_without_sizes` |
| capacitor 결합 (AC coupling, RC 미분기 pulse) | capacitor는 무시(R3): 결합 node는 저항 pull-up만 남아 pulse를 찾지 못하고 그 latch도 놓침 | redteam `rc_differentiator` |
| gate에만 쓰인 supply (VBIAS / VREF / VCTRL), 또는 bulk에 없이 PMOS와 NMOS source에 모두 쓰인 supply | R2: 값 모름. 그 supply를 쓰는 MOS는 X라 지나는 clock / pulse가 멈추거나 위상을 모름. 경고 한 줄에 나열 | redteam `diff_receiver`, `cml_divider`, `diff_ring_vco`, `dcc_integrator` |
| 원래 이름이 `supply =` 규칙(기본 `V*`)에 맞는 신호 (`VCTRL`, cell 안에서 만든 `vn`) | 예외 없이 supply. 그 net을 지나는 clock / data는 끊김. cell port 이름(`VOUT`)만 맞는 net은 원래 이름(`dq`)을 따르므로 신호 | redteam `lowercase_v_internal`, `port_named_vout`(통과) |
| 원래 이름이 `supply =`에 맞지 않는 ground / power (TOP의 `GND`가 cell port `VSS`에 연결) | 신호로 읽음 (cell port 이름으로 supply가 되지 않음). bulk에 쓰이면 경고 한 줄에 나오므로 `supply =`에 추가 | redteam `ground_named_gnd` |
| 입력이 14개를 넘는 CCC (넓은 pass mux, bit line에 cell이 여러 개 붙은 sense amp) | R8: 표가 없어 loop를 시뮬레이션하지 않음. 안의 cross-coupled 쌍은 `opaque_ccc`, loop는 `undecided_loop` 후보. 쌍이 아닌 저장 구조는 놓침 | redteam `mux16_into_latch`, `blsa_8cells` |
| 5 주기 이상마다 반복하는 분주기 | 분주기(새 root)로 보지 않음. 입력이 clock뿐이면 출력이 위상 모름으로 clock을 이어받고 loop는 pass(latch 아님) | 코드 (`simulate_loop`) |
| pulse 폭 | ps가 아니라 단(stage) 수 | pulsefind README |
| side 입력이 6개를 넘거나 side logic CCC 입력이 4개를 넘는 pulse 경로 | 열거하지 못하고 `size_limited` | pulsefind README |

### 찾지만 불확실

| 회로 | 결과 | 근거 |
| --- | --- | --- |
| clock 경로에 극성이 다른 입력에 따라 바뀌는 logic (XOR polarity select, 주파수 체배기, CK를 select로 쓰는 mux) | latch는 찾지만 ctrl `inverted: null`, class `ClockedOther`, `root: null`, `transparent_when: null` | redteam `xor_polarity_select`, `frequency_doubler` |
| ctrl net에 root가 여러 개 (CK / WCK mux) | `ClockedOther`, `root: null`, `inverted: null` | 테스트 `latch_on_multi_root_ctrl` |
| 싸움이 있는 latch (jam latch, bus holder, level shifter 뒤 latch) | `ClockedOther`, 위상 모름 | 테스트 `jam_latch_on_cell_keeper`, `jam_latch_without_sizes` |
| set / reset이 clock이나 pulse로 gate된 SR latch (gated D latch) | `ClockedOther`로 찾음. ctrl은 gate된 `SN` / `RN`, data는 gate NAND의 data 입력 | 테스트 `pulse_gated_set_reset` |
| 분주기 flop (D가 자기 QB), Johnson counter | 찾음. `divider: true`, loop가 `DIVn` root | 테스트 `flip_flop_divider_and_derived_clock`, redteam `johnson_quadrature` |
| `--hier`: clock이 닿는 loop가 소자 65,536개를 넘는 cell을 지남 | 그 cell을 펼치지 않고 stderr에 `boundary_loop` 메모. 그 loop의 latch를 놓칠 수 있음 | 코드 (`LOOP_OPEN_LIMIT`) |
| `--hier`: 소자 256개를 넘는 cell과 경계에서 clock이 걸린 CCC가 갈림 | 펼치지 않고 `boundary_ccc` 메모 | 코드 |
| 자식 cell 안에서 만든 root 이름 | `--hier`는 `XA/XB/DIV3`처럼 instance 경로가 붙음. flat과 이름이 다름 | latchfind README |

### 놓침 (확인된 버그, 수정 예정)

현재 열린 항목 없음.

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
| `W='2*wp'`, `W=wp`, `W={k*wn}`, `W = 1u`, `.PARAM`, subckt parameter 기본값 | 계산함. 소자 크기는 판정에 쓰지 않고(R3), 계산한 값은 저항의 10T 판정과 amsplan 출력에 씀 | 같은 테스트 (`params.cdl`), 단위 테스트 `numbers_and_expressions` |
| `$PINS` (pin 이름으로 연결) | 정상. **이전에는** 주석으로 버려 pin 수 불일치로 instance를 비워 둠 | 같은 테스트 (`pins.cdl`) |
| 노드 `0` | ground(global, supply). **이전에는** cell마다 따로인 이름 없는 신호 net | 같은 테스트 (`ground.cdl`) |
| supply가 아닌 `.GLOBAL` net을 cell 안에서 port 없이 씀 (global clock) | 계층을 따라 port로 넘김. **이전에는** `--hier`에서 연결이 끊겨 그 clock의 latch를 **전부 놓침** (flat은 정상) | 테스트 `global_clock_inside_cells` |
| 저항값이 10T 이상인 저항, 저항 같은 parameter(`R`, `Rt`, `res`, `resistance`)가 10T 이상인 `X` instance와 `Rt` strap (`R1 a b 10T`, `R=1e13`, `'2*rbig'`, `XEM a b EMSW R=10T`, pin 3개인 `XEM a b c EMSEL Rt=20T`) | open인지 short인지 정하지 않고 **분석 전에 멈추고 목록과 규칙 초안**을 보여 줌 (종료 코드 3, `--check`에도 나옴). `open_10t` / `short_10t = CELL/소자` 규칙만 정함 (`X` instance는 master에 `cell` 규칙이 있어도 이 규칙으로 정함, 둘 다 맞으면 오류). `--allow-undefined`면 open으로 읽고 경고. **이전에는** 묻지 않고 open으로 버림 | 단위 테스트 `resistor_of_10t_is_listed`, 테스트 `elements_of_10t_are_decided_by_open_10t_and_short_10t`, `same_circuit_in_other_syntax` (`open_res.cdl`) |
| `Rt` strap만으로 된 cell(EM / metal option)에 닫힌 strap이 여러 개 (내부 node를 지나는 사슬, 독립 strap 두 개) | 모두 short. port 3개 이상을 한 net으로 묶는 strap만 selector의 선택 안 된 입력으로 보고 open (`Rt`가 같아 정할 수 없으면 닫고 경고). **이전에는** 가장 작은 strap 하나만 남겨 사슬 / 두 번째 strap이 끊기고, 그 길의 clock과 latch를 **놓침** | 테스트 `straps_and_clamps_on_clock_path` |
| MOS bulk인데 `supply =` 규칙에 맞지 않는 net (`GND`, shield / dummy supply) | 경고 한 줄 (bulk 개수 순 5개). 신호로 읽히므로 실제 supply이면 그 위 gate가 rail을 잃고 clock이 조용히 멈춤. **이전에는** 경고 없음 | 테스트 `bulk_net_outside_supply_rule_is_warned` |
| 한 cell에 clock buffer와 VDD-VSS 사이 큰 clamp NMOS(power clamp, dummy)가 같이 있음 | rail 값은 bulk로 먼저 정하므로(R2) clamp는 영향 없음. **이전에는** `--hier`가 그 cell에서 VDD를 low로 읽어 clock이 멈추고 뒤 latch를 **놓침** (flat은 정상) | 테스트 `straps_and_clamps_on_clock_path` |
| `X` 줄의 `M=` (병렬 instance) | 그 아래 MOS의 W에 곱해 기록 (판정에는 쓰지 않음) | 단위 테스트 `instance_multiplier_scales_devices` |
| instance 줄의 parameter 값 (`XI1 a y INV WN=0.2u WP=0.35u`) | 크기는 판정에 쓰지 않으므로 값마다 변형을 만들지 않고 master 하나로 분석. 저항 parameter(`R=`, `Rt=`)는 instance 값을 읽음 (10T 이상이면 `open_10t` / `short_10t`로 정함) | 테스트 `jam_latch_without_sizes` |
| 계산할 수 없는 parameter 값 | 경고 한 줄. 저항값이면 short로 읽음 (크기는 쓰지 않으므로 영향 없음) | 코드 |
| `D`, `Q`, `L`, `V`, `I`, `E`~`H` 등 다른 소자, `.LIB`, `.CONNECT` 등 지시어 | 읽지 않음. 종류별 개수와 예를 경고 (`.MODEL`, `.OPTION`, `.TEMP`, `.END`는 경고 없음) | 같은 테스트 (`ignored.cdl`) |
| 형식이 틀린 줄 (노드가 모자란 `M` / `R` / `C`, master 없는 `X`) | 건너뛰고 경고. **이전에는** 한 줄 때문에 전체 실행이 실패 | 단위 테스트 `unread_input_is_warned` |
| 정의 없는 master (`XS a b c RSW`, `.SUBCKT RSW`가 어디에도 없음) | 분석 전에 멈추고 목록 + 규칙 초안 출력. 사용자가 `cell` 규칙(boolean 식 / `open` / `short`)으로 정하거나(`blackbox` / `res` / `cap` 규칙도 받음), `--allow-undefined`(black box)로 진행. **이전에는** 빈 cell로 읽어(경고만) 그 cell을 지나는 clock이 끊기고 뒤의 latch를 목록에도 없이 놓침 (이슈 #61의 저항 스위치) | 테스트 `custom_cells.rs` |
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
