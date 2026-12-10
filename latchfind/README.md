# latchfind

트랜지스터 레벨 CDL에서 토폴로지만으로 clock tree와 latch를 찾습니다. 시뮬레이션도 이름 휴리스틱도 쓰지 않습니다.
이름은 rules 파일(`src/config.rs`)의 regex로만 해석하고, TOP clock net은 `--clock`으로 받습니다.
옵션과 rules 파일 키는 [저장소 README](../README.md#사용법), 판정 규칙 R1~R8과 한계는
[탐지 규칙과 한계](../README.md#탐지-규칙과-한계)에 있습니다. 이 문서는 내부 동작과 측정을 다룹니다.

```
cargo run -- tests/netlists/cells.cdl tests/netlists/t_pll_fb.cdl --top TOP --clock CK
cargo run -- tests/netlists/t_models.cdl --top TOP --config tests/netlists/rules.cfg --clock CK
cargo test
```

코드 위치: `cell` 규칙(boolean 식 / open / short)은 `cdl::Library::apply_cells`, 식을 complementary CMOS subckt
(`MASTER%cell`, supply `.GLOBAL %VDD/%VSS`)로 만드는 것은 `cellexpr::build`, 정의 없는 cell 목록은
`cdl::Library::undefined_masters`와 `cdl::undefined_report`입니다. black box instance는 flatten하지 않고 port를 influence-only
간선으로 hub에 묶습니다 (PLL 도달성은 통과하고, loop를 만들지 않으며, clock을 전파하지 않음).
supply와 rail 값(R1, R2)은 `--hier`도 cell 밖 연결까지 합친 전체 netlist 기준으로 정합니다 (테스트 `rails_from_sources_without_bulk`).
값 모름 supply 경고는 `--hier`에서 `[hier] warning:`과 `master/net`으로 나옵니다.

## Netlist 문법

`src/cdl.rs`. 이전 circuit-kb 프로젝트의 SPICE 부분집합을 따릅니다. 문법별 결과와 테스트는 저장소 README의 "CDL 읽기" 표에 있습니다.

- 주석: `*`는 줄 전체. `$`는 줄 처음이나 공백(또는 `,`) 뒤, 따옴표 밖일 때만 줄 끝까지 (`net$1`의 `$`는 이름).
- `+`는 앞 줄에 이어지는 줄 (사이의 주석 / 빈 줄 무시). 파일 첫 줄의 `+`는 버리고 경고.
- 지시어와 소자 문자는 대소문자 무관. subckt 이름은 구분하되, 정의 안 된 master가 다른 대소문자로 하나만 정의돼 있으면 그것을 쓰고 경고. net 이름은 구분.
- `X` 줄의 master: `/` 뒤(`/ INV`, `/INV`) 또는 마지막 토큰. `$PINS pin=net ...`이 있으면 pin 이름으로 연결 (빠진 port는 열린 net, 없는 pin 이름은 경고).
- 크기: `M` 줄의 `W`, `L`, `M`(병렬 개수), `X` 줄의 `M=`을 기록하지만 판정에는 쓰지 않습니다. 값은 접미사 있는 숫자(`1u`, `2MEG`, `1e-6`)나
  식(`'2*wp'`, `{k*wn}`, `max(..)`)이고 `.PARAM`과 subckt parameter 기본값(`.SUBCKT INV a y wp=1u`, `PARAM: wp=1u`)으로 계산합니다.
  instance 줄의 크기 parameter로 변형을 만들지 않습니다.
- 노드 `0`은 모든 층에서 같은 ground net (supply). supply 이름이 아닌 `.GLOBAL` net을 subckt 안에서 port 없이 쓰면 그 subckt와 위의
  모든 subckt에 port로 덧붙여 넘깁니다 (경고).
- `.INCLUDE` / `.INC`: 포함한 파일 기준 상대 경로, 한 번씩, 따옴표 허용, `$VAR` / `${VAR}` / `~` 펼침. UTF-8 BOM, CRLF, UTF-8이 아닌 바이트 처리.
- bus port `A<3:0>`는 `A<3> .. A<0>`로 펼칩니다 (instance 노드 목록에서도).
- 멈추지 않고 경고만 하는 것: port 수가 다른 instance(black box, pin은 위치 순), 같은 이름 subckt 중복(뒤의 정의), 자기 자신을 포함하는
  재귀 instance(제거), `.ENDS` 누락, 안이 빈 subckt의 instance, 읽지 않는 소자와 지시어, 형식이 틀린 줄(건너뜀).
- `Rt=`가 있는 `X` 줄은 metal strap / EM 저항: 10T 미만이면 short(두 net이 합쳐지고 두 이름 모두로 찾을 수 있음). `Rt` strap만으로 된
  subckt에서 port 3개 이상을 한 net으로 묶게 되는 strap은 `Rt`가 작은 것부터 이어 가며 정합니다 (`I1-O Rt=0.1`, `I2-O Rt=1k`이면 `I1-O`만 short).
- 10T 이상 저항(`R` 줄 값, 저항 parameter `R` / `Rt` / `res` / `resistance`(대소문자 무관)가 붙은 `X` 줄, `Rt` strap)은 pin 수,
  cell 이름, master의 `cell` 규칙과 상관없이 항상 open입니다. 규칙이 필요 없고 실행도 멈추지 않으며 개수만 경고합니다
  (`open_10t` / `short_10t` 규칙은 없어져 오류). `Rt` strap만으로 된 cell의 selector 판정에도 10T 이상 strap은 끼지 않습니다(open).
  그 밖의 `R` 소자는 유한 저항.
- drain == source인 MOS는 MOS 커패시터 (gate-drain cap으로 기록). 커패시터는 기록만 하고 판정에 쓰지 않습니다.
- MOS bulk인데 `supply =`에 맞지 않는 net은 bulk 단자를 port를 따라 올라가 찾고 경고합니다.
- nettran 형식 `XM1 d g s b pmos_model l=..`: 노드가 정확히 4개, master가 정의된 subckt가 아니고(대소문자 무관) `nmos` / `pmos` 중 하나에만
  맞으면 MOS (`XM` 같은 접두는 보지 않음). 규칙에 맞는데 노드 수가 4가 아니면 경고하고 instance로 둡니다.
- `res` / `cap`에 맞는 `X` 줄(노드 2개, 또는 3번째가 substrate인 3개)은 앞 두 노드 사이 저항 / 커패시터. 한 master가 여러 규칙에 맞으면 경고하고 instance.
- 몇 줄을 MOS / 저항 / 커패시터로 읽었는지 경고 한 줄로 알립니다.

## 처리 단계

규칙 번호는 저장소 README의 R1~R8입니다 (`src/circuit.rs`, `src/analysis.rs` 모듈 문서).

1. 읽기(R1)와 rail 값(R2).
2. Channel-connected component(CCC)와 switch-level 평가(R3).
3. CCC별 진리표(입력 14개까지) → 부호 있는 net 그래프 (pos / neg / binate / opaque). 출력이 0 / 1 사이로 바뀌면 연결,
   Z로 바뀌면 약한 연결. X 소자(값 모름 supply가 gate에 닿는 MOS)가 있는 CCC에서는 X와의 사이도 약한 연결(R8).
4. Loop(R4): SCC와 cycle parity(짝수 = 저장 후보 / 홀수 / 혼합). 저장 후보는 core로 나눕니다: 들어오는 clock(같은 loop 안에서 만든 것 포함,
   예: 스스로 clock을 끄는 counter)을 한 묶음씩 0과 1로 고정하고, 남는 loop를 다시 나눕니다. 위상을 아는 clock은 root 위상대로 함께,
   모르는 clock은 inverter / buffer로만 이어진 것끼리 함께 고정해 불가능한 조합을 피합니다. 더 나뉘지 않는 loop가 core입니다.
   그렇게 해도 홀수로 남는 부분(스스로 reset하는 sense amp: sense 쌍 → 완료 신호 → reset SR → 쌍의 precharge)은 그 안에서 만든
   clock net을 하나씩 0과 1로 고정해 남는 짝수 loop를 core로 둡니다(작은 것부터, 이미 둔 core를 품은 loop는 빼고. 2026-12-08부터,
   전에는 홀수 부분 전체를 버려 sense 쌍과 reset SR 쌍을 놓침. 테스트 `self_resetting_sense_amp_keeps_its_clock`).
   core는 loop의 CCC 입력에 걸린 clock(root, 위상)에만 달려 있으므로, 같은 층을 round마다 다시 분석할 때 그 clock이 그대로인 loop는
   앞 round의 core를 씁니다(`Structure::cores`).
5. Clock 전파(R5): TOP clock에서 root + phase와 함께. CCC마다 같은 root의 phase를 아는 clock은 함께 바뀌고(CK와 CKB) 다른 입력은 모든 값
   (inverter로 만든 EN / ENB는 상보 유지). root 0과 1에서 다른 값이 되는 출력이 clock입니다. clock마다 `src`를 함께 넘깁니다.
   떠 있을 수 있는 clock net(precharge / domino)은 `dynamic`으로 표시합니다.
   source / drain(R5): 위 평가와 loop 시뮬레이션이 더 바꿀 것이 없으면, 위상을 아는 한 root의 clock이 MOS의 source / drain 한쪽에
   있을 때 다른 쪽 net도 clock으로 둡니다(gate 값은 보지 않음, 위상은 같게, `src`는 그 net). 평가가 clock을 주지 못한 net에만
   더합니다: pass 소자가 다른 static gate가 구동하는 net으로 들어가 싸우는 경우(X)가 그 예입니다. 평가가 찾은 clock과 위상은 그대로이고,
   supply(V*), root, loop net(저장 node)에는 넣지 않으며, R3이 끊은 pass 소자를 거슬러 static gate 출력으로 들어가지 않습니다.
   channel로만 읽히는 net(gate가 읽지 않는 clock buffer 출력 등)도 CCC 출력으로 두되 logic edge는 만들지 않습니다(`chan_read`).
   위상 모름 / 여러 root clock은 넘기지 않습니다(평가하지 않은 경로에서 온 것이라 data가 clock처럼 퍼짐: 합성 DDR3의 DQ 수신기,
   gen_chip의 sense amp → CSL → LIO). 테스트 `tests/channel.rs`.
6. Loop 시뮬레이션(R5, R6): clock이 들어가는 loop마다 root별로 clock 입력을 함께, loop 상태가 반복될 때까지(최대 256주기) 움직이고
   나머지 입력은 모든 값(12개까지). 초기값은 모두 0, 모두 1, 그리고 고정 입력 하나를 반대 값으로 두었을 때 끝난 상태(reset 해제:
   reset으로 한 단만 1이 되는 one-hot pointer ring). 반복 구간에서 반주기마다 바뀌면 따라감, 2주기 이상으로 반복하면 주기와 상관없이
   분주기(`DIVn`, FIFO pointer 포함), X는 입력이
   clock뿐일 때만 따라감(위상 모름). 입력이 clock뿐이고 따라가면 pass 단, 안정되지 않으면 발진기 경고, 시뮬레이션하지 못하면(R8)
   root를 위상 모름으로 넘기고 `undecided_loop`. 256주기 안에 반복하지 않거나 loop 하나의 시뮬레이션 전체(모든 고정 입력 조합과
   시작 상태를 합친 반주기 수)가 2^20을 넘어 run을 멈춘 net도 같습니다: 입력과 상관없이 root를 위상 모름으로 넘기고 `undecided_loop`
   (2026-12-07 전에는 입력이 clock뿐이 아니면 clock이 거기서 멈췄음. 테스트 `long_period_loop_keeps_its_clock`, 9-bit LFSR).
   clock이 들어가는 홀수 loop가 안정되면(스스로 reset하는 sense amp, one-shot) 반주기마다 같은 값으로 돌아오는 net도 그 사이에
   pulse가 있을 수 있어(unit delay로는 보이지 않음) root를 위상 모름으로 넘기고 그 loop의 latch에 `self_timed_loop`를 붙입니다
   (2026-12-08부터. 전에는 거기서 clock이 멈춰 sense 쌍 뒤 출력 latch를 놓침. pulse 폭과 극성은 pulsefind R7).
   clock이 loop를 지나는 고정점 반복이 256번 뒤에도 바뀌고 있으면 `[warn]` 줄을 냅니다.
   결과는 loop 모양(gate 묶음의 진리표, 배선, clock 위상) 기준으로 실행 내내 캐시합니다(`analysis::SimCache`): `--hier`에서 같은
   cell을 round마다, 인스턴스마다, clock context마다 다시 분석해도 같은 loop는 한 번만 시뮬레이션합니다.
   어느 run에서든 분주가 보이면 그 loop는 분주기로 정해지고 나머지 고정 입력 조합은 돌리지 않습니다(분주기 loop는 다른 결과를 쓰지
   않으므로 결과가 같습니다). 반주기마다 gate 묶음을 다시 평가하는 대신, 묶음과 그 입력 값이 같으면 앞의 평가 결과를 씁니다.
7. Latch 분류(R6): 저장 core에 clock이 들어가면 latch. data가 한 위상에서 저장 net을 정하고 다른 위상에서 loop가 닫히면
   `TransparentLatch`(transparent 위상 포함), 그 밖은 `ClockedOther`, clock이 없으면 `UnclockedBistable`.
8. 동적 latch(`Report::dyn_latches`, class `DynamicLatch`): loop 없는 CCC 출력 중 한 phase에서는 모든 data 값에 떠 있고 다른 phase에서는
   data를 따르는 net (동적 TG / C2MOS, TSPC). precharge된 입력은 clock만으로 상수가 되면 phase마다 대입합니다.

엔진 메모:

- static driver 절단: 완전한 static gate 출력에서 나가는 pass 소자는 CCC를 합치지 않고 driver가 먼 쪽 CCC의 source가 됩니다 (단방향 가정).
  없으면 driver 하나가 구동하는 TG latch 여러 개가 한 CCC로 합쳐집니다. 먼 쪽이 rail에 이르는 직렬 stack의 중간 node(jam latch의 write
  stack)면 끊지 않지만, 아무 gate도 읽지 않고 rail에도 닿지 않는 stub(떠 있는 net으로 가는 TG, TG 사슬의 중간 net)이면 끊습니다. 그런
  stub은 driver 판정에도 넣지 않습니다 (stub이 많으면 소자 한도를 넘어 inverter 출력이 driver가 아니게 되고, stub TG의 gate가 driver의
  입력이 되던 문제).
- TOP port: 모든 channel 연결이 gate가 읽는 net이나 위와 같은 stub으로 가면 외부에서 구동되는 source입니다. 아무 gate도 읽지 않는 net을
  거쳐 rail에 닿으면(XOR / AOI / Schmitt 출력 port) 안에서 구동되는 net입니다. 전에는 stub 하나만 있어도 source가 아니어서 TOP clock이
  뒤의 latch CCC에 들어가고 loop가 clock을 거쳐 돌았습니다.
- 진리표는 고유한 CCC 모양마다 한 번 계산하고 `--cache FILE`로 실행 간에 보관합니다. `--cone` / `--hier`는 `FILE.cone`에 cell 요약을
  subtree 내용 hash로 보관해 바뀐 cell과 그 상위만 다시 요약합니다. parse / flatten / build / analyze는 매번 다시 합니다 (clock 전파는
  cell 경계를 넘으므로 cell 하나만 바뀌어도 아래쪽 clock이 바뀔 수 있음).
- parse는 약 1 MB 단위로 나눠 모든 core에서 token화하고 순서대로 합칩니다 (순차 parse와 같은 결과, `cdl::tests`).
- loop 시뮬레이션은 loop마다 window clock 입력 값으로 memo합니다.
- `review` 코드는 저장소 README의 [review 코드](../README.md#review-코드-저신뢰-후보)입니다 (pulsefind와 같은 코드).

## `--hier`: subckt별 분석, instance마다 재사용 (full chip 권장)

DRAM full chip은 같은 블록(mat, sense amp 열, decoder)이 수없이 반복되고 clock(SAE 등)이 그 안까지 들어가므로, clock cone만 펼쳐도
거의 전부를 펼치게 됩니다. `--hier`(`src/hier.rs`)는 펼치지 않습니다. 메모리는 펼친 크기가 아니라 가장 큰 한 층 + master별 결과에 비례합니다.

- 각 master를 자기 층만 만들고(자식은 닫힌 상자) 부모가 port에서 보는 clock(root, 위상, floating 여부)을 seed로 줍니다. 이 port별 값이
  "문맥"이고, (master, 문맥)마다 한 번 분석해 모든 instance가 결과를 같이 씁니다. 같은 root의 CK / CKB 상관관계는 문맥 안에서 유지됩니다.
- graph는 port에서 끊기지 않습니다. 아래로는 부모 clock이 자식 seed, 위로는 자식이 port로 내보내는 clock(자식 안의 OSC / DIV root 포함)을
  부모에 seed하고 바뀌지 않을 때까지 부모를 다시 분석합니다. 자기 출력이 되돌아온 값은 그 자식 문맥에 넣지 않습니다. 한 라운드 안에서
  자식 출력은 worklist로 바로 다음 자식에 전해집니다 (buffer cell 40단도 한 라운드). 라운드 한도는 64이고, 넘은 층은 `--timing` 없이도 이름과 함께 경고합니다.
- 경계를 넘는 구조는 작은 자식(소자 256개 이하)을 부모 층에 펼쳐서 봅니다: clock이 걸린 pass-through cell(TG), 경계에서 갈라진 CCC에
  clock이 있음, clock이 닿는 loop가 자식을 지남(요약의 port 간 도달 관계; clock이 구동하는 loop면 소자 65,536개까지), 상관될 수 있는
  window 입력(같은 net이나 같은 닫힌 cell에서 나온 LS 앞 CK / CKB 인버터)을 구동하는 cell, port 두 개가 한 net에 묶인 cell (D=QB인 TSPC divider).
- 펼치지 않는 경계: net에 완전한 static gate 출력이 하나(`static_out`)이고 다른 channel 연결이 자식의 pass 입력(`pass_in`)뿐이며 이 층의
  소자가 없으면, flat에서도 거기서 잘리므로 CCC가 갈라진 것으로 보지 않습니다 (gate cell → flop cell의 D).
- 펼쳐도 표를 만들 수 없는 CCC: 자식 요약의 channel group(자식 안 net으로만 이어진 소자 묶음, 닿는 port, gate 입력 수)을 부모 층에서 port net으로
  이어 보고(전원과 static gate 출력에서는 잇지 않음), 합쳐질 수 없는 gate 입력이 14개를 넘으면 그 net은 flat에서도 opaque CCC 안에 있다고 봅니다
  (`hint_analog`; bit line의 cell 512개, 공통 SAP / SAN의 sense amp 열). 그 net에서는 loop를 끊고, 그 net을 지나는 loop 때문에 자식을 펼치지 않고,
  자식 문맥에 그 port를 알립니다 (TG 입력 port 제외). 같은 port 묶음의 group은 하나로 합칩니다.
- 극성을 정하지 못한 CCC(모델 규칙에 안 맞고 혼자서는 rail을 모르는 NAND2 등)는 요약에서 모든 입력 → 모든 출력으로 봅니다 (도달 관계는 극성과 무관).
- 펼친 뒤 다시 만든 층에서 닫힌 채 남은 자식의 clock은 이름으로 이어받고, 같은 master의 다음 문맥은 앞 문맥에서 펼친 자식을 처음부터 펼칩니다.
- 그보다 큰 자식이 그런 위치에 있으면 상자로 두고 stderr에 `boundary_ccc` / `boundary_loop` 메모를 냅니다.
- clock이 닿지 않는 자식(cell array, data path)은 만들지 않습니다. 홀수 loop가 있는 자식은 clock이 logic을 거쳐 닿기만 해도 분석합니다 (enable이 clock에서 오는 timer).
- 자식 요약에서 port의 rail 값(극성 추론)과 자식 channel port가 구동하는 net(부모 pass 소자의 source)을 가져옵니다.
- 요약의 `reach` / `comb_reach`는 (입력 port 집합, 출력 port 집합) 묶음(`summary::PortRel`)이라 모든 입력이 모든 출력에 닿는 블록도 묶음 하나입니다
  (64 port씩 비트 병렬 계산).
- loop를 펼칠지 볼 때 clock 도달을 닫힌 자식의 저장소 너머로도 따라가 (flat이 flop 소자를 통해 따라가는 것과 같음) 층에 직접 쓴 카운터의 DFF 자식들을 한 번에 펼칩니다.
- `--latches`는 instance 트리를 따라 flat 이름으로 씁니다 (latch 없는 subtree는 건너뜀). storage net이 port면 부모 쪽 reader의 출력도 `out`에 넣습니다.

flat과 다른 점: 자식 안에서 만든 root 이름에 instance 경로가 붙습니다 (`XA/XB/OSC3`, 번호는 층마다). 아무것도 구동하지 않는 떠 있는 net이
TG로 들어가면 flat은 그 net을 CCC에 넣지만 `--hier`는 자식 port를 외부 입력으로 봅니다.

clock 전파는 찾는 순서와 무관합니다 (flat과 `--hier`는 같은 net을 다른 순서로 만남): net의 `src`는 그 net을 구동하는 출처(edge, CCC,
loop)마다 최근 값으로 정하고 출처들이 모두 같을 때만 그 값입니다. CCC의 `src`는 알려진 위상 / 모르는 위상 경로가 같은 함수로 구합니다
(자기 출력과 같은 loop의 되먹임 입력은 다른 입력으로 치지 않음). loop는 clock 입력이 다 정해진 뒤의 값으로 판정하고, 판정이 바뀌면
(줄어든 경우) seed에서 다시 전파합니다.

부모에서 한 net에 묶인 cell port 두 개(예: TG latch의 D와 CKB가 같은 clock)는 자식 안에서도 한 net으로 합쳐 분석합니다 (묶인 모양이
memo key에 들어가 같은 master라도 묶임이 다르면 따로 분석). 부모나 형제 cell 안의 inverter가 만든 반전 관계(EN / ENB)도 port를 따라
자식에 넘겨, flat처럼 두 입력을 같은 값으로 잡는 불가능한 조합을 세지 않습니다 (`CellSummary::inv_ports`: cell port 사이의 정적 반전 쌍).
dynamic latch의 제어 clock은 게이트에 들어온 모든 root를 차례로 시험합니다 (root 번호 순서가 flat과 `--hier`에서 달라 한쪽만 찾던 문제).

아직 다른 경우 (무작위 계층 900개 중 3개, `benches/hier_fuzz_known.txt`): 게이트의 data 입력이 사실은 상수(X AND NOT X를 다른 cell에서
만든 것)인데 flat은 clock 한 위상에서 강제되는 값으로 보아 dynamic latch(data가 안 움직임)로 보고하고 `--hier`는 "clock이 강제하는 값"을
cell port 너머로 넘기지 않는 경우(2개), 여러 instance의 pass-gate mux가 TOP clock net을 읽고 구동해 flat은 모든 instance를 지나는 한
loop(짝홀 섞임: storage 후보)로 보고 `--hier`는 instance마다 홀수 loop(oscillator)로 보는 경우(1개)입니다. pulsefind `--hier`는 data
net에서 만든 pulse를 clock이 닿는 cell에서만 찾으므로, clock이 닿지 않는 cell의 data pulse가 제어하는 latch는 flat에만 나옵니다.

검증: 시험 netlist와 red-team 사례 전부, full chip 모양의 작은 칩(`tests/netlists/t_chip_small.cdl`, latch 1,188개)에서 full flatten과 같은
latch 목록 (`tests/hier.rs`, `redteam/tests/redteam.rs`의 `hier_matches_full`, `hier_matches_full_flatten_on_chip_shape`). 무작위 계층
(`benches/gen_hier_fuzz.py SEED DEPTH`, seed 1-300 × 깊이 3-5)에서 flat이 보고한 latch의 storage net을 `--hier`가 모두 보고하는지
`benches/hier_fuzz.py`가 보고 CI에서 돌립니다: 900개 중 897개 (이 비교를 넣기 전 main 666개, 그다음 861개). 줄여 만든 사례는 `tests/hier_fuzz.rs`.
실제 칩 netlist로는 돌려 보지 않았습니다.

다른 분석을 얹는 hook (`hier::LevelHook`, `Hier::run_hooked`, pulsefind `--hier`가 사용): 층마다 파생 root(pulse 출력 등)를 받아 seed하고
다시 분석합니다. hook은 파생 root를 뺀 분석 `search`, 넣은 분석 `rep`, data에서 만든 root 표시 `from_data`, `ctrl_only()`면 latch 제어 입력으로
이어지는 net 표시 `ctrl`(`summary::ctrl_reach`, 자식에는 부모 쪽에서 제어 입력에 닿는 port를 문맥으로 넘김)을 받습니다. `OpenSmall`로 작은
자식을 더 펼칠 수 있습니다 (`Reconvergent`: clock이 갈라졌다 다시 만나는 경로 위의 자식, `All`: 모든 작은 자식). root 이름은 라운드 사이에
이름으로 맞춥니다 (`analysis::root_index`).

`--timing`은 단계별 시간, RSS(현재 / peak, MB), `[hier]` 진행 줄(10초마다 현재 cell, 2초 넘는 cell 요약과 5초 넘는 cell 분석은 따로 한 줄,
소자 20만 개 이상이거나 닫힌 child 2만 개 이상인 층은 분석 시작 전에 이름과 크기)을 출력하고, 끝에 `[hier] steps:`(flatten / build / analyze /
opens / children / finish 합계)와 자기 시간이 가장 긴 층 12개(소자, net, 닫힌 child, flatten 횟수, 라운드)를 출력합니다.
`[sim]` 줄은 loop 시뮬레이션에 쓴 시간, run 수, 새로 시뮬레이션한 loop 수와 캐시에서 가져온 수, `[cores]` 줄은 latch core 찾기(4단계)에
쓴 시간, 새로 나눈 loop 수와 앞 round 결과를 쓴 수이고, `[hier] cell results kept:`는 실행 끝에
메모리에 남은 cell 결과의 크기(결과, latch, 자식 사용, port 출력, clock 끝점 수)입니다. 출력할 것(latch, 파생 root, rail, clock 끝점,
발진기, 경계 메모)이 아래에 하나도 없는 자식은 결과 트리에 남기지 않습니다.

### `--profile FILE`: 실제 netlist 모양을 숫자로 받아오기

`--hier`와 함께 cell별 크기와 비용을 JSON 줄로 씁니다 (pulsefind `--hier`도 같음). 이름은 없고 master는 정의 순서 번호입니다.

- `master` 줄: port 수, 직접 소자 수, 자식 master 번호와 instance 수, subtree 소자 수, 요약 크기(`reach` / `comb_reach` port 쌍 수, `paths`,
  `ctrl_in`, `osc`), 분석한 문맥 수와 시간
- `level` 줄 ((master, 문맥)마다): 깊이, 문맥(clock port 수, reach만 된 port 수), flatten 횟수, round 수, 수렴 여부, 마지막 build의 소자 / net /
  닫힌 자식 / 펼친 자식 수, 자식 edge 수, latch 수, 단계별 자기 시간, RSS와 peak
- `run` 줄: 전체 합계

```
latchfind chip.cdl --config chip.rules --clock CK --hier --latches out.jsonl --timing --profile chip.profile
python3 benches/profile_report.py chip.profile        # 시간 / RSS가 몰린 층, 문맥이 많은 master, 크기 분포
```

이 파일(또는 `profile_report.py` 출력)을 받으면 같은 분포의 합성 netlist로 재현합니다. 계층 모양(자식 수, port 수)은 이름 없이도 드러나므로
공개해도 되는지 먼저 확인하세요.

## `--cone`: clock cone만 flatten (full chip에는 `--hier`)

`src/cone.rs`. TOP만 펼치고 모든 instance를 닫아 둔 채 build + analyze를 반복하면서, port가 clock-like net이나 clock되는 latch의 storage에 연결된
instance, clock 입력이 있는 CCC나 loop가 경계를 넘는 instance, TOP clock이 닿는 홀수 loop가 있는 cell(또는 홀수 loop 위의 소자 256개 이하 cell)을
엽니다. 알려진 clock / storage net에 붙은 하위 instance와 소자 256개 이하 subtree는 flatten 중에 바로 열고, `open =` subckt는 항상 펼칩니다.

cell 요약(`src/summary.rs`)은 master마다 한 번 만듭니다 (작은 cell은 통째로, 큰 cell은 자기 층 + 자식 요약). 홀수 loop 여부, 작은 cell의 port 간
경로와 극성, port 간 도달 관계를 담습니다. 짝수 loop는 clock을 만들지 않아 열지 않고, 극성이 입력에 따라 바뀌는 경로(XOR, sense amp equalizer)와
opaque CCC는 loop 판정에서 빼므로 그것으로만 닫히는 ring은 보지 못합니다. clock이 닿지 않는 oscillator는 열지 않습니다 (full flatten에서도 root가
아님). pad 직렬 저항 뒤가 닫힌 cell이어도 port를 읽는 쪽으로 보아 clock이 이어집니다.

시험 netlist와 red-team 사례 전부에서 full flatten과 같은 latch 목록입니다 (`tests/cone.rs`, `cone_matches_full`). 한계: 반복 블록 안까지 clock이
들어가면 거의 전부 펼침, 소자 256개 초과 cell을 지나는 loop의 극성은 따라가지 않음(`open =` 사용).

## 합성 netlist 측정

모두 이 저장소의 합성 netlist이고 4 core, release입니다. 실제 칩의 시간 / RSS는 여기서 추정한 것입니다.

### full chip 모양 (`benches/gen_chip.py`)

std cell, ICG, MUX, DIV2, pulse 생성기, ring osc, VREF 차동 수신기, 1T1C 배열 / sense amp / X decoder를 가진 mat, 변형 master, buffer cell 사슬,
소문자 `inv`와 `m=`이 섞인 큰 flat logic 층을 만듭니다 (`--help`로 크기 조절).

```
python3 benches/gen_chip.py > chip.cdl                       # subckt 6,036, X 줄 10만 7천, flatten MOS 2억 2천만
python3 benches/gen_chip.py --flat-cells 8000 --variants 400 > chip2.cdl   # X 줄 90만, MOS 2억 3천만
latchfind chip.cdl --config chip.rules --clock CK --clock WCK --hier --latches out.jsonl --timing
```

| netlist | latchfind `--hier` |
| --- | --- |
| `chip.cdl` (기본) | 3.8 s, peak 84 MB, latch 168,872 |
| `chip2.cdl` | 71 s, peak 436 MB, latch 562,680 (닫힌 자식 10만 개짜리 logic 층을 층마다 3~4번 다시 펼침) |
| `--flat-cells 400000 --peri 20000 --variants 400` (logic 셀 5만 한 층, flop 2만 한 층) | 25 s, peak 223 MB, latch 288,548 |
| 반복 많은 DRAM형 계층 `TOP > A > B > C > D > SUB > MAT`, MOS 1,240만 | 0.3 s, 14 MB (`--cone` 110.5 s, 10,989 MB, latch 같음) |
| 같은 계층, MOS 1억 7,200만 | 3.0 s, 67 MB |
| 무작위 master 6,800개, MOS 210만 | 8.4 s, 428 MB (`--cone` 20.0 s, 1,571 MB) |

### 대형 peri 모양 stress (`benches/gen_stress.py`)

DRAM peri에서 흔한 구조를 한 층에 모읍니다: 직접 소자 2만 5천, 닫힌 자식 5,800개, 모든 입력이 모든 출력에 닿는 decoder 자식, 넓은 bus repeater,
분주 카운터(자식 cell 안 / 층에 직접 쓴 DFF + INV), enable ring oscillator, TG clock mux, ICG, 여러 clock에 물린 같은 master, 자기 자식을 가진
sub-block(8bit bus 40개가 지나가는 DQ 블록 모양, `--mesh`면 parity tree로 모든 bit가 모든 bit에 닿음), 닫힌 채 남는 큰 블록 (`--help`).

크기를 하나씩 키우면 거의 선형입니다 (2026-12-03):

| 바꾼 크기 | 시간, peak RSS |
| --- | --- |
| 기본 (PERI subtree 195만 소자) | 9.2 s, 355 MB |
| 닫힌 자식 2,900 → 23,200 | 9.4 → 11.7 s, 348 → 405 MB |
| 직접 소자 2.5만 → 20만 | 9.2 → 16.7 s, 355 → 482 MB |
| decoder 32x512 → 64x2048 (200개) | 9.2 → 38.7 s, 355 → 953 MB (출력 net 수에 비례) |
| bus 1,024 → 4,096 bit | 9.2 → 23.8 s, 355 → 516 MB |
| `--mesh --sub-ports 8192 --sub 4` (port 1만 6천 개가 서로 모두 닿는 블록 4개) | 17.6~19.6 s, 434~461 MB (pulsefind `--hier` 81 s, 461 MB) |
| `--inline-cnt 8` (층에 직접 쓴 12단 카운터 8개) | 13.7 s |

남은 비선형 (저장소 README "성능 관련"과 같음): 분주 cell로 이어진 카운터는 단마다 round 한 번(앞 단 root는 그 cell을 분석해야 생기고 다음 단
clock은 층의 inverter를 거침), 같은 master의 문맥 수만큼 분석(`--profile`의 `contexts`로 확인), 펼칠 자식이 생길 때마다 층 전체를 다시 flatten / build.

### loop 시뮬레이션과 출력 행 수 (`benches/gen_loopsim.py`, `benches/gen_rows.py`)

`gen_loopsim.py`: 단마다 data mux(선택, 외부 입력)가 있는 TG flop shift ring 12종. ring 하나가 고정 입력 10개짜리 clock loop라서 loop
시뮬레이션이 2^10 조합을 여러 시작 상태로 돕니다 (`--divide`: 꼬리를 홀수로 닫아 Johnson counter, 분주기). `gen_rows.py`: `TOP > BANK >
ROW > REG` 64 x 64 x 64 x latch 10개 = latch 줄 262만, 모든 cell에 200 bit bus가 지나갑니다. 규칙은 `supply = V.*`, `nmos = nch.*`, `pmos = pch.*`.

| 입력 | 2026-12-07 전 | 지금 (출력 바이트 단위 동일) |
| --- | --- | --- |
| `gen_loopsim.py` | 17.3 s | 1.9 s |
| `gen_loopsim.py --divide` | 18.1 s | 0.5 s |
| `gen_rows.py` (`--latches` 파일) | 4.7 s | 2.7 s |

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
  (`cell .. = short`, 10T 이상은 규칙 없이 open), bus port, master 앞의 `/`, 소문자 keyword.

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
python3 benches/gen_ddr3.py --out chip                     # 64 Mb x8 (기본): subckt 72, flatten 소자 1억 3,500만
python3 benches/gen_ddr3.py --out chip --density 512       # 512 Mb x8: flatten 소자 10억 8,000만
python3 benches/gen_ddr3.py --out t --density 1 --rows 128 --mat-bl 16 --mat-wl 64   # 작은 칩 (flat과 비교용)
sh chip.run        # chip.run에 latchfind / pulsefind / check_truth 명령이 들어 있음 (--clock CK_T:CK_C --clock DQS_T:DQS_C)
python3 benches/check_truth.py chip.truth.json --latches chip.latches.jsonl --pulses chip.pulses.jsonl
```

`--rx-tail enable`은 입력 수신기 tail을 bias rail(VBN) 대신 enable 신호로 만듭니다(둘 다 실제로 쓰는 구조).

측정 기록 (`--hier`, `--rx-tail enable`, 합성에서만 확인):

- main #71에서는 64 Mb 기본형이 latch 0개(CK 수신기에서 clock이 멈춤, 아래 1)였고 512 Mb는 BANK 층에서 메모리 6 GB를 넘었습니다.
- opaque CCC hub(#73, 아래 7)와 펼쳐도 opaque로 남는 자식을 펼치지 않는 수정(#74) 뒤 512 Mb는 latchfind 6.9 s / 226 MB,
  pulsefind 21 s / 250 MB가 되었고 정답 비교 결과는 같았습니다.
- 용량별 (#78: 큰 BANK 층에서 자식 context를 만들고 결과를 쓸 때의 선형 탐색을 hash / 이진 탐색으로 바꾼 뒤, 출력은 byte 단위로 같음).
  당시 놓침은 모든 용량에서 46개였고 지금은 1개입니다 (아래 4).

| 용량 | latchfind | pulsefind |
| --- | --- | --- |
| 64 Mb | 1.8 s, peak 116 MB | 4.8 s, peak 117 MB |
| 512 Mb | 5.0 s, peak 224 MB | 13 s, peak 258 MB |
| 1 Gb | 8.1 s, peak 391 MB | 23 s, peak 459 MB |
| 2 Gb | 16 s, peak 700 MB | 48 s, peak 843 MB |
| 4 Gb | 38 s, peak 1,311 MB | 108 s, peak 1,550 MB |
| 8 Gb | 81 s, peak 2,462 MB | 214 s, peak 2,988 MB |

남은 시간: latchfind 8 Gb는 BANK 층(net 214만, 자식 779개) context 2개(각 약 29 s, net 수에 비례)와 BANK summary 13 s.
pulsefind는 sense amp latch 수백만 줄(4 Gb에서 1.8 GB)을 쓰는 데 약 40%를 씁니다.

IO sense amp latch(512개, `pulse:CK`)의 storage는 모든 용량에서 sense amp 안의 두 node, data는 MIO / MIOB와 tail node입니다. 규칙: opaque CCC 위의
net(`hint_analog`)인 control 입력 중 clock root나 위상이 정해지지 않은 것은 다른 control이 남아 있으면 data로 옮깁니다. pulsefind에서는 MIO에 write
driver를 거친 clock이 닿아 `samples_clock`이 붙고, 작은 칩에서는 sense amp의 `out`에 이웃 bit line과 MIO가 나옵니다.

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

auto precharge timer(flag → ICLK flop 12단 → precharge pulse → flag reset)는 net 85개의 홀수 loop로 잡혀, pulse 생성기인지 보는 toggle
simulation을 loop마다 약 0.1 s 하고 같은 PERI 층을 여는 단계마다 다시 했습니다. #86에서 같은 loop의 결과를 다른 context / 단계에서 재사용해
64 Mb x8 pulsefind가 10.2 s에서 5.2 s가 되었습니다 (출력 같음).

이 칩에서 처음 드러난 문제 (모두 합성 예에서 확인, 실제 칩 결과 아님):

1. **CK 입력 수신기에서 clock이 멈춤 → 칩 전체에서 latch 0개.** tail gate가 bias rail(VBN)이면 VBN의 high/low를 정할
   source / bulk 쓰임이 없어 값 모름이 됩니다(R2). 크기 비교는 없앴으므로 tail을 enable 신호로 만든 `--rx-tail enable`은
   통과합니다. 도구가 값을 추측하지 않고, `[rail]` 줄에 나온 net(clock / latch 결과가 그 값에 달린 supply만, 2026-12-06부터)을 rules 파일의 `rail_high` / `rail_low`로 지정합니다
   (2026-12-04 사용자 결정). `rail_high = VBN|VZQREF`로 기본형 64 Mb / 512 Mb와 enable형 64 Mb 모두 must-find 놓침 0,
   must-not 0 (`--hier`).
2. **tie cell(TIEH / TIEL: gate와 drain을 묶은 MOS)을 발진 loop로 읽음.** 출력이 값 모름이 되어 DLL delay line을 지난
   clock이 멈추고, DLL clock domain의 flop(read 출력, OE / ODT, serializer counter) 51개를 놓칩니다.
3. **pulse로 clock되는 ripple counter**(refresh counter)는 첫 단만 찾고 나머지 단은 `UnclockedBistable` (고침, 아래 4와 같은 원인).
4. **끝나면 스스로 clock을 끄는 구조**(ZQ: SR latch → clock gate → counter → 완료 신호가 SR을 reset)는 전체가 홀수 loop
   하나가 되어 그 안의 flop 36개와 SR latch를 놓쳤습니다 (고침, 2026-12-04). 원인: loop를 clock으로 나눌 때 위상을 모르는
   clock(분주기 출력)이면 첫 clock 입력 하나만 고정해 flop의 CKB / CKI 중 하나가 풀려 있었고, loop 안에서 만든 clock은
   아예 고정하지 않았습니다. 이제 위의 core 나누기로 합성 DDR3 64 Mb / 512 Mb의 must-find 놓침이 46개에서 1개가 됩니다.
   남은 1개는 ZQ 비교기(StrongARM)의 기준 전압 `VZQREF`가 V* 이름이라 gate에만 쓰여 값 모름(R2)이었기 때문입니다: 그 입력
   MOS가 X라 1 ↔ X 변화만 남아 loop가 그래프에서 사라졌습니다. 2026-12-05부터 X 소자가 있는 CCC는 그 변화도 연결로 보아
   (R8) `unknown_rail` 후보로 냅니다. 남은 항목까지 넣은 x4 / x8 / x16, 1 / 64 / 512 Mb 모두 놓침 0, must-not 0, 시간 같음.
   기본형(`--rx-tail bias`)은 결과가 같지만 멈춘 수신기 뒤 cell까지 분석해 512 Mb latchfind 1.1 s → 17 s(449 MB);
   `rail_high = VBN|VZQREF`면 5.8 s, 놓침 0.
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

이슈로 들어온 문제가 합성 칩에서 보이지 않았던 이유와 보강 (2026-12-07, 합성에서만 확인):

| 이슈 | 합성 칩에 없던 것 | 보강 (옵션) |
| --- | --- | --- |
| #94 FIFO pointer | pipe가 2칸(toggle flop 하나)뿐이라 Johnson / one-hot pointer가 없었음 | read pipe 8칸 Johnson pointer(`--pipe`), DQS domain write FIFO(`--wfifo`, pointer는 `--wptr ring`(reset으로 1 하나를 넣는 ring) / `johnson`). latch의 clock이 pointer뿐인 구조 |
| 큰 cell에서 loop simulation 시간 | 모든 master가 소자 256개 이하이고 loop가 작은 std cell 안에만 있어 서로 다른 simulation이 100개 정도 | DLL을 transistor 수준 한 층으로 풀어 씀(`--custom`, gate cell을 한 층에 녹임) |
| "not settled" (변화 0) | 두 root의 clock이 cell 사슬을 지나는 곳이 없었음 | write leveling monitor clock: CK / DQS를 고른 clock이 지연 cell 사슬(`--wl-chain`)을 지나 flop으로 |
| #96 저항 cell | clock 경로에 정의된 저항 strap cell이 없었음 | CLKGEN에 저항 3개 직렬 cell(`SWRES`)과 그 뒤 MOS cap. 보고된 netlist로는 아직 재현하지 못함 |
| #96 SAFF (2026-12-08) | sense-amp flip-flop이 StrongARM + SR(ZQ 비교기)뿐이라, sense 쌍이 스스로 reset하는 홀수 loop가 없었음 | bank address 3 bit를 `SAFFSR`(끝나면 NO가 RST / RSTB를 set해 tail을 끊고 쌍을 다시 precharge, 출력 NOR SR)로 받음. 기본 생성에 포함 |
| 공통 | 생성된 rules로 기본 실행이 멈춤(10T 질문, 지금은 VBN `[rail]`)이라 아무도 결과를 보지 않았고, CI에서 돌리지 않았음 | rules에 `rail_high = VBN`을 쓰고, CI가 작은 칩(`--rows 64 --mat-bl 16 --mat-wl 64`)을 latchfind와 pulsefind `--hier`로 돌려 `check_truth.py --pulses .. --strict`(어느 쪽이든 놓침이나 보고하면 안 되는 latch가 있으면 실패) |

예전 버전으로 확인한 것: `--wptr johnson --wfifo 8`(4단 Johnson)은 #95 이전에서 write FIFO latch 512개를 놓치고 #95부터 찾습니다.
`SAFFSR`은 2026-12-08 이전에서 작은 칩의 must-find 9개(3 bit x sense 쌍 / RST 쌍 / 출력 SR)를 놓치고 이후 찾습니다.
`--wl-chain`의 지연 cell 사슬은 #97 이전에서 `DLYCH round 8 not settled`를 냅니다(기존 DLL의 `DLY8`도 같았지만 실행이 rail에서
멈춰 보지 못했습니다). 큰 cell 한 개의 시간과 출력 줄 수는 합성 칩 규모(64 Mb에서 수천 줄)로는 재현되지 않습니다.

이 보강으로 새로 드러난 놓침 (고침): reset이 자기 inverter / buffer를 거쳐 첫 단에 들어가는 one-hot ring(`RS = !RSTB`로 첫 단을
set, 나머지는 `RSTB`로 clear)은 loop window가 `RSTB`와 `RS`를 서로 다른 입력으로 고정해, reset을 한 번 푼 시작 상태가 나오지
않아 분주기가 아니었습니다(write FIFO latch 256개 놓침, main에서). 이제 고정 입력을 만드는 gate가 loop 밖에 있고 표가 있으며,
입력이 하나 이상이고 그 입력에 clock이나 다른 loop의 net이 없으면, 그 gate를 window에 넣어 계산하고 대신 그 입력을 고정합니다.
고정 입력 수가 늘지 않는 동안 반복하고, 끝에 고정 입력이 처음보다 줄었을 때만 넓힌 window를 씁니다(`merge_held`). 입력이 없는
source(기준 전압 분압기 등)는 전처럼 두 값으로 고정합니다. 테스트 `t_pointer`의 `RPTR2`. 기존 합성 입력(stress, stress x2,
loopsim, rows, 이전 DDR3 64 Mb 두 종류)의 출력은 byte 단위로 같습니다.

### flat (`benches/gen_shiftreg.py`)

`gen_shiftreg.py N`: N x (DFF + INV + NAND2), 블록당 30 MOS. 거의 선형입니다 (2026-11-30).

| 블록 N | MOS | 시간 | 찾은 latch |
| --- | --- | --- | --- |
| 1,000 | 30k | 0.09 s | 2,000 |
| 10,000 | 300k | 0.97 s | 20,000 |
| 50,000 | 1.5M | 6.1 s | 100,000 |

약 450만 MOS flat netlist는 20.7 s입니다. full chip은 flat이 아니라 `--hier`로 돌립니다: 비용은 고유한 (master, clock 문맥) 수와 가장 큰 한 층의 크기에 비례합니다.
`--cone` 예: REG16 2,000개(DFF 32k) + clock과 무관한 NAND 200만 개(약 880만 MOS)에서 full flatten 37.9 s, `--cone` 3.3 s.
