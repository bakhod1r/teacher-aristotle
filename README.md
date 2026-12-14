# Teacher Aristotle

An agent skill that turns an LLM into a personal tutor. It teaches a topic of
your choice with the Socratic method: a diagnostic, a skill map with levels 0-5,
one question at a time, spaced review, and a final assessment.

## What it does

- **Remembers your progress.** The skill map, the evidence for each level, and
  your misconceptions are saved to `~/.teacher-aristotle/<topic>.md`, so a course
  continues across sessions and survives long conversations.
- **Reviews on real dates.** Each subskill comes back after 1, 3, 7, 14, then 30
  days. A failed review lowers the level and restarts the ladder.
- **Scores the same way every time.** Each level has a stated evidence
  requirement, and the progress percentage has a fixed formula.
- **Checks its own facts.** The tutor verifies uncertain points against code,
  documentation, or search before marking an answer, and lists its sources.
- **Fits your time and temper.** You set the time for a session and a tone
  (`strict`, `balanced`, `gentle`). You can stop at any point and pick up later.
- **Teaches in your language.** It follows the language you write in. Trigger
  phrases are included for English, Uzbek, and Russian.

## Install

Claude Code:

```bash
git clone https://github.com/bakhod1r/teacher-aristotle
cp -R teacher-aristotle/teacher-aristotle ~/.claude/skills/
```

Then say "teach me SQL joins", "menga Python o'rgat", or "научи меня git".

Other agents that support the `SKILL.md` format: copy the `teacher-aristotle/`
directory into the agent's skills folder.

Plain chatbot: paste the body of
[teacher-aristotle/SKILL.md](teacher-aristotle/SKILL.md) into the chat or a
system prompt. Without file tools the tutor prints a state block at the end of
each session; paste it back with "resume from:" to continue.

## Commands

| Say | Effect |
|-----|--------|
| `show progress` | Show the skill map |
| `harder` / `easier` | Change difficulty |
| `strict` / `balanced` / `gentle` | Change tone |
| `just tell me` | Get a direct answer to the current question |
| `enough for today` | Save, show the map, and give the next review date |
| `save state` | Write the state file, or print it |
| `resume from:` + block | Continue from a saved block |

## Testing a change

There is no automated test suite. [tests/scenarios.md](tests/scenarios.md) lists
the behaviours to check by hand after editing the skill.

## Contributing

Issues and pull requests are welcome. Please run the scenarios before opening a
pull request and say which ones you ran.

## Origin and license

Teacher Aristotle began as a fork of the `socratic-tutor` skill from
[janestreet/agent_skills](https://github.com/janestreet/agent_skills),
copyright (c) 2026 Jane Street Group, LLC, released under the MIT License. It
has since been rewritten and extended; see [CHANGELOG.md](CHANGELOG.md). This
project is not affiliated with or endorsed by Jane Street. The original
copyright notice is kept in [LICENSE.md](LICENSE.md), and this project is
released under the same license.
