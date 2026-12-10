# pulsefind

pulse generator와 **clock tree나 pulse로 제어되는 모든 latch**를 찾고, latch마다 입력과 제어 net 이름을 돌려줍니다.
트랜지스터 레벨 CDL의 토폴로지만 씁니다 (시뮬레이션 없음). `latchfind` 위에 만들었습니다 (같은 CDL reader, rules 파일
(`--config`), CCC 진리표, clock 전파, latch core 분류). 옵션 표는 [저장소 README](../README.md#4-pulsefind-pulse로-제어되는-latch까지)에 있습니다.

```
cargo run -- ../latchfind/tests/netlists/cells.cdl my.cdl --top TOP --clock CK --clock WCK
cargo run -- tests/netlists/cells.cdl tests/netlists/latches.cdl --top L_MIXED --clock CK --clock WCK --jsonl
cargo test
```

## 흐름

1. latchfind 실행: TOP clock의 clock map과 loop.
2. pulse 검출 (`src/pulse.rs`, R7):
   - **pulse generator**: clock 성격의 stem이 반전 parity가 다른 가지들을 거쳐 net R에 다시 만나고, R의 정상 상태가 어떤 side 입력 값에서도
     stem에 의존하지 않는 경우. edge, 시작, 폭은 단(stage) 수입니다 (CCC 진리표 위의 unit-delay 순서, `src/sim.rs`). 일부 side 입력 값에서만
     생기면 그 조건(예: `EN=1`)을 기록합니다. stem은 data net도 됩니다 (`--data-depth`, address-transition detector 등). mux select, tri-state enable처럼
     latchfind가 극성 edge를 주지 않는 입력 → 출력도 binate edge로 따라갑니다. 게이트 모양에 대한 특례는 없고, stem의 edge에 pulse가 생기면 폭이나
     stem 종류와 상관없이 root입니다. side 입력은 작은 앞단 logic을 region에 넣어 정하므로 clock과 그 반전 같은 묶인 net에 불가능한 값을 주지 않습니다.
     극성이 다른 가지가 만나도 unit delay에서 pulse가 없으면(같은 길이) 확정 pulse는 아닙니다. 그 net에 clock이 없으면 `GLITCHk` root가 되고
     그 뒤 latch에 `possible_glitch`가 붙습니다(실제 지연 차이로 glitch가 생길 수 있음). 한도(side 입력 6개 초과, 표 없는 CCC, 안정되지 않음) 때문에
     어느 side 입력 조합에서도 R이 0/1로 정해지지 않고 R에 clock이 없으면 `PULSEUk` root(`size_limited`, confidence `unknown`)로 냅니다
     (2026-12-07부터, 놓침보다 과검출). R에 clock이 이미 있으면(clock select mux 등) latchfind가 그 clock으로 latch를 찾으므로 내지 않습니다.
   - **self-timed one-shot**: 홀수 cycle loop로, 모든 상수 입력에서 안정되고(여러 지연 배정, inertial) clock 입력이 토글하면 pulse를 내는 것.
     clock이 닿는 홀수 loop인데 pulse도 발진도 확인되지 않으면(너무 큼, 또는 clock 하나를 토글해서는 pulse가 안 남) `ODDLOOPk` root(`unclassified_odd_loop`).
   - TOP clock이 닿지 않는 free-running **oscillator**.
   - 같은 parity의 재수렴(stretcher), binate logic: 보고만 하고 root로 쓰지 않습니다.
3. pulse generator / one-shot / free oscillator 출력을 파생 root(`PULSEk`, `ONESHOTk`, `FREEOSCk`)로 넣고 latchfind를 다시 돌립니다 (`analyze_with`).
4. clock되는 모든 latch core(TransparentLatch, ClockedRegenerative, ClockedOther; keeper와 unclocked bistable 제외)의 I/O (`src/latches.rs`):
   - **ctrl**: core CCC의 clock 입력 전부(다른 root 포함)와 root 기준 phase.
   - **input**: ctrl로 gate되는 pass 소자의 반대쪽 net 중 외부에서 구동되는 것 (TG 앞에 mux가 있으면 mux 출력). 없으면 core CCC의 나머지 gate 입력
     (C2MOS), 그것도 없으면 ctrl net을 만드는 gate의 clock 아닌 입력 (`SN = !(P & D)`이면 D). `--hier`와 같은 규칙(latchfind `latches.rs`).
   - **storage**: core net. **out**: storage net 중 core 밖 logic을 구동하는 것.
   - latchfind가 core를 조건화하지 못했지만 core로 들어가는 ctrl gate pass 소자가 모두 같은 root 값에서 도통하면 그 값에서 transparent한 latch로 봅니다.
5. **review 태그**: 애매한 경우는 따로 보고하지 않고 해당 latch의 `review`에 붙입니다 (비어 있으면 깨끗한 latch).
   - `undecided_loop`: latch loop가 너무 커서 시뮬레이션하지 못함 (R8), 또는 시뮬레이션이 한도(256주기 / 반주기 2^20) 안에 끝나지 않음.
   - `self_timed_loop`: latch가 clock이 들어가고 안정되는 홀수 loop(스스로 reset하는 sense amp) 안에 있음 (latchfind와 같음).
   - `from_data_net`: data net에서 만든 pulse.
   - `unknown_rail`: storage의 CCC에 X 소자 (latchfind와 같음).
   - `size_limited`: side 입력이 너무 많아 열거하지 못함.
   - `free_oscillator`: TOP clock과 무관한 발진기.
   - `possible_glitch` / `unclassified_odd_loop`: `GLITCHk` / `ODDLOOPk` root가 제어하는 latch, 또는 root로 쓰지 않은 같은 판정(그 net에 이미
     clock이 있음)이 storage를 거치지 않고 ctrl net에 닿는 latch.
   - `ctrl_in_own_loop`: ctrl net이 모두 그 latch 자신의 loop 안에서 만들어짐 (스스로 clock을 끄는 counter, PLL 귀환 안의 flop; flat 실행만).
   - `opaque_ccc`, `blackbox_clock`: latchfind와 같음.
   - gated 조건, 폭, ctrl phase를 모르는 것은 review 사유가 아닙니다 (목표는 어느 latch가 clock / pulse로 제어되는가). 조건과 폭은 `root` record에,
     모르는 phase는 ctrl의 `inverted: null`로만 나옵니다.

## `--hier`: full chip

flat 실행은 전체를 펼쳐 메모리가 MOS 수에 비례합니다 (MOS 1개당 약 1 KB, MOS 2억 개면 200 GB 이상으로 추정). full chip은 `--hier`로 돌립니다.

```
pulsefind chip.cdl --top TOP --clock CK --clock WCK --hier --timing > out.jsonl
```

- latchfind `--hier` 위에서 (master, clock 문맥)마다 한 번 분석하고, 층마다 pulse 검출(`src/hier.rs`의 `PulseHook`) 결과를 그 층의 파생 root로 넣어
  다시 분석합니다. 자식 안에서 만든 root는 `XA/XB/PULSE0`처럼 경로가 붙습니다.
- pulse 탐색은 한 층에서 두 번만 돕니다: 첫 분석(자식들이 처음부터 파생 root를 문맥으로 받도록)과 자식 출력이 수렴한 뒤. 수렴 후 파생 root가 바뀌면
  그 층만 한 번 더 돕니다. 작은 자식을 펼칠지는 clock이 닿은 net 집합이 바뀐 라운드에서만 다시 계산합니다. 같은 회로와 같은 clock 상태면 이전 탐색
  결과를 다시 씁니다.
- flat과 같은 탐색 규칙: 각 층에서 그 층이 만든 파생 root를 뺀 분석으로 탐색하고, data에서 만든 root(`from_data_net`, free oscillator; 자식이나
  부모 문맥에서 온 것 포함)가 clock하는 net은 clock stem이 아니라 data net으로 봅니다.
- **latch를 제어하는 pulse만 찾음** (flat도 같음, `--all-findings`면 끔): stem과 재수렴 지점이 latch 제어 입력으로 이어지는 net일 때만 검사합니다
  (`latchfind::summary::ctrl_reach`). 제어 입력은 loop가 지나는 CCC 소자의 gate 중 loop 밖 net(TG latch의 CK / CKB, D는 아님), loop 위 닫힌 자식의
  입력 port(TG 입력 `pass_in` 제외), 자식 요약의 `ctrl_in` port, 부모 쪽에서 제어 입력에 닿는 port입니다 (그래서 같은 master라도 출력이 latch를
  제어하는 instance와 아닌 instance는 따로 분석). level shifter와 keeper loop도 loop이므로 실제 latch보다 넓게 봅니다. data pulse가 flop D(TG)에만
  닿으면 D는 `input`이고 그 pulse root는 나오지 않습니다.
- 펼치는 작은 자식: clock net에서 갈라졌다 다시 만나는 경로(이 층 logic과 자식 요약의 `comb_reach`로 판단, 48단 이내, storage를 지나지 않음) 위에 있고
  latch 제어 입력으로 이어지는 net에 붙은 소자 256개 이하 자식만. gate cell로 만든 chop(지연 cell + NAND)은 이렇게 한 층에서 보입니다. 나머지는
  상자로 두고 자식 문맥마다 한 번 분석합니다.
- `--hier-open-all`: clock이 닿지 않는 작은 자식도 펼침 (clock이 닿는 cell 안의 ATD). clock이 전혀 닿지 않는 cell은 분석하지 않으므로 그 안의
  data pulse는 flat 실행으로만 찾습니다.
- `--data-budget N`: 한 층에서 data net 출발 재수렴 검사를 N번 하면 남은 data stem을 건너뛰고 끝에 `[pulsefind] warning:`으로 층 이름과 수를
  출력합니다 (예: 합성 랜덤 logic 층은 stem 약 2,500개 중 1,500~2,500개 건너뜀, 검사 한 번에 1~1.5 s). 그 층의 ATD가 빠질 수 있으니 필요하면
  값을 올리거나 0(무제한)으로 돌립니다.
- 같은 모양의 재수렴 영역(clock 가지마다 반복되는 chop 등)은 한 번만 시뮬레이션합니다: 영역의 CCC와 진리표, stem / 출력 / side 입력의 연결을
  번호로 바꾼 모양이 같으면 결과가 같으므로 앞의 결과를 씁니다 (층과 문맥을 넘어 공유, 결과는 메모 없이 돈 것과 같음).
- 정의 없는 cell 처리, `--timing`, `--profile FILE`은 latchfind와 같습니다. `--timing`은 더해서 `[pulse] level hook:` 줄(탐색 수, 단계별 시간,
  재수렴 지점 수와 실제로 시뮬레이션한 수, 파생 root를 뺀 재분석 시간)과 `[hier] cell results size (approx.):` 줄(끝까지 유지하는 cell 결과의
  대략 크기: latch record, box use, 파생 root, 나머지)을 출력합니다. 느리거나 RSS가 클 때 이 두 줄을 같이 보면 어디가 큰지 알 수 있습니다.
- 출력 record 종류와 이름은 flat과 같습니다. pulse 관련 review 코드는 이름 없이 latch에 붙고 자세한 내용(조건, 폭, stem)은 `root` record에 있습니다.

시험 netlist 10개(latch가 있는 모든 경우)에서 flat과 같은 latch / ctrl / input과 같은 종류의 root를 찾습니다 (`tests/hier.rs`, ATD는 `--hier-open-all`에서).

측정 (2026-12-02, 4 core, release, 생성기는 `benches/`). 생성기의 MOS model은 `pch` / `nch`이므로 rules 파일에 `nmos = nch.*`, `pmos = pch.*`가 필요합니다.

| netlist | flat | `--hier` |
| --- | --- | --- |
| DRAM형 계층 `gen_dram.py 1 2 2 4 4` (MOS 110만) | 9.4 s, 1,130 MB | 0.1 s, 13 MB |
| DRAM형 계층 `gen_dram.py 2 8 8 8 8` (MOS 1억 4천만, latch 32만 7천) | (추정 약 140 GB) | 2.6 s, 13 MB |
| 넓은 한 층 `gen_wide.py 20000 200` (MOS 86만, slice 200종) | 19.0 s, 619 MB | 1.5 s, 53 MB |
| `latchfind/benches/gen_chip.py` 기본 (MOS 2억 2천만, latch 16만 9천) | - | 5.6 s, 90 MB |
| `gen_chip.py --flat-cells 8000 --variants 400` (MOS 2억 3천만, latch 56만) | - | 78 s, 471 MB |
| `gen_chip.py --flat-cells 400000 --peri 20000 --variants 400` (latch 29만) | - | 29 s, 240 MB |
| clock 체인 `gen_chain.py 100 10 cells.cdl 0 100000` (버퍼 cell / 인버터 100단, 10단마다 chop + latch, data 소자 20만) | 1.0 s, 209 MB | 3.6 s, 204 MB |
| 같은 체인, 버퍼 cell에 곁가지 인버터 200개 (극성 요약이 없는 큰 cell) | 1.1 s | 3.3 s, 209 MB |

pulse generator가 많은 peri 모양 (`benches/gen_pulse_peri.py --pg N`: 한 블록에 clock 가지 N개, 가지마다 chop pulse와 TG latch 4개, 5개 중 1개는
pulse를 다시 chop, 7개 중 1개는 data로 만든 ATD pulse; 블록 6종을 CK / CKB / pulse 위에 두고 TOP에 16번)에서 `--hier` (2026-12-10, 4 core):

| `--pg` | 파생 root (instance) | latch | 전 | 후 |
| --- | --- | --- | --- | --- |
| 1600 | 18만 | 61만 | 48.7 s, 295 MB | 26.9 s, 294 MB |
| 3200 | 37만 | 123만 | 145 s, 569 MB | 64 s, 568 MB |
| 6400 | 74만 | 246만 | 386 s, 1,117 MB | 136 s, 967 MB |

전에는 닫힌 인버터 cell 쌍 목록을 자식 instance / CCC마다 처음부터 훑었고(층 크기의 제곱), 같은 모양 chop을 가지마다, 그리고 위쪽 stem마다 다시
시뮬레이션했고, 출력 때 파생 root record를 전부 메모리에 모았습니다. 결과 출력은 전과 바이트 단위로 같습니다.

`gen_dram.py`의 SUB에는 1T1C 배열 4개, sense amp 32개(SAE), chop pulse generator, pulse로 clock되는 TG latch 8개가 있습니다. flat은 bit line이
access transistor 64개와 한 CCC(입력 14개 초과)라 sense amp를 latch로 보지 못하지만, `--hier`는 배열을 상자로 두므로 sense amp도
latch(ClockedRegenerative)로 나옵니다.

## 출력

기본은 텍스트, `--jsonl`은 한 줄에 객체 하나입니다. 파생 root는 latch를 하나 이상 제어할 때만 나옵니다 (모두 보려면 `--all-findings`).
net 이름은 flat 이름입니다 (각 net의 가장 위쪽 이름, instance 안은 `inst/net`).

```
{"type":"root","name":"PULSE0","kind":"pulse_generator","net":"PB","source":"WCK","stem":"WCK","stem_stage":0,"confidence":"high","condition":null,"pulses":[{"edge":"rise","level":"0","start_stages":1,"width_stages":3}]}
{"type":"latch","id":0,"class":"TransparentLatch","root":"PULSE0","transparent_when":0,"transparent_during_pulse":true,"ctrl":[{"net":"PB","root":"PULSE0","phase":"+"},{"net":"P","root":"PULSE0","phase":"-"}],"input":["QF"],"input_is_clock":false,"storage":["XL/N1","XL/N2"],"out":["XL/N2"],"review":[]}
```

## 한계

- pulse 폭은 ps가 아니라 단 수입니다. 짧은 pulse가 살아남는지는 시뮬레이션이 필요합니다 (소자 크기는 보지 않음, R3).
- domino / precharge 노드로 만든 pulse, 지연 경로 안의 loop(Schmitt), ratioed 소자의 싸움(X, R3), RC 등 analog 지연(capacitor 무시, R3)으로 만든 pulse는 다루지 않습니다.
- 진리표가 없는 큰 CCC, 입력 4개 초과 side logic CCC, 6개 초과 side 입력은 `size_limited`입니다. 그 net에 clock이 없으면 `PULSEUk` 후보로 냅니다.
- flat 실행 속도 참고: buffer tree 위 latch instance 400개에 약 0.34 s (driver 하나가 latch 8개를 구동해도 모두 찾음).
