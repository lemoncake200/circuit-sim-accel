# 이슈 작성법 (손으로 옮겨 적는 짧은 형식)

GitHub에 접근할 수 없는 환경에서 로컬 LLM이 이슈를 만들면, 사용자가 **화면을 보고 손으로
옮겨 적어** GitHub에 올립니다. 그래서 이슈는 아래 짧은 형식으로, 필요한 것만 씁니다.

## 사용 환경 정보 금지 (가장 먼저 지킴)

이슈에는 사용 환경의 정보를 **절대** 넣지 않습니다: 실제 이름(cell / net / instance / lib / model), 경로, netlist나
로그의 원문 줄, 회사 / 제품 / 공정 / 칩 사양, 사용 환경의 툴과 버전, 사람 이름. 사용자가 넣어 달라고 해도 대체 이름으로 바꾼
글만 씁니다. 저장소는 공개되어 있고, 올린 글은 고쳐도 기록이 남습니다. 자세한 규칙은 아래 "비식별화"와
[user-queries.md](user-queries.md#내보내기-금지-모든-출력에-먼저-적용).

## 검사기 (반드시 통과)

이슈, 의견, 확인 답처럼 사용자가 옮겨 적을 글은 **`tools/leakcheck.py`를 통과한 것만** 보여 줍니다.

1. 처음 한 번: 사용자에게 회사, 제품, 프로젝트, 사용 환경의 툴, 사람 이름을 물어 저장소 **밖**의 `site_deny.txt`에
   한 줄에 regex 하나로 적습니다 (대소문자 무시). 이 파일은 저장소에 넣지 않습니다.
2. 글을 저장소 밖 파일(`draft.txt`)에 쓰고, 글을 만들 때 본 사용 환경 파일을 모두 `--src`로 줍니다
   (netlist, rules, 결과 jsonl, 로그):
   ```
   python3 tools/leakcheck.py draft.txt --src r.cdl --src r.cfg --src out.jsonl --deny site_deny.txt
   ```
3. 종료 코드 0이면 마지막에 나온 `L: ok <8자>` 줄을 글 끝에 붙여 보여 줍니다. 1이면 그 글은 **보여 주지 않고**,
   나온 줄을 고쳐 다시 돌립니다. 검사기를 돌릴 수 없으면(파일 없음, Python 없음) 글을 보여 주지 않고 그 이유만
   말합니다.
4. 검사기, 그 테스트, deny 목록을 글이 통과하도록 고치지 않습니다. 건너뛰는 옵션은 없습니다.

검사기가 잡는 것: `--src` 파일에 나오는 이름(이 저장소에 이미 공개된 단어와 `A`, `N1` 같은 자리 표시 이름 제외),
deny 목록, 절대 / 홈 경로, 이 저장소 밖 URL, e-mail, IP, 7자리 이상 숫자, 줄 수 / 줄 길이 / netlist 길이.
잡지 못하는 것: 원래 이름과 비슷하게 바꾼 이름, 일반 단어로 쓴 회로나 제품 설명, deny 목록에 없는 이름. 이것은
위 규칙대로 LLM이 지킵니다. `L:` 줄이 없는 이슈는 검사하지 않은 글로 봅니다.

## 상한 (반드시 지킴)

- 전체 **20줄 이하**, 한 줄 **72자 이하**. netlist는 **12줄 이하**.
- 출력은 다른 부분 한두 줄만 (전체 로그, JSON 전체, 경로 금지).
- ASCII 위주의 짧은 이름: `A`, `B`, `N1`, `XL`. 헷갈리는 글자(`l`/`1`, `O`/`0`)는 피합니다.
- 문제 하나에 이슈 하나.

## 형식

한 글자 키 + `:`. 해당 없으면 그 줄을 뺍니다. `T C G W N L`은 필수입니다.

```
T: <도구> | <증상 한 줄>
V: <commit 앞 7자> <rhel8|rhel7|빌드한 곳>
C: <명령, 파일은 r.cdl, rules는 r.cfg>
R: <관련 rules만, ; 로 구분>
G: <실제 결과, 다른 부분만>
W: <기대 결과 + 이유 한 줄>
N:
<합성 netlist, 12줄 이하>
X: <추가 정보: --hier / --cone 여부, review 코드, 규모, 시간, peak RSS>
L: ok <leakcheck가 출력한 8자>
```

도구: `latchfind`, `pulsefind`, `amsplan`, `mlsgui`, `skillview`, `SKILL`. 판정 기준에 대한 의견은 `T: 의견 | Q<번호> | ...`,
확인 요청에 대한 답은 `T: 확인 | K<번호> | ...` ([user-queries.md](user-queries.md)).

## 예 (가상의 문제)

```
T: latchfind | C2MOS latch가 Keeper로 나옴
V: 72523fe rhel8
C: latchfind cells.cdl r.cdl --top T --clock CK --cone --latches -
R: nmos=n;pmos=p
G: XL/n1,n2 class=Keeper
W: TransparentLatch CK=1 (CK/CKB로 C2MOS 입력이 열림)
N:
.SUBCKT T CK D Q VDD VSS
XB CK CKB VDD VSS INV
XL D Q CK CKB VDD VSS C2LAT
.ENDS
X: --cone 없이도 같음. review=[]
L: ok 005cbd2f
```

## 합성 netlist 줄이기

- **저장소의 셀을 이름으로 씁니다** (`latchfind/tests/netlists/cells.cdl`, 정의는 적지 않음):
  `INV a y`, `NAND2 a b y`, `TGLAT d q ck ckb`, `C2LAT d q ck ckb`, `JAMLAT d q ck ckb`,
  `DFF d q ck`, `CSINV a y ctl` (모두 끝에 `VDD VSS`). 명령에는 `cells.cdl`을 앞에 둡니다.
- 새 transistor는 `M<이름> d g s b n|p` (W/L이 결과에 영향을 줄 때만 `W=2 L=1` 비율로).
- 문제가 되는 latch / clock 경로 주변만 남깁니다. 그대로 저장소 도구로 돌려서 같은 증상이 나는지 먼저
  확인합니다. 재현이 안 되면 `N:` 대신 `X: 재현 못 함, <구조 설명 한 줄>`.

## 비식별화

- 실제 cell / net / instance / lib / model 이름, 경로, 서버 이름은 쓰지 않습니다. 짧은 대체 이름을 일관되게 씁니다.
  원래 이름과 비슷하게 만들지 않습니다 (앞 글자, 약어, 번호를 남기지 않음).
- 실제 netlist를 줄이거나 이름만 바꾼 것도 쓰지 않습니다. `cells.cdl` 셀이나 새로 만든 합성 회로만 씁니다.
- 남길 것: 일반적인 TOP clock 이름(`CK`, `WCK`), `V*` supply 여부, bus 표기(`<3>`), 계층 구분자(`/`),
  이름 모양이 문제일 때 그 모양.
- 숫자(소자 수, 시간, latch 수)와 W/L 비율은 괜찮습니다. 다만 전체 칩 규모(전체 소자 수, subckt 수,
  netlist 크기)는 자릿수 정도로만 씁니다 (예: "MOS 수억 개"). 회사, 제품, 사용하는 툴 버전은 쓰지 않습니다.

## 도구별로 `X:`에 넣을 것 (짧게)

- latchfind: `--hier` / `--cone` 결과가 다르면 `--hier 없이 OK` 또는 `둘 다 놓침`; `[hier]` boundary 메모가 있으면 그 줄; `review` 코드;
  속도/메모리 문제면 가능하면 `--profile FILE` 결과를 `latchfind/benches/profile_report.py`로 요약한 출력(이름 없음), 아니면 `--timing`의 total(peak RSS 포함), 마지막 `[cone] round` 줄 또는 `[summary]` / `[hier]` 진행 줄(특히 `slow` 줄), `[cache]` 줄의 숫자만 (예: `cone r3 769k open 78k closed 2.1M dev RSS 1300MB; total 27.7s peak 1909MB`).
- pulsefind: root 이름과 `review` 태그. amsplan / mlsgui: target, before/after, 오류 문구 한 줄.
- SKILL: CIW 오류 한 줄과 함수 이름.
