# Graph execution report: 인터뷰 확정으로 사람 게이트 통합

**날짜:** 2026-12-21
**브랜치:** `cursor/consolidate-human-gates-60d4`
**이슈:** #519

## 요약

기본 그래프 흐름에서 인터뷰 `confirm` 한 번이 SPEC 요약과 실행 계획(스텝, 담당 러너)을 함께 확정한다. 확정 후 문서 작성이 끝나면 `awaiting_approval`과 `awaiting_spec_review` 없이 실행으로 들어간다. `--strict-review` 또는 수정 메모가 있을 때만 두 게이트가 남는다. Cursor 사이드바는 단계별 배지, 확인 단계 전용 버튼, 내부 지시문을 뺀 플랜 카드를 쓴다.

## 디스패치 (이번 작업)

| 단계 | 담당 | 모델 | 결과 |
| --- | --- | --- | --- |
| 스펙·게이트 전이 | 이 세션의 단일 에이전트 | Grok 4.7 | `docs/specs/SPEC-consolidate-human-gates.md`, `src/app.rs`, `src/graph/interview.rs`, `src/cli.rs` |
| 사이드바 UX | 같은 에이전트 | Grok 4.7 | `editors/vscode/lib/gateUx.js`, `editors/vscode/media/sidebar.js` |
| 웹 확인 카드 | 같은 에이전트 | Grok 4.7 | `src/web/assets/session.js`, `src/web/assets/board.js` |

외부 graph subagent 디스패치는 사용하지 않음. 우선 검증 러너 `cursor-agent`, `agy`, `opencode`는 확인 카드의 담당 러너 픽스처로 검사했고, 라이브 CLI 호출은 하지 않음.

## 검증

헤드리스 인터뷰 스위트 9건, 바이너리 `tc_39*` 10건과 `tc_514*` 4건, `editor_cursor` 47건, 라이브러리 인터뷰·spec-first 테스트, `node --test editors/vscode/test/*.test.js` 63건이 통과했다. 명령과 결과는 [REVIEW-consolidate-human-gates](../reviews/REVIEW-consolidate-human-gates.md)에 있다.
