# latchfind (가능성 검증 프로토타입)

트랜지스터 레벨 CDL netlist에서 토폴로지만으로 latch와 clock tree를 인식합니다.
시뮬레이션도 이름 *휴리스틱*도 쓰지 않습니다: 이름은 설정 파일(`src/config.rs`)에 사용자가
준 regex 규칙으로만 해석하고, TOP clock net은 `--clock`으로 넘깁니다.

```
cargo run -- tests/netlists/cells.cdl tests/netlists/t_pll_fb.cdl --top TOP --clock CK
cargo run -- tests/netlists/t_models.cdl --top TOP --config tests/netlists/rules.cfg --clock CK
cargo test
```

Rules 파일 (전체 일치 regex, 같은 키를 반복하면 누적; glob `SG_INV*`는 `SG_INV.*`로 씀):

```
supply = V.*                       # 생략하면 기본값
nmos   = nch_.*                    # MOS model 이름
pmos   = pch_.*
res    = rppoly.*|rm.*             # X 줄 저항 (정의 안 된 master)
cap    = cmim.*|cfmom.*            # X 줄 커패시터
std_cell.INV   = SG_INV.*|C_INV.*  # 종류별 standard gate (subckt 이름)
std_cell.NAND2 = SG_ND2.*
blackbox = ARRAY_.*|ANA_.*         # flatten하지 않음: cell array, analog macro
short:t1,t3 = RSW.*                # custom cell: 이 pin들을 한 net으로
cut      = DUMMY_.*                # custom cell: 연결 없음
switch   = EM.*                    # custom cell: R / Rt / res / resistance >= 10T open, 아니면 short
switch:1,3 = EMSEL.*               # ... 이 두 pin 사이 (이름 또는 1부터 센 위치)
open_10t  = FUSEBOX/R.*            # 10T 이상 소자: open (CELL/소자 이름)
short_10t = OPT/XR1                # ... short (처음 두 node를 한 net으로)
rail_high = VBN|VREF.*             # supply의 high / low를 직접 지정 (원래 이름). gate에만 쓰인 bias 등
rail_low  = VBBN                   # R2로 정하지 못하는 supply용. 둘 다 맞으면 값 모름
```

Custom cell 규칙(`short` / `cut` / `switch`)은 맞는 master의 모든 instance를 고정된 연결(short strap)로 바꾸거나
버립니다. 정의가 있어도 내용은 쓰지 않습니다 (`cdl::Library::apply_cells`). 자세한 뜻은 루트 README.

정의도 규칙도 없는 master가 top 아래에 남으면 실행은 분석 전에 멈추고(종료 코드 3) 목록과 규칙 파일 초안을
출력합니다 (`cdl::Library::undefined_masters`, `cdl::undefined_report`). `--check`는 그 목록만 출력하고,
`--allow-undefined`는 남은 것을 black box로 읽고 계속합니다.

Black box로 지정한 instance는 flatten하지 않습니다. 그 포트들은 influence-only 간선으로
hub에 묶입니다 (PLL 도달성은 통과하고, loop를 만들지 않으며, clock을 전파하지 않음).

P / N은 model 규칙(`nmos` / `pmos`)으로만 정합니다. 어느 규칙에도 맞지 않는 MOS model이 있으면 정의 없는 cell과
같이 분석 전에 멈추고 `# nmos = ..` / `# pmos = ..` 초안을 보여 줍니다 (`--allow-undefined`면 그 MOS는 on / off를 모르는
X 소자). 원래 이름(net을 만든 곳의 이름: TOP의 port와 net, cell 안에서 만든 net, `.GLOBAL`)이 `supply =` 규칙(기본 `V*`)에 맞는
net은 예외 없이 supply입니다 (구조를 보고 신호로 바꾸지 않음). cell port 이름은 따지지 않습니다: 부모의 `dq`가 cell port
`VOUT`에 연결되면 신호입니다 (`--hier`는 모든 instance에서 supply에 연결된 port만 supply로 봄). supply의
rail 값은 bulk로 정합니다: PMOS bulk에만 쓰이면 high, NMOS bulk에만 쓰이면 low, 둘 다이면 값 모름. 어느 bulk에도
쓰이지 않으면 source / drain으로 정합니다: PMOS에만 쓰이면 high, NMOS에만 쓰이면 low, 둘 다이거나 gate에만 쓰이면
값 모름 (channel 양 끝이 모두 supply인 clamp / power switch MOS는 세지 않음). `--hier`도 cell 밖 연결까지 합친 전체
netlist 기준으로 같은 값을 씁니다 (테스트 `rails_from_sources_without_bulk`). 값 모르는 supply가 gate / source / drain에 닿는 MOS는 X로 읽고, 그런 net은 실행 시작에 경고 한 줄로 나열합니다
(`[netlist] warning: N supply net(s) are used by MOS, but neither their MOS bulks nor their MOS sources say ...`, `--hier`는 `[hier] warning:`과
`master/net`). Standard cell instance는 종류와 함께 기록합니다.

Netlist 문법 (`src/cdl.rs`; 이전 circuit-kb 프로젝트의 SPICE 부분집합을 따름):

- `*`는 줄 전체 주석. `$`는 줄 처음이나 공백(또는 `,`) 뒤, 따옴표 밖에 있을 때만 줄 끝까지 주석입니다
  (`$[pch]`, `$X=..`, `$ 설명` 모두 주석). 이름 가운데의 `$`(`net$1`)는 이름의 일부입니다.
- `+`는 앞 줄에 이어지는 줄입니다. 사이에 주석 줄이나 빈 줄이 있어도 됩니다. 파일 첫 줄의 `+`는 버리고 경고합니다.
- `.SUBCKT` / `.ENDS` / `.GLOBAL` / `.PARAM`, 지시어와 소자 문자는 대소문자 무관. subckt 이름은 대소문자를 구분하되,
  정의되지 않은 master가 다른 대소문자로 하나만 정의돼 있으면 그것을 쓰고 경고합니다. net 이름은 대소문자를 구분합니다.
- `X` 줄의 master: `/` 뒤(`/ INV`, `/INV`) 또는 마지막 토큰. `$PINS pin=net ...`이 있으면 pin 이름으로 연결합니다
  (빠진 port는 열린 net, 없는 pin 이름은 경고).
- 크기: `M` 줄의 `W`, `L`, `M`(병렬 개수), `X` 줄의 `M=`을 읽어 기록하지만 **판정에는 쓰지 않습니다** (모든 MOS는 같은
  세기). 값은 접미사 있는 숫자(`1u`, `0.5um`, `2MEG`, `1e-6`)나 식(`W='2*wp'`, `W={k*wn}`, `max(..)`)이고, `.PARAM` 값과
  subckt parameter 기본값(`.SUBCKT INV a y wp=1u`, `PARAM: wp=1u`)으로 계산합니다. 계산한 값을 쓰는 곳은 저항값(10T 판정,
  `switch` 규칙)과 amsplan 출력입니다. instance 줄의 크기 parameter로 변형을 만들지 않습니다 (master 하나로 분석).
  계산할 수 없는 값은 경고하고, 저항값이면 short로 읽습니다. `=` 앞뒤의 공백(`W = 1u`)도 됩니다.
- 노드 `0`은 SPICE ground입니다: 모든 층에서 같은 net이고 supply로 봅니다.
- `.GLOBAL` net 중 supply 이름이 아닌 것(global clock 등)을 subckt 안에서 port 없이 쓰면, 그 net을 그 subckt와
  위의 모든 subckt에 port로 덧붙여 계층을 따라 넘깁니다 (연결은 같음; `--hier`도 연결이 끊기지 않음; 경고로 알림).
- `.INCLUDE` / `.INC`: 포함한 파일 기준 상대 경로, 따옴표 있어도 됨, `$VAR` / `${VAR}` / `~` 펼침. UTF-8 BOM, CRLF 줄 끝 처리.
- 읽지 않는 것은 종류별로 한 줄씩 경고합니다(조용히 버리지 않음): `D`, `Q`, `L`, `V`, `I`, `E`~`H` 같은 다른 소자,
  `.MODEL` / `.OPTION` / `.TEMP` / `.END` 외의 지시어(`.LIB`, `.CONNECT` 등), 형식이 틀린 줄(건너뜀),
  열린 subckt 없이 나온 `.ENDS`(중첩 `.SUBCKT` 정의는 지원하지 않음), 안이 빈 subckt의 instance.
- Bus 포트 `A<3:0>`는 순서대로 비트 `A<3> .. A<0>`로 펼칩니다 (instance 노드 목록에서도).
- `Rt=`가 있는 `X` 줄은 instance가 아니라 metal strap / EM 저항입니다: `Rt >= 10T`이면 open,
  그보다 작으면 short이고 두 net이 합쳐집니다 (다른 이름 표기도 이름으로 계속 찾을 수 있음).
  `Rt` strap만으로 된 subckt(EM / metal option cell)는 닫힌 strap을 모두 short로 둡니다. 예외는 selector뿐입니다:
  `Rt`가 작은 strap부터 이어 가다가 cell의 port 3개 이상을 한 net으로 묶게 되는 strap은 선택되지 않은 입력으로 보고
  open으로 둡니다 (`I1-O Rt=0.1`, `I2-O Rt=1k`이면 `I1-O`만). 이미 묶인 strap과 `Rt`가 같아 순서를 정할 수 없으면
  닫힌 채로 두고 경고합니다. **이전에는** cell마다 가장 작은 strap 하나만 남겨, 내부 node를 지나는 strap 사슬
  (`A-M`, `M-B`)이나 한 cell 안의 독립 strap 두 개(`A-B`, `C-D`)가 끊겼습니다 (그 길의 clock과 latch를 놓침).
  일반 `R` 소자는 유한 저항으로 남습니다. 단 저항값이 10T 이상인 소자는 open인지 short인지 도구가 정하지 않습니다:
  `R` 줄의 값(`R1 a b 10T`, `R=1e13`, 모델 이름 뒤의 값, 식 `'2*rbig'`)과, 저항 같은 parameter
  (`R`, `Rt`, `res`, `resistance`, 대소문자 무관)가 붙은 `X` 줄입니다. `X` 줄은 pin 수와 cell 이름을 보지 않습니다
  (metal option cell `XEM a b EMSW R=10T`, pin 3개 selector `XEM a b c EMSEL Rt=20T`). 10T 미만이면 그 `X` 줄은
  보통 instance입니다 (pin 2~3개의 `Rt=` 줄은 위의 strap). 10T 이상인 `X` instance는 master의 cell 규칙이
  정하고, 그 밖의 소자(`Rt` strap 포함)는 `open_10t` / `short_10t = CELL/소자` 규칙(CELL은 그 줄이 있는 subckt,
  밖이면 `(top)`)이 정합니다. 규칙 없는 소자가 남으면 정의 없는 cell처럼 분석 전에 멈추고 목록과 초안을 보여 줍니다
  (`--allow-undefined`면 open으로 읽고 경고).
- drain == source인 MOS는 MOS 커패시터입니다 (gate-drain 사이 cap으로 기록).
- MOS bulk로 쓰였는데 `supply =` 규칙에 맞지 않는 net은 경고 한 줄로 알립니다 (개수가 많은 것부터 5개). 그런 net은
  신호로 읽히므로, 규칙 밖 이름의 supply(`GND`, shield / dummy supply 등)가 있으면 그 위의 gate가 rail을 잃고 clock이
  조용히 멈춥니다. 경고에 나온 이름이 supply이면 `supply =`에 추가하십시오. 구조만 봅니다(bulk 단자를 port를 따라 올라감).
- `X` 줄이라도 노드가 정확히 4개이고 master가 정의된 subckt가 아니면서 `nmos` / `pmos` 규칙 중 하나에만
  맞으면 MOS로 읽습니다 (`XM1 d g s b pmos_model l=.. nfin=..`, nettran 형식; `M` 줄과 같이 W / L / `M=` 처리,
  d == s면 MOS 커패시터). 이름 규칙만으로 정하며 `XM` 같은 접두는 보지 않습니다. 같은 이름의 subckt가
  있으면(대소문자 무관) 그 subckt를 펼칩니다. 규칙에 맞는데 노드 수가 4가 아니면 경고를 남기고 instance로 둡니다.
- 같은 방식으로 `res` / `cap` 규칙에 맞는 `X` 줄(노드 2개, 또는 3번째가 substrate인 3개, 위치로 연결)은 앞의 두
  노드 사이 저항 / 커패시터입니다 (`XR1 a b rppoly l=..`). 규칙이 없으면 정의 없는 master로 목록에 올라 실행이
  멈춥니다 (위). 한 master가 여러 규칙에 맞으면 경고하고 instance로 둡니다.
- 커패시터는 읽어서 기록하지만 판정에는 쓰지 않습니다 (AC 결합 pulse는 찾지 않음).

처리 단계 (규칙 R1~R8은 저장소 README "탐지 규칙과 한계"; `src/circuit.rs`, `src/analysis.rs`의 모듈 문서):

1. 읽기(R1)와 rail 값(R2): 위.
2. Channel-connected component(CCC)와 switch-level 평가(R3): 모든 MOS와 10T 미만 저항은 같은 세기의 switch이고,
   서로 다른 값이 싸우면 X입니다. 값은 0 / 1 / X / Z.
3. CCC별 진리표(입력 14개까지) -> 부호 있는 net 그래프 (pos / neg / binate / opaque). 입력이 바뀔 때 출력이 0과 1
   사이로 바뀌면 연결(출력이 Z로 바뀌는 것도 약한 연결). X 소자(값 모름 supply가 gate에 닿는 MOS)가 있는 CCC에서는 0 / 1과
   X 사이로 바뀌는 것도 연결로 봅니다(R8): 그렇지 않으면 그 소자를 지나는 loop가 통째로 사라집니다.
4. Loop(R4): net 그래프의 SCC. cycle parity로 짝수(저장 후보) / 홀수 / 혼합을 표시하고, 저장 후보는 clock 위상별로
   나눈 core로 latch 여부를 봅니다. Core 나누기: loop에 들어오는 clock을 한 묶음씩 0과 1로 고정하고, 어느 쪽에서든 남는
   loop를 같은 방법으로 다시 나눕니다. 이때 들어오는 clock에는 같은 loop의 다른 부분에서 오는 clock도 들어갑니다(스스로
   clock을 끄는 counter처럼 clock이 loop 안에서 만들어지는 경우). 위상을 아는 clock은 root 위상대로 함께, 위상을 모르는
   clock은 inverter / buffer로만 이어진 같은 net에서 온 것끼리(CK와 flop 안에서 만든 반전) 함께 고정하므로 불가능한 값
   조합은 쓰지 않습니다. 어떤 clock으로도 더 나뉘지 않는 loop가 core입니다.
5. Clock 전파(R5): TOP clock에서 root + phase와 함께 (TOP clock net 자체는 출력 driver 등 다른 clock이 구동해도 그 root로 고정). 각 CCC에서 같은 root의 phase를 아는 clock은 모두 함께 바뀌고
   (CK와 CKB), 다른 입력은 모든 값을 가집니다 (inverter로 만든 EN/ENB 쌍은 상보 관계 유지). 어떤 입력 값에서 root 0과
   1일 때 다른 값으로 구동되는 출력은 clock입니다. 입력이 모두 한 `src`의 clock이면 X도 오가는 것으로 봅니다.
   clock마다 `src`(root에서 오는 길에 다른 입력이 처음 섞인 net)를 함께 넘깁니다. Precharge / domino 노드처럼 떠
   있을 수 있는 clock net은 `dynamic`으로 표시합니다.
6. Loop 시뮬레이션(R5 / R6): clock이 들어가는 loop마다 root별로 그 clock 입력을 함께 12주기 움직이고, 나머지 입력은
   모든 값(12개까지), 초기값은 모두 0과 모두 1에서 돌립니다. 마지막 8주기에서 loop net이 반주기마다 바뀌면 clock을
   따라감, 2 / 3 / 4 주기마다 반복하면 분주기(`DIVn` root), X나 불규칙 / 안정되지 않음은 입력이 clock뿐일 때만 따라감
   (위상 모름)입니다. 입력이 clock뿐이고 따라가면 pass 단(LS)이라 저장이 아니며 clock이 지나갑니다. 안정되지 않는 loop는
   발진기로 경고합니다(R4, root로 쓰지 않음). 시뮬레이션하지 못하는 loop(R8)는 들어오는 root를 위상 모름으로 넘기고
   `undecided_loop`입니다.
7. Latch 분류(R6): 저장 core에 clock이 들어가면 latch. data가 한 위상에서 저장 net을 정하고 다른 위상에서 loop가
   닫히면 `TransparentLatch`(transparent 위상 포함), 그 밖은 `ClockedOther`, clock이 없으면 `UnclockedBistable`.
8. 동적 latch (`Report::dyn_latches`): loop가 없는 CCC 출력 중, 한 clock phase에서는 모든
   data 값에 대해 떠 있고(hold) 다른 phase에서는 data를 따라가는 net입니다 (동적 TG / C2MOS
   latch, TSPC). Precharge된 입력은 clock만으로 상수가 되면 phase마다 대입합니다. latch 목록에
   `class: "DynamicLatch"`로 나옵니다.

엔진 메모:

- Static driver 절단: 완전한 static gate(INV, NAND, AOI, ...)의 출력에서 나가는 pass 소자는
  CCC를 합치지 않습니다; driver가 먼 쪽 CCC의 source 역할을 합니다 (단방향 가정). 이것이 없으면
  여러 TG latch를 구동하는 driver 하나가 그 latch들을 한 CCC로 합쳐 버렸습니다.
- CCC 모양 cache: 진리표는 고유한 CCC 모양마다 한 번만 계산합니다; `--cache FILE`로 실행 간에
  보관합니다. `--cone`이면 `FILE.cone`에 cell별 loop 요약도 subtree 내용 hash를 키로 보관해서,
  바뀐 cell과 그 상위 cell만 다시 요약합니다. parse/flatten/build/analyze는 매번 다시 돕니다:
  clock 전파는 cell 경계를 넘으므로 cell 하나만 바뀌어도 그 아래쪽 clock이 어디서든 바뀔 수
  있습니다 (이전 cone에서 시작하는 방식도 시험했지만, 처음 몇 라운드는 작아서 아낀 것이 없고
  instance가 하나 더 열리는 수정에서는 큰 라운드가 한 번 더 돌아 오히려 느렸습니다).
- Parse는 netlist를 약 1 MB 단위로 나눠 모든 core에서 token화하고 순서대로 합칩니다 (결과는
  순차 parse와 같음, `cdl::tests`).
- Loop 시뮬레이션은 loop마다 window clock 입력 값으로 memo합니다 (clock이 바뀐 loop만 다시 돌림).
- 출력: `--latches out.jsonl`은 clock되는 latch마다 레코드 하나를 줍니다: `ctrl` (net, root,
  inverted), `data`, `storage`, `out`, `class`, `transparent_when`, `samples_clock`, `divider`,
  `review`.
- `review`: 검토가 필요한 이유 코드 목록 (비어 있으면 확신). `undecided_loop` (R8: 시뮬레이션하지 않은 loop),
  `opaque_ccc` (표 없는 CCC 안의 cross-coupled 쌍, 구조로만 찾음), `dynamic_storage` (feedback 없는 charge 저장),
  `samples_clock` (data 입력이 다른 root의 clock), `unknown_rail` (storage의 CCC에 X 소자: 값 모름 supply가 gate에 닿는
  MOS), `blackbox_clock` (root `BBOX_<net>`: clock 입력이 있는 black box의
  구동원 없는 출력). pulsefind와 같은 코드를 씁니다. 자세한 기준은 저장소 README의 "탐지 규칙과 한계".

## `--cone`: clock cone만 flatten

clock tree와 거기 연결된 latch만 필요하므로, `--cone`은 clock이 닿는 instance만 펼칩니다
(`src/cone.rs`). 처음엔 TOP만 펼치고 모든 instance를 닫아 둔 채(port만 연결) build + analyze를
반복하면서, 닫힌 instance 중 다음에 해당하는 것을 엽니다.

- port가 clock-like net 또는 clock되는 latch의 storage net에 연결됨
- port가 clock 입력이 있는 CCC의 net이고, instance 안에서 그 port가 소자 channel에 닿음
  (CCC가 경계를 넘어 이어짐), 또는 그 net을 읽고 clock CCC의 입력을 구동함 (경계를 넘는 loop)
- TOP clock이 닿는(닫힌 cell은 요약으로 통과) 홀수 loop: 안에 홀수 loop(ring oscillator,
  self-reset one-shot)가 있는 cell, 그리고 보이는 회로의 홀수 loop 위에 있는 소자 256개 이하의
  작은 cell (여러 cell에 걸친 ring). loop 전체가 펼쳐져야 oscillator / one-shot root로 잡힙니다.

cell별 요약(`src/summary.rs`)은 master마다 한 번 만듭니다: 작은 cell은 통째로, 큰 cell은 자기
층만 펼치고 자식은 요약으로 대신합니다. 요약은 홀수 loop 여부, 작은 cell의 port 간 경로와 그
극성(반전 / 비반전), 그리고 port 간 도달 관계입니다. 짝수 loop(SR latch, level shifter)는 clock을
만들지 않으므로 열지 않습니다. 극성이 다른 입력에 따라 바뀌는 경로(XOR, sense amp의
equalizer)와 opaque CCC는 극성을 모르므로 loop 판정에서 뺍니다; 그렇지 않으면 sense amp마다
"홀수"로 보여 전부 열립니다. 그 대가로 XOR이나 opaque CCC로만 닫히는 ring은 보지 못합니다.
clock이 닿지 않는 oscillator(enable이 pin에서 오는 timer)는 열지 않습니다: latchfind는 TOP
clock에서 출발해 clock tree를 찾으므로 full flatten에서도 그런 ring은 root가 되지 않습니다
(pulsefind의 FREEOSC는 full flatten 결과에서 봐야 합니다).

pad의 직렬 저항 뒤가 바로 닫힌 cell이어도, 닫힌 instance의 port를 "읽는 쪽"으로 보아 TOP
clock이 저항 너머로 이어집니다.

이미 알려진 clock / storage net 이름에 붙은 하위 instance는 flatten 중에 바로 열고, 소자 256개
이하의 작은 subtree는 통째로 엽니다. 설정의 `open = REGEX`에 맞는 subckt는 항상 전부 펼칩니다
(PLL/DLL처럼 storage 뒤에서 clock을 만드는 블록). clock이 닿지 않는 logic은 parse만 하고 펼치지
않습니다. 시험 netlist 전부에서 full flatten과 같은 latch 목록이 나옵니다 (`tests/cone.rs`).

예: REG16 2,000개(DFF 32k) + clock과 무관한 NAND 200만 개 (약 880만 MOS)에서 full flatten
37.9 s, `--cone` 3.3 s (4회 반복, latch 64,000개, 결과 동일; 2026-11-30 측정, 4 core).

red-team 70개 사례 전부에서 `--cone`이 full flatten과 같은 latch를 찾습니다
(`redteam/tests/redteam.rs`의 `cone_matches_full`).

한계: 분석 자체는 incremental이 아님 (위 cache 항목), 큰 cell(소자 256개 초과)을 지나는 loop의
극성은 따라가지 않음 (`open =` 규칙 사용), CCC 진리표는 전수 계산 (입력 <= 14개),
loop 시뮬레이션은 고정 입력 <= 12개 / loop net <= 64개 (R8). MSRV 1.88; 의존성 하나 (`regex`, MSRV 1.65).

## `--hier`: subckt별 분석, instance마다 재사용 (full chip 권장)

`--cone`은 clock이 닿는 instance를 결국 펼칩니다. DRAM full chip은 같은 블록(mat, sense amp 열,
decoder)이 수없이 반복되고 clock(SAE 등)이 그 안까지 들어가므로, cone이 거의 전부를 펼쳐
flatten 크기만큼 메모리를 씁니다 (MOS 수억 개 규모에서 수십~100 GB 이상). `--hier`(`src/hier.rs`)는
펼치지 않습니다.

- 각 master를 **자기 층만** 만들고(자식은 닫힌 상자), 부모가 그 port에서 보는 clock(root, 위상,
  floating 여부)을 seed로 줍니다. 이 port별 clock 값이 "문맥"이고, (master, 문맥)마다 한 번만
  분석해 모든 instance가 결과를 같이 씁니다. 같은 root의 CK / CKB는 문맥 안에서 상관관계가
  유지됩니다.
- **graph는 port에서 끊기지 않습니다.** 아래로: 부모의 clock이 자식 port의 seed. 위로: 자식이
  port로 내보내는 clock(자식 안에서 만든 OSC / DIV root 포함)을 부모에 다시 seed하고, 바뀌는 것이
  없을 때까지 부모를 다시 분석합니다 (clock이 자식에서 나와 부모 logic을 지나 다른 자식으로
  들어가는 경우). 자기 출력이 되돌아온 값은 그 자식의 문맥에 넣지 않습니다.
  한 라운드 안에서 자식의 출력은 worklist로 바로 다음 자식에 전해집니다 (buffer cell 40단처럼 닫힌
  자식이 길게 이어진 clock 경로도 라운드 한 번에 끝까지 감; 전에는 라운드당 한 단, 16 라운드에서
  멈춰 그 뒤 latch를 놓쳤음). 라운드 한도는 64이고, 넘은 층은 `--timing` 없이도 이름과 함께 경고합니다.
- 경계를 넘는 구조는 작은 자식(소자 256개 이하)을 부모 층에 펼쳐서 봅니다: clock이 걸린
  pass-through cell(TG, pass gate), 경계에서 갈라진 CCC에 clock이 있음, clock이 닿는 loop가 자식을
  지남(요약의 port 간 도달 관계로 판단; clock이 구동하는 loop면 소자 65,536개까지), clock이 닿는
  loop의 window 입력 중 서로 상관될 수 있는 것(같은 net이나 같은 닫힌 cell에서 나옴: level shifter
  앞의 CK / CKB 인버터)을 구동하는 cell, port 두 개가 한 net에 묶인 cell (D=QB인 TSPC divider).
- 펼치지 않는 경계: net에 완전한 static gate 출력이 정확히 하나 있고(자식 요약의 `static_out`) 그 net의
  다른 channel 연결이 자식의 pass 입력(`pass_in`, TG 입력)뿐이며 이 층의 소자가 없으면, flat에서도
  그 pass 소자는 거기서 잘리므로 CCC가 갈라진 것으로 보지 않습니다 (gate cell → flop cell의 D).
  wide한 logic 층에서 수만 개를 펼치던 원인이었습니다.
- 펼쳐도 표를 만들 수 없는 CCC: 자식 요약에 channel group(자식 안의 net으로만 이어진 소자 묶음, 그 묶음이
  닿는 port, gate 입력 수)을 둡니다. 부모 층은 이 group들을 port net으로 이어 보고(전원과 완전한 static
  gate 출력에서는 잇지 않음, flat에서 거기서 잘릴 수 있으므로), 어느 부모에서도 합쳐질 수 없는 gate
  입력만 세어 14개를 넘으면 그 net은 flat에서도 opaque CCC 안에 있다고 봅니다 (bit line의 cell 512개,
  공통 SAP / SAN에 묶인 sense amp 열). 그런 net에서는 loop 구조를 끊고(flat에서 opaque CCC의 analog net과
  같게), 그 net을 지나는 loop 때문에 자식을 펼치지 않으며, 자식 문맥에도 그 port를 알려 줍니다 (TG 입력
  port는 제외: flop의 D가 그런 net이어도 flop은 그 net이 구동하는 것으로 분석). 같은 port 묶음을 가진
  group은 하나로 합쳐 요약이 커지지 않습니다.
- 펼친 뒤 다시 만든 층에서, 닫힌 채 남은 자식이 지난 패스에 준 clock은 이름으로 이어받고(첫
  라운드부터 다시 전파하지 않음), 같은 master의 다음 문맥은 앞 문맥에서 펼친 자식을 처음부터 펼칩니다.
- 자식 요약의 port 간 도달 관계는 극성을 정하지 못한 cell(모델 이름이 규칙에 안 맞고 혼자서는
  rail을 모르는 NAND2 등)에서 비어 있었습니다; 이제 그런 CCC는 모든 입력 → 모든 출력으로 봅니다
  (도달 관계는 극성과 무관). 이 때문에 그런 cell로 만든 SR loop / one-shot을 지나는 loop를 놓쳤습니다.
- 그보다 큰 자식이 그런 위치에 있으면 상자로 두고 stderr에 `boundary_ccc` / `boundary_loop`
  메모로 알립니다 (검토 대상).
- clock이 닿지 않는 자식(cell array, data path)은 아예 만들지 않습니다. 안에 홀수 loop가 있는
  자식은 clock이 logic을 거쳐 닿기만 해도 분석합니다 (enable이 clock에서 오는 timer).
- 따로 만든 층에서도 맞게 보도록 자식 요약에서 정보를 가져옵니다: port의 rail 값(극성 추론),
  자식 channel port가 구동하는 net(부모 pass 소자의 source).
- `--latches` 출력은 instance 트리를 따라가며 flat 이름으로 씁니다 (latch가 없는 subtree는 건너뜀).
  storage net이 port면 부모 쪽 reader의 출력도 `out`에 넣습니다.

flat과 다른 점: 자식 안에서 만든 root 이름에 instance 경로가 붙습니다 (`XA/XB/OSC3`; 번호는
층마다 매김). 아무것도 구동하지 않는 떠 있는 net이 TG로 들어가는 경우, flat은 그 net을 CCC에
넣지만 `--hier`는 자식 port를 외부 입력으로 봅니다.

검증 (2026-12-02): latchfind 시험 netlist 18개, red-team 68개 사례 전부에서 full flatten과 같은
latch 목록 (`tests/hier.rs`, `redteam/tests/redteam.rs`의 `hier_matches_full`), 그리고 full chip
모양 생성기의 작은 칩(`tests/netlists/t_chip_small.cdl`, latch 1,188개)에서 같은 목록
(`hier_matches_full_flatten_on_chip_shape`). 실제 칩 netlist로는 아직 돌려보지 않았습니다.

full chip 모양 생성기 `benches/gen_chip.py` (std cell, ICG, MUX, DIV2, pulse 생성기, ring osc, VREF
차동 수신기, 1T1C 배열 / sense amp / X decoder를 가진 mat, 변형 master, buffer cell 사슬, 소문자
`inv`와 `m=` 섞인 큰 flat logic 층; `--help`로 크기 조절):

```
python3 benches/gen_chip.py > chip.cdl                       # 기본: subckt 6,036, X 줄 10만 7천, flatten MOS 2억 2천만
python3 benches/gen_chip.py --flat-cells 8000 --variants 400 > chip2.cdl   # X 줄 90만, MOS 2억 3천만
latchfind chip.cdl --config chip.rules --clock CK --clock WCK --hier --latches out.jsonl --timing
```

| netlist | 이 변경 전 | 이 변경 후 |
| --- | --- | --- |
| `chip.cdl` (기본) | 26.3 s, peak 97 MB, latch 137,308 (수렴 실패 8층, latch 누락) | 3.8 s, peak 84 MB, latch 168,872 |
| `chip2.cdl` (X 줄 90만) | 281 s, peak 885 MB | 71 s, peak 436 MB, latch 562,680 |
| `--flat-cells 400000 --peri 20000 --variants 400` (logic 한 층 셀 5만, flop 2만 한 층) | (재지 않음) | 25 s, peak 223 MB, latch 288,548 |

`chip2.cdl`의 남은 시간은 닫힌 자식 10만 개짜리 logic 층들(층마다 3~4번 다시 펼침)입니다:
flatten 16.5 s, build 3.8 s, analyze 9.6 s, opens 16.1 s, children 12.0 s, finish 3.8 s.

측정 (반복이 많은 합성 DRAM형 계층 `TOP > A > B > C > D > SUB > MAT`, 4 core):

| flatten 크기 | `--cone` | `--hier` |
| --- | --- | --- |
| MOS 1,240만 | 110.5 s, peak RSS 10,989 MB | 0.3 s, peak RSS 14 MB (latch 목록 동일) |
| MOS 1억 7,200만 | (돌리지 않음) | 3.0 s, peak RSS 67 MB |
| 무작위 master 6,800개, MOS 210만 (반복 적음) | 20.0 s, 1,571 MB | 8.4 s, 428 MB |

다른 분석을 얹는 hook (`hier::LevelHook`, `Hier::run_hooked`; pulsefind `--hier`가 사용):
분석하는 층마다 파생 root(pulse 출력 등)를 받아 seed하고 다시 분석하며 (hook은 그 층의 파생 root를
뺀 분석 `search`와 넣은 분석 `rep`, data에서 만든 root 표시 `from_data`, 그리고 `ctrl_only()`면 latch
제어 입력으로 이어지는 net 표시 `ctrl`(`summary::ctrl_reach`; 자식에는 부모 쪽에서 제어 입력에 닿는 port를
문맥으로 넘김)을 받음), `OpenSmall`로 작은 자식을
더 펼칠 수 있습니다 (`Reconvergent`: clock이 두 갈래로 나뉘었다 다시 만나는 경로 위의 자식, `All`:
모든 작은 자식). root 이름은 라운드 사이에 이름으로 맞춥니다 (`analysis::root_index`).

메모리는 펼친 크기가 아니라 가장 큰 한 층 + master별 결과에 비례합니다. `--timing`은
`[hier]` 줄(분석한 (master, 문맥) 수, 가장 큰 층의 소자 / net 수, 펼친 작은 자식 수)을 출력합니다.
`--cache FILE`을 주면 cell 요약을 `FILE.cone`에 저장해 다음 실행에 재사용합니다.

### `--profile FILE`: 실제 netlist 모양을 숫자로 받아오기

`--hier`와 함께 쓰면 cell별 크기와 비용을 JSON 줄로 씁니다 (pulsefind `--hier`에도 같은 옵션).
**이름은 없습니다**: master는 정의 순서의 번호로만 나옵니다.

- `master` 줄 (subckt마다): port 수, 직접 소자 수, 자식 master 번호와 instance 수, subtree 소자 수,
  요약 크기(`reach` / `comb_reach` port 쌍 수, `paths`, `ctrl_in`, `osc`), 분석한 문맥 수와 그 시간
- `level` 줄 (분석한 (master, 문맥)마다): 깊이, 문맥(clock이 들어온 port 수, reach만 된 port 수),
  flatten 횟수, round 수, 수렴 여부, 마지막 build의 소자 / net / 닫힌 자식 / 펼친 자식 수, 자식 edge 수,
  latch 수, 단계별 자기 시간, 끝났을 때 RSS와 peak
- `run` 줄: 전체 합계

```
latchfind chip.cdl --config chip.rules --clock CK --hier --latches out.jsonl --timing --profile chip.profile
python3 benches/profile_report.py chip.profile        # 시간 / RSS가 몰린 층, 문맥이 많은 master, 크기 분포
```

실제 netlist 결과를 그대로 받을 수 없으므로, 이 파일(또는 `profile_report.py` 출력)을 받으면 같은 분포의
합성 netlist를 만들어 재현합니다. 계층 모양(자식 수, port 수)은 이름 없이도 드러나므로 공개해도 되는지
먼저 확인해 주십시오.

### 대형 peri 모양 stress (`benches/gen_stress.py`)

DRAM peri에서 흔한 구조를 한 층에 모은 생성기입니다: 직접 소자 2만 5천, 닫힌 자식 5,800개, 모든
입력이 모든 출력에 닿는 decoder 자식, 넓은 bus repeater, 분주 카운터(자식 cell 안 / 층에 직접 쓴 DFF +
INV), enable ring oscillator, TG clock mux, ICG, 여러 clock에 물린 같은 master(문맥 다수), 자기 자식을
가진 sub-block(8bit bus 40개 = 320 bit가 지나가는 DQ 블록 모양, `--mesh`면 parity tree로 모든 bit가
모든 bit에 닿음), 닫힌 채 남는 큰 블록. 각 크기는 옵션으로 바꿉니다 (`--help`).

크기를 하나씩 키운 측정 (2026-12-03, 이 컨테이너 4 core, release, latchfind `--hier`, #51 기준).
모두 크기에 거의 선형이었습니다:

| 바꾼 크기 | 시간, peak RSS |
| --- | --- |
| 기본 (PERI subtree 195만 소자) | 9.2 s, 355 MB |
| 닫힌 자식 2,900 → 23,200 | 9.4 → 11.7 s, 348 → 405 MB |
| 직접 소자 2.5만 → 20만 | 9.2 → 16.7 s, 355 → 482 MB |
| decoder 32x512 → 64x2048 (200개) | 9.2 → 38.7 s, 355 → 953 MB (출력 net 수에 비례) |
| bus 1,024 → 4,096 bit | 9.2 → 23.8 s, 355 → 516 MB |

초선형이었던 두 경우와 이 변경 후 (latch 결과는 main과 byte 단위로 같음; 여러 실행을 동시에 돌려 시간은
위 표보다 깁니다):

| netlist | main (#51) | 이 변경 후 |
| --- | --- | --- |
| `--mesh --sub-ports 8192 --sub 4` (port 1만 6천 개가 서로 모두 닿는 블록 4개) | 69~116 s, 3,474 MB | 17.6~19.6 s, 434~461 MB |
| 같은 netlist, pulsefind `--hier` | 280 s, 3,469 MB | 81 s, 461 MB |
| `--inline-cnt 8` (층에 직접 쓴 12단 카운터 8개) | 22.8 s | 13.7 s |
| 기본 | 13.4 s, 394 MB | 11.4 s, 397 MB |
| decoder 32x1024 | 24.1 s, 624 MB | 21.8 s, 637 MB |

고친 두 가지:

- **요약 port 쌍**: cell 요약의 `reach` / `comb_reach`를 (입력 port 집합, 출력 port 집합) 묶음으로
  저장합니다 (`summary::PortRel`). 모든 입력이 모든 출력에 닿는 블록이 port² 개 쌍이 아니라 묶음 하나가
  됩니다. 계산도 64개 port를 한 번에 따라가는 비트 병렬 방식입니다. 요약을 쓰는 곳(자식 edge, 열 loop
  판정, 제어 입력, latch `out`)은 묶음을 그대로 씁니다. `--cache`의 `.cone` 파일 형식이 바뀌어 처음
  한 번은 요약을 다시 만듭니다.
- **층 안 카운터**: 어느 loop를 펼칠지 볼 때 clock에서의 도달을 닫힌 자식의 저장소 너머로도 따라갑니다
  (flat이 flop 소자를 통해 따라가는 것과 같음). 앞 단 출력이 다음 단 clock인 카운터의 DFF 자식들을
  한 번에 펼칩니다 (전에는 단마다 층 전체를 다시 flatten).

남은 비선형 / 알려진 한계 (합성에서 확인했거나 코드로 추정):

- 분주 cell(`DIV2`처럼 loop가 cell 안에 있음)이 이어진 카운터는 단마다 round 한 번입니다 (round마다
  층 전체 분석). 앞 단의 출력 root는 그 cell을 분석해야 생기고, 다음 단 clock은 층의 inverter를
  거쳐야 하기 때문입니다 (확인: 12단에서 11 round).
- 같은 master가 instance마다 다른 문맥을 받으면 문맥 수만큼 분석합니다. 기본 stress에서 decoder
  master 하나가 200 instance에 432 문맥(round 사이의 중간 문맥 포함)입니다. 작은 cell이면 문제가
  안 되지만 큰 cell이면 문맥 수 x 크기입니다. `--profile`의 master별 `contexts`로 실제 netlist에서 확인합니다.
- 층 하나는 펼칠 자식이 생길 때마다 통째로 다시 flatten / build합니다 (펼침 단계 수 x 층 크기).

### 실제 DRAM처럼 설계한 합성 칩 (`benches/gen_ddr3.py`, 정답 비교 `benches/check_truth.py`)

`gen_chip.py` / `gen_stress.py`는 분석에 부담을 주는 *모양*을 만든 것이라, 실제 칩에는 없는 구조가 섞여 있습니다
(어떤 소자의 source / bulk로도 쓰이지 않는 V* net, 역할 없는 flop 등). 그래서 정확도와 성능 결론이 실제와 다를 수
있습니다. `gen_ddr3.py`는 공개된 DDR3 SDRAM 규격(datasheet의 pin, bank, 주소 표, 명령, mode register, DLL, 8n prefetch)에서
출발해 각 블록이 pin에서 정해지는 일을 하도록 설계한 칩입니다. 실제 제품 netlist가 아니며, 회로는 공개 자료 수준의 일반적인
구조입니다.

- pin: `CK_T/CK_C`, `CKE`, `CS_N`, `RAS_N`, `CAS_N`, `WE_N`, `ODT`, `RESET_N`, `ZQ`, `A`, `BA<2:0>`, `DQ`, `DQS_T/DQS_C`, `DM`(x8에서 TDQS 겸용), `TDQS_N`(x8),
  `VREFCA`, `VREFDQ`, `VDD/VSS`, `VDDQ/VSSQ` (x16은 `LDQS/UDQS`, `LDM/UDM`). net 이름은 모두 대문자(LVS 출력과 같게).
- bank 8개, page 1 KB(x8) / 2 KB(x16), 행 / 열 주소 폭은 용량에서 계산(512 Mb 이상은 DDR3 주소 표와 같음, 64 Mb는 같은
  구성을 줄인 것). bank = subarray(512 x 512 mat 16개 + sub-word driver strip) 여러 줄 + open bitline sense amp strip + row
  decoder(VPERI → VPP level shifter) + bank control(ACT / PRE / precharge-all / refresh로 set / reset되는 bank active SR latch,
  행 주소 latch, fuse 주소와 비교하는 redundancy, WL / sense enable 지연) + column decoder(CSL pulse) + IO sense amp / write
  driver / GIO driver.
- clock: CK 차동 수신기, CKE flop, clock gating(ICG), buffer cell tree. DLL: NAND delay line, fine mixer, replica(level shifter
  포함), phase detector, 1/16 update clock, shift register, rise / fall 분리, MR1로 끄기, MR0로 reset.
- 명령: 수신기, ICLK flop, ACT / RD / WR / PRE / REF / MRS / ZQC decode, decode 결과로 gating한 clock에서 만든 chop pulse,
  MR0~MR3 latch, test mode latch(`--test-modes`), AL / CL / CWL shift register(ICLK → DLL clock), 출력 / ODT enable, refresh
  counter, self refresh(CKE low + REF, 자체 ring oscillator와 분주기). RD / WR의 A10(auto precharge: bank마다 flag SR latch와
  MR0 WR만큼 세는 ICLK counter, 끝나면 그 bank의 precharge pulse), A12(BC4), ZQC의 A10(ZQCL / ZQCS) latch, PASR / ASR / SRT,
  power-down(CKE flop으로 ICLK gating, PPD=0이면 DLL 정지, 그동안 비동기 ODT), Qoff, MPR.
- DQ: DQS 수신기와 preamble gating latch, DQ마다 1:8 deserializer(DQS 상승 / 하강), write align latch, pipe latch(입력 /
  출력 pointer), DLL clock의 8:1 serializer, VPERI → VDDQ level shifter, ZQ code로 켜는 출력 leg, ODT leg, DM 입력, GIO keeper.
  write leveling(DQS 상승 edge가 CK를 sampling하는 flop, 결과를 DQ로), 시작 열(CA<2:0>)과 burst type으로 정하는 읽기 순서,
  BC4 쓰기, Rtt_Nom / Rtt_WR(dynamic ODT) / ODS 다리 선택, x8의 TDQS / TDQS_N.
- ZQ calibration: VDDQ/2 기준, clocked 비교기 + SR, up/down counter, 완료 pulse로 code 갱신.
- 전원: bias, bandgap(BJT `Q` 줄), fuse trim 기준 전압, VCORE / VPERI regulator, VBLP / VCP(VCORE/2), VPP / VBB charge pump
  (검출기 + ring oscillator + pump cap), power-on reset, 그 신호로 읽는 fuse latch, ESD와 power clamp.
  **모든 V\* net은 어떤 소자의 source / drain / bulk로 쓰이는 rail**이고(gate에만 쓰이는 V\* net 없음), 신호는 V로 시작하지 않습니다.
- CDL 문법: `.GLOBAL`(array rail), `*.PININFO`, `$` 주석, `+` 이어 쓰기, parameter cell과 instance parameter, `PARAM:`,
  `M=`, X 줄 MOS / 저항 / 커패시터, `R` / `C` 줄, `Q` / `D` 줄(경고와 함께 읽지 않음), e-fuse와 metal option cell
  (`switch` 규칙, 10T open), bus port, master 앞의 `/`, 소문자 keyword.

DDR3 규격(JESD79-3의 명령, mode register, 기능)과 대조 (2026-12-05, 합성 칩이 무엇을 갖췄는지):

| 항목 | 상태 | 합성 칩의 회로 |
| --- | --- | --- |
| 명령 ACT / RD / WR / PRE / PREA / REF / MRS / ZQCL / ZQCS / NOP / DES | 있음 | decode + 명령으로 gating한 clock의 pulse |
| RDA / WRA (A10 auto precharge), MR0 WR | 있음 | bank마다 flag SR latch + ICLK counter → bank precharge pulse. 읽기의 tRTP는 같은 counter로 단순화 |
| BL8 / BC4 / on-the-fly (MR0 A1:A0, A12) | 있음 | A12 latch, OE 창과 DQ 쓰기 절반. BC4 쓰기에서 A2로 고르는 nibble은 data 경로만 다르므로 넣지 않음(항상 아래 nibble) |
| burst type, 시작 열 (MR0 A3, CA<2:0>) | 있음 | 시작 열을 serializer clock domain flop으로 받아 beat마다 읽을 열을 계산(sequential / interleave 표 그대로) |
| CL (MR0 A6:A4, A2), CWL (MR2 A5:A3), AL (MR1 A4:A3) | 있음 | ICLK shift register + mux(CL은 A2까지 16 tap) |
| DLL enable / reset (MR1 A0, MR0 A8), DLL-off | 있음 | |
| power-down, PPD (MR0 A12) | 있음 | CKE flop으로 ICLK gating, PPD=0이면 DLL 정지와 비동기 ODT |
| self refresh, ASR / SRT (MR2 A6 / A7), PASR (MR2 A2:A0) | 있음 | 자체 발진기와 분주기. 온도 센서(diode와 기준 전압을 self refresh timer edge에 비교, SR latch)가 뜨거우면 ASR에서 두 배 빠르게, SRT면 항상. PASR은 refresh bank mask |
| ODT 동기 / 비동기, Rtt_Nom (MR1 A2 / A6 / A9), Rtt_WR (MR2 A10:A9) | 있음 | 다리 3개, 쓰기 창(ICLK flop) 동안 Rtt_WR |
| ODS (MR1 A1 / A5) | 있음 | 가장 큰 출력 다리 끄기 |
| write leveling (MR1 A7) | 있음 | DQS가 CK를 sampling하는 flop(clock이 data), 결과를 DQ로 |
| TDQS / TDQS_N (MR1 A11, x8), Qoff (MR1 A12) | 있음 | TDQS_N pin과 termination, DM 끔 / 출력 끔 |
| MPR (MR3) | 있음 | 고정 pattern 0101(규격에 정의된 location 00) |
| ZQ calibration | 있음 | 비교기, counter, ZQCL 512 / ZQCS 64 cycle |
| RESET_N, test mode (MR0 A7) | 있음 | 비동기 reset, 예약 BA로 쓰는 test mode register(제조사 정의 영역) |
| 8 bank, 8n prefetch, page, 주소 표 | 있음 | 512 Mb 이상은 DDR3 주소 표와 같음 |
| read preamble / postamble | 있음 | DQS 출력 enable 창(DLL clock flop): data 한 cycle 앞에서 low(preamble), 끝난 뒤 반 cycle(하강 DLL clock flop) low(postamble), 그 밖에는 꺼짐 |
| x4 / x8 / x16 | 있음 | x4: DQ 4개, DQS / DM 하나, core는 x8 폭으로 읽고 쓰며 A11 열 주소 latch로 GIO 절반을 고르는 switch(쓰기는 다른 절반 mask) |
| tRCD / tRP 등 timing 값 | 넣지 않음 | 숫자 timing은 회로 구조가 아님. 회로에는 지연 사슬과 counter의 단 수로만 있음(clock / pulse / latch 구조는 같음) |
| DDR3L(1.35 V) | 넣지 않음 | 전압 값만 다르고 회로 구조는 같음 |

생성기는 netlist와 함께 **정답 latch 목록**(`PREFIX.truth.json`)을 씁니다. 설계에 넣은 모든 latch마다 종류(tag)를 붙였고,
`check_truth.py`가 도구와 같은 방법으로 flat 이름(각 net의 가장 위쪽 이름)을 풀어 `--latches` 출력과 맞춥니다.

| tag | 기대 | 뜻 |
| --- | --- | --- |
| `clock:CK`, `clock:DQS` | 찾아야 함 | CK / DQS에서 온 clock(clock tree, gated clock, DLL, 분주기)으로 동작 |
| `pulse:CK` | 찾아야 함 | CK에서 온 신호로 만든 pulse(chop, gated pulse)가 제어. pulsefind는 pulse root를 줘야 함 |
| `osc`, `level`, `keeper`, `datapulse`, `ls:clock` | 선택 | self refresh 발진기 domain / sense amp(bank active level로 켜지고 CSL pulse로 써짐) / GIO keeper / data에서 만든 pulse / 입력이 clock인 level shifter |
| `none`, `por` | 보고하면 안 됨 | 정적 신호의 level shifter / power-on에서 읽는 fuse latch |

```
python3 benches/gen_ddr3.py --out chip                     # 64 Mb x8 (기본): subckt 69, flatten 소자 1억 3,500만
python3 benches/gen_ddr3.py --out chip --density 512       # 512 Mb x8: flatten 소자 10억 8,000만
python3 benches/gen_ddr3.py --out t --density 1 --rows 128 --mat-bl 16 --mat-wl 64   # 작은 칩 (flat과 비교용)
sh chip.run        # chip.run에 latchfind / pulsefind / check_truth 명령이 들어 있음 (--clock CK_T:CK_C --clock DQS_T:DQS_C)
python3 benches/check_truth.py chip.truth.json --latches chip.latches.jsonl --pulses chip.pulses.jsonl
```

`--rx-tail enable`은 입력 수신기 tail을 bias rail(VBN) 대신 enable 신호로 만듭니다(둘 다 실제로 쓰는 구조).

첫 측정 (2026-12-04, main #71 기준, 합성에서만 확인, 4 core, `--hier`):

| netlist | latchfind | 찾아야 할 latch 1,475개 중 놓침 |
| --- | --- | --- |
| 64 Mb 기본 | 0.3 s, peak 34 MB, latch 0 | 1,475 (전부) |
| 64 Mb `--rx-tail enable` | 3.2 s, peak 364 MB | 675 |
| 위 + 수신기 소자 크기를 모두 같게 (실험용으로 netlist를 고침) | 3.6 s, peak 392 MB | 106 |
| 위 + tie cell을 supply 직결로 (실험용) | 3.8 s, peak 386 MB | 55 |
| 512 Mb `--rx-tail enable` + 수신기 크기 같게 | BANK 층에서 메모리 6 GB 넘음 (중단) | - |

opaque CCC hub 수정 뒤, 그리고 펼쳐도 opaque로 남는 자식을 펼치지 않게 한 뒤 (`--rx-tail enable` + 수신기 크기 같게, 4 core):

| netlist (flatten 소자) | main #71 | hub 수정 (#73) | 안 펼침 | 찾아야 할 latch 중 놓침 (셋 다 같음) |
| --- | --- | --- | --- | --- |
| 64 Mb (1억 3,500만) | 3.6 s, peak 392 MB | 2.4 s, peak 140 MB | 2.0 s, peak 120 MB | 106 / 1,475 |
| 128 Mb | 9.9 s, peak 1,391 MB | 4.1 s, peak 311 MB | 2.5 s, peak 136 MB | 108 |
| 256 Mb | 37 s, peak 5,516 MB | 10.1 s, peak 819 MB | 3.4 s, peak 161 MB | 110 |
| 512 Mb (10억 8,000만) | 6 GB 넘음 (중단) | 30 s, peak 2,607 MB | 6.9 s, peak 226 MB | 112 |

pulsefind `--hier` 512 Mb: 55 s, peak 2,701 MB → 21 s, peak 250 MB. 정답 비교 표(태그별 보고 수, pulse root 수)는
수정 전과 같습니다. `pulse:CK` 1,044개 중 1,043개를 latch로 내고 그중 pulse root가 붙은 것은 895개입니다.

규칙 단순화(#76) 뒤 더 큰 용량 (`--rx-tail enable`, 4 core, 합성에서만 확인). 큰 용량에서 시간 대부분은 BANK 층(8 Gb에서
net 214만 개, 자식 779개)이었고, 그 안에서 자식 context를 만들 때 포트 수에 비례하는 선형 탐색(context 포트, gate된 src class,
root 이름)과 결과를 쓸 때 box 포트마다 하던 선형 탐색이 컸습니다. hash / 이진 탐색으로 바꾼 뒤 (출력은 byte 단위로 같음):

| 용량 | latchfind 전 → 후 | pulsefind 전 → 후 | 찾아야 할 latch 중 놓침 |
| --- | --- | --- | --- |
| 64 Mb | 2.5 s → 1.8 s, peak 116 MB | 5.7 s → 4.8 s, peak 117 MB | 46 |
| 512 Mb | 7.6 s → 5.0 s, peak 224 MB | 20 s → 13 s, peak 258 MB | 46 |
| 1 Gb | 13.5 s → 8.1 s, peak 391 MB | 39 s → 23 s, peak 459 MB | 46 |
| 2 Gb | 38 s → 16 s, peak 700 MB | 73 s → 48 s, peak 843 MB | 46 |
| 4 Gb | 66 s → 38 s, peak 1,311 MB | 167 s → 108 s, peak 1,550 MB | 46 |
| 8 Gb | 123 s → 81 s, peak 2,462 MB | 346 s → 214 s, peak 2,988 MB | 46 |

남은 시간: latchfind 8 Gb에서 BANK 층 한 context가 약 29 s(flatten 4.5 s, 자식 8.6 s, 마무리 8.9 s 등 net 수에 비례)이고
context가 2개, BANK summary가 13 s입니다. pulsefind는 sense amp latch 수백만 줄(4 Gb에서 1.8 GB)을 쓰는 데 남은 시간의
약 40%를 씁니다.

안 펼침 수정에서 바뀐 출력 (합성에서만 확인): gen_chip 기본 / gen_stress 기본의 latch 출력은 수정 전과 같습니다.
gen_ddr3의 IO sense amp latch(512개, `pulse:CK`, 계속 찾음)는 storage가 모든 용량에서 sense amp 안의 두 node로
같아졌습니다(전에는 64 Mb에서 MIO / GIO까지 묶인 loop였고 512 Mb에서는 두 node). data는 이제 MIO / MIOB와 tail node입니다
(전에는 용량에 따라 tail node, 또는 opaque CCC의 입력인 array 제어 신호 BLEQ / IOSW / SANEN 등이었고 MIO / MIOB는 ctrl에
root 없이 나왔음). 규칙: opaque CCC 위의 net(`hint_analog`)인 control 입력 중 clock root나 위상이 정해지지 않은 것은, 다른
control이 남아 있으면 data로 옮깁니다. pulsefind에서는 MIO에 write driver를 거친 clock이 닿아 `samples_clock` review가
붙습니다. 작은 칩에서는 sense amp의 pulsefind `out`에 이웃 bit line과 MIO가 나옵니다(64 Mb 이상에서 전에도 그랬음).

남은 항목까지 넣은 뒤 (2026-12-05, CL 12 이상, preamble / postamble, burst 순서, 온도 센서, x4, `--rx-tail enable`,
4 core, 합성에서만 확인). x8 정답은 clock:CK 646, clock:DQS 147, pulse:CK 1,024, osc 14개입니다.

| netlist | latchfind | pulsefind | 찾아야 할 latch 중 놓침 | 보고하면 안 되는 것 |
| --- | --- | --- | --- | --- |
| 64 Mb x4 | 2.3 s, peak 119 MB | 6.1 s, peak 119 MB | 1 (ZQ 비교기, 전과 같음) | 0 |
| 64 Mb x8 | 2.5 s, peak 118 MB | 5.5 s, peak 119 MB | 1 | 0 |
| 64 Mb x16 | 3.2 s, peak 159 MB | 7.2 s, peak 160 MB | 1 | 0 |
| 512 Mb x4 | 6.2 s, peak 255 MB | 17.6 s, peak 320 MB | 1 | 0 |
| 512 Mb x8 | 4.9 s, peak 224 MB | 12.1 s, peak 259 MB | 1 | 0 |
| 작은 칩 (1 Mb) | 0.9 s | 3.5 s | 1 | 0 |

새로 넣은 latch(CL shift, postamble flop, 온도 센서 비교기와 SR latch, A11 열 주소 latch)는 모두 찾습니다.

X 소자가 있는 CCC의 연결을 고친 뒤 (2026-12-05, 같은 netlist, 합성에서만 확인): 위 6개 모두 찾아야 할 latch 중 놓침 0,
보고하면 안 되는 것 0. ZQ 비교기는 `undecided_loop`, `unknown_rail` review 코드를 단 latch 후보로 나옵니다. 시간과 메모리는
위 표와 같은 범위입니다(64 Mb x8 latchfind 2.3 s / pulsefind 5.8 s, 512 Mb x8 4.4 s / 13.2 s). 출력이 바뀐 것은 이 비교기
latch 하나가 늘고 그 뒤 SR latch의 data에서 `CP`가 빠진 것뿐입니다(gen_chip, gen_stress 출력은 같음). 기본형(`--rx-tail
bias`, CK 수신기 tail이 VBN)은 결과가 같지만(clock이 수신기에서 멈춤, 위 문제 1) 수신기 뒤의 cell이 clock에 "닿은" 것으로
분석되어 시간이 늘었습니다: 512 Mb latchfind 1.1 s → 17 s, peak 449 MB. `rail_high = VBN|VZQREF`를 주면 512 Mb latchfind 5.8 s(peak 224 MB), pulsefind 14.4 s, 놓침 0, `unknown_rail` 0개입니다.

규격 기능을 채운 뒤 (2026-12-05, `--rx-tail enable`, 4 core, 합성에서만 확인). 정답의 clock:CK latch는 316 → 580개,
clock:DQS 145 → 147개(write leveling flop), pulse:CK 1,014 → 1,024개(A12 / ZQC A10 latch, auto precharge flag)입니다.

| netlist | latchfind | pulsefind | 찾아야 할 latch 중 놓침 | 보고하면 안 되는 것 |
| --- | --- | --- | --- | --- |
| 64 Mb x8 | 1.8 s, peak 118 MB | 10.2 s, peak 118 MB (전 3.8 s) | 1 (ZQ 비교기, 전과 같음) | 0 |
| 64 Mb x16 | 2.8 s, peak 159 MB | 11.6 s, peak 159 MB | 1 | 0 |
| 512 Mb x8 | 4.0 s, peak 223 MB | 18.1 s, peak 260 MB (전 10.8 s) | 1 | 0 |

새 latch는 모두 찾습니다. pulsefind가 느려진 원인은 auto precharge timer입니다: flag → ICLK flop 12단 → precharge pulse →
flag reset이 홀수 loop(net 85개)로 잡혀, pulse 생성기인지 보는 toggle simulation을 loop마다 약 0.1 s 하고, 같은 PERI 층을
여는 단계마다 다시 했습니다(bank 8개 × 여러 번). #86에서 같은 loop의 toggle 결과를 다른 context / 단계에서 재사용해
64 Mb x8 10.2 s → 5.2 s, x16 11.6 s → 7.0 s, 512 Mb 18.1 s → 13.2 s가 되었습니다(출력 같음). `--io 16`은 전에는 instance 줄 끝의 `$` 주석이
줄바꿈 뒤로 넘어가 읽히지 않았습니다(생성기 버그, 고침).

이 칩에서 처음 드러난 문제 (모두 합성 예에서 확인, 실제 칩 결과 아님):

1. **CK 입력 수신기에서 clock이 멈춤 → 칩 전체에서 latch 0개.** tail gate가 bias rail(VBN)이면 VBN의 high/low를 정할
   source / bulk 쓰임이 없어 값 모름이 됩니다(R2). 크기 비교는 없앴으므로 tail을 enable 신호로 만든 `--rx-tail enable`은
   통과합니다. 도구가 값을 추측하지 않고, 경고에 나온 net을 rules 파일의 `rail_high` / `rail_low`로 지정합니다
   (2026-12-04 사용자 결정). `rail_high = VBN|VZQREF`로 기본형 64 Mb / 512 Mb와 enable형 64 Mb 모두 must-find 놓침 0,
   must-not 0 (`--hier`).
2. **tie cell(TIEH / TIEL: gate와 drain을 묶은 MOS)을 발진 loop로 읽음.** 출력이 값 모름이 되어 DLL delay line을 지난
   clock이 멈추고, DLL clock domain의 flop(read 출력, OE / ODT, serializer counter) 51개를 놓칩니다.
3. **pulse로 clock되는 ripple counter**(refresh counter)는 첫 단만 찾고 나머지 단은 `UnclockedBistable` (고침, 아래 4와 같은 원인).
4. **끝나면 스스로 clock을 끄는 구조**(ZQ: SR latch → clock gate → counter → 완료 신호가 SR을 reset)는 전체가 홀수 loop
   하나가 되어 그 안의 flop 36개와 SR latch를 놓쳤습니다 (고침, 2026-12-04). 원인: loop를 clock으로 나눌 때 위상을 모르는
   clock(분주기 출력)이면 첫 clock 입력 하나만 고정해 flop의 CKB / CKI 중 하나가 풀려 있었고, loop 안에서 만든 clock은
   아예 고정하지 않았습니다. 이제 위의 core 나누기로 합성 DDR3 64 Mb / 512 Mb의 must-find 놓침이 46개에서 1개가 됩니다.
   남은 1개는 ZQ 비교기(StrongARM)의 기준 전압 `VZQREF`가 V* 이름이라 supply이고 gate에만 쓰여 값 모름(R2)이기 때문이었습니다.
   그 입력 소자가 X라 0 / 1과 X 사이의 변화만 남아 net 그래프에서 loop가 사라졌습니다. 2026-12-05부터 X 소자가 있는 CCC에서는
   그 변화도 연결로 보아(R8) 비교기를 `unknown_rail` review 코드를 단 latch 후보로 냅니다 (`rail_high`에 `VZQREF`를 넣으면
   코드 없이 찾음).
   `--hier` 한계: flop의 storage loop만 따로 cell에 있고 CKB / CKI를 만드는 inverter가 cell 밖에 있으면 두 port의 반전 관계를
   cell 안에서 모르므로 이 flop을 나누지 못합니다 (redteam `clock_path_family_*`의 `loop2` 분할, flat에서는 찾음).
5. **flat과 `--hier` 결과가 다름** (작은 칩: flat은 pipe latch 128개를 놓치고, `--hier`는 DQ slice의 flop 16개를 더 놓침).
6. **sense amp(98,304개)**: latchfind는 보고하지 않고 pulsefind는 모두 CSL pulse root로 보고합니다 (두 도구가 다름).
7. **512 Mb에서 메모리 초과 (고침)**: sense amp strip은 SAP / SAN 공통 node와 MIO 선 때문에 strip 여러 개가 CCC 하나로
   묶이고(입력 1,165 x 출력 1,028), 입력이 많아 표를 만들 수 없는 CCC(opaque)는 모든 입력 → 모든 출력 간선을 만들었기 때문에
   간선 수가 subarray 수의 제곱으로 늘었습니다. 이제 입력 x 출력이 65,536을 넘는 opaque CCC는 내부 hub net 하나를 두고
   입력 → hub → 출력으로 이어 같은 도달 관계를 선형 간선으로 나타냅니다. 또 BANK 층이 clock이 닿는 loop(MIO를 지남)를 온전히
   보려고 sense amp 자식 6만 개를 펼치던 것(층 하나에 소자 55만)은, 펼쳐도 CCC가 opaque로 남는 경우라 이제 펼치지 않습니다
   (위 "펼쳐도 표를 만들 수 없는 CCC").

## 성능 (flat, release 빌드, 이 컨테이너)

생성한 shift register (`benches/gen_shiftreg.py N`: N x (DFF + INV + NAND2), 블록당 30 MOS):

| 블록 N | MOS | 시간 | 찾은 latch |
| --- | --- | --- | --- |
| 1,000 | 30k | 0.09 s | 2,000 |
| 10,000 | 300k | 0.97 s | 20,000 |
| 50,000 | 1.5M | 6.1 s | 100,000 |

거의 선형입니다 (2026-11-30, 4 core). 약 450만 MOS flat netlist는 24.5 s에서 20.7 s로 줄었습니다
(parse 병렬화, flatten의 net 이름 처리, FxHash, 종료 시 메모리 해제 생략).
Full chip은 flat으로 돌리지 않고 `--hier`로 돌립니다: 비용은 *고유한* (master, clock 문맥) 수와
가장 큰 한 층의 크기에 비례합니다.
