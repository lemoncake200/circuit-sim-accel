# 코드 구조

개발자용 지도입니다. 규칙(R1~R8)의 뜻은 [README](../README.md#탐지-규칙과-한계), 단계별 내부 동작은
[latchfind/README.md](../latchfind/README.md#처리-단계)와 [pulsefind/README.md](../pulsefind/README.md#흐름)에 있습니다.
그림으로 보려면 [how-it-works.html](how-it-works.html).

## crate

루트 workspace가 없습니다. crate마다 따로 빌드하고 `Cargo.lock`도 따로입니다 (GUI가 백엔드에 WebKitGTK 의존을 끌어오지 않게).

```
latchfind  (regex)            CDL 읽기, 회로 모델, clock / loop / latch 분석, --hier, --cone
  ├─ pulsefind                pulse 검출, pulse로 제어되는 latch의 입력 / 제어 net
  ├─ skillview                결과 → Virtuoso review 파일 / margin point 파일 (+ skill/ SKILL 패키지)
  ├─ amsplan (serde)          target cell → analog 영역, 경계 net, AMS setup 파일 (+ mlsweb 브라우저 모드)
  │    └─ gui (tauri 1.8)     데스크톱 GUI mlsgui
  └─ redteam                  합성 공격 사례, 분할 변형(split) 검사 (latchfind, pulsefind, amsplan 사용)
```

## latchfind 데이터 흐름

```
CDL 파일들 ─ cdl::read_netlists ─ cdl::parse_all ─▶ Library (subckt, instance, 경고)
                                   │ config::Config (rules 파일: 이름 해석은 여기만)
                                   │ cdl::gate_undefined: 정의 없는 cell이면 멈춤 (종료 코드 3)
          flat:  cdl::load ─▶ Flat ─ Circuit::build_cached ─▶ Circuit ─ analysis::analyze ─▶ Report
          --hier: hier::Hier::run (master × clock 문맥마다 자기 층만 Flat/Circuit/Report)
          --cone: cone::run_with (옛 방식, 비교용)
Report ─ latches::latches ─▶ LatchRecord ─ latches::to_jsonl ─▶ --latches 출력
       ─ rails::rail_needs ─▶ [rail] 줄,  diag ─▶ [clock-end] / hint / 발진기 / 미수렴 경고
```

| 모듈 | 역할 | 중요한 것 |
| --- | --- | --- |
| `config.rs` | rules 파일. 전체 일치 regex, 대소문자 무시 | 이름을 해석하는 유일한 곳 |
| `cdl.rs` | CDL reader, `.INCLUDE`, parameter 식, bus, `$PINS`, `cell` 규칙 적용, flatten, rail mask(R1, R2) | `Library`, `Flat`, `Device`, `RailMasks`, `parse_all`(1 MB 단위 병렬 token화), `load` |
| `cellexpr.rs` | `cell 이름 = (pins) OUT = 식` → complementary CMOS subckt | `build`, `parse_body` |
| `circuit.rs` | P / N, rail 값, CCC, switch-level 평가(R3), CCC 진리표(입력 14개까지), 부호 있는 net graph | `Circuit`, `Ccc`, `Edge`, `Pol`, `Val`, `MAX_CCC_INPUTS` |
| `cache.rs` | CCC 모양별 진리표 cache(`--cache`) | `VERSION`: 평가가 바뀌면 올림 |
| `analysis.rs` | loop(SCC, parity, R4), clock 전파(R5, `Clk.src`), loop 시뮬레이션(R5, R6, `SimCache`), core 나누기, latch 분류, 동적 latch, clock 끝점 | `analyze`, `analyze_with`(파생 root), `analyze_structured`(`--hier`), `Report`, `Core`, `CoreClass`, `Seeds`, `Structure` |
| `latches.rs` | latch 레코드(ctrl / data / storage / out / class / review), JSONL | `LatchRecord`, `to_jsonl` (serde 없이 씀) |
| `hier.rs` | `--hier`: (master, 문맥)마다 분석, 자식 seed / 위로 올리기, 작은 자식 펼치기, 경계 메모, 이름 붙인 출력, `LevelHook` | `Hier::run`, `run_hooked`, `PortCtx`, `LevelHook`, `OpenSmall`, `OPEN_LIMIT`(256), `LOOP_OPEN_LIMIT`(65,536) |
| `summary.rs` | cell 요약: port 간 도달(`PortRel` 묶음), 홀수 loop, channel group, rail hint, 제어 입력 도달(`ctrl_reach`) | `CellSummary`, `summarize`, `subtree_hashes` |
| `cone.rs` | `--cone`, `.cone` 상태 파일(cell 요약 저장), RSS 측정 | `STATE_VERSION`: 요약이 바뀌면 올림, `SMALL_SUBTREE` |
| `rails.rs` | 결과가 값에 달린 supply만 고르기 (`[rail]`) | `rail_needs`, `Need` |
| `diag.rs` | latchfind / pulsefind 공통 stderr 진단 | 두 도구가 같은 줄을 냄 |
| `fx.rs` | 빠른 hash (FxHash) | |
| `main.rs` | 옵션, 이름 입력 해석(`--clock`, `--top`), 실행 | 오류는 panic 없이 한 줄 + 종료 코드 |

## pulsefind

| 모듈 | 역할 |
| --- | --- |
| `lib.rs` | flat 흐름: latchfind 분석 1 → pulse 검출 → pulse / one-shot / free osc 출력을 파생 root(`Derived`)로 `analyze_with` → latch I/O, review 태그 |
| `pulse.rs` | R7: 극성이 다른 경로의 재수렴(pulse generator), 같은 극성 재수렴, 스스로 reset하는 홀수 loop(one-shot), 발진기 |
| `sim.rs` | CCC 진리표 위의 unit-delay 3값 평가 (pulse 폭 = 단 수) |
| `hier.rs` | `--hier`: `PulseHook`(latchfind `LevelHook`)이 층마다 pulse를 찾아 파생 root로 돌려줌. (cell, 문맥)마다 한 번 |
| `latches.rs` | latch마다 ctrl / input / storage / out (latchfind `latches.rs`와 같은 input 규칙) |
| `main.rs` | 옵션, 텍스트 / JSONL 출력 |

## amsplan, skillview, gui

- amsplan: `session`(latchfind 한 번 실행, 회로 + latch 보관), `region`(target 앞 / 뒤 latch 추천, analog 영역, 경계 방향 d2a / a2d, supply),
  `cdlindex`(`analog.cdl` 원문 추출), `ams`(env, Verilog 이름, 템플릿 데이터), `template`(작은 템플릿 언어), `app`(GUI 명령 5개, `mlsgui`와 `mlsweb` 공유).
  사이트 값은 `amsplan/env/<site>/`(예: `env/example/`)에만.
- skillview: `lib.rs`(flat 이름 → 회로도 이름, review TSV), `margin.rs`(margin point 파일), `skill/*.il`(Virtuoso SKILL, 사이트 설정은 `csaConfig.il`).
  SKILL은 Virtuoso에서 확인된 함수가 일부뿐입니다 ([skillview/README.md](../skillview/README.md#검증-상태-중요)).
- gui: Tauri v1 껍데기(`src/main.rs`)와 `ui/`. 로직은 amsplan `app`.

## 꼭 지킬 불변식

- **`--hier` = flat**: 같은 netlist에서 `--hier`는 full flatten과 같은 latch를 찾아야 합니다. 검사: `latchfind/tests/hier.rs`,
  `redteam/tests/redteam.rs`(`hier_matches_full`, `hier_split_matches_full`), `hier_fuzz.py`. 알려진 차이는 `hier_fuzz_known.txt`와 README.
- **latchfind와 pulsefind의 latch 판정은 같은 코드**(latchfind `analysis` / `latches`)입니다. 한쪽만 고치지 않습니다.
- **결정적 출력**: 같은 입력이면 같은 출력(바이트 단위). 병렬 parse도 순차와 같은 결과. `tools/regress.py`가 이것을 비교합니다.
- **cache 형식**: CCC 평가가 바뀌면 `cache.rs`의 `VERSION`, cell 요약이 바뀌면 `cone.rs`의 `STATE_VERSION`을 올립니다 (옛 파일을 버리게).
- **이름은 `config.rs` 규칙으로만**. 분석 코드에서 net / cell 이름 문자열을 보지 않습니다.
- **panic 없음**: 잘못된 입력은 한 줄 메시지와 종료 코드(1 일반, 2 이름 입력, 3 정의 없는 cell). `usage_matrix.py`가 13가지를 검사.

## 테스트는 어디에

| 무엇을 | 어디에 |
| --- | --- |
| latch / clock 판정 (flat) | `latchfind/tests/synthetic.rs` + `latchfind/tests/netlists/t_*.cdl` (cell은 `cells.cdl`, rules는 `rules.cfg`) |
| `--hier`가 flat과 같은지 | `latchfind/tests/hier.rs` (새 netlist는 여기 목록에도 추가) |
| MOS source / drain clock (R5) | `latchfind/tests/channel.rs` |
| CDL 문법 / 방언 | `latchfind/tests/dialect.rs` + `tests/netlists/dialect/` (같은 회로를 다른 문법으로) |
| 정의 없는 cell, `cell` 규칙 | `latchfind/tests/custom_cells.rs` |
| 이름 입력, 오류 메시지 | `latchfind/tests/user_input.rs`, `latchfind/benches/usage_matrix.py` |
| `[clock-end]` | `latchfind/tests/clock_ends.rs` |
| pulse | `pulsefind/tests/cases.rs` + `pulsefind/tests/netlists/`, `--hier`는 `pulsefind/tests/hier.rs` |
| 논문 / 교과서 회로, 알려진 약점 | `redteam/src/cases.rs`에 case 추가 (`Pass` 또는 `Known("이유")`; Known이 통과하기 시작하면 테스트가 알려 줌) |
| 칩 규모 정확도 | `gen_ddr3.py`에 블록 추가 + truth 항목 (`check_truth.py --strict`) |
| amsplan / mlsweb | `amsplan/tests/plan.rs`, `mlsweb.rs` |
| skillview / SKILL | `skillview/tests/export.rs`, `margin.rs`, `check_skill.py`, `flow.sh` |
