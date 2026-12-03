# 환경 디렉터리 (AMS setup용 사이트 어댑터)

시뮬레이터 설치나 사이트 흐름에 따라 달라지는 것은 모두 Rust 코드가 아니라 환경 디렉터리에
있습니다. 출력을 사이트에 맞추려면:

1. `example/`을 새 디렉터리(예: `site/`)로 복사합니다. 내부 경로나 옵션이 들어가면
   이 저장소 밖에 두세요.
2. `env.json`과 템플릿을 고칩니다 (아래 체크리스트).
3. 사용: `amsplan generate ... --env site/`, 또는 GUI를 `mlsgui --env site/`로
   시작합니다 (또는 `MLSGUI_ENV=site/`, 또는 `mlsgui` 바이너리 옆에 `env/`로 둡니다).

아래 항목은 모두 Rust 수정 없이 바꿀 수 있습니다.

## 구성

```
DIR/
  env.json          이름 규칙, supply 전압, 사이트 변수, 템플릿 목록
  templates/*.tmpl  아래 데이터로 렌더링되는 텍스트 파일
```

## env.json

| 키 | 의미 |
| --- | --- |
| `name` | GUI 헤더와 생성 파일에 표시되는 이름 |
| `verilog.top_path` | Verilog testbench에서 CDL top의 위치, 예: `tb.dut` |
| `verilog.separator` | Verilog 계층 구분자, 보통 `.` |
| `verilog.bus` | `["<>", "[]"]`이면 CDL `D<3>`을 Verilog `D[3]`으로; `[]`이면 이름 유지 |
| `verilog.escape` | 식별자가 아닌 이름을 Verilog escaped name(`\X-1 `)으로 씀 |
| `supply_volts` | supply net별 전압, flat 이름(`XA/VINT`) 또는 local 이름(`VDD`)으로 지정 |
| `analog_netlist` | 추출한 analog CDL의 파일 이름 (기본값 `analog.cdl`) |
| `vars` | 자유로운 사이트 변수 (툴 명령, 옵션, threshold), 템플릿에서 사용 |
| `templates[]` | `src` (DIR 기준), `dst` (출력 디렉터리 기준), `executable` |

전압이 없는 supply는 `UNSET`으로 렌더링되고 경고가 나옵니다.

## 항상 쓰는 파일 (env와 무관)

| 파일 | 내용 |
| --- | --- |
| `plan.json` | 선택: target, 앞/뒤 latch, latch 쪽 |
| `partition.json` | analog instance, 방향이 붙은 경계 net, supply, 경고 |
| `setup.json` | 템플릿이 보는 데이터 그대로 (템플릿이나 스크립트를 작성할 때 유용) |
| `analog.cdl` | analog instance의 master와 그 아래 전부, 입력 CDL에서 그대로 복사 |

## 템플릿 언어

```
{{NAME}}                 값
{{#LIST}} ... {{/LIST}}  각 항목마다 반복; 항목 필드는 이름으로; {{.}} = 항목 자체
{{^LIST}} ... {{/LIST}}  LIST가 비었거나 없을 때만
{{! comment }}           버려짐
```

태그만 있는 줄은 빈 줄을 남기지 않습니다. 알 수 없는 `{{NAME}}`은 생성할 때 오류가 나므로
오타가 바로 드러납니다.

## 템플릿에서 쓸 수 있는 데이터

모든 `vars` 항목, 그리고 아래 값들 (이름이 겹치면 아래 값이 우선):

| 이름 | 값 |
| --- | --- |
| `ENV_NAME` | env.json의 `name` |
| `TOP`, `NETLISTS`, `CLOCKS` | 분석 입력 (공백으로 구분) |
| `NETLIST_LIST` | `{path}` 목록 |
| `TARGET`, `TARGET_V` | target instance, CDL 경로와 Verilog 경로 |
| `LATCHES_BEFORE`, `LATCHES_AFTER`, `LATCHES_INSIDE`, `LATCH_SIDE` | latch 선택 (`mls` 또는 `analog`) |
| `ANALOG_NETLIST` | analog CDL의 파일 이름 |
| `ANALOG_INSTS` | `{path, vpath, master, inputs, outputs, inouts, supplies, ports}` 목록 |
| `ANALOG_MASTERS` | `{name, inputs, outputs, inouts, supplies}` 목록 (방향은 instance들에 걸쳐 합침) |
| `PORTS` | 모든 analog instance의 모든 포트: `{inst, vinst, master, port, net, vnet, dir, crossing}` |
| `BOUNDARY` | 모든 경계 net: `{net, vnet, dir, clock, latch, top_port, insts}` |
| `D2A`, `A2D`, `BIDIR`, `UNDRIVEN` | `BOUNDARY`를 방향별로 나눈 것 |
| `SUPPLIES` | `{net, vnet, rail, high, low, volt}`; `rail`은 토폴로지로 정한 `high`/`low` |
| `WARNINGS` | 문자열 목록 |

방향: 경계 net의 `dir`은 `input`(MLS가 구동하고 analog가 읽음: d2a), `output`(analog가 구동:
a2d) 또는 `inout`입니다. 포트의 `dir`은 그 instance 기준(`input`, `output`, `inout`,
`supply_high`, `supply_low`, `supply`)이고, `crossing`은 포트 net이 MLS로 넘어가는지(`d2a`,
`a2d`, `bidir`) analog 안에 머무는지(``)를 나타냅니다.

## 사이트 어댑터 체크리스트

각 항목은 예제 템플릿에 `VERIFY`로 표시되어 있습니다.

1. `vcsAD.init.tmpl`
   - analog engine 줄 (`vars`의 `AMS_CHOOSE`): 사이트에서 쓰는 방식의 analog engine (예: PrimeSim + FAS cosim);
   - instance를 SPICE로 바꾸는 방법 (예제는 `use_spice -inst ...`);
   - `port_dir` 문법, 또는 흐름이 다른 곳에서 방향을 가져오면 제거;
   - interface element (`d2a` / `a2d`): 키워드, threshold, rise/fall time; 필요하면 supply
     domain별로 (각 경계 net에 analog instance가 나열되고, `PORTS`에 instance의 supply가 있음);
   - 양방향 net(`BIDIR`)이 나오면 그 규칙.
2. `analog_top.sp.tmpl`: model library include, option, supply를 넣는 방법 (예제는 전압원).
3. `run_ams.sh.tmpl`: module/env 설정, `vlogan`과 `vcs` 명령, MLS Verilog 파일 목록
   (`MLS_FILELIST`), testbench top (`TB_TOP`), `simv` 옵션.
4. `env.json`: `vpath`가 MLS Verilog 계층과 정확히 맞도록 `verilog.top_path`와 이름 규칙;
   모든 supply의 `supply_volts`.
5. 작은 블록에서 한 번 생성하고, 렌더링된 파일 옆에 `setup.json`을 열어 손으로 만든 동작하는
   setup과 비교합니다.
