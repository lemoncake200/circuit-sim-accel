# 개발 이어가기 가이드

이 저장소를 공개 저장소(GitHub) 없이, 사용 환경 안에서 계속 개발하는 사람과 LLM(종류 무관)을 위한 문서입니다.
사용 환경에 맞추기만 할 때는 [llm-guide.md](llm-guide.md)를 따릅니다. 코드를 고치는 개발은 이 문서를 따릅니다.

읽는 순서:

1. 이 문서: 빌드, 테스트, 변경 절차, **바꾸면 안 되는 사용자 규칙**
2. [architecture.md](architecture.md): crate와 모듈, 데이터 흐름, `--hier` 구조
3. [open-work.md](open-work.md): 남은 일, 알려진 놓침, 되돌린 수정, 결정 이력
4. [how-it-works.html](how-it-works.html): clock tree / latch / pulse를 찾는 방법 (브라우저로 여는 애니메이션, 인터넷 불필요)
5. 저장소 [README의 탐지 규칙과 한계](../README.md#탐지-규칙과-한계): 판정 규칙 R1~R8, review 코드, 한계 표

## 1. 가져오기 (인터넷이 되는 곳에서 한 번)

GitHub Release(`latest` 또는 `v*`)의 `mls-source-vendored.tar.gz` 하나면 됩니다. 없으면 저장소에서 `ci/vendor.sh backend mls.tar.gz`.

| 들어 있는 것 | 용도 |
| --- | --- |
| 소스 (`git archive`) | 그대로 빌드 가능 |
| `vendor/`, `.cargo/config.toml` | 백엔드 crate 의존성(regex, serde, serde_json과 그 의존 crate 15개, 약 15 MB). crates.io / 프록시 없이 빌드 |
| `mls-repo.bundle` | git 이력 전체. commit 메시지에 결정과 측정값이 있음 |
| `VERSION` | commit |

```
tar xzf mls-source-vendored.tar.gz
git clone mls-source-vendored/mls-repo.bundle mls          # 이력이 있는 작업 사본
cp -r mls-source-vendored/vendor mls-source-vendored/.cargo mls/
cd mls && git switch -c main && git remote remove origin    # 브랜치 이름을 붙이고, bundle을 가리키는 origin은 지움
```

- GUI(`gui/`, Tauri v1)의 의존 crate는 약 400개, 900 MB(대부분 Windows용 crate, `cargo vendor`가 뺄 수 없음)라 묶지 않았습니다.
  프록시로 받거나, 인터넷 되는 곳에서 `ci/vendor.sh all`로 만든 `vendor/`를 가져옵니다.
- `vendor/`와 `.cargo/`는 `.gitignore`에 있어 commit되지 않습니다. 지우면 crates.io / 프록시로 돌아갑니다.
- `Cargo.lock`을 바꾸면(의존성 추가 / 갱신) `vendor/`를 다시 만들어야 하므로, 의존성은 되도록 늘리지 않습니다.

## 2. 빌드와 테스트

툴체인: **rustc 1.88.0** (각 `Cargo.toml`의 `rust-version`, `ci/env.sh`의 `RUST_VERSION`). edition 2021.
rustup이 있으면 `cargo +1.88.0`, 없으면 PATH의 rustc / cargo를 그대로 쓰고 버전이 다르면 경고합니다. Python 스크립트는 표준 라이브러리만, 3.6 이상.

| 명령 | 하는 일 | 걸리는 시간 (4 core) |
| --- | --- | --- |
| `ci/local-ci.sh quick` | 백엔드 crate 5개 build + test (debug assertion) | 몇 분 |
| `ci/local-ci.sh` | CI의 backend job 전체: 위 + `tools/test_leakcheck.py` + 작은 합성 DDR3 정답 비교 + 실사용 입력 매트릭스 + `--hier` 대 flat 무작위 비교 + SKILL 정적 검사 | 빌드 포함 약 4~5분 |
| `ci/local-ci.sh gui` | 위 + 모든 crate release build + test, gui fmt / clippy, Xvfb smoke (WebKitGTK 4.0 개발 패키지, Xvfb 필요) | 더 김 |
| `ci/crates.sh backend release` | release build + test (바이너리는 `<crate>/target/release/`) | |
| `tools/regress.py --base <commit>` | 그 commit과 지금 사본의 출력 / 시간 / RSS 비교 (아래 3절) | quick 약 3분, full 더 김 |
| `(cd redteam && cargo run --release)` | 논문 / 교과서 회로 사례별 pass / FAIL | |
| `(cd redteam && cargo run --release --bin split)` | 같은 트랜지스터를 다른 cell 경계로 묶은 변형에서 `--hier`가 flat과 같은지 | |

- 항상 `--locked`.
- `.github/workflows/ci.yml`은 GitHub에서만 돕니다. 같은 검사를 `ci/local-ci.sh`가 합니다. RHEL 7 검사(`ci/el7.sh`)는 docker가 필요해 빠졌습니다.
- `--hier` 대 flat 무작위 비교(`latchfind/benches/hier_fuzz.py`)는 `hier_fuzz_known.txt`에 없는 새 차이가 생기면 실패합니다.
  고쳐서 깨끗해진 case는 "now clean"으로 나오니 목록에서 지웁니다.

## 3. 변경 절차

1. **재현**: 문제를 합성 netlist로 재현합니다. `latchfind/tests/netlists/cells.cdl`의 cell(INV, NAND2, TGLAT, C2LAT, DFF ...)로
   가장 작게 줄입니다. 실제 netlist와 실제 이름은 저장소에 넣지 않습니다 (테스트, 문서, commit 메시지 모두).
2. **테스트 먼저**: 고치기 전에 실패하는 테스트를 넣습니다. 어디에 넣는지는 [architecture.md](architecture.md#테스트는-어디에)의 표.
3. **고치기**: 규칙을 늘리지 말고, 이미 있는 규칙(R1~R8)을 정확히 구현하는 쪽으로 고칩니다 (4절).
4. **`ci/local-ci.sh`** 통과.
5. **`tools/regress.py --base <고치기 전 commit>`** (분석을 바꿨으면 `--set full`):
   - 출력이 같아야 하는 변경(성능, 리팩터링)은 모든 case가 `same`.
   - 결과를 바꾸는 변경은 `WORK/<case>.<tool>.diff`의 차이를 하나씩 설명할 수 있어야 합니다. 늘어난 것은 과검출인지, 줄어든 것은 놓침이 아닌지.
   - 시간 / peak RSS가 늘면 이유를 적습니다. 큰 실제 netlist에서는 합성에서 보이지 않던 증가가 커질 수 있습니다 ([open-work.md](open-work.md)의 회귀 사례).
6. **문서**: 동작이 바뀌면 같은 변경에서 README(규칙, review 코드, 한계 표)와 crate README를 고칩니다 (7절).
7. **commit 메시지**: 무엇을, 왜, 측정값(합성 netlist 이름과 숫자). 다음 사람(또는 LLM)이 `git log`로 결정을 찾습니다.

실제 netlist에서 돌려 볼 때 쓸 출력:

- `--timing`: 단계별 시간, RSS, `[hier]` 진행 줄과 끝의 `[hier] steps:`, `[sim]`, `[cores]`.
- `--profile FILE` + `python3 latchfind/benches/profile_report.py FILE` (`--compare OLD NEW`): 이름 없는 cell별 크기와 비용. 같은 분포의 합성 netlist로 재현할 때 씀.
- `[clock-end]`(clock이 latch에 닿지 못하고 멈춘 곳과 이유), `[rail]`(결과가 값에 달린 supply), `--check`(정의 없는 cell 목록).
- 목표 메모리: full chip을 `--hier`로 **RSS 6 GB 안**에서 (사용자가 그 상한으로 시험).

## 4. 사용자 규칙 (바꾸지 않음)

사용자가 정한 원칙입니다. 바꿔야 할 것 같으면 코드를 고치기 전에 사용자에게 묻고, 답을 받은 뒤에만 바꿉니다.

**목표**

- 핵심 목적은 **clock / pulse에 연결된 latch를 모두 찾는 것**입니다. 쓰임은 둘: (1) 시뮬레이션 분할 경계(MLS → latch → analog target → latch → MLS),
  (2) margin point(latch data 입력 대 그 clock / pulse ctrl) 전부.
- 범위는 clock tree와 거기 연결된 latch, 그리고 latch를 제어하는 pulse뿐입니다. clock이 닿지 않는 bistable 일반은 찾지 않습니다.
- latch 분할은 analog cell 입력이 부정확하게 digital로 바뀌지 않게 하려는 것입니다 (latch의 구동이 중요).

**판정 규칙**

- **규칙은 최소이고 결정적**이어야 합니다. 덕지덕지 붙은 특례를 싫어합니다. 현재 규칙은 README의 R1~R8뿐입니다.
- **사용자가 말하지 않은 분류 규칙을 만들지 않습니다** (예전 저장소에 있었더라도). 새 규칙이 필요하면 먼저 묻습니다.
  R1~R8을 정확히 구현하기 위한 내부 장치(예: `src` 기록)는 규칙이 아니지만, 결과가 바뀌면 설명합니다.
- **recall 우선, 놓침보다 과검출**: 불확실하면(한도 초과, 위상 모름, 수렴 안 함, black box, 판정 불가 loop) latch / pulse를 버리거나 clock을
  멈추지 말고 **review 코드를 붙인 후보**로 냅니다.
- **알려진 놓침은 실제 칩 결과를 기다리지 않고 바로 고칩니다.** 후보에도 없는 latch는 사용 현장에서 아무도 알아챌 수 없습니다.
  정말 고칠 수 없으면 저신뢰 후보로 냅니다.
- **이름 휴리스틱 금지**: 이름은 rules 파일의 regex(`supply`, `nmos`, `pmos`, `res`, `cap`, `std_cell.*`, `blackbox`, `open`, `cell`, `rail_high/low`)와
  `--clock`으로 받은 TOP clock net으로만 해석합니다.
- **`V*` net은 예외 없이 supply** (`supply =` 규칙, 원래 이름 기준). high / low는 P / N의 bulk, 없으면 source 사용으로만 정하고,
  정할 수 없으면 값 모름(X)이며 **추측하지 않습니다** (0 / 1을 다 넣어 보는 방식도 거절됨). 사용자는 `rail_high` / `rail_low`로 지정합니다.
  묻는 것은 결과가 그 값에 달린 supply만(`[rail]`).
- **저항 10T 이상은 항상 open** (규칙, 멈춤 없이 경고만).
- **크기(W / L, ratio, 세기 비교)를 쓰지 않습니다.** 모든 MOS는 같은 세기, 싸움은 X이고 누가 이기는지 정하지 않습니다.
- clock은 저장 구조에서 멈추지 않습니다. level shifter와 latch를 구별하지 않습니다 (LS는 clock이 입력으로만 지나가는 pass 단).
  gated clock은 clock입니다 (조건은 따지지 않음). TOP clock의 절대 위상이나 root 이름은 목표에 필요 없습니다.
- clock-like 입력에서 clock-like 출력이 나오면 clock-like입니다 (data가 clock과 함께 토글해도 clock으로 셈: 좁히지 않기로 함).
- 정의 없는 cell, 규칙에 맞지 않는 MOS model은 분석 전에 멈추고 묻습니다 (조용히 추측하면 clock이 끊겨 latch를 놓침).

**성능**

- full chip은 수억 MOS, 수천 subckt 규모입니다. 백엔드는 **빠르고 메모리가 적어야** 합니다 (시간과 RSS 모두). full chip은 `--hier`.
- 사용 현장에서 성능 문제를 다시 보고받지 않도록, 합성 stress로 미리 찾습니다 (`gen_stress.py`, `gen_chip.py`, `gen_ddr3.py`, `gen_pulse_peri.py`).

**결과를 말할 때**

- 합성 netlist로만 확인한 것과 실제 netlist로 확인한 것을 구분합니다. 한계를 숨기거나 쉬운 문제처럼 말하지 않습니다.
- 규칙 번호(R5 등)를 사용자에게 쓸 때는 뜻을 함께 씁니다.

**환경**

- RHEL 8.1이 주 대상, rustc 1.88. RHEL 7.6 지원(`mlsweb`, `ci/el7.sh`)은 임시이고 더 늘리지 않습니다. 주 GUI는 Tauri v1 `mlsgui`
  (gpui, Tauri v2는 RHEL 8에서 안 됨).
- 시뮬레이션 흐름(amsplan 출력)은 PrimeSim AMS, FAS cosim, VCS elab 템플릿 기준이고 사이트 값은 `amsplan/env/<site>/`에만.

## 5. 도구

| 도구 | 용도 |
| --- | --- |
| `latchfind/benches/gen_ddr3.py` + `check_truth.py` | 공개 DDR3 규격으로 설계한 합성 칩과 정답 파일. 정확도 기준 (`--strict`). `--density 512`, `--rx-tail bias/enable` |
| `latchfind/benches/usage_matrix.py` | 같은 칩을 사람이 실제로 주는 형태(이름 표기, 여러 파일, black box, 잘못된 입력 13가지)로 돌려 결과 일치 확인 |
| `latchfind/benches/gen_hier_fuzz.py` + `hier_fuzz.py` | 무작위 계층(3~5단)에서 `--hier`가 flat이 찾은 storage를 모두 찾는지. `hier_fuzz_known.txt` = 알려진 차이 |
| `latchfind/benches/gen_stress.py` | 큰 peri 모양 성능 stress (`--scale`, `--mesh`) |
| `latchfind/benches/gen_chip.py` | full chip 모양(깊은 계층, mat 반복, 수천 master) |
| `latchfind/benches/gen_loopsim.py`, `gen_rows.py`, `gen_shiftreg.py` | loop 시뮬레이션 / 출력 줄 수 / flat 크기 stress |
| `latchfind/benches/profile_report.py` | `--profile` 요약, `--compare`로 두 실행 비교 |
| `pulsefind/benches/gen_pulse_peri.py`, `gen_chain.py`, `gen_wide.py`, `gen_dram.py` | pulse가 많은 층, clock 사슬, 넓은 층, DRAM 모양 |
| `redteam/` | 82개 사례(`src/cases.rs`, `Pass` / `Known(이유)`), `split` 바이너리(경계 변형) |
| `tools/regress.py` | 변경 전후 출력 / 시간 / RSS 비교 |
| `tools/leakcheck.py` | 사용 환경 밖으로 나갈 글 검사 ([issue-guide.md](issue-guide.md)) |
| `ci/vendor.sh`, `ci/local-ci.sh`, `ci/crates.sh` | 오프라인 의존성, CI 대체, crate별 build + test |
| `skillview/tests/check_skill.py`, `flow.sh` | SKILL 정적 검사(Virtuoso 없이), Virtuoso 흐름 셸 스크립트 |

## 6. 실제 netlist와 저장소

- 실제 netlist, rules, 결과, 로그는 저장소 **밖** 경로에 둡니다. 저장소의 테스트와 문서에는 합성 회로와 `A`, `N1`, `CK` 같은 중립 이름만 씁니다
  (사본이 다른 곳으로 나갈 때를 대비. 공개 저장소에 다시 합칠 수도 있음).
- 저장소 밖으로 나갈 글은 여전히 `tools/leakcheck.py`를 통과해야 합니다 ([llm-guide.md](llm-guide.md)의 절대 규칙).

## 7. 문서 규칙

- 문서는 **한국어**, 코드 / 옵션 / 파일 이름은 원문. 짧게, 이해할 수 있는 선에서.
- 변경 이력("이전에는 ...")보다 현재 상태를 씁니다. 이력은 commit 메시지와 [open-work.md](open-work.md)의 결정 이력에.
- 한계 표의 근거 표시를 지킵니다: `테스트`(테스트 이름), `합성`, `코드`. 실제 칩으로 확인하지 않은 것은 그렇게 씁니다.
- rules 파일 키는 저장소 README에 한 번, CDL 문법은 `latchfind/README.md`의 "Netlist 문법"에 한 번, review 코드 표는 저장소 README에만.
- `skillview/README.md`의 Virtuoso 함수 표는 `check_skill.py`가 읽으므로 형식을 유지합니다.
- 사용자에게 물을 것은 [user-queries.md](user-queries.md)에 Q(의견) / K(확인)로 적고, 답이 오면 고치고 "정리된 항목"으로 옮깁니다.
