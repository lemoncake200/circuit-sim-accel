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
3. 답을 아래 형식으로 적어, 사용자가 이슈로 옮겨 적게 합니다. 사용 환경 안에서 개발을 이어가는 경우에는 이슈 대신 개발 담당이
   답을 바로 받아, 고친 뒤 이 문서의 항목을 "정리된 항목"으로 옮깁니다 ([dev-guide.md](dev-guide.md)).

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

## Q7. clock 후보를 어떻게 찾고 있는지 (#120 4번)

- **배경**: #120에서 clock 후보 자동 탐색(`latchfind --clock-auto`, SKILL의 Find Clocks 단계)을 요청함. 도구는 이름으로 추측하지
  않는다는 규칙이 있음(사용자가 준 정규식만 씀). 구조만으로 찾으면 TOP port마다 clock으로 넣어 latch ctrl까지 닿는지 보는 방식인데,
  data pad도 clock처럼 섞여 나오고 full chip에서는 오래 걸림.
- **지금**: 넣지 않음. clock 이름은 `--clock`으로 사용자가 줌.
- **물을 것**: 지금 쓰는 clock 찾기 스크립트가 무엇을 보고 후보를 고르는지 (이름 패턴, 연결 구조, 다른 도구 결과), 결과를 어떻게
  쓰는지(그대로 `--clock`에 넣는지, 사람이 고르는지), 후보가 몇 개쯤 나오는지. 스크립트 원문이나 실제 이름은 쓰지 말고 방식만.
- **선택지**: A. 이름 패턴(정규식)으로 고름: rules 파일에 clock 정규식 항목을 두는 방식이면 됨. B. 연결 구조로 고름 (`X:`에 어떤
  구조인지). C. 다른 도구 결과를 씀. D. 그 밖 (`X:`에).
- **물을 때**: 사용자가 clock 이름을 모르거나, clock 찾기 스크립트를 말할 때.

## K5. SKILL `csaQ` 인자 2개 오류 (#120 1번)

- **배경**: #120에서 `csaFlow.il` 235~236줄의 `csaQ` 2인자 호출로 CIW 오류가 난다고 함. 저장소의 `csaFlow.il`(release
  tarball과 같음)에는 인자 2개로 부르는 곳이 없음 (모든 호출을 검사함). 그래서 쓰고 있는 파일이 release와 다를 수 있음.
  2026-12-15부터 `csaQ`는 여러 조각을 받아 이어 붙이므로 `csaQ(dir "/x.sh")`도 동작함.
- **모을 것**: 최신 release의 `skill/`로 바꾼 뒤에도 오류가 나는지. 나면 CIW 오류 줄(이름은 A, B로 바꿔서)과 그 줄 번호의
  저장소 코드 줄. 쓰던 `skill/csaFlow.il`이 release 파일과 다른지 (`diff`의 줄 수만).
- **물을 때**: SKILL 흐름(A, CDL export)을 쓸 때.

## K4. 3114f43 이후 `--hier` 시간 / RSS 증가, latch 감소, round limit (#96)

- **배경**: 신고: 같은 netlist / rules / root에서 eb3dd33 → 727fdc8, 시간 6.5배, peak RSS 4.2배, latch -5%(27만 소자 큰
  master 한 곳에 몰림), `did not settle ... (round limit)` 경고 542 level. 큰 master의 summary reach pairs 15배.
- **지금 (합성 회로로 확인한 것)**: reach pairs 증가는 3114f43(#116)의 CCC 모양 cache key 수정에서 옴. 수정 전에는 모양이
  같고 입력 하나가 자기 net인지만 다른 CCC 둘이 cache를 같이 써서, 나중 것이 앞 것의 영향 edge를 받았음(실행 순서에 따라
  edge가 빠짐). 합성 DDR3의 sense amp strip에서 빠졌던 `SANEN → bit line` 경로가 생겨 reach pairs가 1.5~2배. 합성 칩
  (DDR3 64 / 512Mb, stress, chip, black box 포함)에서는 latch 출력이 같고 시간 / RSS는 +10~20%로, 신고만큼 늘지 않음.
  round limit 경고도 나오지 않음. 그래서 무엇이 시간과 round를 늘리고 latch를 줄이는지 모름.
  2026-12-15: 사용자 결정으로 latch 분석을 eb3dd33 동작으로 되돌림 (#115, #116). black box root 수정(#114)은 남김(latch를
  더하기만 함). 합성 칩에서는 black box가 없으면 eb3dd33과 latch 출력이 바이트 단위로 같음. 큰 칩에서도 같은지는 아직 모름.
- **모을 것**:
  0. 먼저 되돌린 지금 버전으로 신고했던 실행(같은 netlist / rules / root)을 다시 돌려, eb3dd33와 시간 / peak RSS / latch 수가
     같은지, `did not settle` 경고가 없는지 알려 주세요. 다르면 아래 1~4도 모아 주세요.
  아래 1~4는 회귀 원인을 찾아 되돌린 수정을 다시 넣기 위한 것입니다. 신고와 같은 netlist / rules / root로, 가장 빨리 끝나는
  조합(예: CK 경로 root 2개, full top)으로:
  1. eb3dd33와 727fdc8을 각각 `--hier --timing --profile old.jsonl` / `--profile new.jsonl`로 돌림 (cache는 새로).
  2. `python3 latchfind/benches/profile_report.py old.jsonl --compare new.jsonl --top 10` 출력 전부 (이름 없음).
  3. 727fdc8 stderr에서 `did not settle` 줄의 level 수, `repeats an earlier state (a cycle)` 줄 수.
  4. 줄어든 latch의 `class`별, `review` 코드별 개수 (old / new).
- **물을 때**: 이 버전을 처음 쓸 때(0번), `did not settle ... (round limit)` 경고가 나올 때, 버전을 바꾼 뒤 시간 / RSS가 크게 늘거나 latch 수가 줄었을 때.

## 정리된 항목 (다시 묻지 않음, 번호도 다시 쓰지 않음)

- Q6 sense amp latch의 data net: 지금대로 (margin point 대조가 instance 경로 기준이라 바꿀 필요 없음, #96).
- K1 black box 출력의 `BBOX_` root: 증상 없음 (신고 정정, root가 만들어짐, #96).
- K2 스스로 reset하는 sense amp flip-flop: 9e868cb 이후 sense 쌍과 reset 쌍이 `self_timed_loop` latch로 나옴 (#96).
- K3 `--clock` instance 경로의 시간 / RSS: 경로 위 큰 cell을 펼치는 비용은 작음. 시간 / RSS는 root가 닿는 범위에 비례 (#96).

## 정해진 절차 (의견이 아니라 사용자의 값이 필요한 것)

아래는 도구가 멈추거나 경고하는 곳입니다. LLM은 값을 추측하지 않고 사용자에게 물어 rules 파일에 씁니다
([README](../README.md#2-이름-규칙-파일---config----rules)).

- 정의 없는 cell: `cell` 규칙(boolean 식 / open / short) 또는 정의 netlist 추가.
- 규칙에 맞지 않는 MOS model: `nmos` / `pmos` regex.
- 값 모름 supply: `rail_high` / `rail_low` (Q4).
