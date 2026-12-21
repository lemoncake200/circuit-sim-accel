# AGENTS.md

이 저장소에서 일하는 모든 LLM / 코딩 에이전트(종류 무관)와 사람을 위한 안내입니다.
도구가 이 파일 대신 다른 이름(`CLAUDE.md`, `GEMINI.md`, `.cursorrules`, `.github/copilot-instructions.md` 등)을 읽으면 그 파일에도 같은 내용을 두세요.

1. **어떤 작업이든 시작하기 전에 [READ_THIS/README.md](READ_THIS/README.md)를 읽고 따릅니다.**
   작업 종류(사용 환경에 맞추기 / 코드 개발)에 따라 읽을 문서가 거기 있습니다.
2. 절대 규칙: 사용 환경의 정보(실제 이름, 경로, netlist / 로그 원문, 회사 / 제품 / 공정 정보, 사람 이름)를 저장소 밖으로 내보내지 않습니다.
   밖으로 나갈 글은 `tools/leakcheck.py`를 통과한 것만 ([READ_THIS/llm-guide.md](READ_THIS/llm-guide.md)).
3. 판정 규칙은 사용자가 정한 것만 씁니다. 새 분류 규칙, 이름으로 추측하는 규칙, 소자 크기로 판정하는 규칙을 만들지 않습니다.
   바꿔야 할 것 같으면 사용자에게 먼저 묻습니다 ([READ_THIS/dev-guide.md](READ_THIS/dev-guide.md#4-사용자-규칙-바꾸지-않음)).
4. 문서는 한국어로 씁니다 (코드, 옵션, 파일 이름은 원문).
