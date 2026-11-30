# 사내 LLM 작업 가이드 (GLM 5.3 Flash 등)

이 문서는 사내 LLM이 이 저장소를 사내 환경에 맞출 때 따르는 규칙입니다. 짧게 유지합니다.

## 역할

- 할 일: 사내 환경 값(이름 규칙, 경로, 툴 명령, 옵션)을 **설정 파일에만** 채워 넣고, 빌드와 실행을 확인하는 것.
- 하지 않을 일: Rust 코드 수정. 동작이 이상하면 코드를 고치지 말고 이슈를 씁니다 ([issue-guide.md](issue-guide.md)).

## 수정해도 되는 곳

| 파일 | 무엇을 | 참고 |
| --- | --- | --- |
| rules 파일 (예: `site_rules.cfg`, 저장소 밖에 둠) | `supply`, `nmos`, `pmos`, `std_cell.*`, `blackbox` regex | `latchfind/README.md` |
| `amsplan/env/<site>/` (`example/`을 복사, 저장소 밖에 둠) | `env.json`, `templates/*.tmpl`의 `VERIFY` 항목 | `amsplan/env/README.md` 체크리스트 |
| `skillview/skill/csaConfig.il` (또는 `.cdsinit`에서 변수 덮어쓰기) | lib/view 이름, instance 접두사, bus 표기, 하이라이트 layer | `skillview/README.md` |
| `ci/env.sh` | 툴체인 버전, dnf 패키지 이름 | 사내 빌드 스크립트에서 사용 |
| `~/.cargo/config.toml` (저장소 밖) | crates.io 프록시 / vendor 경로 | `gui/README.md` |

## 수정하면 안 되는 곳

- `*/src/*.rs`, `*/tests/`, `Cargo.toml`, `Cargo.lock`, `skillview/skill/csaReview.il`, `.github/`.
- 이름으로 cell / latch / clock을 알아내는 규칙을 코드나 템플릿에 넣지 않습니다.
  이름은 rules 파일의 regex와 `--clock`으로 주는 TOP clock net으로만 씁니다 (프로젝트 원칙).
- 사내 이름, 경로, netlist를 이 저장소나 이슈에 그대로 넣지 않습니다.

## 빌드와 테스트 (rustc 1.88.0, 오프라인)

```
ci/crates.sh backend          # gui 빼고 모든 crate build + test (rustup, ci/env.sh 값 사용)
ci/crates.sh all              # gui 포함 (webkit2gtk3-devel 필요)

# rustup 없이 rustc 1.88만 있을 때: crate 디렉터리마다
cd latchfind && cargo build --locked --release && cargo test --locked && cd ..
```

- crates.io 프록시가 없으면 인터넷 되는 곳에서 crate 디렉터리마다 `cargo vendor`를 하고 `vendor/`를 복사합니다.
- 항상 `--locked`. `cargo update`나 의존성 추가는 하지 않습니다.
- 바이너리는 각 crate의 `target/release/`에 생깁니다 (`latchfind`, `pulsefind`, `amsplan`, `skillview`, GUI는 `gui/target/release/mlsgui`).
- 테스트가 실패하면 사내 설정과 무관한 문제이므로 이슈로 올립니다.

## 작업 순서

1. 작은 블록 하나(latch 수십 개)로 `latchfind ... --config site_rules.cfg --clock CK --latches out.jsonl`을 돌리고,
   `model_mismatch`, 못 찾은 latch, 이상한 clock root를 확인합니다.
2. `amsplan generate ... --env <site> --out run1`로 setup을 만들고 `setup.json`과 렌더링된 파일을
   손으로 만든 동작하는 setup과 비교합니다. 템플릿만 고칩니다.
3. Virtuoso에서 `csaLoad("review.tsv")`로 이름이 회로도에서 찾아지는지 봅니다. 못 찾으면 `csaConfig.il`만 고칩니다.
4. 설정으로 해결되지 않으면 이슈 텍스트를 만들어 사용자에게 줍니다. 사용자가 복사해서 GitHub에 올립니다.
