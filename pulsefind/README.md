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
     Side 입력 조건(enable, bias)은 보관합니다.
   - **self-timed one-shot**: 홀수 cycle이 있는 loop로, 모든 상수 입력에서 안정되고
     (여러 지연 배정, inertial) clock 입력이 토글하면 펄스를 내는 것.
   - TOP clock에서 도달하지 않는 free-running **oscillator**.
   - 같은 parity의 재수렴(stretcher), binate logic: 보고만 하고 root로 쓰지 않습니다.
3. 각 pulse generator / one-shot / free oscillator 출력은 파생 clock root(`PULSEk`,
   `ONESHOTk`, `FREEOSCk`)가 되고 latchfind를 다시 실행합니다 (`analyze_with`). 그래서
   pulse와 그 보수로 clock되는 latch가 그 root로 조건화됩니다.
4. clock되는 모든 latch core의 latch I/O (`src/latches.rs`) (TransparentLatch,
   ClockedRegenerative, ClockedOther; keeper와 unclocked bistable은 제외):
   - **ctrl**: 조건 root의 clock인 core CCC 입력과, 그 root 기준 phase;
   - **input**: storage에서 ctrl로 gate되는 pass 소자를 거쳐 도달하는 net 중 외부에서 구동되는 것
     (완전한 gate 출력, top 포트, 또는 구동 안 됨), 그리고 storage 쪽 소자의 gate 중
     storage도 ctrl도 아닌 것 (C2MOS 입력);
   - **storage**: core net.
   latchfind가 core를 조건화하지 못했지만 core로 들어가는 ctrl gate pass 소자가 모두 같은
   root 값에서 도통하면, 그 값에서 transparent한 latch로 보고합니다.

## 출력

기본은 텍스트이고, `--jsonl`은 한 줄에 객체 하나를 줍니다:

```
{"type":"root","name":"PULSE0","kind":"pulse_generator","net":"PB","source":"WCK","stem":"WCK","stem_stage":0,"confidence":"high","condition":null,"pulses":[{"edge":"rise","level":"0","start_stages":1,"width_stages":3}]}
{"type":"latch","id":0,"class":"TransparentLatch","root":"PULSE0","transparent_when":0,"transparent_during_pulse":true,"ctrl":[{"net":"PB","root":"PULSE0","phase":"+"},{"net":"P","root":"PULSE0","phase":"-"}],"input":["QF"],"input_is_clock":false,"storage":["XL/N1","XL/N2"]}
```

Net 이름은 flat 이름입니다 (각 net의 가장 위쪽 이름, instance 안은 `inst/net`).

## 한계

- Pulse 폭은 ps가 아니라 단 수입니다; 짧은 펄스가 살아남는지는 W/L이나 시뮬레이션이 필요합니다.
- Flat만 지원; buffer tree 위의 latch instance 400개에 약 0.34초 (driver 하나가 latch 8개를
  구동해도 모두 찾음, latchfind가 static gate 출력에서 CCC를 자르기 때문).
- Domino/precharge 펄스와 지연 경로 안의 loop(Schmitt)는 다루지 않습니다.
