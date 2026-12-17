# Changelog

## Unreleased

Added:
- Catalog. A "Catalog" button in the sidebar opens catalogs you create yourself. You open one
  catalog at a time and move with a breadcrumb; new catalogs and outlines are created in the
  catalog you are in, so there are no parent pickers. Catalogs nest inside each other; course outlines (modules and units) are saved inside a catalog and do not
  nest. "Add" on an outline creates a course from it, then starts the level check. Deleting a
  catalog deletes the catalogs and outlines inside it, never your own courses.
- Sidebar shows a "Catalogs" section above "Courses": nested folders with their outlines.
  Click an outline to add it as a course, or to open it if it is already added.
- Sidebar catalogs are an accordion (opening one closes its siblings) and show the number of
  outlines and the average progress of the added courses inside. The old "Courses" list is hidden.
- Reorder catalogs by dragging them in the sidebar, or with Alt+Up / Alt+Down on a focused
  catalog. Only catalogs with the same parent can be reordered; the order is saved.
- API: `POST /api/catalog/reorder` with `{ "ids": [...] }`; `GET/POST /api/catalog`, `DELETE /api/catalog/{id}`, `POST /api/catalog/{id}/courses`,
  `DELETE /api/catalog/courses/{id}`.

## 0.6.4 - 2026-12-16

Added:
- Messages you sent can be edited. Every message has an Edit button. For the last message of a
  thread, "Send again" replaces the tutor's reply and takes back its grade, then asks the tutor
  again with the new text. For older messages, "Save" corrects the text only; replies and grades
  stay as they are. Edited messages are marked "(edited)". Esc cancels and Ctrl/Cmd+Enter sends.
- API: `PATCH /api/courses/{slug}/messages/{id}` and `POST /api/courses/{slug}/messages/{id}/rewind`.
- Messages longer than 20,000 characters are refused.

## 0.6.3 - 2026-12-16

Fixed:
- The chat shows more of the Markdown that models write instead of printing it raw: tables,
  links (`http` and `https` only, opened in a new tab), block quotes, horizontal rules,
  `~~strike~~`, `__bold__`, headings of any level, `•` bullets, nested lists, task lists
  and bold text that contains a `*`. Bare web addresses become links.
- A fenced code block without a language no longer starts with an empty line.

Added:
- `scripts/markdown-test.js`, run in CI: checks the renderer's output and fuzzes it so that
  only the tags the renderer itself produces can appear.

## 0.6.2 - 2026-12-16

Fixed:
- Tutor replies show `*text*` and `_text_` as italics instead of printing the asterisks or
  underscores. Markers inside code spans, in arithmetic such as `2 * 3` and inside names such
  as `snake_case` are left alone.

## 0.6.1 - 2026-12-14

Added:
- Git sync also writes pages meant for reading: `README.md` lists every course with progress,
  target, open gaps and last message, and `courses/<course>.md` holds the skill map, gaps,
  terms and the chat threads of that course. Restore still reads only the `.json` files.
- The app answers at `http://teacher-aristotle.localhost:3847`. With `--short-url` it also
  answers on port 80 for this machine only, so the address is `http://teacher-aristotle.localhost`
  and the browser completes it from `teacher-aristotle`. `--open` opens the app in the default
  browser; `scripts/install-macos.sh` and the Homebrew service turn the short address on.
- `install.sh`: installs the release binary for the machine after checking its SHA-256, or
  builds from source; `--skill` also installs the agent skill.
- Homebrew formula with a `brew services` definition, in `Formula/`.
- Release workflow: a `v*` tag builds macOS and Linux binaries (arm64 and x86_64), publishes
  them with `SHA256SUMS` and updates the formula.

## 0.6.0 - 2026-12-14

Web studio (`webapp-rs/`), a local Rust app with an embedded UI and SQLite storage.

Added:
- Hierarchical courses with a compact sidebar tree and a per-course action menu.
- Level first: a course is created empty, a five-question level check sets the level, then the
  outline is built for it. An unfinished check is saved and can be resumed.
- One chat thread per unit, with an "All" view; only the current thread goes to the model.
- Automatic stage switching: a mastered unit moves the focus on, and the next empty module
  gets its units built.
- Edit course dialog with explicit save: rename, change the goal, reorder, move, add and delete
  modules and units.
- Undo for the most recent tutor grade.
- Per-task model selection (tutor chat, planning, everything else) across Gemini API, Claude CLI
  and Claude API.
- Backups: daily, before destructive migrations and before restores; restore, download and a
  JSON export without API keys.
- Git sync: an hourly push of a JSON copy to a private repository, and restore from it.
- Reading settings (12 themes, fonts, size, margins), stored in SQLite.
- Pomodoro timer merged with the session timer, habits, activity heatmap, Anki export.
- `--help`, `--version`, `--no-backup`; `scripts/install-macos.sh`; `scripts/smoke.sh`; CI.

Changed:
- New units start at 0% instead of 10%; untouched units of existing courses were moved to 0.
- The tutor stays on the focus unit, and a grade always goes to that unit.
- The port is bound before the database is opened; database and backup files are private
  (0600/0700 on unix).

Removed:
- The Python web app, course categories, the language picker, the manual score tab, goal
  creation from the UI, and desktop notifications.

## 0.4.0 - 2026-12-14

Added:
- Teach-back step at the end of each unit.
- Learner profile shared by all courses (`state.py profile`).
- Module test-out: one hard question puts a half-known module at 70.
- One lab per technical module is now required.
- Cheat sheet file, flashcard export (`state.py cards`), and an optional daily
  reminder (`state.py due --notify`).
- Teaching from the user's own material.
- Question log, so reviews and gap questions do not repeat a case.
- `tests/run_scenarios.py`: drives real sessions and checks the results.

Changed:
- A question may carry data but not the method; the rule is now explicit.
- Score limits are explained once and shown on the map as `held: ...`.
- 100 now needs a teach-back as well as an edge case.

## 0.3.0 - 2026-12-14

Added:
- `scripts/state.py`: keeps the course in a JSON file and does the scoring,
  limits, gaps, review dates, map, and session clock. Unit tests in
  `tests/test_state.py`.
- Reply layout: every teaching reply is split into Answer, Concept, and
  Question under headings.
- Partial credit for answers with several numbered parts.
- Fast path: a unit that starts at 50 or more opens with one hard question
  worth +20.
- One hands-on lab per module for technical topics.
- ASCII diagrams for ideas that have a shape.
- A two-line recap at the end of each unit, and a `summary` command.
- Term warm-up at the start of a returning session.
- Time budget: half-time notice and a stop at 5 minutes left.
- Interview mode for the final assessment.
- Teaching text is written in full sentences whatever style is in force.
- Teacher persona: a top teacher of the chosen field who explains each idea
  through an everyday example first.
- Questions are set in the field's own situations and shaped to the user's
  goal; everyday settings are kept for concepts.

Changed:
- The state file is now `<topic-slug>.json`, written only by the script.

## 0.2.0 - 2026-12-14

Changed:
- Teaching is now divide and conquer: topic, modules, units. Each unit gets a
  short concept, then a check question and an apply question.
- Every unit has a score from 0 to 100 that changes on each answer. A wrong
  answer lowers it by 10 and opens a gap; levels 0-5 are read from the score.
- The diagnostic asks one question per module and sets a fixed starting score.
- A review counts as failed on the first wrong answer.
- Sources lists only what was actually opened or run.

Added:
- Gap work: after a wrong or incomplete answer the tutor gives the full answer,
  then asks on the same point from another angle until two correct answers in
  a row; no new unit and no score above 79 while a gap is open.
- Module questions and a final assessment that combine units.
- Working examples are saved in the state file.
- The closing summary always names a day to come back.
- A course never turns into a lecture, even with little time.
- Every term is explained in plain words on first use and kept in a Terms list.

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
