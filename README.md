# circuit-sim-accel

> **로컬 LLM / 에이전트: 작업 전에 [READ_THIS/](READ_THIS/README.md)를 먼저 읽으세요.** 사용자에게 물을 것과 절대 규칙이 있습니다.

DRAM full-chip 아날로그 시뮬레이션을 MLS(CDL을 Verilog 모델로 변환한 것) 기반 분할로 빠르게 하기 위한 저장소입니다.
clock tree와 거기 연결된 latch를 찾고, 고른 target cell만 analog로 돌리는 AMS setup을 만듭니다.

## 구성

| 디렉터리 | 내용 |
| --- | --- |
| `latchfind/` | 백엔드: 토폴로지만으로 clock tree와 latch 인식 |
| `pulsefind/` | latchfind 위에서 pulse generator와 clock / pulse로 제어되는 latch의 입력 / 제어 net 추출 |
| `amsplan/` | target cell과 경계 latch로 analog 영역, 경계 net, AMS setup 파일 생성 (라이브러리, CLI, 브라우저 모드 `mlsweb`) |
| `gui/` | amsplan 위의 데스크톱 GUI `mlsgui` (Tauri v1, RHEL 8 이상) |
| `skillview/` | 결과를 Virtuoso 회로도에서 검토: review 파일 생성(Rust)과 하이라이트 SKILL 패키지 |
| `redteam/` | 논문 / 교과서 회로로 만든 합성 사례로 약점 찾기 |
| `READ_THIS/` | **로컬 LLM이 작업마다 먼저 읽을 문서**: 작업 가이드, 사용자에게 물을 것, 이슈 형식 |
| `ci/` | CI용 build / test 스크립트. 환경에 따라 다른 값은 `ci/env.sh`에만 있음 |

crate는 각각 따로 빌드합니다(루트 workspace 없음). 그래서 백엔드에는 GUI 라이브러리가 필요 없습니다.
문서는 한국어로 쓰고 코드, 옵션, 파일 이름은 원문 그대로 둡니다.
무엇을 찾지 않거나 찾을 수 없는지는 [탐지 규칙과 한계](#탐지-규칙과-한계)에 정리했습니다.
로컬 LLM용 작업 가이드는 [READ_THIS/llm-guide.md](READ_THIS/llm-guide.md), 문제 보고는 [READ_THIS/issue-guide.md](READ_THIS/issue-guide.md)입니다.
이슈나 답으로 옮겨 적을 글은 `tools/leakcheck.py`(사용 환경 이름, 경로 등 검사)를 통과한 것만 올립니다.

## 사용법

흐름: **latchfind**로 clock tree와 latch를 찾고, 필요하면 **pulsefind**로 pulse로 제어되는 latch까지 찾고,
**skillview + SKILL**로 Virtuoso에서 확인하고, **amsplan / GUI**로 target cell을 골라 AMS setup을 만듭니다.
아래 예제는 저장소의 시험 netlist(`latchfind/tests/netlists/cells.cdl`, `amsplan/tests/netlists/pipeline.cdl`)로 돌아갑니다.

### 1. 설치와 빌드 (rustc 1.88, 오프라인 가능)

[Releases](https://github.com/lemoncake200/circuit-sim-accel/releases)의 `latest`(main push마다 교체) 또는 `v*` 태그 release에서 받습니다.

| 파일 | 내용 |
| --- | --- |
| `mls-rhel8-x86_64.tar.gz` | RHEL 8 이상: `mlsgui`, `latchfind`, `pulsefind`, `amsplan`, `mlsweb`, `skillview`, SKILL 패키지 `skill/`, 예제 환경 `env/` |
| `mls-rhel7-x86_64.tar.gz` | RHEL 7.6 (임시): 위에서 `mlsgui`만 없음 |
| `mls-source.tar.gz` | 같은 commit의 소스 (`git archive`). crate는 vendor하지 않음: 빌드할 때 crates.io 프록시로 받음 |
| `mls-source-vendored.tar.gz` | 소스 + 백엔드 의존 crate(`vendor/`, `.cargo/config.toml`) + git 이력(`mls-repo.bundle`). 인터넷 / 프록시 없이 빌드하고 개발을 이어갈 때 ([READ_THIS/dev-guide.md](READ_THIS/dev-guide.md)) |

압축을 푼 디렉터리의 `VERSION`에 commit이 있습니다 (이슈의 `V:` 줄에 앞 7자). 같은 파일이 Actions 실행 페이지 artifact로도 30일 남습니다.

직접 빌드하면 바이너리는 `<crate>/target/release/<crate>`에 생깁니다.

```
ci/crates.sh backend                                        # 저장소 루트에서: gui 빼고 전부 build + test
ci/crates.sh backend release                                # 같은 일을 --release로 (release 바이너리도 생김)
(cd latchfind && cargo +1.88.0 build --locked --release)    # pulsefind, amsplan, skillview도 같음
(cd gui && cargo +1.88.0 build --locked --release)          # GUI: dnf install webkit2gtk3-devel 필요
```

- 항상 `--locked`. rustup 없이 rustc 1.88만 있으면 `+1.88.0`을 뺍니다.
- crates.io는 `~/.cargo/config.toml`의 프록시로 받거나, `ci/vendor.sh`(백엔드, `all`이면 GUI 포함)로 만든 `vendor/`와 `.cargo/`를 씁니다
  ([gui/README.md](gui/README.md)). `latchfind`의 의존성은 `regex` 하나입니다. rustup이 없으면 PATH의 rustc 1.88을 그대로 씁니다.
- 개발을 이어갈 때(테스트, CI를 손으로 `ci/local-ci.sh`, 변경 전후 비교 `tools/regress.py`): [READ_THIS/dev-guide.md](READ_THIS/dev-guide.md).

#### RHEL 7.6 (임시 지원)

주 대상은 RHEL 8이고 주 GUI는 Tauri 창(`mlsgui`)입니다. RHEL 7 지원이 필요 없어지면 `amsplan/src/bin/mlsweb.rs`,
`amsplan/tests/mlsweb.rs`, `ci/el7.sh`, CI `el7` job, `ci/env.sh`의 `EL7_*`, 이 절을 지웁니다(`amsplan::app`과 `ui/`는 Tauri가 계속 씀). 7.6 전용 기능은 더 늘리지 않습니다.

| 구성 요소 | RHEL 7.6 | 근거 |
| --- | --- | --- |
| CLI (`latchfind`, `pulsefind`, `amsplan`, `skillview`) | glibc 2.17에서 빌드한 바이너리만 | CI `el7` job: CentOS 7.6.1810 (glibc 2.17, gcc 4.8.5)에서 build + test, glibc symbol 버전 검사 |
| `mlsweb` (GUI 화면을 브라우저로) | 가능 | `el7` job에서 HTTP 테스트. 화면은 Chromium으로만 확인 (RHEL 7.6 Firefox ESR 미확인) |
| `mlsgui` (Tauri 창) | 불가 | Tauri v1.8은 WebKitGTK 2.24 이상 필요, RHEL 7.6은 2.20.5 (7.7은 2.22.7, 7.9는 2.28.2) |
| SKILL 패키지 | 영향 없음 | Virtuoso 안에서 실행 |
| Python 스크립트 (`*/benches/gen_*.py`) | Python 3.6 이상 | 기본 `python`은 2.7. vermin 정적 분석으로만 확인 |

- RHEL 8 바이너리는 RHEL 7에서 돌지 않습니다 (`GLIBC_2.18 not found`). `mls-rhel7` 빌드는 RHEL 8에서도 돌 것입니다 (원칙상, CI 미확인).
- RHEL 7.6에서 직접 빌드: rustup + rustc 1.88.0과 `gcc`만 있으면 됩니다. `ci/crates.sh backend` 후 crate마다 release 빌드, GUI 대신 `mlsweb`.
- 오래된 CA 목록 때문에 프록시 HTTPS가 실패하면 프록시 CA를 `/etc/pki/ca-trust/source/anchors/`에 넣고 `update-ca-trust`.
- docker로 같은 검사: `ci/el7.sh`.

아래 예제의 `$N`은 netlist와 공통 옵션입니다. 모든 도구에 같은 netlist, `--top`, `--config`를 줍니다. CDL 파일은 여러 개 줄 수 있습니다.

```
cp latchfind/tests/netlists/cells.cdl amsplan/tests/netlists/pipeline.cdl .   # 시험용 예제
echo 'supply = V.*' > rules.cfg
N="cells.cdl pipeline.cdl --top TOP --config rules.cfg"
```

### 2. 이름 규칙 파일 (`--config` / `--rules`)

규칙의 regex는 **대소문자를 가리지 않습니다** (`V.*`는 `vdd`에도 맞음). 파일 앞의 UTF-8 BOM, CRLF 줄 끝, tab은 그대로 읽습니다.

이름을 해석하는 유일한 곳입니다. 값은 전체 일치 regex이고 같은 키를 반복하면 누적됩니다 (glob `SG_INV*`는 `SG_INV.*`로 씀).

```
supply   = V.*                     # supply net (생략하면 V.*)
nmos     = nch_.*                  # MOS model 이름 -> N / P (필수, P / N은 이것으로만 정함). X 줄 MOS에도 씀
pmos     = pch_.*
res      = rppoly.*|rm.*            # 정의 없는 master의 X 줄(노드 2~3개)을 저항으로
cap      = cmim.*|cfmom.*           # ... 커패시터로
std_cell.INV = SG_INV.*|C_INV.*    # 종류별 standard gate (subckt 이름)
blackbox = ARRAY_.*|ANA_.*         # flatten하지 않음: cell array, analog macro
open     = PLL_.*|DLL_.*           # --hier / --cone에서 항상 펼침
cell NAND2X = (A B Y VDD VSS) Y = !(A & B)   # 정의 없는 cell: pin(줄 순서) 다음 출력 = boolean 식
cell EFUSE  = short                # 모든 pin을 한 net으로
cell RSW    = (T1 T2 T3) short T1 T3   # 이 pin들만 한 net으로 (나머지 pin은 연결 없음)
cell DUMMY_.* = open               # 아무 데도 연결하지 않음
rail_high = VBN|VREF.*             # supply의 high / low를 직접 지정 (원래 이름). R2로 정하지 못하는 bias 등
rail_low  = VBBN                   # 둘 다 맞으면 값 모름
```

- `rail_high` / `rail_low`: 값(high / low)을 R2로 정하지 못하는 supply가 많아도 모두 물을 필요는 없습니다. 도구는
  **결과가 그 값에 달린 supply만** stderr의 `[rail]` 줄에 나열합니다 (latchfind / pulsefind, flat / `--hier` 같음).
  - `[clock]`: clock-like net(clock 또는 pulse)이 그 supply가 gate에 닿는 MOS가 있는 CCC에 들어가는데, 그 CCC의 출력 중
    clock-like가 아니고 storage도 아닌 net이 표에서 X인 곳이 있음. 즉 supply 값에 따라 clock이 지나갈 수도 멈출 수도 있음.
  - `[latch]`: 보고된(clock 있는) latch의 storage CCC에 그 supply가 gate에 닿는 MOS가 있음 (review `unknown_rail`).
  - clock이 닿지 않는 곳의 bias / 기준 전압은 값을 몰라도 결과가 같으므로 묻지 않습니다. 값을 추측하지는 않습니다.
  - clock이 앞에서 멈추면 그 뒤는 볼 수 없으므로, 나열된 값을 넣고 다시 돌리면 clock 경로 뒤쪽의 supply가 새로 나올 수 있습니다.
    합성 DDR3 64 Mb(`--rx-tail bias`): 처음 `VBN` 1개(CK / DQS 수신기 tail) → `rail_high = VBN` 후 `VREFDQ`(DQ 입력
    수신기, 출력 serializer 때문에 DQ pad가 clock-like) / `XPERI/XZQ/VZQREF`(ZQ 비교기 latch) → 셋 다 주면 질문 없음.
    전에는 칩 전체에서 값 모름인 supply 16개를 모두 나열했습니다.
- `blackbox`: 내용을 보지 않고 port끼리 도달 관계만 남깁니다. amsplan의 영역 탐색도 여기서 멈춥니다. clock이 들어가는
  black box의 port 중 그 층에서 구동하는 것이 없는 net은 `BBOX_<net>` root가 되고 그 뒤 latch는 `blackbox_clock` 저신뢰 후보입니다.
  "구동"은 supply까지 MOS channel(직렬 stack 포함)이나 저항으로 이어지는 것만 셉니다: flop의 D처럼 pass gate가 읽기만 하는 net,
  `--hier`에서 cell의 port인 net도 root가 됩니다 (2026-12-08 전에는 둘 다 root가 안 되어 그 뒤 latch를 놓침).
- `cell 이름 = ...`: 정의가 없거나 믿을 수 없는 cell이 무엇인지 사용자가 직접 씁니다. 도구가 정해 둔 모양은 없고 셋 중 하나입니다
  (2026-12-05 사용자 결정).
  - boolean 식 `(P1 P2 ..) OUT = 식; OUT2 = 식`: 괄호 안에 instance 줄 순서대로 pin을 모두 쓰고(개수가 줄과 같아야 함) 출력마다 식을 씁니다.
    `!` / `~` not, `&` / `*` and, `|` / `+` or, `^` xor, `0`, `1`, 괄호 (not > and > xor > or). 자기 출력을 넣어도 됩니다
    (latch: `Q = D & E | Q & !E`). 식은 같은 세기의 complementary CMOS로 바뀌어 다른 cell처럼 분석되고, 식에 없는 pin은 연결하지 않습니다.
  - `open`: 연결 없음. `short`: 모든 pin, 또는 적은 pin(이름이나 1부터 센 위치)만 한 net으로.

  맞는 master의 모든 instance에 적용하고 정의가 있어도 내용은 쓰지 않습니다. pin 수가 다른 instance는 그대로 두고 경고합니다.
  저항 parameter가 10T 이상인 instance는 `cell` 규칙과 상관없이 항상 open입니다. 옛 `short:..` / `cut` / `switch`는 오류입니다.
- 10T 이상 소자는 규칙 없이 **항상 open**입니다 (2026-12-07 사용자 결정: 저항이 10T면 무조건 open). 실행을 멈추지 않고
  `N element(s) with a resistance of 10T or more read as open` 경고 한 줄에 개수와 처음 5개(`CELL/소자=값`)를 적습니다.
  예전의 `open_10t` / `short_10t` 규칙은 없어졌고, rules 파일에 남아 있으면 그 줄을 지우라는 오류가 납니다.
- `open`: 항상 펼칠 subckt. `--hier`는 clock이 닿는 PLL(링 VCO)을 이름 없이 찾지만(테스트 t_pll_sub), 소자 256개가 넘고
  clock loop가 지나는 cell이 `boundary_loop` 메모로 남으면 여기에 넣습니다.

**정의 없는 cell은 먼저 묻습니다.** `.SUBCKT` 정의도 규칙도 없는 master, `nmos` / `pmos`에 맞지 않는 MOS model이
top 아래에 있으면 latchfind / pulsefind / amsplan(GUI, mlsweb 포함)은 분석 전에 멈추고
목록과 규칙 파일 초안을 출력합니다 (종료 코드 3). 내용을 추측해 읽으면 clock이 끊기거나 엉뚱하게 이어져 latch를 조용히 놓치기 때문입니다.

```
latchfind $N --check        # 목록과 초안만 출력 (남은 것이 없으면 종료 코드 0)
```

목록에는 master마다 instance 수, pin 수, parameter 이름, 첫 instance 줄과 `# cell 이름 = (P1 .. Pn) OUT = ...`,
`# cell 이름 = open`, `# cell 이름 = short` 주석 줄이 나옵니다. 한 줄을 골라(식이면 pin 이름과 식을 채워) 주석을 풀어 rules 파일에 넣거나
정의가 든 netlist를 추가합니다. MOS model은 `# nmos = ..` / `# pmos = ..` 초안이 나옵니다 (크기나 연결로 P / N을 추측하지 않음).
`--allow-undefined`를 주면 남은 cell은 black box, 맞지 않는 MOS는 on / off를 모르는 X 소자로 읽고 계속합니다. clock이 들어가는
black box의 구동원 없는 출력은 `BBOX_<net>` root가 되고 그 뒤 latch는 `blackbox_clock` 저신뢰 후보입니다.
GUI에서는 같은 목록이 Analyze 아래에 나오고 "black box로 읽기" 체크박스가 `--allow-undefined`입니다.

### 3. latchfind: clock tree와 latch 찾기

```
latchfind $N --clock CK                                   # loop / clock 리포트 (텍스트)
latchfind $N --clock CK --latches latches.jsonl           # latch 레코드 (JSON Lines)
latchfind $N --clock CK_t:CK_c --clock WCK --latches -    # 차동 clock 쌍, 여러 TOP clock, stdout
latchfind $N --clock CK --latches latches.jsonl --hier --cache chip.cache --timing   # full chip 권장
```

| 옵션 | 뜻 |
| --- | --- |
| `--clock NET` | TOP clock net (반복 가능). `CK_t:CK_c`는 차동 쌍 (root 하나, `CK_c`는 반전). cell 안의 net은 instance 경로로 (`XB/XC/SCK`, 2026-12-08부터 `--hier`도): analog buffer 뒤처럼 TOP에서 이을 수 없는 clock을 그 instance에서만 root로 둠. `--hier`는 그 경로의 instance를 TOP 층에서 펼침 (같은 master의 다른 instance는 그대로). 이름 읽기는 아래 "이름 입력" |
| `--check` / `--allow-undefined` | 정의 없는 cell 목록만 출력 / black box로 읽고 계속 (위) |
| `--latches FILE` | clock되는 latch마다 한 줄: `ctrl`(net, root, inverted), `data`, `storage`, `out`, `class`, `transparent_when`, `review` |
| `--all` | clock 없는 bistable(SR latch)도 `--latches`에 포함 |
| `--report` | loop / clock 리포트 (`--latches`가 없으면 기본). loop마다 parity와 `PASS`(clock이 입력으로만 지나감) / `UNDECIDED`(R8) / `DIVIDER` / `OSC` |
| `--clock-ends N` | root마다 clock이 latch에 닿지 못하고 멈춘 net을 stderr `[clock-end]`로 출력 (가까운 것부터 N개, 기본 5, 0 = 끔). 이유: 정의 안 된 / 연결이 맞지 않는 cell(`unresolved`), black box, 읽는 소자 없음, 읽는 gate 출력이 clock-like 아님. 어느 cell이 clock tree를 끊는지 볼 때 씀. `--hier`는 (master, 문맥)마다 한 번 |
| `--hier` | subckt마다 자기 층만 만들어 clock 문맥별로 한 번 분석하고 instance마다 재사용. 펼치지 않아도 port를 통해 graph는 이어짐. **full chip 권장**. 시험 netlist와 red-team 사례 전부에서 full flatten과 같은 결과 |
| `--cone` | (옛 방식, 비교용) clock이 닿는 instance만 펼침. 반복 블록 안까지 clock이 들어가면 거의 전부 펼쳐 메모리가 큼 (MOS 수억 개 규모에서 수십~100 GB 이상). 합성 DDR3에서 FIFO pointer로 clock되는 latch를 놓침 (`--hier`와 flat은 찾음). `--hier`를 쓰세요 |
| `--cache FILE` | CCC 진리표 cache, 바뀐 cell만 다시 계산. `--hier` / `--cone`이면 `FILE.cone`에 cell 요약도 저장 |
| `--timing` | 단계별 시간, RSS, 진행 줄(`[summary]`, `[hier]`, `[cone]`, `[cache]`, `[sim]`)을 stderr에. `--hier`는 끝에 `[hier] steps:`, loop 시뮬레이션 시간과 캐시 적중(`[sim]`), latch core 찾기 시간(`[cores]`), 자기 시간이 긴 계층 12개 (이슈에 첨부) |
| `--profile FILE` | `--hier`의 cell별 크기와 비용을 이름 없이 JSON 줄로 ([latchfind/README.md](latchfind/README.md#--profile-file-실제-netlist-모양을-숫자로-받아오기)) |

발진하는 loop(링 발진기, PLL VCO)는 `[warn] N oscillating loop(s)`로 나열합니다. 발진기는 root로 쓰지 않으므로(R4)
clock 원천이면 그 net을 `--clock`에 추가합니다. `--hier`는 clock이 닿지 않는 cell을 분석하지 않아 그 안의 발진기는 목록에 없습니다.
netlist 문법은 [latchfind/README.md](latchfind/README.md#netlist-문법)에 있습니다. 읽지 못한 것은 모두 실행 시작의
`[netlist] warning:` 줄에 개수와 예가 나옵니다.

출력 예 (`--latches`, 한 줄):

```
{"class":"TransparentLatch","root":"CK","transparent_when":1,"ctrl":[{"net":"ckb","root":"CK","inverted":1},{"net":"ckbuf","root":"CK","inverted":0}],"data":["DIN0"],"storage":["XL0/n1","XL0/n2"],"out":["q0"],"samples_clock":false,"divider":false,"review":[]}
```

`review`가 비어 있지 않으면 사람이 확인할 latch입니다 ([review 코드](#review-코드-저신뢰-후보)).

**이름 입력** (`--clock`, `--top`; latchfind / pulsefind / skillview / amsplan 모두 같음)

- 대소문자는 상관없습니다 (`--top chip`, `--clock ck_t`). 정확히 같은 이름이 먼저이고, 대소문자만 다른 이름이 하나뿐이면 그것으로 읽습니다.
- `DQ[3]`은 `DQ<3>`으로, 앞의 `/`(`/XPERI/ICLK`)는 빼고 읽습니다.
- instance 경로가 cell의 port에서 끝나면 그 port가 위에서 이어진 net입니다 (`XPERI/CK_T` = TOP의 `CK_T`).
- 다르게 읽은 것은 stderr `[clock] --clock ck_t: read as CK_T`, `[top] ...`로 알립니다.
- 다음은 분석 전에 멈추고 이유를 출력합니다 (종료 코드 2, panic 없음): 없는 net / instance, supply net(`supply` 규칙), `CK:`처럼 빈 쪽,
  `CK:CK`처럼 같은 net 쌍. TOP에 없고 cell 안에만 있는 이름이면 줄 경로를 예로 보여 줍니다
  (`give its instance path, e.g. --clock XPERI/XCLK/NET7`).
- 차동 clock의 두 쪽을 `--clock CK_T --clock CK_C`처럼 따로 주면 서로 다른 root라 한 번에 하나씩만 움직이고, 차동 수신기는 그것을
  통과시키지 않아 그 뒤 latch를 거의 다 놓칩니다 (합성 DDR3: 2,792개 → 417개). 두 root가 같은 gate에서 멈추면
  `[clock] hint: ... give them as one --clock CK_T:CK_C`를 출력합니다. 판정은 바꾸지 않습니다.
- `--clock`이 없으면 `[clock] warning: no --clock given`을 출력합니다 (`--all`이면 생략).
- 값이 빠진 옵션(`--latches`로 끝남), 모르는 옵션(`--bogus`), 읽을 수 없는 rules / netlist 파일, rules 오류도 panic 없이 한 줄
  메시지와 종료 코드 1입니다.
- netlist 한 cell 안에 대소문자만 다른 net 이름(`CK`와 `ck`)이 있으면 경고합니다 (Virtuoso처럼 다른 net으로 읽음, SPICE는 하나로 봄).

### 4. pulsefind: pulse로 제어되는 latch까지

```
pulsefind $N --clock CK --clock WCK                  # 텍스트
pulsefind $N --clock CK --clock WCK --jsonl > pulses.jsonl
pulsefind $N --clock CK --all-findings               # latch를 제어하지 않는 pulse와 기타 검출 결과도
pulsefind $N --clock CK --data-depth 0               # clock net에서 만든 pulse만
pulsefind $N --clock CK --clock WCK --hier --timing > pulses.jsonl   # full chip (JSONL)
```

| 옵션 | 뜻 |
| --- | --- |
| `--hier` | latchfind `--hier` 위에서 계층마다 pulse를 찾음 (full chip용). 없으면 전체를 flatten (작은 블록용) |
| `--all-findings` | 기본은 latch 제어 입력으로 이어지는 net에서만 pulse를 찾음 (latch D 입력에만 닿는 glitch는 제외). 이 옵션이면 전부 |
| `--hier-open-all` | clock이 닿지 않는 작은 cell도 펼침 (data에서 만든 pulse, 예: ATD) |
| `--data-depth N` | data net 출발 pulse를 찾는 깊이 (기본 16, 0 = clock net 출발만) |
| `--data-budget N` | 계층마다 data net 출발 검사 횟수 상한 (기본 20000, 0 = 무제한). 넘으면 남은 data stem을 건너뛰고 `[pulsefind] warning:`에 계층 이름 출력. clock net 출발은 제한 없음 |
| `--timing` | latchfind `--hier`와 같은 `[hier] steps:` 줄(+ `level hook` = pulse 탐색 시간) |
| `--clock-ends N` | latchfind와 같은 `[clock-end]` 줄 (기본 5, 0 = 끔). `--clock`으로 준 root만 출력 (pulsefind가 만든 pulse root는 제외). `--hier`의 미수렴 층 목록, boundary note도 latchfind와 같은 줄로 출력 |

latch마다 `ctrl`(net, root, phase), `input`, `storage`, `out`, `review`를 줍니다. clock이 닿지 않는 free oscillator(`FREEOSCk`)는
pulsefind 결과에서만 root가 됩니다 (`--hier`에서는 `--hier-open-all`이 필요하고, clock이 전혀 닿지 않는 cell 안의 것은 찾지 않음).
자세히: [pulsefind/README.md](pulsefind/README.md).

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

storage / ctrl / data / out net과 clock tree를 역할별 색으로 표시합니다. lib / view 이름, CDL과 회로도의 이름 차이
(`XI0` ↔ `I0`, `A<3>` ↔ `A[3]`), 하이라이트 layer는 `skillview/skill/csaConfig.il`에서만 바꿉니다.
`csaFlowForm()`은 Virtuoso 안에서 CDL export → 분석 → margin point(latch data 입력 × clock / pulse ctrl) 확인 → probe 생성
procedure 호출을 한 form으로 합니다. SKILL은 Virtuoso 없이 작성해 실제 Virtuoso 확인이 필요합니다 ([skillview/README.md](skillview/README.md)).

### 6. amsplan: target cell → analog 영역 → AMS setup

```
A="--netlist cells.cdl --netlist pipeline.cdl --top TOP --clock CK --rules rules.cfg"
amsplan analyze   $A                                         # instance, latch(L0, L1 ...), clock root
amsplan suggest   $A --target XT                             # 앞 / 뒤의 가장 가까운 latch
amsplan partition $A --target XT --before auto --after auto  # analog instance, 경계 net(d2a / a2d), supply
amsplan generate  $A --target XT --before auto --after auto --env site_env --out run_xt
```

- `--before` / `--after`: latch id(`L*`) 또는 `auto`(가장 가까운 것), 반복 가능. 더 먼 latch를 고르면 그 사이 단이 analog로 들어옵니다.
  `--latch-side analog`면 고른 latch도 SPICE로.
- `generate` 출력: `plan.json`, `partition.json`, `setup.json`, `analog.cdl`과 환경 디렉터리의 템플릿 (예제: `partition.txt`, `analog_top.sp`, `vcsAD.init`, `run_ams.sh`).
- 환경 디렉터리: `amsplan/env/example/`을 복사해 PrimeSim / VCS / FAS 설정을 채웁니다 (`VERIFY` 표시, [amsplan/env/README.md](amsplan/env/README.md)).

### 7. GUI (mlsgui)

```
mlsgui --env /path/to/site_env      # 또는 MLSGUI_ENV=..., 또는 바이너리 옆 env/
mlsweb --env /path/to/site_env      # RHEL 7 등 Tauri 창이 안 되는 곳: 출력된 http://127.0.0.1:PORT/#t=... 를 같은 머신 브라우저에서
```

CDL, TOP clock, rules 파일을 넣고 Analyze → target instance를 고르면 앞 / 뒤 latch가 추천됨 → analog 영역과 경계 net이 바로 갱신
→ 출력 디렉터리를 넣고 Generate. remote X / VNC에서 창이 비면 `WEBKIT_DISABLE_COMPOSITING_MODE=1`.
`mlsweb`은 127.0.0.1에서만 받고 터미널에만 출력되는 token(`#t=...`)이 없는 요청은 거부합니다.
자세히: [gui/README.md](gui/README.md), [amsplan/README.md](amsplan/README.md#mlsweb-브라우저-모드).

### 8. 문제 보고 (이슈)

GitHub에 접근할 수 없는 환경에서도 손으로 옮겨 적을 수 있게 이슈는 **20줄 이하**의 한 글자 키 형식
(`T` 도구와 증상, `C` 명령, `G` 실제 결과, `W` 기대 결과, `N` 합성 netlist ...)입니다.
형식과 예: [READ_THIS/issue-guide.md](READ_THIS/issue-guide.md) (GitHub "New issue" → "문제 보고" 양식도 같음).
사용자에게 묻는 것(정하지 않은 판정 기준, 고친 뒤 실제 회로에서 확인할 것)과 답 형식: [READ_THIS/user-queries.md](READ_THIS/user-queries.md).

## 탐지 규칙과 한계

모든 판정은 CDL 토폴로지만으로 합니다 (시뮬레이션 없음). 판정 규칙은 R1~R8뿐이고 이름이나 소자 크기로 추측하는 규칙은 없습니다.
**실제 칩 netlist로 확인한 항목은 없습니다.** 근거 표시: `테스트` = 저장소 자동 테스트(이름 표시), `합성` = 작은 합성
netlist로 직접 확인, `코드` = 코드만 읽고 판단.

### 규칙 (R1~R8)

| 규칙 | 내용 |
| --- | --- |
| R1 읽기 | 원래 이름(net을 만든 곳의 이름: TOP의 port와 net, cell 안에서 만든 net, `.GLOBAL`)이 `supply =`(기본 `V.*`)에 맞는 net과 node `0`은 예외 없이 supply. cell port 이름은 따지지 않음 (`--hier`는 모든 instance에서 supply에 연결된 port만 supply). P / N은 `nmos` / `pmos` 규칙으로만 정함. 정의 없는 cell, 규칙에 맞지 않는 MOS model은 분석 전에 멈추고 물음. 10T 이상 저항은 항상 open (묻지 않음). 정의 없는 cell은 사용자가 `cell` 규칙(boolean 식 / open / short)으로 씀. TOP port는 외부 입력 |
| R2 rail | `rail_high` / `rail_low`가 원래 이름에 맞으면 그 값 (사용자 지정 우선, 둘 다 맞으면 값 모름). 그 밖에는 PMOS bulk에만 쓰이면 high, NMOS bulk에만 쓰이면 low, 둘 다이면 값 모름. bulk에 없으면 PMOS source / drain에만 쓰이면 high, NMOS에만 쓰이면 low, 둘 다이거나 gate에만 쓰이면 값 모름 (channel 양 끝이 모두 supply인 clamp / power switch는 세지 않음). `--hier`도 전체 netlist 기준 같은 값. 값 모름 supply가 gate / source / drain에 닿는 MOS는 X로 읽고 그 supply를 경고 한 줄(`supply net(s) are used by MOS, but neither their MOS bulks nor their MOS sources say ...`)에 나열. bias / 기준 전압이면 `rail_high` / `rail_low`로 지정 (도구가 추측하지 않음) |
| R3 소자 | 모든 MOS는 같은 세기의 switch (W / L / 배수 등 크기는 쓰지 않음). 10T 미만 저항은 도선, capacitor는 무시. 값은 0 / 1 / X / Z, 서로 다른 값이 싸우면 X (어느 쪽이 이기는지 정하지 않음). 완전한 static gate 출력에서 나가는 pass 소자는 그 출력에서 끊음 |
| R4 loop | net graph의 SCC가 loop. 짝수 cycle이 있으면 저장 후보. 홀수 loop가 clock 없이 돌거나 clock을 넣어도 안정되지 않으면 발진기: 경고만 하고 root로 쓰지 않음 (그 net을 `--clock`에 주면 root). clock이 들어가고 안정되는 홀수 loop(스스로 reset)는 clock을 위상 모름으로 넘김(`self_timed_loop`). 예외(recall 우선): pulsefind는 TOP clock이 닿지 않는 자유 발진기를 `FREEOSCk` root로 쓰고 그 latch에 `free_oscillator` review 코드를 붙임 |
| R5 clock | `--clock`에서 시작. gate / loop마다 한 root의 clock 입력을 함께 움직이고 나머지 입력을 가능한 모든 값으로 고정했을 때 출력이 0과 1을 오가면 그 root의 clock. 입력이 그 root의 clock뿐이면(아래 `src`) X(싸움, 발진)도 오가는 것으로 봄. clock은 저장 구조에서도 멈추지 않음. `--clock` net은 다른 clock이 같은 net을 구동해도(양방향 pad) 그 root로 고정. source / drain: 위상을 아는 한 root의 clock이 MOS의 source / drain 한쪽에 있으면 다른 쪽 net도 같은 위상의 clock (gate 값 무관, 위 평가가 clock을 주지 못한 net에만; supply, root, loop net, R3이 끊은 static gate 출력 쪽으로는 아님) |
| R6 latch | clock이 들어가는 저장 후보 loop가 latch이고 그 clock이 ctrl. loop는 들어오는 clock(같은 loop의 다른 부분에서 오는 것 포함)을 0과 1로 고정했을 때 남는 loop로 더 나눔 (홀수로 남는 부분은 그 안에서 만든 clock을 하나씩 고정해 남는 짝수 loop) (위상 모르는 clock은 inverter / buffer로만 이어진 것끼리 함께 고정). 예외: 입력이 한 root의 clock뿐이고 출력이 같은 주기로 따라가면 pass 단(level shifter, SR pulse 생성기)이라 latch가 아니고 clock이 지나감. 2주기 이상으로 반복하면(주기 무관, FIFO pointer ring 포함) 분주기: latch이면서 새 root `DIVn`. data = clock 아닌 입력, 없으면 ctrl을 구동하는 gate의 clock 아닌 입력. loop 없는 node가 한 clock 위상에서 떠 있고 다른 위상에서 data를 따르면 동적 latch |
| R7 pulse (pulsefind) | 극성이 다른 경로가 다시 만나는 곳(reconvergence), 스스로 reset하는 홀수 loop(one-shot). latch를 제어할 때만 보고 |
| R8 판정 불가 | 입력 14개 초과 CCC(표를 만들지 않음), 고정 입력 12개 초과 또는 net 64개 초과 loop, black box, X 소자: clock은 위상 모름으로 통과, latch에는 review 코드. X 소자(값 모름 supply가 gate에 닿는 MOS)가 있는 CCC에서는 출력이 0 / 1과 X 사이로 바뀌는 것도 연결로 봄 (그 소자를 지나는 loop가 사라지지 않게, `unknown_rail`) |

**`src`("한 root의 clock뿐")**: clock마다 root에서 오는 길에 다른 입력(enable, data)이 처음 섞인 net을 기억합니다 (섞인 적이
없으면 root). 입력의 `src`가 모두 같으면 "clock뿐"입니다. 그래서 gated clock `NAND(CK, EN)`과 그 반전이 들어가는 level shifter는
pass이고, `NAND(CK, D)` / `NAND(CK, !D)`로 set / reset하는 gated D latch는 `src`가 달라 latch입니다. root가 여럿인 clock
(CK / DIV mux 출력)도 같습니다. `--hier`는 cell 경계에서 `src`를 넘겨 flat과 같게 판정합니다
(테스트 `pulse_gated_set_reset`, `level_shifter_passes_clock`, redteam `clock_path_family_*`).

### review 코드 (저신뢰 후보)

확정할 수 없는 구조라도 clock이 닿으면 버리지 않고 latch 레코드로 내며 `review`에 이유를 붙입니다.

| 코드 | 대상 | 근거 |
| --- | --- | --- |
| `self_timed_loop` | clock이 들어가는 홀수 loop(스스로 reset하는 sense amp, one-shot) 안의 latch. 그 loop net은 위상 모름으로 clock을 넘김(pulse는 unit delay로 보이지 않음) | 테스트 `self_resetting_sense_amp_keeps_its_clock`, 합성 DDR3 `SAFFSR` |
| `undecided_loop` | R8로 시뮬레이션하지 않은 loop (넓은 pass mux가 latch와 한 CCC, 고정 입력이 많은 loop). class `ClockedOther`, 위상 모름 | 테스트 `wide_loop_is_a_latch_for_review`, redteam `mux16_into_latch` |
| `opaque_ccc` | 표가 없는 CCC 안의 cross-coupled 쌍에 clock gate 소자가 붙음 (구조로만 찾음) | redteam `blsa_8cells`, `lio_shared_4sa` |
| `dynamic_storage` | 되먹임 없이 charge로 값을 갖는 동적 latch (TG / C2MOS, TSPC 단) | redteam `tspc_divider` |
| `samples_clock` | data 입력이 다른 root의 clock (위상 검출기, CDC) | 테스트 `clock_as_latch_data` |
| `unknown_rail` | storage의 CCC에 X 소자(값 모름 supply가 gate에 닿는 MOS). `rail_high` / `rail_low`로 값을 주면 없어짐 | 테스트 `comparator_with_gate_only_reference` |
| `blackbox_clock` | ctrl이 clock 입력 있는 black box의 구동원 없는 출력(`BBOX_<net>` root). 진짜 clock이면 그 net을 `--clock`에 주는 것이 정확함 | redteam `blackboxed_pll` |

pulsefind는 `from_data_net`, `size_limited`, `unclassified_odd_loop`, `free_oscillator`, `possible_glitch`, `ctrl_in_own_loop`를 더합니다
([pulsefind/README.md](pulsefind/README.md)). 크기 비교 / capacitor / 샘플링 규칙을 없애면서 `keeper_half_latch`, `ac_coupled_clock`,
`dynamic_ctrl`, `sampled_loop`, `undetermined_loop`는 없앴습니다.

### 찾지 않음 (설계상)

| 회로 | 결과 | 근거 |
| --- | --- | --- |
| clock이 들어가지 않는 bistable (NAND / NOR SR latch, cross-coupled inverter, clock 없는 level shifter) | 찾지 않음. latchfind `--all`일 때만 `UnclockedBistable`. `--hier --all`은 clock이 닿지 않는 cell을 분석하지 않아 flat보다 적음 | 테스트 `sr_latch_unclocked` |
| level shifter와 latch의 구별 | 하지 않음. clock이 입력으로만 들어가는 LS는 R6 예외로 pass, 그 밖은 latch 후보 (위상 모름) | 테스트 `level_shifter_is_transparent_for_clock`, `level_shifter_passes_clock` |
| clock / pulse가 아닌 신호(정적 enable, mode pin)로만 열리고 닫히는 latch | 찾지 않음 | 코드 |
| 같은 root의 clock이 data와 ctrl에 함께 들어가는 위상 검출기 | 같이 움직이므로 출력이 일정: 출력은 clock이 아니고 loop는 `ClockedOther` | 테스트 `clock_as_latch_data` |
| latch D 입력에만 닿는 pulse | pulsefind 기본 출력에 없음 (`--all-findings`) | 코드 (`summary::ctrl_reach`) |
| `blackbox =` cell 안 | 분석하지 않음. clock 입력이 있으면 구동원 없는 출력이 `BBOX_<net>` root (`blackbox_clock`) | redteam `blackboxed_pll` / `blackboxed_pll_declared` |
| 발진기(ring, VCO)가 만드는 clock | R4: root로 쓰지 않고 경고에 나열, `--clock`에 주면 찾음. clock 입력만 있는 loop가 발진하면(CK로 켜지는 burst ring) X로 보아 CK가 위상 모름으로 지나감. pulsefind flat은 TOP clock이 닿지 않는 발진기를 `FREEOSCk` root로 씀 | 테스트 `pll_generated_clock`, `free_oscillator_is_listed`, redteam `burst_ring_big_cell` |
| `--hier`에서 clock이 닿지 않는 cell | 분석하지 않음 (그 안의 latch, data pulse, 발진기 모두 없음) | 코드 |

### 찾을 수 없음 (규칙상 한계)

| 회로 | 결과 | 근거 |
| --- | --- | --- |
| 크기(ratio)로 동작하는 회로: keeper를 이기는 write, ratioed one-shot, Schmitt trigger | 싸움은 X(R3). latch는 찾지만 위상(`transparent_when`)은 모름. ratio로 pulse를 만드는 one-shot은 pulse가 나오지 않지만 `ODDLOOPk` root(`unclassified_odd_loop`)로 뒤 latch를 후보로 냄(2026-12-07부터). 지연 경로의 Schmitt는 극성을 몰라 pulse로 보지 않음 (latch는 CK의 latch로 찾음) | redteam `bus_holder`, `gio_bus_keeper`, `oneshot_xor_reset`, `schmitt_delay_chop`, 테스트 `jam_latch_without_sizes` |
| capacitor 결합 (AC coupling, RC 미분기 pulse) | capacitor 무시(R3): pulse를 찾지 못하고 그 latch도 놓침 | redteam `rc_differentiator` |
| gate에만 쓰인 supply (VBIAS / VREF / VCTRL), bulk 없이 PMOS와 NMOS source에 모두 쓰인 supply | R2: 값 모름. 그 MOS는 X라 지나는 clock / pulse가 멈추거나 위상 모름. clock / pulse / latch 결과가 그 값에 달린 supply만 `[rail]` 줄에 나열 (`rail_high` / `rail_low`로 지정, 아래 참고). 그 소자를 지나는 loop는 `unknown_rail` latch 후보로 남음 (2026-12-05) | redteam `diff_receiver`, `diff_ring_vco` (`cml_divider`는 2026-12-05부터, `dcc_integrator`는 2026-12-08부터 통과: clock이 들어가고 안정되는 홀수 loop가 clock을 위상 모름으로 넘김) |
| 원래 이름이 `supply =`에 맞는 신호 (`VCTRL`, cell 안에서 만든 `vn`) | 예외 없이 supply라 그 net을 지나는 clock / data는 끊김. cell port 이름(`VOUT`)만 맞는 net은 원래 이름(`dq`)을 따라 신호 | redteam `lowercase_v_internal`, `port_named_vout`(통과) |
| 원래 이름이 `supply =`에 맞지 않는 ground / power (TOP `GND`가 cell port `VSS`에 연결) | 신호로 읽음. bulk에 쓰이면 경고에 나오므로 `supply =`에 추가 | redteam `ground_named_gnd` |
| 입력 14개 초과 CCC (넓은 pass mux, bit line에 cell이 여러 개 붙은 sense amp) | R8: loop를 시뮬레이션하지 않음. cross-coupled 쌍은 `opaque_ccc`, loop는 `undecided_loop` 후보. 쌍이 아닌 저장 구조는 놓침 | redteam `mux16_into_latch`, `blsa_8cells` |
| 256 주기 안에 상태가 반복되지 않는 loop, reset 하나를 푸는 것보다 복잡한 순서로만 움직이는 loop, 시뮬레이션 총량(모든 고정 입력 조합 x 시작 상태 x 주기)이 반주기 2^20을 넘는 loop | 분주기(새 root)로 보지 않음. 256 주기 / 2^20 한도에 걸린 loop는 입력과 상관없이 출력이 위상 모름으로 clock을 이어받고 `undecided_loop` 후보 (2026-12-07부터. 전에는 입력이 clock뿐이 아니면 clock이 멈춤). reset 순서 문제는 그대로 분주기로 못 봄 | 테스트 `long_period_loop_keeps_its_clock`, 코드 (`simulate_loop`) |
| pulse 폭 | ps가 아니라 단(stage) 수 | pulsefind README |
| side 입력 6개 초과, side logic CCC 입력 4개 초과인 pulse 경로 | 열거하지 못하고 `size_limited`. 그 net에 clock이 없으면 `PULSEUk` 후보 root(2026-12-07부터) | pulsefind README |

### 찾지만 불확실

| 회로 | 결과 | 근거 |
| --- | --- | --- |
| clock 경로에 극성이 다른 입력에 따라 바뀌는 logic (XOR polarity select, 주파수 체배기, CK를 select로 쓰는 mux) | latch는 찾지만 class `ClockedOther`, `root` / `inverted` / `transparent_when`이 null | redteam `xor_polarity_select`, `frequency_doubler` |
| ctrl net에 root가 여럿 (CK / WCK mux) | `ClockedOther`, `root` / `inverted` null | 테스트 `latch_on_multi_root_ctrl` |
| 싸움이 있는 latch (jam latch, bus holder, level shifter 뒤 latch) | `ClockedOther`, 위상 모름 | 테스트 `jam_latch_on_cell_keeper`, `jam_latch_without_sizes` |
| set / reset이 clock이나 pulse로 gate된 SR latch (gated D latch) | `ClockedOther`. ctrl은 gate된 `SN` / `RN`, data는 gate NAND의 data 입력 | 테스트 `pulse_gated_set_reset` |
| 분주기 flop (D가 자기 QB), Johnson counter | 찾음. `divider: true`, loop가 `DIVn` root | 테스트 `flip_flop_divider_and_derived_clock`, redteam `johnson_quadrature` |
| FIFO pointer: 긴 Johnson counter, reset으로 한 단만 1인 one-hot ring | 찾음 (2026-12-07). 주기와 상관없이 분주기(`DIVn`)라 pointer 출력이 ctrl인 FIFO latch를 찾음. loop net이 64개 넘으면 전처럼 `undecided_loop`로 위상 모름 clock을 넘김 | 테스트 `pointer_rings_clock_their_fifo_latches` |
| `--hier`: clock이 닿는 loop가 소자 65,536개 초과 cell을 지남 | 펼치지 않고 stderr에 `boundary_loop` 메모. 그 loop의 latch를 놓칠 수 있음 | 코드 (`LOOP_OPEN_LIMIT`) |
| `--hier`: 소자 256개 초과 cell과 경계에서 clock이 걸린 CCC가 갈림 | 펼치지 않고 `boundary_ccc` 메모 | 코드 |
| 자식 cell 안에서 만든 root 이름 | `--hier`는 `XA/XB/DIV3`처럼 instance 경로가 붙어 flat과 다름 | latchfind README |

### 놓침 (확인된 버그, 수정 예정)

- 2026-12-15 성능 회귀(#96) 때문에 latch 분석을 2026-12-09 동작으로 되돌렸습니다. 그 뒤에 고쳤던 `--hier` 대 flat 차이
  (무작위 계층에서 flat만 찾는 latch)가 다시 있습니다. 자세한 목록은 `latchfind/README.md`의 `--hier` 절.
- `blackbox`로 둔 차동 수신기의 출력이 flop의 D(pass gate)로 다시 들어가고, 그 flop의 clock이 같은 출력에서 나오는 경우
  (DQS write leveling): black box 출력 net이 pass gate를 통해 홀수 loop에 묶여 `OSC`로 보이고, 그 net을 ctrl로 쓰는 latch를
  놓칩니다 (합성 DDR3 `blackbox = RXAMP`: latch 2개, flat과 `--hier` 모두). 수신기를 black box로 두지 않으면 찾습니다. 2026-12-08 확인.

### `--hier` 경계 검사 (분할 변형)

같은 트랜지스터를 다른 cell 경계로 다시 묶은 변형에서 `--hier`가 원래 netlist의 flat 결과와 같은지 검사합니다
(`redteam/src/split.rs`, `cargo run --release --bin split`). 경계 8가지: gate(CCC)마다, 트랜지스터마다, 저장 loop마다,
loop 안 gate까지 2단, CCC 반 나누기, 무작위 2단 3종. 대상은 redteam case, latchfind / pulsefind 테스트 netlist, clock 경로 계열
(`clockpath.cdl`: 차동 / 단일 clock, LS cell, 분주, LS inline, phase mux, ICG, 지연 pulse, gate 뒤 LS)입니다.
테스트 `hier_split_matches_full`은 3가지 경계(gate별, loop 2단, 무작위 1)를 매번 돌립니다.

2026-12-03 결과: 123개 원본 × 8 = 984회 (black box를 쓰는 `blackboxed_pll`, `blackboxed_pll_declared`는 다시 묶을 수 없어 뺌).
latch / data / ctrl / pulsefind latch가 flat과 다른 것은 10회(원본 7개)이고 남은 차이는 다음과 같습니다.

| 경우 | 결과 | 근거 |
| --- | --- | --- |
| 트랜지스터 하나씩 cell | jam latch의 data가 D 대신 stack 중간 node | 분할 `dev` (테스트 밖) |
| Johnson 분주기 출력 둘로 만든 pulse(`J0 & !J1`) | flat 결과부터 net 순서에 따라 바뀜 (DIV root의 위상 기준 net) | 테스트 (`quadrature_pulse`) |
| clock 없는 ring을 트랜지스터 하나씩 cell로 나눔 (pulsefind) | `--hier --hier-open-all`이 그 ring(`FREEOSCk`)과 그 latch를 못 찾음. gate 단위 이상으로 묶으면 찾음 | 분할 `dev` (`ring11_free`, `ring_big_delay_cell`, `t_cone_loops`) |
| latch의 `out` | 출력을 읽는 gate가 형제 cell 안이면 `out`이 그 cell의 출력 port net (flat은 cell 안의 net). 약 80회 | 분할 (테스트는 `out`을 비교하지 않음) |

### CDL 읽기 (netlist 문법)

latchfind / pulsefind / amsplan은 같은 reader(`latchfind/src/cdl.rs`)를 씁니다. 같은 회로를 다른 문법으로 쓴 파일들이 기준 파일과
같은 latch 목록을 내는지 flat과 `--hier` 모두 검사합니다 (테스트 `same_circuit_in_other_syntax`, `tests/netlists/dialect/`).
자세한 문법: [latchfind/README.md](latchfind/README.md#netlist-문법).

| 문법 | 결과 | 근거 |
| --- | --- | --- |
| `+` 이어지는 줄(사이에 주석 / 빈 줄), `*` / `$` 주석(`$[pch]`, `$X=`), 탭, 대소문자 섞인 지시어, `.ENDS 이름`, `.END`, CRLF, UTF-8 BOM | 정상 | 테스트 `same_circuit_in_other_syntax` |
| 이름 안의 `$` (`net$1`), `/INV`(`/`와 master를 붙여 씀), `$PINS`(pin 이름으로 연결) | 정상 | 같은 테스트 (`names.cdl`, `pins.cdl`) |
| `W='2*wp'`, `W=wp`, `W={k*wn}`, `W = 1u`, `.PARAM`, subckt parameter 기본값 | 계산함. 크기는 판정에 쓰지 않고(R3) 저항의 10T 판정과 amsplan 출력에만 씀 | 같은 테스트 (`params.cdl`), 단위 테스트 `numbers_and_expressions` |
| 노드 `0` | ground (global, supply) | 같은 테스트 (`ground.cdl`) |
| supply가 아닌 `.GLOBAL` net을 cell 안에서 port 없이 씀 (global clock) | 계층을 따라 port로 넘김 (`--hier`도 이어짐) | 테스트 `global_clock_inside_cells` |
| 10T 이상 저항, 저항 parameter(`R`, `Rt`, `res`, `resistance`)가 10T 이상인 `X` instance와 `Rt` strap | 항상 open (pin 수, cell 이름, master의 `cell` 규칙과 상관없이). 멈추지 않고 개수 경고 한 줄. 옛 `open_10t` / `short_10t` 규칙은 오류 | 단위 테스트 `resistor_of_10t_is_open`, 테스트 `elements_of_10t_are_always_open`, `same_circuit_in_other_syntax` (`open_res.cdl`) |
| `Rt` strap만으로 된 cell(EM / metal option)에 닫힌 strap이 여럿 (사슬, 독립 strap 두 개) | 모두 short. port 3개 이상을 한 net으로 묶게 되는 strap만 selector의 선택 안 된 입력으로 보고 open (`Rt`가 같아 정할 수 없으면 닫고 경고) | 테스트 `straps_and_clamps_on_clock_path` |
| MOS bulk인데 `supply =`에 맞지 않는 net (`GND`, shield / dummy supply) | 경고 한 줄 (bulk 개수 순 5개). 신호로 읽히므로 실제 supply면 그 위 gate가 rail을 잃고 clock이 조용히 멈춤 | 테스트 `bulk_net_outside_supply_rule_is_warned` |
| 한 cell에 clock buffer와 VDD-VSS 사이 큰 clamp NMOS | rail은 bulk로 먼저 정하므로(R2) 영향 없음 | 테스트 `straps_and_clamps_on_clock_path` |
| `X` 줄의 `M=` (병렬 instance) | 아래 MOS의 W에 곱해 기록 (판정에는 안 씀) | 단위 테스트 `instance_multiplier_scales_devices` |
| instance 줄 parameter (`XI1 a y INV WN=0.2u WP=0.35u`) | 값마다 변형을 만들지 않고 master 하나로 분석. 저항 parameter(`R=`, `Rt=`)는 instance 값을 읽음 | 테스트 `jam_latch_without_sizes` |
| 계산할 수 없는 parameter 값 | 경고 한 줄. 저항값이면 short (크기는 안 쓰므로 영향 없음) | 코드 |
| `D`, `Q`, `L`, `V`, `I`, `E`~`H` 등 다른 소자, `.LIB`, `.CONNECT` 등 지시어 | 읽지 않음. 종류별 개수와 예를 경고 (`.MODEL`, `.OPTION`, `.TEMP`, `.END`는 경고 없음) | 같은 테스트 (`ignored.cdl`) |
| 형식이 틀린 줄 (노드가 모자란 `M` / `R` / `C`, master 없는 `X`) | 건너뛰고 경고 | 단위 테스트 `unread_input_is_warned` |
| 정의 없는 master | 분석 전에 멈추고 목록 + 규칙 초안 ([위](#2-이름-규칙-파일---config----rules)) | 테스트 `custom_cells.rs` |
| 중첩 `.SUBCKT` 정의 | 지원하지 않음. 앞 subckt를 닫고 경고, 짝 없는 `.ENDS`도 경고 | 같은 테스트 |
| `.INCLUDE` 경로의 `$VAR` / `${VAR}` / `~` | 환경 변수로 펼침. 없는 변수는 경고하고 건너뜀 | 단위 테스트 `include_with_env_var` |
| net 이름 대소문자 (`VDD`와 `vdd`) | 다른 net (Virtuoso 회로도처럼 구분) | 코드 |
| iterated instance(`XI0<3:0>`), bus 반복(`<*2>A`), 간격 있는 bus(`A<0:6:2>`) | 펼치지 않음. pin 수가 안 맞으면 경고하고 black box | 코드 |
| amsplan의 `analog.cdl` 추출 | 주석 / `/INV` / `$PINS` / 대소문자 master / `.INCLUDE` / 비 UTF-8을 같은 규칙으로 처리 | 테스트 `cdlindex::dialect` |

이 점검은 합성 netlist로만 했습니다. 실제 netlist에서는 실행 시작의 `[netlist] warning:` 줄을 먼저 보세요.

### 성능 관련 (결과와 별개)

- 분주 cell(`DIV2`처럼 loop가 cell 안)로 이어진 카운터는 단마다 round 한 번입니다 (12단에서 11 round, 합성 확인).
- 같은 master가 instance마다 다른 clock 문맥을 받으면 문맥 수만큼 분석합니다 (stress의 decoder master 하나가 200 instance에 432 문맥).
- 층 하나는 펼칠 자식이 생길 때마다 통째로 다시 flatten / build합니다.
- pulsefind `--hier`: 펼친 cell 안의 flop 출력이나 pulse가 다음 cell로 clock을 넘기면, 예전에는 한 단마다 층 전체를 다시 펼쳐
  stress에서 같은 층을 24번 분석했습니다 (stress 99 s, stress x2 294 s). 2026-12-10부터 닫힌 자식이 출력을 넘긴 뒤에 펼칠 cell을
  정하고, 한 층에서 3번째 펼침부터는 clock이 닿는 작은 자식을 한 번에 펼칩니다 (층 크기 100만 소자까지). stress 28 s, stress x2 87 s,
  latch 집합은 같거나 몇 개 더 (합성 확인). latchfind도 flop 사슬에서 같은 모양(한 단마다 다시 펼침)이 합성 회로로 재현되지만,
  같은 방식으로 바꾸면 합성 칩에서 빨라지지 않고 결과 일부(review / data)가 바뀌어 그대로 둡니다.
- pulsefind `--data-budget`에 닿은 층은 data pulse가 빠질 수 있습니다 (`[pulsefind] warning:`).
- 실제 full chip의 시간 / RSS는 합성 netlist 측정에서 추정한 것입니다 ([latchfind/README.md](latchfind/README.md)).

## CI

`.github/workflows/ci.yml`은 `main` push와 모든 pull request에서 돌고, 같은 branch에 새 commit이 오면 이전 실행은 취소됩니다.

- **backend**: `gui/`를 뺀 모든 crate를 rustc 1.88.0으로 build + test (`ci/crates.sh backend`). debug assertion과 overflow 검사를
  켠 유일한 job이며 `opt-level=1`로 빌드합니다. `Cargo.toml`이 있는 새 crate는 자동 포함.
- **el8**: `rockylinux:8`(glibc 2.28)에서 모든 crate를 release로 build + test (`ci/crates.sh all release`), `gui/` fmt + clippy,
  Xvfb headless GUI smoke test, 바이너리와 `skill/`을 `mls-rhel8-x86_64` artifact로 (30일 보관).
- **el7**: CentOS 7.6.1810(glibc 2.17, gcc 4.8.5, vault.centos.org 7.6 저장소)에서 `gui/`를 뺀 crate를 release로 build + test,
  `GLIBC_2.17`보다 새 symbol이 없는지 검사, `mls-rhel7-x86_64` artifact. JavaScript action이 CentOS 7 컨테이너에서 돌지 않아
  host에서 `ci/el7.sh`가 `docker run`을 합니다.
- **release**: 세 job이 통과하면 두 패키지, `mls-source.tar.gz`, `mls-source-vendored.tar.gz`(`ci/vendor.sh`)를 GitHub Release로 올립니다. `main` push마다 `latest`를 다시 만들고,
  `v*` 태그 push(`git tag v0.2.0 && git push origin v0.2.0`)는 고정 release를 만듭니다. pull request에서는 돌지 않습니다.

backend job은 작은 합성 DDR3 칩으로 두 가지를 돌립니다: 정답 파일 비교(`check_truth.py --strict`)와 **실사용 입력 매트릭스**
(`latchfind/benches/usage_matrix.py`). 매트릭스는 사람이 실제로 주는 형태의 입력으로 latchfind / pulsefind를 돌려 결과가 서로
맞는지 봅니다: 소문자 / `[n]` / port를 지나는 경로 / cell 안 net 경로로 준 `--clock`, `--top`으로 준 하위 block과 full chip,
CRLF / BOM / tab / 소문자 netlist / 두 파일 / `.INCLUDE`, `--cache` 두 번, clock 경로 cell의 `blackbox`, flat과 `--hier`,
잘못된 입력 13가지(종료 코드와 메시지, panic 없음), 차동 쌍을 따로 준 경우의 hint. 새 이슈 유형은 여기에 한 줄씩 더합니다.
이어서 무작위 계층 900개에서 `--hier`가 flat이 찾은 storage를 모두 찾는지 봅니다(`latchfind/benches/hier_fuzz.py`). `hier_fuzz_known.txt`에
없는 새 차이가 생기면 실패합니다.
직접 돌리기: `python3 latchfind/benches/gen_ddr3.py --out /tmp/c --rows 64 --mat-bl 16 --mat-wl 64` 후
`python3 latchfind/benches/usage_matrix.py /tmp/c --latchfind latchfind/target/release/latchfind --pulsefind pulsefind/target/release/pulsefind`.

`dnf` / `yum`은 미러 오류에 대비해 3번까지 다시 시도하고, Rocky 8은 mirrorlist 대신 `dl.rockylinux.org`를 씁니다.
대상 머신에서 같은 스크립트를 직접 돌릴 수 있습니다: `ci/crates.sh all`, `ci/gui-smoke.sh gui/target/release/mlsgui`.
GitHub 없이 backend job 전체를 손으로 돌리려면 `ci/local-ci.sh` (`gui`를 붙이면 el8의 GUI 단계까지). 툴체인 버전과 패키지 이름은 `ci/env.sh`.
