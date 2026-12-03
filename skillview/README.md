# skillview: Virtuoso에서 latch / clock tree / pulse 검토

latchfind와 pulsefind가 CDL에서 찾은 latch, clock tree, pulse를 Virtuoso 회로도에서 직접 열어 보고
하이라이트하는 도구입니다. 두 부분으로 되어 있습니다.

1. **`skillview` (Rust CLI)**: 분석 결과(JSON Lines)와 CDL 계층을 읽어 *review 파일*(TSV)을 씁니다.
   flat net 이름을 사용자가 보게 될 회로도 안의 이름으로 바꾸는 일을 여기서 합니다.
2. **`skill/` (SKILL 패키지)**: review 파일을 읽고, 항목을 고르면 해당 회로도까지 계층을 따라 내려가
   열고, 역할별 색으로 net과 instance를 하이라이트합니다. 다음/이전 항목, 같은 항목의 다른 cell,
   하이라이트 지우기를 CIW 명령이나 작은 form으로 합니다.

## 검증 상태 (중요)

**기준 버전: Virtuoso IC23.1.** 다만 IC23.1 SKILL reference는 Cadence Support 로그인 뒤에만 있어서
직접 보지 못했습니다. 아래 근거는 세 가지입니다.

- **실제 Virtuoso 확인 (IC23.1, 이슈 #29)**: 이것으로 확정한 부분만 "확인됨"으로 적었습니다.
- **공개 Cadence 포럼 예제**: 대부분 IC6.1.x 시절입니다. 이름과 인자 형식의 근거로 썼고, IC23.1에서도
  같다는 보장은 없습니다.
- **Rust 쪽**은 합성 계층 netlist로 테스트했습니다 (`cargo test`).

SKILL은 Virtuoso가 없는 곳에서 작성해서 실행해 보지 못했고, 괄호 균형만 기계적으로 확인했습니다. 리스트,
table, 문자열, 파일 I/O 같은 기본 SKILL은 표준 함수입니다. Virtuoso 호출은 모두 `errset()`으로 감싸서,
틀려도 중단 대신 메시지만 나옵니다.

### Virtuoso 함수별 상태

| 함수 | 쓰는 곳 | 상태 | 확인할 점 |
| --- | --- | --- | --- |
| `geCreateHilightSet(cv lpp)` | 하이라이트 | 확인됨 (IC23.1, #29) | 첫 인자는 cellview (window를 주면 nil) |
| `geAddHilightFig(set fig)` | 하이라이트 | 확인됨 (IC23.1, #29) | `geAddHilightObject`는 IC23.1에 없음. instance, 도형이 없는 net도 받는지 |
| `hiRedraw()` | 하이라이트 후 | 확인됨 (IC23.1, #29 권장) | |
| `set->enable = t` | 하이라이트 | 포럼 예제 | enable 전에는 안 보인다는 설명이 IC23.1에도 맞는지 |
| `geDeleteHilightSet(set)`, `geIsValidHilightSet(set)` | `csaClear` | 포럼 예제 | 두 함수 존재 여부 |
| `geOpen(?lib ?cell ?view ?mode "r")` | 회로도 열기 | 포럼 예제 | |
| `geOpen(?window w ...)` | 창 재사용 | 근거 없음 | `?window`가 있는지. 실패하면 새 창을 엶 |
| `geGetTopLevelCellView(w)` | top cellview | 근거 없음 | 없으면 `geGetWindowCellView(w)`를 씀 |
| `geGetWindowCellView(w)`, `hiGetCurrentWindow()`, `hiGetWindowList()` | top, 창 확인 | 흔히 쓰임, 근거 없음 | 존재 여부 |
| `hiZoomIn(w bBox)` | 확대 | 포럼 예제 (IC6.1.8) | geOpen 직후 확대가 무시되는지 (그래서 `hiEnqueueCmd`로 뒤로 미룸) |
| `hiEnqueueCmd("...")` | 확대 지연 | 포럼 언급 | 존재 여부. 없으면 바로 확대 |
| `hiCreateListBoxField(?callback ...)`, `hiGetListBoxValue(field)` | form | 포럼 예제 | 예전 코드의 `?changeCB` / `?doubleClickCB`는 틀린 이름이라 뺐음 |
| `hiCreateCyclicField(?callback)`, `hiCreateBooleanButton(?callback)`, `hiCreateButton`, `hiCreateAppForm(?buttonLayout 'Close)`, `hiDisplayForm` | form | 근거 없음 | keyword 이름. form이 안 떠도 CIW 명령은 모두 동작함 |
| `dbOpenCellViewByType`, `dbFindAnyInstByName`, `dbFindNetByName`, `~>figs`, `~>pins`, `~>bBox`, `~>objType` | DB 조회 | 흔히 쓰는 DB 함수 | |

확인 방법 (IC23.1):

- CIW에서 `isCallable('geGetTopLevelCellView)`처럼 함수마다 `isCallable`로 존재 여부를 봅니다.
- 인자 형식은 `cdnshelp`(Cadence Help)에서 함수 이름으로 찾습니다. 하이라이트 함수는
  "Virtuoso Design Environment SKILL Reference", form 함수는 "Cadence User Interface SKILL Reference"에
  있습니다.
- 실제 동작: `csaLoad(...)` 후 `csaShow(0)`, `csaNextCell()`, `csaClear()`, `csaForm()`을 차례로 실행하고
  CIW 메시지를 봅니다.

## 사용 흐름

```
# 1) 분석 (같은 CDL, --top, --config를 다음 단계에도 그대로 씁니다)
latchfind chip.cdl --top TOP --config rules.cfg --clock CK --latches latches.jsonl
pulsefind chip.cdl --top TOP --config rules.cfg --clock CK --jsonl > pulses.jsonl

# 2) review 파일
skillview chip.cdl --top TOP --config rules.cfg \
    --latches latches.jsonl --pulses pulses.jsonl --clock CK -o review.tsv
```

- `--latches`: latch 하나당 항목 하나 (이름 `L0`, `L1`, ...). latchfind의 `review` 목록과
  `samples_clock`, `divider`는 review 태그가 됩니다.
- `--pulses`: pulse root (`PULSE0` 등, 출력 net과 stem net, 이 pulse가 제어하는 latch의 storage net),
  latch (`P<id>`, pulsefind의 `review` 태그 포함), 기타 finding.
- `--clock`: latchfind의 clock 분석을 다시 돌려 root마다 clock tree 항목을 하나 만듭니다. `--pulses`의
  pulse root도 파생 root로 넣습니다. 여러 root가 섞인 net은 `*multi*` 항목으로 갑니다.
- `--latches`와 `--pulses`를 둘 다 주면 같은 latch가 두 번 나올 수 있습니다. 필요한 쪽만 주세요.
- netlist에서 찾지 못한 이름이 있으면 경고를 냅니다 (분석 때와 다른 CDL / `--top` / `--config`를 준 경우).

```
;; 3) Virtuoso CIW (top 회로도를 열어 둔 상태에서)
csaSkillDir = "/path/to/skillview/skill"
load(strcat(csaSkillDir "/csaInit.il"))
csaLoad("review.tsv")
csaList("clock")          ; 항목 목록 (latch clock pulse finding, 생략하면 전부)
csaFind("CK")             ; 이름으로 보기
csaNextCell()             ; clock tree는 여러 cell에 걸쳐 있음: cell 단위로 넘김
csaSetFilter("latch" t)   ; review 태그가 있는 latch만
csaNext()  csaPrev()
csaShowNet("XA/XB/n1")    ; latchfind / pulsefind 출력의 아무 flat net
csaClear()
csaForm()                 ; 목록 + 버튼 form (선택 사항)
```

## 무엇이 어디에 보이나

**latch**: storage 소자(storage net에 channel이 닿는 transistor)들의 공통 상위 instance를 *latch cell*로
정하고 그 회로도를 엽니다. 그 안에서 다음을 하이라이트합니다.

| 역할 | 내용 | 기본 색 (`csaConfig.il`) |
| --- | --- | --- |
| `storage` | storage net | y0 |
| `dev` | storage 소자 (transistor, 또는 그것이 든 하위 instance) | y1 |
| `ctrl` | clock / 제어 net | y2 |
| `data` | data 입력 | y3 |
| `out` | 출력 | y4 |

ctrl이나 data net은 보통 latch cell보다 위 계층 이름으로 나옵니다 (`XDF/ckb`). 이런 net은 instance의
port 연결을 따라 **latch cell의 pin 이름**으로 바꿔서 보여줍니다 (`XDF/ckb` -> `XDF/XM` 안의 `ck`).
latch cell에 들어오지 않는 net은 그 net이 원래 있는 cell에 따로 보여주며, `csaNextCell()`로 넘어갑니다.
더 깊은 하위 cell 안에만 있는 net은 그 하위 instance를 하이라이트합니다.

**clock tree**: root의 clock 성격 net 전부를 각자 정의된 cell에서 보여줍니다. `clk`(root와 같은 phase),
`clkb`(반대 phase), `clk?`(phase 모름, 예: mux select), `dyn`(dynamic / precharge / tri-state clock
노드), 그리고 그 root가 제어하는 latch의 `storage`. top cell이 먼저, 그다음 깊이 순서입니다.

**pulse**: pulse 출력 net(`pulse`), 만들어진 clock(`stem`), 이 pulse가 제어하는 latch의 `storage`.

## 사이트별 설정 (`skill/csaConfig.il`)

사용 환경에 맞춰 바꿀 부분은 모두 이 파일에 있습니다. `csaReview.il`은 바꾸지 않는 것을 목표로 합니다.

- `csaTopLib`, `csaTopCell`, `csaTopView`: CDL top subckt에 해당하는 회로도. `nil`이면 `csaLoad` 때 현재
  창의 cellview를 씁니다. review 파일 머리에 CDL top 이름이 있어 다르면 경고합니다.
- `csaViews`: instance master로 내려갈 때 시도할 view 이름 순서 (`"schematic"`, `"cmos_sch"`).
- `csaInstPrefixes`: CDL netlister가 붙이는 instance 접두사 (`I0` -> `XI0`, `M0` -> `MM0`).
  이름을 먼저 그대로 찾고, 없으면 첫 글자가 이 목록에 있을 때 떼고 찾습니다.
- `csaTryBrackets`: CDL `A<3>`를 회로도 `A[3]`로도 찾기.
- `csaNetNameFn`, `csaInstNameFn`: 그 밖의 이름 규칙을 처리할 procedure (CDL 이름 -> 추가 후보 이름 목록).
- `csaRoleLayers`: 역할별 하이라이트 layer-purpose. 기본은 `y0`..`y9` `drawing`이며 techlib에 맞게 바꿉니다.
- `csaZoom`, `csaNewWindow`, `csaVerbose`.

iterated instance(`I0<0:7>`)는 CDL 쪽 비트 이름(`XI0<3>`)의 앞부분으로 instance를 찾기만 합니다.
비트 하나만 골라 내려가지는 않습니다. 그 안의 net은 iterated instance의 첫 master 회로도에서 찾게 됩니다.

## review 파일 형식

UTF-8, 한 줄에 레코드 하나, TAB 구분, 빈 값은 `-`, top cell은 `.`입니다. SKILL은
`parseString(line "\t\n")`으로 읽습니다 (`eval`/`load`를 하지 않으므로 net 이름이 코드로 실행되지 않음).

```
#skillview	1	TOP
I	<번호>	<kind>	<이름>	<태그,태그|->	<요약>
H	<번호>	<cell 경로|.>	<역할>	<N|I>	<cell 안 이름>	<flat 이름>
```

`kind`는 `latch | clock | pulse | finding`, `N`은 net, `I`는 instance(하위 cell 또는 소자)입니다.
한 항목의 `H` 줄은 cell별로 모여 있고 첫 cell을 먼저 엽니다. 다른 도구(GUI 등)도 같은 파일을 쓸 수 있습니다.

## 한계

- CDL과 회로도의 이름 차이는 설정 규칙으로만 맞춥니다. netlister가 이름을 바꾸는 규칙(특수 문자 escape 등)이
  있으면 `csaNetNameFn` / `csaInstNameFn`을 써야 합니다. 못 찾은 이름은 CIW에 `역할:이름(flat 이름)`으로 나옵니다.
- latchfind `--cone` 실행(일부 instance를 flatten하지 않음)의 결과에는 닫힌 instance 안의 net이 없습니다.
  skillview는 CDL을 항상 전부 flatten해서 읽으므로 이름은 찾지만, 분석 결과 자체에는 그 net이 없습니다.
- full chip clock tree 항목은 net이 매우 많을 수 있습니다. cell 단위로 넘겨 보거나 `csaShowNet`을 쓰세요.
- 계층 진입은 Virtuoso의 descend가 아니라 해당 cellview를 창에 여는 방식입니다 (Return으로 상위로 가지 않음).
