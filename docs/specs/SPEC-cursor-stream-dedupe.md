# SPEC: cursor-stream-dedupe

Status: Implemented (v0.2.1)
Created: 2026-10-17
Related: v0.2.0 dogfood report (Linux, `dmuxai` release binary, Cursor runner, Plan turn "이 프로젝트 파악")

## 1. Decision summary

In v0.2.0, each Cursor text segment that came before a tool call was shown twice, in the TUI and the dashboard chat alike.

cursor-agent 2026.10.16 with `--stream-partial-output` streams a segment as partial `assistant` deltas (`timestamp_ms`). Before the next tool call, it then sends a **segment aggregate**: an `assistant` event with `model_call_id` and `timestamp_ms` that repeats the whole segment. The adapter treated anything with `timestamp_ms` as a delta, so it appended the segment a second time. The final whole-turn aggregate (no `timestamp_ms`) was already skipped.

The fix: segment aggregates contribute only text that was not streamed.

## 2. Scope

- In scope:
  - `src/agent/cursor.rs` `normalize_event`;
  - a recorded, sanitized cursor-agent stream fixture;
  - unit tests.
- Out of scope: other runners. AGY, Codex and the opencode custom agents were checked end to end and did not duplicate (see §5).

## 4. Requirements

| ID | Priority | Requirement | Tests |
| --- | --- | --- | --- |
| FR-800 | Must | Given cursor-agent `assistant` events, Then partial deltas (`timestamp_ms` without `model_call_id`) and segment/final aggregates are deduplicated per segment: a segment aggregate (`model_call_id`) adds only the tail beyond that segment's streamed partials, and an aggregate that does not extend the streamed partials adds nothing. Full assistant messages repeating a segment across a tool call do not duplicate it, and excess newlines collapse to at most one blank line (`\n\n`). Amended by FR-3872/FR-3873 (#377): only the final assistant segment after the last `tool_call` is emitted as `TextDelta`; pre-tool narration is emitted as `Activity` instead | TC-800, TC-801, TC-1684, TC-1685, TC-1686 |
| FR-801 | Must | Given a stream without partial deltas (older cursor-agent, or no `--stream-partial-output`), Then each segment aggregate's text is captured once. The final aggregate adds only the part of the final segment not yet seen: nothing when it repeats the last segment; the unseen tail when it is a whole-turn aggregate | TC-801 |
| FR-3872 | Must | Given a Cursor stream with mid-turn assistant narration before one or more `tool_call` events followed by a final assistant message after the last `tool_call`, Then `TextDelta` (and the turn's JSON `text`) holds only the final assistant message after the last `tool_call`, trimming stray leading newlines at the tool boundary while preserving paragraph formatting inside the final message; earlier pre-tool narration stays out of `TextDelta` and is emitted as `Activity` (`ActivityItem::Thinking`) | TC-3872, TC-3873 |
| FR-3873 | Must | Given events arriving after the terminal `result` event (`state.terminal == true`), such as a late post-completion notice after background shell jobs finish or a duplicate `result`, Then `normalize_event` never emits `TextDelta` or a duplicate `Completed`/`Error`; non-empty late assistant text is reported separately in `Activity` instead of being appended to the final answer | TC-3872, TC-3873 |

## 5. Acceptance scenarios and test design

| ID | Requirement | Level | Fixture | Oracle | Test |
| --- | --- | --- | --- | --- | --- |
| TC-800 | FR-800 | unit (recorded) | `tests/fixtures/cursor/stream-partial-tool-segments.jsonl`: a real composer-2.5 Plan turn with tool calls between segments. Tool payloads, session/request ids and paths are stripped. Random tool `call_id`s are kept | `TextDelta` equals only the final assistant summary after the last tool call (appearing once); the pre-tool narration is in `Activity` once and absent from `TextDelta`; one `Completed` | `src/agent/cursor.rs` `tc_800_recorded_cursor_stream_text_appears_once` |
| TC-801 | FR-800, FR-801 | unit | synthetic events | Aggregates after partials add nothing, or only the unstreamed tail; without partials the segment shows once. Also covered: tool-call segment reset; identical consecutive segments; a whole-turn final aggregate after streamed partials; a final aggregate repeating the last segment or the whole turn; an unstreamed last segment; Korean tails; a non-extending aggregate; an error after partials | `src/agent/cursor.rs` `tc_801_cursor_segment_aggregates_add_only_missing_text`, `cursor_aggregate_edge_cases` |
| TC-1684 | FR-800 | unit | realistic stream-json lines with partial deltas followed by a full assistant message repeating the paragraph and a tool call | Pre-tool status paragraph is emitted once in `Activity` and excluded from `TextDelta`; post-tool repeat is ignored; `TextDelta` equals only the final paragraph | `src/agent/cursor.rs` `tc_1684_no_duplicate_first_paragraph`, `tc_1684_no_duplicate_first_paragraph_after_tool_call` |
| TC-1685 | FR-800 | unit | realistic stream-json lines with newlines across chunks and tool calls | Tool-boundary leading newlines are stripped from the final segment and consecutive paragraphs within a segment collapse excess newlines to `\n\n` | `src/agent/cursor.rs` `tc_1685_single_blank_line_between_paragraphs`, `tc_1685_single_blank_line_collapses_excess_newlines` |
| TC-1686 | FR-800 | unit | realistic stream-json lines with short repeated deltas | Short or prefix-matching deltas are kept as real text instead of being treated as repeats | `src/agent/cursor.rs` `tc_1686_short_repeated_deltas_are_kept` |
| TC-3872 | FR-3872, FR-3873 | unit (recorded-shape) | `tests/fixtures/cursor/stream-narration-tools-late.jsonl`: narration → tool call → narration → tool call → final summary → result → late post-completion message | `TextDelta` equals only the final summary without narration fragments or the late notice; earlier narration and the late post-completion message appear in `Activity`; exactly one `Completed` | `src/agent/cursor.rs` `tc_3872_cursor_final_text_only_and_late_message_isolated` |
| TC-3873 | FR-3872, FR-3873 | unit | synthetic boundary streams | Single-segment turns emit full text; whole-turn aggregates after tool calls exclude pre-tool narration; no post-tool text does not leak pre-tool narration from `result`; result-only streams fall back to `result`; duplicate `result` and late partials after `result` emit no `TextDelta` or second `Completed` | `src/agent/cursor.rs` `tc_3873_cursor_boundary_cases_no_post_tool_text_and_whole_turn_aggregate` |

## 6. Verification

- **Review:** opencode-haiku (Cursor is not a reviewer for v0.2.1); see [REVIEW-cursor-stream-dedupe](../reviews/REVIEW-cursor-stream-dedupe.md).

- **TC-800 against the old logic:** reverting the fix makes TC-800 fail with "segment duplicated".
- **End to end with the real CLIs:** `dmuxai run "이 프로젝트 파악. README와 Cargo.toml을 읽고 세 문장으로 요약해줘." --json` showed no repeated sentence for:
  - `--agent cursor --mode plan`;
  - `--agent agy --mode plan`;
  - `--agent opencode-haiku`.
- **Dashboard chat:** it renders the same App transcript, so it is fixed at the same source.
