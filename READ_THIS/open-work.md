# 남은 일과 결정 이력

2026-12-21 기준입니다. 고치거나 정하면 이 문서를 고칩니다 (끝난 항목은 지우고, 결정은 아래 "결정 이력"에 한 줄).
확인 근거는 모두 합성 netlist입니다. 실제 netlist에서 확인된 것은 따로 적었습니다.

## 1. 되돌린 `--hier` 수정 다시 넣기 (가장 먼저)

**상황**: 2026-12-15 큰 실제 칩에서 #115 / #116 뒤 `--hier` 시간과 peak RSS가 크게 늘고, 일부 층이 수렴하지 않고(round limit),
latch가 조금 줄었다는 보고가 있었습니다(K4, [user-queries.md](user-queries.md)). 합성 칩에서는 재현되지 않았습니다(+10~20%만).
사용자 결정으로 latch 분석을 eb3dd33 동작으로 되돌렸습니다 (commit 8a9bc22, #119). 그래서 #115 / #116이 고친 `--hier` 대 flat 차이가
다시 있습니다: 무작위 계층 900개 중 234개에서 flat만 찾는 latch (`latchfind/benches/hier_fuzz_known.txt`, 수정이 있을 때는 3개).

되돌린 수정 (원래 commit은 `git show c6f2653`, `git show 3114f43`, 되돌린 commit은 `git show 8a9bc22`):

| 원래 | 수정 | 고친 것 |
| --- | --- | --- |
| #115 c6f2653 | clock 고정점의 순서 의존 제거: `--clock` net은 고정(dynamic 아님), source마다 `src` 기록(`SrcBy`), CCC마다 `src` 하나, loop 판정 / 적용을 Jacobi 방식으로 | 같은 회로가 처리 순서에 따라 다른 clock을 받던 것 |
| #115 | `circuit.rs` stub: 읽히지 않는 net으로 TG가 이어진 TOP port도 source, stub은 static driver 판정에서 빼기, driver → stub pass 소자 끊기 | 계층에 따라 CCC 경계가 달라지던 것 |
| #115 | 고정점 중 만든 BBOX root를 재시작 뒤에도 유지 | |
| #116 3114f43 | 한 parent net에 묶인 자식 port를 자식 안에서 합침(`Flat::join_ports`, memo key에 포함) | D = QB처럼 묶인 port |
| #116 | 부모 / 닫힌 자식이 만든 static 반전 쌍을 `Circuit::ext_inv`(`CellSummary::inv_ports`)로 | cell 너머 CK / CKB 상관 |
| #116 | 동적 latch에서 모든 clock root를 시도 (전에는 번호가 가장 낮은 root만) | flat과 `--hier`의 root 번호 차이 |
| #116 | CCC 모양 signature에 "입력이 CCC 안의 net인지"를 넣음 (cache `VERSION` 6) | 모양이 같고 그것만 다른 CCC가 cache를 같이 써서 영향 edge가 실행 순서에 따라 빠짐 (flat에도 있는 오류). 합성 DDR3 sense amp strip의 `SANEN → bit line` 경로. reach pairs 1.5~2배는 이것 때문 |

**할 일**:

1. 실제 칩에서 지금 main과 eb3dd33이 같은지(시간, RSS, latch 수, `did not settle` 경고) 확인합니다 (K4 0번).
2. 한 번에 **한 수정씩** 다시 넣습니다. 넣을 때마다 `ci/local-ci.sh`, `tools/regress.py --base <직전> --set full`,
   실제 칩에서 `--timing --profile` + `profile_report.py --compare`. 시간 / RSS가 튀는 수정을 찾으면 그 수정만 다르게 구현합니다.
3. 넣을 때마다 `hier_fuzz_known.txt`에서 깨끗해진 case를 지웁니다. 원래 PR의 줄인 회귀 case(`latchfind/tests/hier_fuzz.rs`,
   `tests/netlists/hier_fuzz/`, 19 + 7개)도 `git show c6f2653 -- latchfind/tests` / `git show 3114f43 -- latchfind/tests`로 되살립니다.
4. 수정이 모두 들어가도 남는 차이 3개(설명은 3114f43의 `hier_fuzz_known.txt`): 154:4, 154:5(다른 cell에서 X AND NOT X로 만든 상수 data
   입력: flat은 clock 한 위상에서 강제된 값으로 보아 동적 latch, `--hier`는 "clock으로 강제됨"을 port 너머로 넘기지 않음), 46:5(여러
   instance의 TG mux가 TOP clock net을 읽고 구동: flat은 전체가 한 혼합 loop, `--hier`는 instance마다 홀수 loop = 발진기).

## 2. 알려진 놓침과 조용한 곳

"놓침 > 과검출" 원칙에 따라 아래를 줄이는 것이 다음 일입니다. 바꿀 때 분류 규칙이 늘어나면 사용자에게 먼저 묻습니다.

- black box로 둔 차동 수신기 출력이 flop D(pass gate)로 다시 들어가고 그 flop clock이 같은 출력에서 나옴(write leveling):
  `OSC`로 보여 그 net을 ctrl로 쓰는 latch 2개를 놓침 (합성 DDR3 `blackbox = RXAMP`). README "놓침".
- 싸움(X)으로 clock이 멈추는 곳은 stderr `[clock-end]`에만 나오고 후보가 되지 않음.
- 여러 root의 clock이 black box로 들어가면 BBOX root를 만들지 않음 (사용자: black box는 분석하지 말라는 뜻이니 그대로 둠, 2026-12-07).
- 동적 latch / opaque 쌍은 위상을 아는 한 root의 clock이 있어야 함.
- `--hier`의 경계 메모(`boundary_ccc`, `boundary_loop`)는 stderr에만 (그 loop의 latch를 놓칠 수 있음).
- pulsefind: cycle 열거 한도를 넘은 loop는 건너뜀. `--hier`는 clock이 닿는 cell에서만 data net 출발 pulse를 찾음(flat은 어디서나).
- 규칙상 한계(capacitor 결합, ratio 회로, 입력 14개 초과 CCC 등)는 README "찾을 수 없음". 실제로 얼마나 쓰이는지는 Q5.

## 3. 성능

- 남은 비선형: 분주 cell로 이어진 카운터는 단마다 round 하나, 같은 master의 문맥 수만큼 분석, 펼칠 자식이 생길 때마다 층 전체를 다시
  flatten / build. latchfind의 flop 사슬도 pulsefind처럼 단마다 다시 펼침(pulsefind는 2026-12-10에 고침; latchfind에 같은 방식을 넣으면
  합성 칩에서 빨라지지 않고 review / data 일부가 바뀌어 보류).
- root가 많은 실행(여러 PLL 출력 등)은 latch 수가 커지고 6 GB를 넘는다는 실제 칩 보고가 있음. RSS가 latch 수에 비례하는지 합성 칩으로
  조사하는 것은 정하지 않음.
- pulsefind `--hier`는 같은 netlist에서 latchfind보다 2~3배 느림 (pulse hook). stress x2 약 300 s → 2026-12-10 개선 뒤 87 s.
- 측정은 [latchfind/README.md](../latchfind/README.md#합성-netlist-측정)와 `tools/regress.py`.

## 4. 사용자 / 동료에게 물을 것

[user-queries.md](user-queries.md): Q1(gate되지 않은 decoder 출력을 pulse로 볼지), Q2(margin point 출력 형식, 동료와 정할 것), Q3(review
코드 latch를 어떻게 쓸지), Q4(rail high / low 정하는 방법), Q5(규칙상 못 찾는 회로가 쓰이는지), Q7(clock 후보를 어떻게 찾는지), K4(위 1절),
K5(SKILL `csaQ`). 사용 환경 안에서 개발하면 답을 이슈 대신 이 문서에 바로 적고 고칩니다.

## 5. 그 밖

- SKILL 패키지는 일부 함수만 실제 Virtuoso에서 확인됨 ([skillview/README.md](../skillview/README.md#검증-상태-중요)). 흐름 form(`csaFlowForm`)은 미확인.
- amsplan 출력 템플릿(PrimeSim / VCS / FAS)의 `VERIFY` 항목은 사이트에서 채워야 함 ([amsplan/env/README.md](../amsplan/env/README.md)).
- RHEL 8.1로 모두 옮기면 RHEL 7 지원을 지웁니다 (README "RHEL 7.6" 절에 지울 파일 목록).
- GitHub 전용: `.github/workflows/ci.yml`(로컬은 `ci/local-ci.sh`), Release 패키지, `.github/ISSUE_TEMPLATE/`, [issue-guide.md](issue-guide.md)
  (공개 저장소로 보고할 때만).

## 결정 이력 (사용자 결정)

| 날짜 | 결정 |
| --- | --- |
| 2026-11-30 | MLS = CDL을 Verilog 모델로 바꾼 것. 목표: MLS → latch → analog target → latch → MLS 분할로 full chip 아날로그 시뮬레이션 가속 |
| 2026-11-30 | 범위는 clock tree와 거기 연결된 latch만 (일반 bistable 탐지는 LS와 구별이 어려워 나쁨). clock-like 입력 → clock-like 출력이면 clock-like |
| 2026-11-30 | 백엔드 Rust, GUI Tauri v1 (RHEL 8.1), 문서 한국어 |
| 2026-12-02 | pulse도 latch를 제어하는 것만. 성능(시간과 RSS)이 확실해야 배포 |
| 2026-12-02 | full chip은 계층별 분석, 계층을 넘어 graph가 이어져야 함 (→ `--hier`) |
| 2026-12-03 | margin point(latch data 입력 대 clock / pulse ctrl)를 모두 찾는 것이 pulse 쪽 목표 |
| 2026-12-03 | 알려진 놓침은 실제 칩 결과를 기다리지 않고 고침. 못 고치면 저신뢰 후보 |
| 2026-12-03 | 공개 저장소에 사용 환경 정보를 넣지 않음 |
| 2026-12-04 | 규칙은 최소·결정적, 사용자가 말하지 않은 규칙 금지. 크기 판정 전부 제거, 싸움은 X. R1~R8 승인 |
| 2026-12-04 | `V*`는 예외 없이 supply. 값 모름 supply는 추측하지 않고 `rail_high` / `rail_low`로 사용자가 지정 |
| 2026-12-04 | pulsefind의 자유 발진기 root(`FREEOSCk`)는 recall 우선 예외로 유지 |
| 2026-12-05 | 정의 없는 cell은 사용자가 `cell` 규칙(boolean 식 / open / short)으로 씀 |
| 2026-12-06 | rail 값은 clock / pulse 판정이 그 값에 달린 supply만 물음 (`[rail]`) |
| 2026-12-07 | 저항 10T 이상은 항상 open. 과검출이 놓침보다 나음 (불확실하면 review 코드 후보) |
| 2026-12-07 | MOS source / drain 한쪽의 clock은 다른 쪽도 clock (위상을 아는 clock만) |
| 2026-12-08 | data가 clock과 함께 토글해도 clock으로 셈 (규칙을 좁히지 않음). 사용 환경 정보는 절대 내보내지 않음 (`tools/leakcheck.py` 필수) |
| 2026-12-15 | `--hier` 성능 회귀로 latch 분석을 eb3dd33 동작으로 되돌림 (#119). 원인을 안 뒤 하나씩 다시 넣음 |
| 2026-12-15 | clock 자동 탐색은 동료에게 방식을 먼저 물음 (Q7). 이름 추측은 넣지 않음 |
| 2026-12-21 | 개발을 사용 환경 안으로 옮김 (이 문서, [dev-guide.md](dev-guide.md)) |
