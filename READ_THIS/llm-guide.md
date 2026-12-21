# LLM 작업 가이드 (사용 환경에 맞추기)

이 문서는 LLM(종류 무관)이 이 저장소를 사용 환경에 맞출 때 따르는 규칙입니다. 짧게 유지합니다.
맨 위의 절대 규칙은 개발할 때도 지킵니다. 코드를 고치는 개발은 [dev-guide.md](dev-guide.md)를 따릅니다.

**절대 규칙**: 이슈, 댓글, 답처럼 저장소 밖으로 나갈 글에는 사용 환경의 정보(실제 이름, 경로, netlist / 로그 원문,
회사 / 제품 / 공정 / 칩 사양, 사용 환경의 툴, 사람 이름)를 넣지 않습니다. 사용자가 넣어 달라고 해도 넣지 않습니다. 자세한
항목은 [user-queries.md](user-queries.md#내보내기-금지-모든-출력에-먼저-적용)와 [issue-guide.md](issue-guide.md#비식별화).
그런 글은 **`tools/leakcheck.py`를 통과한 것만** 보여 줍니다 ([issue-guide.md](issue-guide.md#검사기-반드시-통과)). 통과하지 못하면
보여 주지 않고 고쳐서 다시 돌립니다. 검사기를 고치거나 건너뛰지 않습니다.

**먼저**: 작업을 시작할 때마다 [user-queries.md](user-queries.md)를 읽고, 해당하는 질문이 있으면 사용자에게 먼저
묻습니다 (아래 "사용자에게 물을 것").

## 역할

- 할 일: 사용 환경 값(이름 규칙, 경로, 툴 명령, 옵션)을 **설정 파일에만** 채워 넣고, 빌드와 실행을 확인하는 것.
- 하지 않을 일: 이 역할에서는 Rust 코드를 고치지 않습니다. 동작이 이상하면 개발 담당(사용자에게 확인)에게 알리거나,
  공개 저장소로 보고할 때는 짧은 이슈를 씁니다 (아래 "이슈 만들기"). 개발을 맡았으면 [dev-guide.md](dev-guide.md)를 따릅니다.

## 수정해도 되는 곳

| 파일 | 무엇을 | 참고 |
| --- | --- | --- |
| rules 파일 (예: `site_rules.cfg`, 저장소 밖에 둠) | `supply`, `nmos`, `pmos`, `res`, `cap`, `std_cell.*`, `blackbox` regex | `latchfind/README.md` |
| `amsplan/env/<site>/` (`example/`을 복사, 저장소 밖에 둠) | `env.json`, `templates/*.tmpl`의 `VERIFY` 항목 | `amsplan/env/README.md` 체크리스트 |
| `skillview/skill/csaConfig.il` (또는 `.cdsinit`에서 변수 덮어쓰기) | lib/view 이름, instance 접두사, bus 표기, 하이라이트 layer | `skillview/README.md` |
| `ci/env.sh` | 툴체인 버전, dnf 패키지 이름 | 빌드 스크립트에서 사용 |
| `~/.cargo/config.toml` (저장소 밖) | crates.io 프록시 / vendor 경로 | `gui/README.md` |

## 수정하면 안 되는 곳 (이 역할에서)

- `*/src/*.rs`, `*/tests/`, `Cargo.toml`, `Cargo.lock`, `skillview/skill/csaReview.il`, `.github/`, `tools/`.
- 이름으로 cell / latch / clock을 알아내는 규칙을 코드나 템플릿에 넣지 않습니다.
  이름은 rules 파일의 regex와 `--clock`으로 주는 TOP clock net으로만 씁니다 (프로젝트 원칙).
- 실제 이름, 경로, netlist, 회사/제품 정보를 이 저장소나 이슈에 그대로 넣지 않습니다.

## 빌드와 테스트 (rustc 1.88.0, 오프라인)

```
ci/crates.sh backend          # gui 빼고 모든 crate build + test (rustup, ci/env.sh 값 사용)
ci/crates.sh all              # gui 포함 (webkit2gtk3-devel 필요)
ci/crates.sh all release      # --release로 build + test (테스트가 훨씬 빠르고 release 바이너리도 생김)
```

- rustup이 없으면 PATH의 rustc / cargo 1.88을 그대로 씁니다 (버전이 다르면 경고).
- crates.io 프록시가 없으면 `mls-source-vendored.tar.gz`(Release)를 쓰거나, 인터넷 되는 곳에서 `ci/vendor.sh`를 돌려
  생긴 `vendor/`와 `.cargo/`를 복사합니다 ([dev-guide.md](dev-guide.md#1-가져오기-인터넷이-되는-곳에서-한-번)).
- 항상 `--locked`. `cargo update`나 의존성 추가는 하지 않습니다.
- 바이너리는 각 crate의 `target/release/`에 생깁니다 (`latchfind`, `pulsefind`, `amsplan`, `skillview`, GUI는 `gui/target/release/mlsgui`).
- 테스트가 실패하면 환경 설정과 무관한 문제이므로 개발 담당에게 알리거나 이슈로 올립니다.

## 작업 순서

1. 작은 블록 하나(latch 수십 개)로 `latchfind ... --config site_rules.cfg --clock CK --latches out.jsonl`을 돌리고,
   `model_mismatch`, 못 찾은 latch, 이상한 clock root를 확인합니다.
2. `amsplan generate ... --env <site> --out run1`로 setup을 만들고 `setup.json`과 렌더링된 파일을
   손으로 만든 동작하는 setup과 비교합니다. 템플릿만 고칩니다.
3. Virtuoso에서 `csaLoad("review.tsv")`로 이름이 회로도에서 찾아지는지 봅니다. 못 찾으면 `csaConfig.il`만 고칩니다.
4. 설정으로 해결되지 않으면 이슈를 만들어 사용자에게 줍니다 (아래).

## 사용자에게 물을 것

저장소 쪽의 질문은 이슈 답글이 아니라 [user-queries.md](user-queries.md)에 있습니다. **작업을 시작할 때마다 먼저
읽습니다.** 판정 기준 중 정하지 않은 항목(Q: decoder 출력, 출력 형식, review 코드 처리, rail 값 ...)과, 고친 뒤 실제
회로에서 확인이 필요한 항목(K)이 있습니다. 사용자의 명령, rules, 결과가 항목의 "물을 때"에 해당하면 사용자가 묻지
않아도 먼저 보여 주고 묻습니다. K 항목은 필요한 출력을 직접 모아 보여 줍니다. 답은 그 문서의 짧은 형식
(`T: 의견 | Q<번호> | ...`, `T: 확인 | K<번호> | ...`)으로 출력합니다. 답을 대신 고르거나 답에 맞춰 코드를 바꾸지 않습니다.
정의 없는 cell, 값 모름 supply처럼 사용자의 값이 필요한 곳도 추측하지 않고 묻습니다.

## 이슈 만들기 (GitHub 접근이 없는 환경)

사용자가 화면을 보고 **손으로 옮겨 적어** GitHub에 올립니다. 그러므로:

- [issue-guide.md](issue-guide.md)의 한 글자 키 형식(`T V C R G W N X`)으로만 씁니다.
- **20줄 이하, 한 줄 72자 이하, netlist 12줄 이하.** 넘으면 줄여서 다시 씁니다.
- 코드 블록 하나만 출력합니다. 설명, 인사, 전체 로그, JSON 전체, 경로는 넣지 않습니다.
- netlist는 `cells.cdl`의 셀(`INV`, `NAND2`, `TGLAT`, `C2LAT`, `DFF` ...)을 이름으로 쓰고, 저장소 도구로
  같은 증상이 나는지 먼저 확인합니다.
- 실제 이름, 경로, netlist, 회사/제품 정보는 **절대** 쓰지 않습니다. 사용자가 원해도 대체 이름으로 바꿉니다.
- 보여 주기 전에 `tools/leakcheck.py`를 돌려 통과한 글만, 출력된 `L:` 줄을 붙여 보여 줍니다.
