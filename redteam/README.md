# redteam

논문·교과서의 DRAM / 클록 / latch 회로 구조로 만든 합성 CDL을 latchfind, pulsefind, amsplan에
돌려서 약점을 찾는 크레이트입니다. 각 케이스에는 "이렇게 나와야 한다"는 기대값이 있습니다.

```
cargo run --release            # 케이스마다 한 줄 (pass / FAIL / ERROR)
cargo run --release -- --md    # Markdown 표
cargo run --release -- div2    # 이름에 div2가 들어간 케이스만
cargo test --release           # 모든 케이스가 선언된 상태와 일치하는지 확인
```

- `netlists/lib.cdl`: 공통 셀 (모델 이름 `nch` / `pch`, `rules.cfg`로 지정).
- `netlists/clocking.cdl`, `storage.cdl`, `dram.cdl`, `supply.cdl`, `pulse.cdl`, `tree.cdl`, `cone.cdl`: 케이스별 top cell (`cone.cdl`은 `--cone` 모드 공격용).
- `src/cases.rs`: 케이스 목록. top cell, TOP clock(`CK_t:CK_c`는 차동 쌍), 기대 결과, 출처.
- `tests/redteam.rs`: 모든 케이스의 상태 확인과, `--cone` 모드가 전체 flatten과 같은 latch를 찾는지 비교 (`CONE_KNOWN`은 아직 놓치는 케이스).

## 상태

- `Pass`: 반드시 통과해야 하는 회귀 테스트입니다.
- `Known(이유)`: 알려진 약점입니다. 테스트는 이 케이스가 여전히 실패하는지 확인합니다.
  고쳐서 통과하기 시작하면 테스트가 실패하면서 `Pass`로 바꾸라고 알려줍니다.

판정 기준(사용자 원칙): clock-like 입력에서 clock-like 출력이 나오면 그 출력도 clock-like입니다.
storage 앞까지는 어떤 로직이든 통과하고, latch가 경계입니다. clock tree에 연결된 storage가 latch입니다.
stem이 clock이 아닌 펄스(래치된 명령에서 만든 CSL 등)는 sim 가속 범위가 아니라 pulse 목표에 속합니다.

결과 보고서: 저장소 밖 프로젝트 문서(스레드에 첨부)를 참고하세요.
