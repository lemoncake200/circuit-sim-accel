# latchfind (가능성 검증 프로토타입)

트랜지스터 레벨 CDL netlist에서 토폴로지만으로 latch와 clock tree를 인식합니다.
시뮬레이션도 이름 *휴리스틱*도 쓰지 않습니다: 이름은 설정 파일(`src/config.rs`)에 사용자가
준 regex 규칙으로만 해석하고, TOP clock net은 `--clock`으로 넘깁니다.

```
cargo run -- tests/netlists/cells.cdl tests/netlists/t_pll_fb.cdl --top TOP --clock CK
cargo run -- tests/netlists/t_models.cdl --top TOP --config tests/netlists/rules.cfg --clock CK
cargo test
```

Rules 파일 (전체 일치 regex, 같은 키를 반복하면 누적; glob `SG_INV*`는 `SG_INV.*`로 씀):

```
supply = V.*                       # 생략하면 기본값
nmos   = nch_.*                    # MOS model 이름
pmos   = pch_.*
std_cell.INV   = SG_INV.*|C_INV.*  # 종류별 standard gate (subckt 이름)
std_cell.NAND2 = SG_ND2.*
blackbox = ARRAY_.*|ANA_.*         # flatten하지 않음: cell array, analog macro
```

Black box로 지정한 instance는 flatten하지 않습니다. 그 포트들은 influence-only 간선으로
hub에 묶입니다 (PLL 도달성은 통과하고, loop를 만들지 않으며, clock을 전파하지 않음).

Model 패턴이 P/N을 바로 정합니다. 구조 추론은 여전히 모든 소자에 대해 실행되어, 어떤 패턴에도
맞지 않는 소자의 종류를 정하고 불일치를 보고합니다 (`model_mismatch`). 어떤 소자의 bulk도
아니면서 gate를 구동하는 `V*` net은 supply가 아니라 analog 신호(VREF, VCTRL)로 다룹니다.
Standard cell instance는 종류와 함께 기록합니다 (향후: 미리 계산한 요약과 기능 교차 확인).

Netlist 문법 (`src/cdl.rs`; 이전 circuit-kb 프로젝트의 SPICE 부분집합을 따름):

- `$`는 줄 끝까지 이어지는 주석; `*`는 줄 전체 주석; `+`는 이어지는 줄.
- Bus 포트 `A<3:0>`는 순서대로 비트 `A<3> .. A<0>`로 펼칩니다 (instance 노드 목록에서도).
- `Rt=`가 있는 `X` 줄은 instance가 아니라 metal strap / EM 저항입니다: `Rt >= 10T`이면 open,
  그보다 작으면 short이고 두 net이 합쳐집니다 (다른 이름 표기도 이름으로 계속 찾을 수 있음).
  `Rt` strap만으로 된 subckt(EM selector)는 `Rt`가 가장 작은 닫힌 strap 하나만 남깁니다.
  일반 `R` 소자는 유한 저항으로 남습니다.
- drain == source인 MOS는 MOS 커패시터입니다 (gate-drain 사이 cap으로 기록).
- 커패시터는 net이 떠 있을 수 있을 때만(loop filter, dynamic node) 그 net을 analog로 만듭니다;
  복원되는 logic net(latch 노드, clock 선)에 붙은 cap은 loop를 끊지 않습니다.

처리 단계 (`src/circuit.rs`, `src/analysis.rs`의 모듈 문서 참고):

1. P/N 극성: model 규칙이 있으면 그것으로, 없으면 토폴로지로 정합니다: 같은 bulk = 같은 종류;
   상보 쌍(같은 gate, 다른 supply rail) = 반대 종류 (parity가 있는 union-find). 절대 방향
   (어느 쪽이 P인지)은 W/L 투표로 정하며, 보고되는 phase에만 영향이 있고 loop parity에는 영향이 없습니다.
2. 각 `V*` net의 rail 값(high/low)을 그 net을 쓰는 소자의 극성으로 정합니다.
3. Channel-connected component(CCC)와 비율 강도(W/L)를 쓰는 switch-level 평가.
4. CCC별 진리표 -> 부호 있는 net 그래프 (pos / neg / binate / weak / opaque).
5. Logic 간선 위의 거친 SCC (analog 노드에서 나가는 간선은 끊음: RC 노드, cap, diode, opaque CCC),
   반전 parity, 정확한 window 검사 (모든 입력 x 모든 초기 상태):
   Comb (가짜 loop, level shifter) / Memory / Oscillates.
6. TOP clock에서 root + phase와 함께 clock 전파. 각 CCC를 지날 때 같은 root의 phase를 아는
   clock은 모두 함께 바뀌고(CK와 CKB), 다른 입력은 모든 값을 가집니다 (inverter로 만든
   EN/ENB 쌍은 상보 관계를 유지). 어떤 입력 설정에서 root 0과 1일 때 다른 값으로 구동되는
   출력은 clock 성격입니다: CK를 data로, 별도 enable을 가진 tri-state driver는 gated clock
   (phase 알려짐)이고, CK를 select로 쓰는 mux는 phase를 모르는 clock 성격입니다. 규칙:
   clock 성격 입력이 clock 성격 출력을 만들면 그 출력은 clock 성격이며, storage까지 어떤
   logic이든 통과합니다 (latch가 경계). Precharge / domino 노드는 clock과 함께 펄스하므로
   역시 clock 성격이고, 떠 있으며 margin에 민감하므로 `dynamic`으로 표시합니다 (tri-state
   clock driver도 마찬가지). TOP clock에서 도달하는 oscillator는 생성된 root(PLL)가 되고,
   자율적으로 clock되는 상태 loop는 divider root가 됩니다.
7. Storage SCC를 clock phase 조건으로 latch core로 나누고 분류합니다:
   TransparentLatch (transparent phase 포함), ClockedRegenerative, Keeper, UnclockedBistable.
   약한 keeper가 있는 loop도 hold phase에서 loop가 닫히면 TransparentLatch입니다 (pulsed half
   latch). Domino처럼 precharge phase에 loop가 끊기면 Keeper로 남습니다.
8. 동적 latch (`Report::dyn_latches`): loop가 없는 CCC 출력 중, 한 clock phase에서는 모든
   data 값에 대해 떠 있고(hold) 다른 phase에서는 data를 따라가는 net입니다 (동적 TG / C2MOS
   latch, TSPC). Precharge된 입력은 clock만으로 상수가 되면 phase마다 대입합니다. latch 목록에
   `class: "DynamicLatch"`로 나옵니다.

엔진 메모:

- Static driver 절단: 완전한 static gate(INV, NAND, AOI, ...)의 출력에서 나가는 pass 소자는
  CCC를 합치지 않습니다; driver가 먼 쪽 CCC의 source 역할을 합니다 (단방향 가정). 이것이 없으면
  여러 TG latch를 구동하는 driver 하나가 그 latch들을 한 CCC로 합쳐 버렸습니다.
- CCC 모양 cache: 진리표는 고유한 CCC 모양마다 한 번만 계산합니다; `--cache FILE`로 실행 간에
  보관합니다. 단, 지금 건너뛰는 것은 진리표 계산뿐이고 parse/flatten/build/analyze는 매번 다시
  돕니다 (진짜 incremental update는 아직 없음).
- Loop window 검사는 window 모양으로 memo합니다 (같은 latch는 한 번만 시뮬레이션).
- 출력: `--latches out.jsonl`은 clock되는 latch마다 레코드 하나를 줍니다: `ctrl` (net, root,
  inverted), `data`, `storage`, `out`, `class`, `transparent_when`, `samples_clock`, `divider`,
  `review`.
- `review`: 검토가 필요한 이유 코드 목록 (비어 있으면 확신). `phase_unknown` (ctrl phase 모름 /
  root 여러 개, 예: clock-select mux 뒤), `dynamic_ctrl` (ctrl이 floating 가능: precharge 노드 /
  tri-state clock driver), `sampled_loop` (loop가 커서 샘플링으로 판정), `undetermined_loop`,
  `dynamic_storage` (feedback 없는 charge 저장), `samples_clock`. pulsefind와 같은 코드를 씁니다.

## `--cone`: clock cone만 flatten

clock tree와 거기 연결된 latch만 필요하므로, `--cone`은 clock이 닿는 instance만 펼칩니다
(`src/cone.rs`). 처음엔 TOP만 펼치고 모든 instance를 닫아 둔 채(port만 연결) build + analyze를
반복하면서, 닫힌 instance 중 다음에 해당하는 것을 엽니다.

- port가 clock-like net 또는 clock되는 latch의 storage net에 연결됨
- port가 clock 입력이 있는 CCC의 net이고, instance 안에서 그 port가 소자 channel에 닿음
  (CCC가 경계를 넘어 이어짐), 또는 그 net을 읽고 clock CCC의 입력을 구동함 (경계를 넘는 loop)
- 소자 256개 이하의 작은 instance가 보이는 회로의 directed cycle 위에 있음 (gate로 읽는 port ->
  channel로 구동하는 port). ring oscillator 단이나 self-reset one-shot의 delay chain처럼 loop가
  닫힌 cell을 지나면 loop 전체가 펼쳐져야 oscillator / one-shot root로 잡힙니다. 큰 블록을
  지나는 loop는 따라가지 않으니 `open =` 규칙을 쓰세요.

pad의 직렬 저항 뒤가 바로 닫힌 cell이어도, 닫힌 instance의 port를 "읽는 쪽"으로 보아 TOP
clock이 저항 너머로 이어집니다.

이미 알려진 clock / storage net 이름에 붙은 하위 instance는 flatten 중에 바로 열고, 소자 256개
이하의 작은 subtree는 통째로 엽니다. 설정의 `open = REGEX`에 맞는 subckt는 항상 전부 펼칩니다
(PLL/DLL처럼 storage 뒤에서 clock을 만드는 블록). clock이 닿지 않는 logic은 parse만 하고 펼치지
않습니다. 시험 netlist 전부에서 full flatten과 같은 latch 목록이 나옵니다 (`tests/cone.rs`).

예: REG16 2,000개(DFF 32k) + clock과 무관한 NAND 200만 개 (약 880만 MOS)에서 full flatten
37.9 s, `--cone` 4.5 s (4회 반복, latch 64,000개, 결과 동일; 2026-11-30 측정). 이 예의 logic은
loop가 없어서, 작은 cell loop를 여는 규칙의 비용은 이 숫자에 거의 드러나지 않습니다.

red-team 70개 사례 전부에서 `--cone`이 full flatten과 같은 latch를 찾습니다
(`redteam/tests/redteam.rs`의 `cone_matches_full`).

한계: 계층 요약 / incremental update 아직 없음, CCC 진리표는 전수 계산 (입력 <= 14개),
window 검사는 입력 <= 12개 / loop net <= 10개. MSRV 1.88; 의존성 하나 (`regex`, MSRV 1.65).

## 성능 (flat, release 빌드, 이 컨테이너)

생성한 shift register (`benches/gen_shiftreg.py N`: N x (DFF + INV + NAND2), 블록당 30 MOS):

| 블록 N | MOS | 시간 | 찾은 latch |
| --- | --- | --- | --- |
| 1,000 | 30k | 0.22 s | 1,999 |
| 10,000 | 300k | 2.3 s | 19,999 |
| 50,000 | 1.5M | 13.4 s | 99,999 |

거의 선형입니다. (실행마다 "빠진" latch 하나는 첫 master이며, 생성기에서 `d0` 입력이 구동되지
않아 data 입력이 없으므로 ClockedOther로 보고됩니다.)
Full chip은 flat으로 돌리지 않습니다: 내용 hash를 키로 하는 master별 요약을 계획하고 있어,
비용은 *고유한* subckt 수와 바뀐 cell에만 비례하게 됩니다.
