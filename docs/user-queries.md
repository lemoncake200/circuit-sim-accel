# 사용자에게 물을 설계 질문

저장소 쪽에서 사용자에게 묻고 싶은 것을 모은 문서입니다. 이슈 답글은 읽히지 않을 수 있으므로, 묻고 싶은 것은
답글이 아니라 여기에 적습니다. 두 종류입니다.

- **Q (설계 질문)**: 판정 기준 중 아직 정하지 않은 항목. 사용자의 의견이 필요합니다.
- **K (확인 요청)**: 신고를 받아 고쳤지만 합성 회로로만 확인한 것, 또는 재현하지 못한 것. 사용자의 회로에서 나온 출력이
  필요합니다.

로컬 LLM이 할 일:

1. **작업을 시작할 때마다** 이 문서를 먼저 읽습니다.
2. 사용자의 명령, rules, 결과가 어느 항목의 **물을 때**에 해당하면, 사용자가 묻지 않아도 **먼저** 그 항목을 보여 주고
   묻습니다. K 항목은 필요한 출력을 LLM이 직접 모아(명령을 돌리거나 이미 있는 출력에서 골라) 사용자에게 보여 줍니다.
3. 답을 아래 형식으로 적어, 사용자가 이슈로 옮겨 적게 합니다.

답을 대신 고르거나, 답에 맞춰 코드나 rules를 바꾸지 않습니다. 판정 규칙 R1~R8([README](../README.md#규칙-r1r8))은
정해진 것이므로 묻지 않습니다. 답이 들어온 항목은 저장소 쪽에서 고치거나 지웁니다.

## 내보내기 금지 (모든 출력에 먼저 적용)

사용자가 이슈, 댓글, 답으로 옮겨 적을 글에는 사용 환경의 정보를 **절대** 넣지 않습니다. 사용자가 넣어 달라고 해도
넣지 않고, 대체 이름으로 바꾼 글만 줍니다. 저장소는 공개되어 있고, 한 번 올린 글은 고쳐도 기록이 남습니다.

- 넣지 않는 것: 실제 cell / net / instance / lib / model 이름, 경로, 서버 이름, netlist나 로그의 원문 줄, 회로도
  내용, 회사 / 제품 / 공정 / 칩 사양, 사용 환경의 툴과 그 버전, 사람 이름, 설계 문서의 내용.
- 이름은 `A`, `B`, `N1`, `XL`, `CK`처럼 짧은 대체 이름으로 바꿉니다. 원래 이름과 비슷하게 만들지 않습니다
  (앞 글자, 약어, 번호를 남기지 않음).
- netlist는 저장소의 `cells.cdl` 셀이나 새로 만든 합성 회로만 씁니다. 실제 netlist를 줄이거나 이름만 바꾼 것도
  쓰지 않습니다. 구조는 "sense 쌍 → NAND → SR"처럼 일반 회로 용어로만 설명합니다.
- 숫자는 도구 출력의 latch 수, 시간, peak RSS만 씁니다. 칩 전체 규모는 자릿수로만 씁니다 (예: "MOS 수억 개").
- 출력하기 전에 위 항목을 하나씩 확인하고, `tools/leakcheck.py`를 돌려 **통과한 글만** 보여 줍니다
  ([issue-guide.md](issue-guide.md#검사기-반드시-통과)). 통과하지 못한 글은 보여 주지 않고 고쳐서 다시 돌립니다.
  사용자에게 옮겨 적기 전에 한 번 더 확인해 달라고 말합니다.

## 답 형식

[issue-guide.md](issue-guide.md)와 같은 한 글자 키 형식, 같은 상한(20줄, 한 줄 72자, netlist 12줄)이고, 위 "내보내기 금지"를 지킵니다.

```
T: 의견 | Q<번호> | <고른 선택지>
V: <commit 앞 7자>
W: <이유 한 줄, 그 판단이 필요했던 회로>
N:
<합성 netlist, 있으면 12줄 이하>
X: <추가: 얼마나 흔한지, 선택지가 갈리는 조건>
L: ok <leakcheck가 출력한 8자>
```

선택지에 없는 답은 `<고른 선택지>`에 `기타`, 내용은 `W:`에 씁니다.

K 항목(확인 요청)의 답은 같은 형식에서 첫 줄만 다릅니다. 실제 이름은 `A`, `B`, `N1`처럼 바꿉니다.

```
T: 확인 | K<번호> | <결과 한 줄>
V: <commit 앞 7자>
G: <항목이 요청한 출력, 관련 줄만>
X: <추가: 규모, 시간, peak RSS>
L: ok <leakcheck가 출력한 8자>
```

## Q1. gate되지 않은 decoder 출력을 pulse로 볼지

- **배경**: clock으로 잡은 주소(latch 출력)를 decode한 net이 다른 latch의 ctrl로 들어감. 출력은 clock edge 뒤에만
  바뀌지만, 주소가 같으면 그대로라 clock마다 0 / 1을 오가지는 않음.
- **지금**: clock / pulse가 아님 (R5: data를 고정하면 latch 출력은 일정). 그 ctrl로 열리는 latch는 latchfind, pulsefind
  (`--all-findings` 포함) 어디에도 나오지 않음. clock / pulse로 gate된 decoder 출력(`NAND(CK, dec)`)은 그 root의
  clock으로 보고 latch를 찾음. 아래 netlist로 확인: `XL1`은 찾고 `XL0`은 없음.
- **선택지**:
  - A. 지금대로 찾지 않음 (decoder 출력은 정적 select).
  - B. pulse로 보고 그 latch를 확정 latch로 냄 (root는 주소 latch의 clock).
  - C. 찾되 review 코드를 붙여 사람이 확인.
- **물을 때**: 주소 / select decode로 열리는 latch가 결과에 없다고 할 때, margin point 목록에 그런 latch가 빠졌을 때.

```
.SUBCKT T CK A0 A1 D VDD VSS
XF0 A0 Q0 CK VDD VSS DFF
XF1 A1 Q1 CK VDD VSS DFF
XN0 Q0 Q1 SB VDD VSS NAND2
XI0 SB S VDD VSS INV
XL0 D QA S SB VDD VSS TGLAT
XN1 S CK GB VDD VSS NAND2
XI1 GB G VDD VSS INV
XL1 D QB G GB VDD VSS TGLAT
.ENDS
```

## Q2. margin point 출력 형식

- **배경**: 목표는 latch data 입력 × clock / pulse ctrl 쌍(margin point) 전체. 이 목록을 읽는 다음 단계(probe 삽입 등)에
  맞는 형식은 정하지 않음.
- **지금**: latch마다 한 줄 JSONL. latchfind `--latches`(`ctrl`, `data`, `storage`, `out`, `class`, `transparent_when`, `review`),
  pulsefind `--jsonl`(`ctrl`, `input`, ...), skillview `review.tsv`. 한 줄에 ctrl과 data가 여럿일 수 있음. 이름은 flat 경로
  (`XA/XB/n1`), `--hier`에서 자식 cell 안에서 만든 root는 `XA/XB/DIV3`처럼 instance 경로가 붙음.
- **선택지**:
  - A. 지금 JSONL 그대로, 다음 단계가 변환.
  - B. (data, ctrl) 쌍마다 한 줄 TSV.
  - C. 기타 (필요한 필드와 순서, 이름 표기를 `W:` / `X:`에).
- **물을 때**: 결과를 다음 단계 도구에 넘기려 할 때, 형식을 바꿔 달라고 할 때.

## Q3. review 코드가 붙은 latch를 어떻게 쓸지

- **배경**: 확정할 수 없는 구조도 clock이 닿으면 버리지 않고 `review`에 이유를 붙여 냄 (recall 우선). 코드 목록:
  [README](../README.md#review-코드-저신뢰-후보), [pulsefind/README.md](../pulsefind/README.md).
- **지금**: 깨끗한 latch와 같은 출력에 섞여 나오고 skillview에서 따로 볼 수 있음. 도구는 어떤 코드도 빼지 않음.
- **선택지** (코드마다):
  - A. margin point에 그대로 포함.
  - B. 사람이 확인한 뒤 포함.
  - C. 제외.
- **답**: `X:`에 코드별로 (`unknown_rail=B; dynamic_storage=A; from_data_net=C`).
- **물을 때**: 결과에 `review`가 비어 있지 않은 latch가 있을 때. 코드별 개수를 함께 보여 줌.

## Q4. V* rail의 high / low를 정하는 방법

- **배경**: 원래 이름이 `supply =`에 맞는 net은 모두 supply (R1). high / low는 R2: `rail_high` / `rail_low` regex가 먼저,
  없으면 MOS bulk / source 쓰임새. gate에만 쓰인 bias / 기준 전압은 값 모름이라 그 MOS는 X: 지나는 clock이 멈추거나
  위상 모름, 그 loop의 latch는 `unknown_rail`.
- **지금**: 도구는 추측하지 않고, clock / pulse / latch 결과가 그 값에 달린 supply만 stderr `[rail]` 줄에 나열
  (`[clock]`: clock이 그 MOS가 있는 CCC에서 X로 멈춤, `[latch]`: latch storage CCC에 그 MOS). clock과 무관한 supply는
  묻지 않음. 사람이 rules에 `rail_high = VBN|VREF.*`처럼 쓰고 다시 돌리면 clock 경로 뒤쪽 supply가 새로 나올 수 있음.
- **선택지**:
  - A. 지금대로 rules에 regex로 씀.
  - B. net 이름과 값의 목록 파일을 읽음 (어떤 자료에서 뽑을 수 있는지 `X:`에).
  - C. 기타.
- **물을 때**: `[rail]` 줄이 나올 때. LLM은 값을 추측해 rules에 넣지 않고, 나열된 이름마다 high / low / 모름을 사용자에게
  물어서 씀. 이 질문(방법)은 그와 따로 한 번 물음.

## Q5. 규칙상 찾지 못하는 회로가 실제로 쓰이는지

- **배경**: R1~R8로는 찾을 수 없는 회로가 있음: capacitor 결합 pulse(RC 미분기), 크기 비로 동작하는 one-shot /
  Schmitt, 256 주기 안에 반복하지 않는 loop, 입력 14개 초과 CCC의 쌍이 아닌 저장 구조
  ([README](../README.md#찾을-수-없음-규칙상-한계)).
- **지금**: 그 latch는 놓치거나 위상 모름. 실제 회로에서 얼마나 흔한지 모름.
- **선택지**: A. 쓰지 않음. B. 쓰임 (어느 회로, 대략 몇 곳인지 `X:`에). C. 모름.
- **물을 때**: 사용자가 결과에 없는 latch를 말했는데 위 회로에 해당할 때.

## Q6. sense amp latch의 data를 어느 net으로 낼지

- **배경**: StrongARM, sense amp flip-flop의 sense 쌍은 clock으로 열리는 latch로 나옴. 이때 `data`는 clock gate
  소자의 반대쪽 node, 즉 입력 쌍과 tail 사이의 공통 node(예: `S`)로 나옴. 입력 MOS의 gate(D / DB)가 아님.
- **지금**: 다른 latch와 같은 규칙이라 바꾸지 않음. margin point의 data가 stack 중간 node가 됨.
- **선택지**:
  - A. 지금대로 공통 node.
  - B. 입력 쌍 MOS의 gate(D / DB).
  - C. 둘 다 냄.
- **물을 때**: 결과의 `data`가 sense amp 안의 stack 중간 node일 때, 사용자가 그 latch의 data 이름이 이상하다고 할 때,
  K2를 물을 때 함께.

## K1. black box 출력에 `BBOX_` root가 생기지 않음 (#96)

- **배경**: rules `blackbox`로 닫은 cell에 clock 입력이 있으면, 그 cell의 구동원 없는 출력은 `BBOX_<net>`
  root가 되고 그 뒤 latch는 `blackbox_clock` 후보로 나와야 함. 신고: 저항으로 된 switch cell을 black box로 닫았더니
  그 출력 net에 `BBOX_<net>` root가 생기지 않음.
- **지금**: 재현하지 못함. switch cell 안 저항 두 개, 출력 net에 drain = source인 MOS cap 두 개(X 줄 / M 줄 모두)로
  만든 합성 회로에서는 `BBOX_<net>`가 생김. 원인 모름.
- **모을 것** (그 출력 net 하나에 대해, 이름은 바꿔서):
  1. 그 net에 연결된 것 전부: 같은 층의 다른 instance 핀(무슨 종류의 cell인지와 핀 역할), MOS 단자, 상위로 나가는 port인지.
  2. `--report`의 `clock roots:` 줄.
  3. stderr의 `[clock-end]` 줄 중 그 net 근처.
- **물을 때**: rules에 `blackbox`가 있을 때, black box로 닫은 cell 뒤의 latch가 결과에 없다고 할 때.

## K2. 스스로 reset하는 sense amp flip-flop (#96, 9e868cb에서 고침)

- **배경**: sense 쌍 → NAND → reset SR 쌍 → 그 reset이 tail을 끊고 sense 쌍을 다시 precharge하는 flip-flop. 전체가
  홀수 loop 하나라, 9e868cb 전에는 clock이 그 loop에서 멈추고 latch 0개.
- **지금**: 같은 구조의 합성 회로에서 latch 3개(flat과 `--hier` 같음): 출력 SR(ctrl = sense 쌍 출력), sense 쌍과 reset
  쌍(ctrl CK, review `self_timed_loop`). 실제 셀이 이 구조와 같은지는 모름.
- **모을 것**: 9e868cb 이후 버전으로 그 셀이 있는 블록을 돌린 결과.
  1. 그 셀 안 latch 수와 각 latch의 `class`, `ctrl`, `review`.
  2. `--report`의 그 셀 부분 `loop#` / core 줄.
  3. 고치기 전 버전의 latch 수(알면).
- **물을 때**: 결과에 `self_timed_loop`가 있을 때, sense amp flip-flop의 latch가 빠졌거나 수가 이상하다고 할 때.

## K3. `--clock`에 instance 경로를 줄 때의 시간 / RSS (#96, #105)

- **배경**: `--hier`에서 `--clock XB/XC/CK`처럼 cell 안 net을 root로 줄 수 있음. 경로 위 instance(`XB`, `XB/XC`)는
  TOP 층에서 펼치므로, 큰 cell을 지나면 TOP 층이 그 cell의 직속 소자만큼 커짐.
- **지금**: 합성 회로로 결과가 flat과 같은 것만 확인. 큰 cell을 지날 때 시간과 RSS는 모름.
- **모을 것**: 같은 블록을 경로 root로 돌린 `--timing` 출력과 peak RSS, 경로 위 cell의 직속 MOS 수(알면). 같은 root를
  subtree를 top으로 돌렸을 때의 시간 / RSS가 있으면 함께.
- **물을 때**: `--clock`에 `/`가 들어갈 때, 그 run이 느리거나 메모리가 크다고 할 때.

## 정해진 절차 (의견이 아니라 사용자의 값이 필요한 것)

아래는 도구가 멈추거나 경고하는 곳입니다. LLM은 값을 추측하지 않고 사용자에게 물어 rules 파일에 씁니다
([README](../README.md#2-이름-규칙-파일---config----rules)).

- 정의 없는 cell: `cell` 규칙(boolean 식 / open / short) 또는 정의 netlist 추가.
- 규칙에 맞지 않는 MOS model: `nmos` / `pmos` regex.
- 값 모름 supply: `rail_high` / `rail_low` (Q4).
