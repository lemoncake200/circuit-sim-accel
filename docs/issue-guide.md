# 이슈 작성법

사내 LLM이 이슈 텍스트를 만들고, 사용자가 사내망 밖에서 GitHub에 그대로 붙여 넣습니다.
그래서 **텍스트만 보고 재현할 수 있어야 하고, 사내 정보가 없어야** 합니다.

## 비식별화 규칙 (붙여 넣기 전에 반드시)

- cell / subckt / instance / net 이름은 일관되게 바꿉니다: `CELL_A`, `XI_1`, `NET_1` ...
  같은 이름은 항상 같은 대체 이름으로. 대응표는 사내에만 둡니다.
- 단, 의미가 있는 부분은 남깁니다: TOP clock 이름(`CK`, `WCK`), `V*` supply 여부, bus 표기(`<3>`),
  계층 구분자(`/`), 이름의 모양이 문제라면 그 모양 (예: `X` 접두사, 특수 문자).
- MOS model 이름은 `nch` / `pch`로, rules regex도 그에 맞게 바꿉니다. 사내 lib 이름, 경로, 서버 이름은 `<path>`로.
- 실제 netlist 발췌는 넣지 않습니다. 대신 **같은 구조의 합성 netlist**를 만듭니다 (아래).
- 숫자(소자 수, 실행 시간, latch 수)와 W/L 비율은 괜찮습니다.

## 최소 재현 netlist 만들기

1. 문제가 되는 latch / clock 경로 / 영역 주변만 남깁니다 (보통 transistor 50개 이하).
2. 이름을 위 규칙으로 바꾸고, model은 `nch` / `pch`, W/L은 비율만 유지합니다.
3. 가능하면 `latchfind/tests/netlists/cells.cdl`의 셀(`INV`, `NAND2`, `TGLAT`, `C2LAT`, `DFF` ...)로 표현합니다.
4. 이 저장소의 도구로 같은 증상이 나는지 사내에서 확인한 뒤 붙입니다. 재현이 안 되면 그렇다고 적습니다.

## 템플릿

아래를 채워서 제목과 본문을 함께 줍니다. 해당 없는 칸은 `-`로 둡니다.
GitHub의 "New issue"에서 같은 양식(`.github/ISSUE_TEMPLATE/bug_report.md`)을 고를 수도 있습니다.

````
제목: [<crate>] <증상 한 줄>      예: [latchfind] C2MOS latch가 Keeper로 분류됨

## 증상
<무엇이 기대와 다른지 한두 문장>

## 기대 결과
<무엇이 나와야 하는지, 왜 그런지 (회로 동작 기준)>

## 환경
- 버전: <git commit hash 또는 CI artifact 날짜>
- OS / rustc: <예: RHEL 8.1 / 1.88.0>
- 도구: <latchfind | pulsefind | amsplan | mlsgui | skillview | SKILL>

## 실행한 명령
```
<명령 그대로, 경로는 <path>로>
```

## rules / 설정 (관련 부분만, 비식별화)
```
<rules 파일, env.json, csaConfig.il 일부>
```

## 출력 / 오류
```
<stderr, JSON 출력 일부, GUI 오류 문구, CIW 메시지 (최대 40줄)>
```

## 재현 netlist (합성)
```
<최소 CDL, 또는 "재현 못 함: 이유">
```

## 규모 (선택)
<transistor 수, 고유 subckt 수, 실행 시간, 메모리>
````

## latchfind 문제일 때 함께 주면 좋은 것

- `--timing` 출력 전체 (`[cone]`, `[cache]` 줄 포함). 단계별 시간과 cone 크기를 봅니다.
- `--cone`으로 놓친 latch라면 `--cone` 없이도 돌려서 둘 다 찾는지 / 둘 다 못 찾는지.
  둘 다 못 찾으면 cone 문제가 아니라 인식 문제입니다.
- 해당 latch의 JSONL 한 줄 (net 이름은 비식별화). `review` 코드가 있으면 그대로.
- 속도 문제라면 MOS 수, 고유 subckt 수, `--cone` 여부, core 수.

## 붙여 넣기 전 확인

- [ ] 사내 cell / net / lib 이름, 경로, 서버 이름이 없다.
- [ ] 명령과 설정만으로 재현 netlist를 돌릴 수 있다.
- [ ] 한 이슈에는 문제 하나만.
