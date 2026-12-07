# 사용자에게 물을 설계 질문

판정 기준 중 아직 정하지 않은 항목입니다. 로컬 LLM은 각 항목의 **물을 때**에 해당하는 상황을 보면 그 항목의
배경, 지금 동작, 선택지를 사용자에게 보여 주고 답을 받아 아래 형식으로 적습니다. 답을 대신 고르거나, 답에 맞춰
코드나 rules를 바꾸지 않습니다. 판정 규칙 R1~R8([README](../README.md#규칙-r1r8))은 정해진 것이므로 묻지 않습니다.

## 답 형식

[issue-guide.md](issue-guide.md)와 같은 한 글자 키 형식, 같은 상한(20줄, 한 줄 72자, netlist 12줄, 실제 이름 금지)입니다.

```
T: 의견 | Q<번호> | <고른 선택지>
V: <commit 앞 7자>
W: <이유 한 줄, 그 판단이 필요했던 회로>
N:
<합성 netlist, 있으면 12줄 이하>
X: <추가: 얼마나 흔한지, 선택지가 갈리는 조건>
```

선택지에 없는 답은 `<고른 선택지>`에 `기타`, 내용은 `W:`에 씁니다.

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

## 정해진 절차 (의견이 아니라 사용자의 값이 필요한 것)

아래는 도구가 멈추거나 경고하는 곳입니다. LLM은 값을 추측하지 않고 사용자에게 물어 rules 파일에 씁니다
([README](../README.md#2-이름-규칙-파일---config----rules)).

- 정의 없는 cell: `cell` 규칙(boolean 식 / open / short) 또는 정의 netlist 추가.
- 10T 이상 소자: `open_10t` / `short_10t`.
- 규칙에 맞지 않는 MOS model: `nmos` / `pmos` regex.
- 값 모름 supply: `rail_high` / `rail_low` (Q4).
