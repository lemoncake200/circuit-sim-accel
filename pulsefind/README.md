# pulsefind (프로토타입)

Pulse generator와 **clock tree나 pulse로 제어되는 모든 latch**를 찾고, 각 latch의 입력과 제어
net 이름을 돌려줍니다. 트랜지스터 레벨 CDL만, 토폴로지만 사용합니다 (시뮬레이션 없음).
`latchfind` 위에 만들었습니다 (같은 CDL reader, rules 파일, CCC 진리표, clock 전파, latch core 분류).

```
cargo run -- ../latchfind/tests/netlists/cells.cdl my.cdl --top TOP --clock CK --clock WCK
cargo run -- tests/netlists/cells.cdl tests/netlists/latches.cdl --top L_MIXED --clock CK --clock WCK --jsonl
cargo test
```

`--config rules.cfg`는 latchfind의 rules 파일(supply / nmos / pmos / std_cell regex)을 받습니다.

## 흐름

1. latchfind 1차 실행: TOP clock에서 만든 clock map, loop.
2. Pulse 검출 (`src/pulse.rs`):
   - **pulse generator**: clock 성격의 stem이 반전 parity가 서로 다른 가지들을 거쳐 net R에
     도달하고, R의 Boolean 정상 상태가 어떤 side 입력 값에서도 stem에 의존하지 않는 경우.
     Edge, 시작, 폭은 단(stage) 수로 셉니다 (CCC 진리표 위의 unit-delay 순서, `src/sim.rs`).
     Side 입력 조건(enable, bias)은 보관하고, 일부 side 입력 값에서만 펄스가 생기면 그 조건
     (예: `EN=1`)을 기록합니다. Stem은 clock net뿐 아니라 data net도 됩니다(`--data-depth`,
     address-transition detector 등). Mux select, tri-state enable처럼 latchfind가 극성 edge를
     주지 않는 CCC 입력→출력 쌍도 binate edge로 따라갑니다. 게이트 모양에 대한 특례는 없습니다.
     stem의 edge에 pulse가 생기면 폭(단 수)이나 stem 종류(clock / data)와 상관없이 모두 root입니다
     (2026-12-04 R7 정리: 이전에는 data에서 만든 3단 미만 pulse를 root로 쓰지 않았음). Side 입력은 작은
     앞단 logic을 region에 넣어 정하므로 clock과 그 반전처럼 서로 묶인 net에 불가능한 값 조합을 주지
     않습니다. 극성이 다른 가지가 만나도 unit delay에서 pulse가 생기지 않으면(같은 길이) root가 아니고
     latch에 `possible_glitch`만 붙입니다.
   - **self-timed one-shot**: 홀수 cycle이 있는 loop로, 모든 상수 입력에서 안정되고
     (여러 지연 배정, inertial) clock 입력이 토글하면 펄스를 내는 것.
   - TOP clock에서 도달하지 않는 free-running **oscillator**.
   - 같은 parity의 재수렴(stretcher), binate logic: 보고만 하고 root로 쓰지 않습니다.
3. 각 pulse generator / one-shot / free oscillator 출력은 파생 clock root(`PULSEk`,
   `ONESHOTk`, `FREEOSCk`)가 되고 latchfind를 다시 실행합니다 (`analyze_with`). 그래서
   pulse와 그 보수로 clock되는 latch가 그 root로 조건화됩니다.
4. clock되는 모든 latch core의 latch I/O (`src/latches.rs`) (TransparentLatch,
   ClockedRegenerative, ClockedOther; keeper와 unclocked bistable은 제외):
   - **ctrl**: core CCC의 clock 입력 전부(root가 다른 clock 포함)와 각 root 기준 phase;
   - **input**: ctrl로 gate되는 pass 소자의 반대쪽 net 중 외부에서 구동되는 것 (TG 앞에 mux가
     있으면 mux 출력, select는 아님). 없으면 core CCC의 나머지 gate 입력 (C2MOS 입력). 그래도
     없으면 ctrl net을 만드는 gate의 clock이 아닌 입력 (pulse로 gate된 set/reset:
     `SN = !(P & D)`이면 D). `--hier`와 같은 규칙(latchfind `latches.rs`)입니다;
   - **storage**: core net.
   - **out**: storage net 중 core 밖의 logic을 구동하는 것 (latch 출력).
   latchfind가 core를 조건화하지 못했지만 core로 들어가는 ctrl gate pass 소자가 모두 같은
   root 값에서 도통하면, 그 값에서 transparent한 latch로 보고합니다.
5. **review 태그**: pulse는 latch에 닿을 때만 의미가 있으므로, 애매한 경우는 따로 보고하지 않고
   해당 latch 레코드의 `review` 목록에 붙입니다 (비어 있으면 깨끗한 latch):
   - `undecided_loop`: latch loop가 너무 커서 시뮬레이션하지 못함 (R8).
   - `from_data_net`: data net에서 만든 pulse.
   - `unknown_rail`: storage의 CCC에 X 소자(값 모름 supply가 gate에 닿는 MOS)가 있음 (latchfind와 같음).
   - pulse가 특정 side 입력 조건에서만 생기는 것(gated)과 폭(단 수)은 latch 검토 사유가 아니라
     root record의 정보로만 둡니다 (목표는 어느 latch가 clock / pulse로 제어되는가이고, 언제
     뜨는지나 폭의 정상 여부가 아님. ctrl phase를 모르는 것도 같은 이유로 코드를 달지 않고
     ctrl의 `inverted: null`로만 나옵니다).
   - `size_limited`: side 입력이 너무 많아 열거하지 못함. `free_oscillator`: TOP clock과 무관한 발진기.
   - `possible_glitch` / `unclassified_odd_loop`: root로 쓰지 않은 애매한
     검출 결과가 storage를 거치지 않고 이 latch의 ctrl net에 도달함 (예: gated clock의 enable에
     만나는 같은 길이의 가지).
   - `unclassified_odd_loop`는 clock이 닿지만 너무 커서 pulse / 발진을 확인하지 못한 홀수 loop에도 붙습니다.
     이 loop는 버리지 않고 `ODDLOOPk` root로 만들어 뒤 latch를 저신뢰 후보로 냅니다.
   - 저신뢰 후보 코드 `opaque_ccc`, `blackbox_clock`은 latchfind와 같습니다
     ([latchfind/README.md](../latchfind/README.md)).

## `--hier`: full chip (subckt별 분석, instance마다 재사용)

기본(flat) 실행은 netlist 전체를 펼치므로 메모리가 MOS 수에 비례합니다 (아래 측정에서 MOS 1개당
약 1 KB, MOS 2억 개 규모면 200 GB 이상으로 추정). 또 같은 pulse generator가 instance마다 따로
검출됩니다. Full chip은 `--hier`로 돌립니다:

```
pulsefind chip.cdl --top TOP --clock CK --clock WCK --hier --timing > out.jsonl
```

- latchfind의 `--hier`(`latchfind/src/hier.rs`) 위에서 돕니다: 각 subckt를 자기 층만 만들고
  (자식은 닫힌 상자), (master, clock 문맥)마다 한 번만 분석해 모든 instance가 결과를 같이 씁니다.
- 분석하는 층마다 pulse 검출을 돌리고(`src/hier.rs`의 `PulseHook`), 찾은 pulse / one-shot /
  free oscillator 출력을 그 층의 파생 root로 넣어 다시 분석합니다. 자식 안에서 만든 root는 이름에
  instance 경로가 붙습니다 (`XA/XB/PULSE0`).
- pulse 탐색은 한 층에서 두 번만 돕니다: 첫 분석(자식들이 처음부터 파생 root를 문맥으로 받도록)과,
  자식 출력이 수렴한 뒤입니다. 그 사이 라운드마다 다시 탐색하지 않습니다. 수렴 후 탐색에서 파생 root가
  바뀌면 그 root를 넣고 그 층만 한 번 더 돕니다. 작은 자식을 펼칠지(`--hier-open-all`이 아닐 때
  재수렴 경로 검사)도 clock이 닿은 net 집합이 바뀐 라운드에서만 다시 계산합니다.
- **flat과 같은 탐색 규칙**: flat은 TOP clock만으로 한 번 탐색하고 그 결과를 root로 넣습니다.
  `--hier`도 각 층에서 그 층이 만든 파생 root를 뺀 분석으로 탐색하고, data net에서 만든 root
  (`from_data_net`, free oscillator; 자식이나 부모 문맥에서 온 것 포함)가 clock하는 net은 clock stem이
  아니라 data net으로 봅니다. 이전에는 랜덤 logic의 data pulse root 하나가 블록 전체를 clock net으로
  만들어 다음 라운드에서 net 수천 개를 clock stem(48단, 상한 없음)으로 다시 탐색했습니다 (합성 칩에서
  pulse 탐색만 300 s 이상).
- 같은 회로와 같은 clock 상태(라운드에서 seed가 바뀌지 않았거나 다른 문맥이 같은 net을 clock)면
  이전 탐색 결과를 다시 씁니다.
- **latch를 제어하는 pulse만 찾음** (flat도 같음, `--all-findings`면 끔): stem과 재수렴 지점이 latch
  제어 입력으로 이어지는 net일 때만 검사합니다 (`latchfind::summary::ctrl_reach`). 제어 입력은 loop가
  지나는 CCC 소자의 gate 중 loop 밖의 net (TG latch의 CK / CKB; D는 channel 입력이라 아님), loop 위의
  닫힌 자식 cell의 입력 port (NAND cell로 만든 SR latch; TG 입력 `pass_in` 제외), 자식 요약의
  `ctrl_in` port(안에서 제어 입력에 닿는 port), 그리고 부모 쪽에서 제어 입력에 닿는 port입니다
  (부모가 자식 문맥에 넣어 줌; 그래서 같은 master라도 출력이 latch를 제어하는 instance와 아닌 instance는
  따로 분석). level shifter나 keeper loop도 loop이므로 실제 latch보다 넓게 봅니다.
  효과 (합성 full chip): 랜덤 logic 층의 data pulse 탐색이 거의 사라져 pulse 탐색 58 s → 0.2 s. 결과도 바뀝니다: 전에는 랜덤 logic에서 만든 data pulse가 flop의 D 입력(TG)에 닿으면
  그 D를 ctrl로 보고 latch에 `samples_clock`과 root `multi` / data pulse root를 붙였는데 (latch 4,598개),
  이제 D는 `input`이고 그 data pulse root는 나오지 않습니다 (196개). latch 목록과 class는 같습니다.
- **어떤 작은 자식을 펼치나**: clock net에서 두 갈래로 나뉘었다가 다시 만나는 경로(이 층의 logic과
  자식 요약의 port 간 도달 관계로 판단, 48단 이내) 위에 있고 latch 제어 입력으로 이어지는 net에 붙은
  소자 256개 이하의 자식만 펼칩니다. 경로는 storage(loop)를 지나지 않습니다 (자식 요약의
  `comb_reach`; flat 탐색도 loop에서 멈춤). 전에는 shift chain처럼 clock이 flop의 CK로, 또 앞 flop의
  Q를 거쳐 D로 오는 것도 재수렴으로 보고 flop 수만 개를 펼쳤습니다 (flop 2만 개 층: 소자 48만 개 층).
  gate cell로 만든 chop(지연 cell + NAND)은 이렇게 한 층에서 보입니다. 그 밖의 자식은 상자로 두고
  자식 문맥마다 한 번 분석합니다 (pulse generator가 자기 cell 안에 있으면 그 cell에서 찾음).
- 정의도 규칙도 없는 cell이 있으면 latchfind와 같이 분석 전에 멈추고 목록과 규칙 초안을 출력합니다
  (`latchfind --check`). `--allow-undefined`를 주면 그 cell들을 black box로 읽고 계속합니다 (flat, `--hier` 모두).
- `--hier-open-all`: clock이 닿지 않는 작은 자식까지 펼칩니다. clock이 닿는 cell 안에서 data
  net으로 만든 pulse(address-transition detector)를 찾을 때 씁니다. clock이 전혀 닿지 않는 cell은
  `--hier`에서 분석하지 않으므로, 그런 cell 안의 data pulse는 flat 실행으로만 찾습니다.
- 출력은 JSONL이며 record 종류와 이름은 flat과 같습니다 (`root`, `latch`; net 이름은 flat 경로).
  latch record의 `review` 중 pulse 관련 코드는 이름 없이 붙고(`from_data_net` 등),
  자세한 내용(조건, 폭, stem)은 해당 `root` record에 있습니다. latch의 `out`은 latchfind 정의
  (storage를 읽는 쪽의 출력 net)를 따릅니다.
- `--data-budget N` (기본 20000, flat에도 적용): 한 층에서 data net 출발 재수렴 검사를 N번 하면 남은
  data stem은 건너뜁니다. 랜덤 logic 층(합성 칩의 LOGIC, 소자 3만)은 stem 약 2,500개 중 1,500~2,500개를
  건너뛰고 검사 한 번에 약 1~1.5 s입니다. 건너뛴 층은 끝에 `[pulsefind] warning:`으로 이름과 수를
  출력합니다; 그 층의 data pulse(ATD)가 빠질 수 있으니 필요하면 값을 올리거나 0(무제한)으로 돌립니다.
  clock net 출발 탐색은 제한하지 않습니다.
- `--timing`: 분석한 (master, 문맥) 수, 가장 큰 층의 크기, 펼친 자식 수, 전체 시간과 peak RSS, 그리고
  latchfind `--hier`의 `[hier] steps:` 줄(`level hook` = pulse 탐색 시간)과 자기 시간이 긴 층 12개.
- `--profile FILE`: cell별 크기, 시간, RSS를 이름 없이 JSON 줄로 씁니다 (latchfind README의
  `--profile` 참고; `latchfind/benches/profile_report.py`로 요약).

시험 netlist 10개(latch가 있는 모든 경우)에서 flat과 같은 latch / ctrl / input, 같은 종류의
root를 찾습니다 (`tests/hier.rs`; ATD는 `--hier-open-all`에서).

측정 (2026-12-02, 이 컨테이너 4 core, release; 생성기는 `benches/`).
생성기 netlist의 MOS model은 `pch` / `nch`이므로 rules 파일에 `nmos = nch.*`, `pmos = pch.*`가
필요합니다 (R1: model 규칙에 맞지 않는 MOS가 있으면 실행이 멈춤):

| netlist | flat | `--hier` |
| --- | --- | --- |
| DRAM형 계층 `gen_dram.py 1 2 2 4 4` (MOS 110만) | 9.4 s, 1,130 MB | 0.1 s, 13 MB |
| DRAM형 계층 `gen_dram.py 2 8 8 8 8` (MOS 1억 4천만, latch 32만 7천) | (돌리지 않음, 추정 약 140 GB) | 2.6 s, 13 MB |
| 넓은 한 층 `gen_wide.py 20000 200` (MOS 86만, 서로 다른 slice 200종) | 19.0 s, 619 MB | 1.5 s, 53 MB |
| full chip 모양 `latchfind/benches/gen_chip.py` 기본값 (subckt 6,036개, flatten 시 MOS 2억 2천만, latch 16만 9천) | (돌리지 않음) | 5.6 s, 90 MB (이 변경 전 416 s) |
| `gen_chip.py --flat-cells 8000 --variants 400` (X 줄 90만, MOS 2억 3천만, latch 56만) | (돌리지 않음) | 78 s, 471 MB (이 변경 전: 6분 넘게 돌다 중단, 층 하나 소자 42만 개로 펼침) |
| `gen_chip.py --flat-cells 400000 --peri 20000 --variants 400` (logic 한 층 셀 5만 개, flop 2만 개 한 층, latch 29만) | (돌리지 않음) | 29 s, 240 MB |
| clock 체인 `gen_chain.py 100 10 cells.cdl 0 100000` (버퍼 cell과 인라인 인버터가 번갈아 100단, 10단마다 chop + latch, 같은 층에 data 소자 20만) | 1.0 s, 209 MB | 3.6 s, 204 MB (2026-12-03 이전: 24 s, 층을 11번 다시 펼침) |
| 같은 체인, 버퍼 cell에 곁가지 인버터 200개 (`gen_chain.py 100 10 cells.cdl 200 100000`, 극성 요약이 없는 큰 cell) | 1.1 s | 3.3 s, 209 MB (2026-12-03 이전: 24 s, 64 rounds 미수렴) |

`gen_dram.py`의 SUB에는 1T1C 배열 4개, sense amp 32개(SAE), chop pulse generator, pulse로 clock되는
TG latch 8개가 있습니다. flat 실행은 bit line이 배열의 access transistor 64개와 한 CCC로 묶여
(입력 14개 초과) sense amp를 latch로 보지 못하지만, `--hier`는 배열을 상자로 두므로 sense amp도
latch(ClockedRegenerative)로 나옵니다.

## 출력

기본은 텍스트이고, `--jsonl`은 한 줄에 객체 하나를 줍니다. 파생 root는 latch를 하나 이상
제어할 때만 출력합니다. latch에 닿지 않는 pulse와 기타 검출 결과까지 모두 보려면
`--all-findings`를 붙입니다.

```
{"type":"root","name":"PULSE0","kind":"pulse_generator","net":"PB","source":"WCK","stem":"WCK","stem_stage":0,"confidence":"high","condition":null,"pulses":[{"edge":"rise","level":"0","start_stages":1,"width_stages":3}]}
{"type":"latch","id":0,"class":"TransparentLatch","root":"PULSE0","transparent_when":0,"transparent_during_pulse":true,"ctrl":[{"net":"PB","root":"PULSE0","phase":"+"},{"net":"P","root":"PULSE0","phase":"-"}],"input":["QF"],"input_is_clock":false,"storage":["XL/N1","XL/N2"],"out":["XL/N2"],"review":[]}
```

Net 이름은 flat 이름입니다 (각 net의 가장 위쪽 이름, instance 안은 `inst/net`).

## 한계

- Pulse 폭은 ps가 아니라 단 수입니다; 짧은 펄스가 살아남는지는 시뮬레이션이 필요합니다 (소자 크기는 보지 않음, R3).
- Flat 실행: buffer tree 위의 latch instance 400개에 약 0.34초 (driver 하나가 latch 8개를
  구동해도 모두 찾음, latchfind가 static gate 출력에서 CCC를 자르기 때문).
- Domino/precharge 노드로 만든 펄스는 pulse로 판정하지 않습니다. 지연 경로 안의 loop(Schmitt), ratioed
  소자의 싸움(X, R3), RC 등 analog 지연 소자(capacitor는 무시, R3)로 만든 펄스도 다루지 않습니다.
- 진리표가 없는 큰 CCC, 입력이 4개를 넘는 side logic CCC, 6개를 넘는 side 입력은 크기 제한으로
  끊깁니다 (`size_limited`).
