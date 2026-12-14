# Changelog

## 0.1.0 - 2026-12-14

First release. Forked from the `socratic-tutor` skill in
janestreet/agent_skills and renamed to Teacher Aristotle.

Added:
- State file at `~/.teacher-aristotle/<topic-slug>.md`, read at the start of
  each session and rewritten after each change.
- Date-based spaced review on a 1, 3, 7, 14, 30 day ladder.
- Evidence requirement for each level, and an evidence log.
- Fixed formulas for the progress bars and the overall percentage.
- Fact checking before marking, with a list of sources.
- Session goal, time budget, and an "enough for today" ending.
- Tone settings: `strict`, `balanced`, `gentle`.
- Teaching in the user's language; Uzbek and Russian trigger phrases.
- Manual test scenarios.

Changed:
- The diagnostic asks at least one question per subskill; untested subskills
  show `?` instead of a guessed level.
- A session can end before mastery.
- Bars use one character set, with an ASCII fallback.
