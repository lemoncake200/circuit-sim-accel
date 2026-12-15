# skillview: Virtuoso에서 latch / clock tree / pulse 검토

latchfind / pulsefind가 찾은 latch, clock tree, pulse를 Virtuoso 회로도에서 열어 하이라이트합니다. Virtuoso 안에서
**netlist 생성 → 분석 → margin point → probe**를 한 form으로 돌리는 흐름([아래](#virtuoso-흐름-a-netlist--b-분석--c-margin-point--d-probe))도 있습니다.

1. **`skillview` (Rust CLI)**: 분석 결과(JSON Lines)와 CDL 계층을 읽어 flat net 이름을 회로도 안의 이름으로 바꾼 *review 파일*(TSV)을 씁니다.
   `--margins`는 latch의 data 입력 × clock / pulse ctrl net 목록(*margin point 파일*)을 씁니다.
2. **`skill/` (SKILL 패키지)**: review 파일을 읽고, 고른 항목의 회로도까지 계층을 따라 열어 역할별 색으로 net과 instance를
   하이라이트합니다. CIW 명령이나 작은 form으로 다음 / 이전 항목, 같은 항목의 다른 cell, 지우기를 합니다.

## 검증 상태 (중요)

**기준 버전은 Virtuoso IC23.1**이지만 IC23.1 SKILL reference는 직접 보지 못했습니다. 근거는 세 가지입니다:
실제 Virtuoso 확인(IC23.1, 이슈 #29; 이것만 "확인됨"), 공개 Cadence 포럼 예제(대부분 IC6.1.x, IC23.1에서 같다는 보장 없음),
Rust 쪽 합성 netlist 테스트(`cargo test`).

SKILL은 Virtuoso 없이 작성해 실행해 보지 못했습니다. 기계적 확인은 `tests/check_skill.py`(CI)의 정적 검사뿐입니다: 괄호 균형,
호출하는 함수가 이 패키지에 있거나 아래 표에 있는지, callback 문자열과 `'csaFoo` symbol이 정의된 procedure인지, 읽는 전역 변수가
어딘가에서 대입되는지, `cond`의 `((f(x)) ...)` 같은 실수. keyword 이름, 인자 형식, 실제 동작은 Virtuoso에서만 확인됩니다.
Virtuoso 호출은 모두 `errset()`으로 감싸 틀려도 중단 대신 메시지만 나옵니다.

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
| `ipcBeginProcess(cmd "" 'data 'err 'post)`, handler `(childId data)` / `(childId exitStatus)` | 흐름 A, B (백그라운드 실행) | 근거 없음 | handler를 symbol로 받는지, stdout/stderr가 handler로 오는지. 실패하면 `run.sh`를 터미널에서 실행 |
| `ipcIsAliveProcess(cid)`, `ipcKillProcess(cid)` | 실행 중 여부, Stop | 근거 없음 | 존재 여부 |
| `view(file)` | 로그 보기 | 근거 없음 | 실패하면 경로만 출력 |
| `hiCreateStringField(?editable nil)`, `hiCreateListBoxField(?multipleSelect t)`, `get(form 'field)`, `field->choices` / `field->value` 대입 | 흐름 form, review form | 근거 없음 | keyword 이름. form이 안 떠도 CIW 명령은 모두 동작함 |
| `hiDisplayAppDBox(?name ?dboxBanner ?dboxText ?buttonLayout 'Close)` | review form의 오류 창 | 포럼 예제 | keyword 이름. 실패해도 CIW와 form의 Status 줄에 같은 문구가 나옴 |
| `si RUNDIR -batch -command netlist -cdslib FILE`과 `si.env` 키 (`simLibName` 등) | 흐름 A (CDL export) | 근거 없음 | File > Export > CDL이 쓰는 si.env와 비교. 다르면 `csaSiEnvExtra` 또는 `csaCdlCommandFn` |
| `cds_root virtuoso`, `$CDSHOME/tools/dfII/etc/cdslib/basic`, cds.lib `INCLUDE` / `DEFINE` | 흐름 A, `csaBasicLib = t` | 흔한 설치 구조 | basic 위치가 다르면 `csaBasicLib`에 경로를 직접 줌 |

확인 방법 (IC23.1):

- 존재 여부: CIW에서 `isCallable('geGetTopLevelCellView)`처럼 함수마다.
- 인자 형식: `cdnshelp`에서 함수 이름으로 ("Virtuoso Design Environment SKILL Reference", form은 "Cadence User Interface SKILL Reference").
- 동작: `csaLoad(...)` 후 `csaShow(0)`, `csaNextCell()`, `csaClear()`, `csaForm()`을 차례로 실행하고 CIW 메시지를 봅니다.
- 흐름(A~D): 작은 회로도에서 `csaFlowForm()`의 A → B → C → D 버튼, 또는 `csaExportCdl()`, `csaRunAnalysis(...)`, `csaMarginLoad(...)`, `csaProbe()`.

## 사용 흐름

```
# 1) 분석 (같은 CDL, --top, --config를 다음 단계에도 그대로 씁니다)
latchfind chip.cdl --top TOP --config rules.cfg --clock CK --latches latches.jsonl
pulsefind chip.cdl --top TOP --config rules.cfg --clock CK --jsonl > pulses.jsonl

# 2) review 파일
skillview chip.cdl --top TOP --config rules.cfg \
    --latches latches.jsonl --pulses pulses.jsonl --clock CK -o review.tsv
```

- `--latches`: latch마다 항목 하나 (`L0`, `L1`, ...). `review`, `samples_clock`, `divider`는 태그가 됩니다.
- `--pulses`: pulse root (`PULSE0` 등: 출력 net, stem net, 제어하는 latch의 storage), latch (`P<id>`, review 태그 포함), 기타 finding.
- `--clock`: clock 분석을 다시 돌려 root마다 clock tree 항목 하나 (`--pulses`의 pulse root 포함). 여러 root가 섞인 net은 `*multi*` 항목.
- `--latches`와 `--pulses`를 둘 다 주면 같은 latch가 두 번 나올 수 있으니 필요한 쪽만 줍니다.
- netlist에서 찾지 못한 이름은 경고합니다 (분석 때와 다른 CDL / `--top` / `--config`).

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

`csaForm()`만 띄워도 됩니다. 위쪽에서 Top Lib / Cell / View와 review 파일을 고르고 **Load**를 누르면:

- 입력값을 `csaTopLib` / `csaTopCell` / `csaTopView`에 넣고 top cellview를 엽니다. Cell을 비우면 지금처럼 현재 창의 top을 씁니다.
- 이전 top의 상태를 모두 지웁니다: 하이라이트, 선택한 item, 열어 둔 하위 cellview(`csaCvCache`). review 파일의 H 경로는 top 기준이라
  이전 top의 것을 다시 쓰지 않습니다. CIW의 `csaLoad(file)`도 같습니다.
- review 파일을 읽고 item 목록을 새로 채웁니다. **Loaded** 줄에 실제 top lib/cell/view, review 파일의 netlist top, item 수가 나옵니다.
- 오류는 조용히 넘어가지 않습니다: review 파일을 열 수 없음, top cellview를 열 수 없음, top과 netlist top이 다름, item을 보일 때 instance를 못
  찾음은 CIW와 form의 **Status** 줄에 나오고, form이 열려 있으면 오류 창(`hiDisplayAppDBox`)도 뜹니다. 일부 net / instance만 못 찾으면 Status에 개수와 첫 이름,
  CIW에 전부.

## 무엇이 어디에 보이나

**latch**: storage 소자(storage net에 channel이 닿는 transistor)들의 공통 상위 instance(*latch cell*)의 회로도를 열고 다음을 하이라이트합니다.

| 역할 | 내용 | 기본 색 (`csaConfig.il`) |
| --- | --- | --- |
| `storage` | storage net | y0 |
| `dev` | storage 소자 (transistor, 또는 그것이 든 하위 instance) | y1 |
| `ctrl` | clock / 제어 net | y2 |
| `data` | data 입력 | y3 |
| `out` | 출력 | y4 |

위 계층 이름으로 나오는 ctrl / data net(`XDF/ckb`)은 port 연결을 따라 **latch cell의 pin 이름**으로 바꿔 보여 줍니다
(`XDF/XM` 안의 `ck`). latch cell에 들어오지 않는 net은 원래 cell에 따로 보여 주고 `csaNextCell()`로 넘어갑니다. 더 깊은 하위 cell 안에만
있는 net은 그 instance를 하이라이트합니다.

**clock tree**: root의 clock 성격 net 전부를 각자 정의된 cell에서 보여 줍니다: `clk`(root와 같은 phase), `clkb`(반대), `clk?`(phase 모름,
예: mux select), `dyn`(dynamic / precharge / tri-state clock 노드), 그 root가 제어하는 latch의 `storage`. top cell부터 깊이 순서입니다.

**pulse**: pulse 출력 net(`pulse`), 만들어진 clock(`stem`), 이 pulse가 제어하는 latch의 `storage`.

## 사이트별 설정 (`skill/csaConfig.il`)

사용 환경에 맞출 부분은 모두 이 파일에 있습니다 (`csaReview.il`은 바꾸지 않는 것이 목표).

한 파일로 설정하기: `skill/csaSite.example.il`을 패키지 밖에 복사해 채우고(업데이트 때 패키지 안 파일은 바뀜), `.cdsinit`에서
다음처럼 읽습니다. `csaSiteFile`은 `csaConfig.il` 바로 뒤에 읽으므로 거기 쓴 값이 이깁니다. release tarball이면 `csaBinDir`를
비워 둬도 `skill/` 위 디렉터리의 바이너리를 씁니다.

```
csaSkillDir = "/path/to/mls-rhel8-x86_64/skill"
csaSiteFile = "/path/to/my_csaSite.il"
load(strcat(csaSkillDir "/csaInit.il"))
```

- `csaTopLib`, `csaTopCell`, `csaTopView`: CDL top에 해당하는 회로도 (`nil`이면 `csaLoad` 때 현재 창). review 파일의 top 이름과 다르면 경고.
- `csaViews`: 내려갈 때 시도할 view 순서 (`"schematic"`, `"cmos_sch"`).
- `csaInstPrefixes`: netlister가 붙이는 instance 접두사 (`I0` -> `XI0`, `M0` -> `MM0`). 그대로 먼저 찾고, 없으면 첫 글자가 목록에 있을 때 떼고 찾음.
- `csaTryBrackets`: CDL `A<3>`를 `A[3]`로도 찾기.
- `csaNetNameFn`, `csaInstNameFn`: 그 밖의 이름 규칙 procedure (CDL 이름 -> 추가 후보 목록).
- `csaRoleLayers`: 역할별 layer-purpose (기본 `y0`..`y9` `drawing`).
- `csaZoom`, `csaNewWindow`, `csaVerbose`.

iterated instance(`I0<0:7>`)는 비트 이름(`XI0<3>`)의 앞부분으로 instance만 찾고, 안의 net은 첫 master 회로도에서 찾습니다.

## review 파일 형식

UTF-8, 한 줄에 레코드 하나, TAB 구분, 빈 값은 `-`, top cell은 `.`입니다. SKILL은
`parseString(line "\t\n")`으로 읽습니다 (`eval`/`load`를 하지 않으므로 net 이름이 코드로 실행되지 않음).

```
#skillview	1	TOP
I	<번호>	<kind>	<이름>	<태그,태그|->	<요약>
H	<번호>	<cell 경로|.>	<역할>	<N|I>	<cell 안 이름>	<flat 이름>
```

`kind`는 `latch | clock | pulse | finding`, `N`은 net, `I`는 instance(하위 cell 또는 소자)입니다. 한 항목의 `H` 줄은 cell별로 모여 있고 첫 cell을 먼저 엽니다.

## Virtuoso 흐름: A netlist → B 분석 → C margin point → D probe

clock tree와 pulse로 제어되는 latch를 모두 찾아 latch마다 **data 입력과 ctrl(clock / pulse) net 쌍**(margin point)을 probe 생성 SKILL에
넘깁니다. `csaFlowForm()`의 네 단계 버튼마다 같은 CIW 명령이 있습니다. 바이너리 경로, CDL export 방법, rules 파일, clock 이름은
`skill/csaConfig.il`의 "Analysis flow" 부분에서만 바꿉니다.

```
;; CIW (load는 위와 같음: csaInit.il이 흐름 파일도 읽음)
csaBinDir = "/tools/mls/mls-rhel8-x86_64"   ; 또는 csaConfig.il에서
csaClocks = list("CK" "WCK")
csaFlowForm()                                ; form, 또는 아래 명령
csaExportCdl()                               ; A: 현재 창의 회로도 -> csa_runs/cdl_001/TOP.cdl
csaRunAnalysis()                             ; B: 그 CDL로 pulsefind --hier + skillview --margins
csaMarginList()  csaMarginShow(3)            ; C: (B가 끝나면 자동으로 읽음)
csaProbe()                                   ; D: csaProbeFn에 행 목록을 넘김
```

| 단계 | 하는 일 | 파일 |
| --- | --- | --- |
| A. netlist | 현재 창(또는 지정한) lib/cell/view의 CDL을 `si` batch로 씀. 이미 있는 CDL 파일을 쓰려면 건너뛰고 B에 파일을 줌 | `skill/csaCdlOut.sh`, `csa_runs/cdl_NNN/` (`si/si.env`, `cdl.sh`, `cdl.log`, `<cell>.cdl`) |
| B. 분석 | `pulsefind`(기본, `--hier`) 또는 `latchfind`로 분석하고 `skillview --margins`로 margin point 파일을 씀. 백그라운드 실행(`ipcBeginProcess`)이라 Virtuoso가 멈추지 않음. 진행 상황은 form의 Status 줄과 CIW, `run.log`에 나옴. Stop 버튼으로 중단 | `skill/csaRun.sh`, `csa_runs/run_NNN/` (`run.sh`, `run.log`, `result.jsonl`, `margins.tsv`, `status`) |
| C. 결과 | `margins.tsv`를 읽어 행 목록을 보여 줌 (정규식 filter). 행을 고르면 latch cell 회로도를 열고 data / ctrl net을 하이라이트 | `skill/csaMargin.il` |
| D. probe | 고른 행(또는 filter를 통과한 전체)을 `csaProbeFn`에 넘김. 기본 `csaProbeStub`은 probe를 만들지 않고 `probe_points.tsv`만 씀 | `skill/csaMargin.il` |

- `run.sh`, `cdl.sh`는 실행 기록이자 재실행 스크립트입니다. `ipcBeginProcess`가 안 되면 터미널에서 `sh run.sh` 후 C부터 합니다.
- B의 기본은 `--hier`입니다. `skillview --margins`도 전체를 flatten하지 않고 latch가 있는 subckt만 한 층씩 펼칩니다. review 파일
  (`csaWriteReview = t`, `skillview -o`)은 전체를 flatten하므로 작은 블록에서만 켭니다.
- 정의 없는 cell이 있으면 backend가 멈춥니다 (exit 3, Status 줄과 log에 안내). rules를 보충하거나 Extra options에 `--allow-undefined`.
- 경로에 공백과 작은따옴표는 쓰지 않습니다 (쓰면 바로 오류).
- A에서 batch `si`가 `basic` / `nlpglobals`를 못 찾고 멈추면 사이트 cds.lib에 Cadence `basic` library가 없는 것입니다.
  `csaBasicLib = t`(설치 안 표준 위치) 또는 경로를 주면 실행 디렉터리에 사이트 cds.lib를 `INCLUDE`하고 `DEFINE basic`을 더한
  cds.lib를 만들어 씁니다. 실패 log에 그 이름이 있으면 `cdl.log`에 이 안내가 나옵니다.
- A는 환경에 `CDS_Netlisting_Mode`가 없으면 `Analog`로 두고 `si`를 실행합니다 (`csaNetlistingMode`, `nil`이면 건드리지 않음).

### margin point 파일 (`skillview --margins`)

```
skillview chip.cdl --top TOP --config rules.cfg --pulses result.jsonl --margins margins.tsv
```

`--pulses`(pulsefind `--jsonl`, `--hier` 포함) 또는 `--latches`(latchfind) 결과를 읽어 latch마다
**data 입력 × ctrl net** 한 쌍에 한 줄을 씁니다. UTF-8, TAB 구분, 빈 값 `-`, top cell `.`:

```
#csamargin	1	TOP
#M	id	latch	class	root	cell	data_cell	data	ctrl_cell	ctrl	ctrl_root	ctrl_phase	data_flat	ctrl_flat	review
M	0	P0	TransparentLatch	CK	XDF/XM	XDF/XM	d	XDF/XM	ck	CK	-	dd	XDF/ckb	-
```

| 열 | 내용 |
| --- | --- |
| `latch` | pulsefind latch id (`P<id>`, review 파일과 같은 이름) 또는 latchfind 순번 (`L<n>`) |
| `cell` | *latch cell*: storage net이 모두 net으로 보이는(자기 net이거나 pin으로 들어오는) 가장 깊은 instance 경로 (CDL 이름) |
| `data_cell`, `data` | data 입력이 latch cell에서 보이면 latch cell과 그 안의 이름(pin 이름 포함), 아니면 그 net이 원래 있는 cell과 이름 |
| `ctrl_cell`, `ctrl`, `ctrl_root`, `ctrl_phase` | ctrl net 같은 방식. phase는 root 기준 `+` / `-` / `?` |
| `data_flat`, `ctrl_flat` | 분석 결과의 flat 이름 (가장 위 계층 철자) |
| `review` | latch의 review 코드. 입력이 없는 latch도 버리지 않고 data `-`와 `no_input`으로 한 줄씩 남김. `input_is_clock`은 분석이 입력을 다른 root의 clock으로 본 경우 |

형식은 probe 쪽과 맞춰 바뀔 수 있어 쓰는 쪽은 `src/margin.rs` 하나이고, 읽는 쪽(`csaMarginLoad`)은 `#M` 머리 줄의 열 이름을 행의 key로
씁니다 (`row->data_flat`). 열을 더하거나 순서를 바꿔도 SKILL은 바꿀 필요가 없습니다.
이름이 review 파일과 같게 나오는지 시험 netlist 6개의 모든 latch(1,000행 이상)에서 확인합니다 (`tests/margin.rs`).

측정 (합성 full chip `latchfind/benches/gen_chip.py` 기본값, flatten 시 소자 5,600만, 이 컨테이너, release):
pulsefind `--hier` 8.2 s / 94 MB, latch 레코드 약 6만 → `skillview --margins` 1.7 s / 145 MB, 11만 9천 행.

### probe 훅 (D)

probe 생성 SKILL은 환경마다 달라 이 저장소에 없습니다. `csaConfig.il`의 `csaProbeFn`에 procedure 이름을 넣으면 D 단계가 행 목록과 함께 부릅니다.

```
procedure(myProbe(rows)
  foreach(r rows
    let((s)
      s = csaMarginSch(r)          ; 회로도 이름: s->cell, s->data, s->ctrl (못 찾으면 nil)
      when(and(s s->data s->ctrl)
        ;; 여기서 probe 생성: r->cell(CDL), s->cell(회로도 instance 경로), r->ctrl_phase ...
        printf("%s: %s vs %s\n" s->cell s->data s->ctrl))))
  length(rows))
csaProbeFn = 'myProbe
```

- 행의 key는 위 표의 열 이름입니다 (`r->latch`, `r->root`, `r->data_flat`, `r->review` (목록) ...). `r->id`는 정수.
- `csaMarginSch(r)`은 CDL 이름을 회로도 이름으로 바꿉니다 (`csaConfig.il`의 이름 규칙, iterated instance 비트는 `I0<3>`). probe SKILL이
  flat 이름을 받으면 `r->data_flat`, `r->ctrl_flat`을 그대로 씁니다.
- 기본 `csaProbeStub`은 `probe_points.tsv`(margin 파일 옆)에 행마다 회로도 이름과 flat 이름을 쓰기만 합니다.

### 시험 (Virtuoso 없이)

`tests/flow.sh target/debug`(CI backend job)가 sh, dash, bash 각각으로 `check_skill.py`(정적 검사와 self test), 실제 바이너리로
`csaRun.sh`(pulsefind `--hier`, latchfind + review, 정의 없는 cell의 exit 3, `--stop`), 가짜 `si`로 `csaCdlOut.sh`(si.env 파일 이름,
출력 없음 → exit 4)를 돌립니다. SKILL procedure 자체(form, ipc handler, 하이라이트)는 실행되지 않습니다.

## 한계

- CDL과 회로도의 이름 차이는 설정 규칙으로만 맞춥니다 (특수 문자 escape 등은 `csaNetNameFn` / `csaInstNameFn`). 못 찾은 이름은 CIW에 `역할:이름(flat 이름)`으로 나옵니다.
- latchfind `--cone` 결과에는 닫힌 instance 안의 net이 없습니다 (skillview는 이름은 찾지만 분석 결과에 없음).
- full chip clock tree 항목은 net이 매우 많을 수 있습니다. cell 단위로 넘기거나 `csaShowNet`을 씁니다.
- 계층 진입은 descend가 아니라 cellview를 창에 여는 방식입니다 (Return으로 상위로 가지 않음).
