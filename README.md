# Teacher Aristotle

**An AI tutor that keeps score.** It splits a topic into small units, asks a
question after every short concept, scores each answer by fixed rules, and
stays on what you got wrong until you get it right twice.

[![webapp-rs](https://github.com/bakhod1r/teacher-aristotle/actions/workflows/webapp-rs.yml/badge.svg)](https://github.com/bakhod1r/teacher-aristotle/actions/workflows/webapp-rs.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE.md)

[Project page](https://bakhod1r.github.io/teacher-aristotle/) ·
[Web studio guide](webapp-rs/README.md) ·
[Changelog](CHANGELOG.md) ·
[Contributing](CONTRIBUTING.md)

![The web studio: tutor chat for one unit on the left, the course skill map with a score for every unit on the right](site/assets/studio.png)

## Why

Ask a chatbot to teach you something and it explains well, then forgets what
you got wrong, never checks you again, and tells you that you are doing great.
Teacher Aristotle adds the parts a good tutor has and a chat does not:

- **A map.** The topic becomes 3-7 modules of one-idea units, each with a score
  from 0 to 100.
- **A record of your mistakes.** A wrong answer opens a gap. The tutor comes
  back to it with new questions until you answer correctly twice in a row.
- **A calendar.** A unit you passed returns after 1, 3, 7, 14 and 30 days. Fail
  a review and the ladder starts again.
- **Scores you cannot talk your way into.** The arithmetic is done by code, not
  by the model, and high scores are locked behind harder kinds of answer.

## What a session looks like

Every reply has the same three parts, so you always know where you stand:

```text
You:  LEFT JOIN returns only the rows that match in both tables.

## Answer
Wrong: that describes INNER JOIN. LEFT JOIN keeps every row of the left
table; where the right table has no match, its columns are NULL.
Gap opened: "LEFT JOIN keeps unmatched left rows".   1.2: 30 -> 20

## Concept
`customers LEFT JOIN orders` returns every customer. A customer with no
orders still appears once, with NULL in the order columns.

## Question
There are 5 customers. Three have one order each, two have none.
How many rows does `customers LEFT JOIN orders` return?
```

The tutor answers in the language you write in.

## Two ways to run it

Both follow the same teaching rules. They keep separate progress.

| | Web studio | Agent skill |
|---|---|---|
| Where | Your browser, served from your own machine | Your terminal, inside Claude Code or another agent |
| What it is | One Rust binary with the UI and SQLite built in | A `SKILL.md` and a small Python state script |
| The tutor | Gemini API, Claude API or the Claude CLI; your choice per task | The agent you already use |
| You see | Skill map, one chat per unit, dashboard, review list | Replies in the chat, a text skill map on request |
| Extras | Level check, backups, Git sync, focus timer, habits, themes | Cheat sheet, flashcards, learner profile, daily reminder |
| Pick it if | You want to see progress and study in a dedicated window | You already live in a coding agent |

## Quick start: web studio

Homebrew, on macOS or Linux:

```bash
brew tap bakhod1r/teacher-aristotle https://github.com/bakhod1r/teacher-aristotle
brew trust bakhod1r/teacher-aristotle
brew install teacher-aristotle
brew services start teacher-aristotle
```

`brew trust` is needed on Homebrew 7 and newer, which does not load a third-party
tap until you approve it; on an older Homebrew, leave that line out.

Open **http://teacher-aristotle.localhost**. After the first visit, typing
`teacher-aristotle` in the address bar is enough.

Without Homebrew, the install script downloads the binary for your machine,
checks its SHA-256 and puts it in `~/.local/bin`:

```bash
curl -fsSL https://raw.githubusercontent.com/bakhod1r/teacher-aristotle/main/install.sh | sh
teacher-aristotle-web --open
```

Or build it yourself with Rust 1.88 or newer:

```bash
git clone https://github.com/bakhod1r/teacher-aristotle
cd teacher-aristotle/webapp-rs
cargo build --release
./target/release/teacher-aristotle-web --open
```

Then, in the app:

1. Open **Settings → AI & Models** and choose a provider. The Claude CLI needs
   no key if `claude` is already signed in on this machine; Gemini and the
   Claude API need a key.
2. Press **New**, type a topic, and answer the five-question level check. The
   outline is built for your level, so it skips what you already know.
3. Answer the tutor's first question.

The [web studio guide](webapp-rs/README.md) covers providers, command-line
flags, backups, Git sync, running at login and the security model.

## Quick start: agent skill

```bash
git clone https://github.com/bakhod1r/teacher-aristotle
cp -R teacher-aristotle/teacher-aristotle ~/.claude/skills/
```

Then say `teach me SQL joins`, `menga Python o'rgat` or `научи меня git`.

- The skill needs Python 3 for its state script, which saves progress to
  `~/.teacher-aristotle/<topic>.json` and does the score arithmetic.
- **Other agents** that read `SKILL.md`: copy the `teacher-aristotle/` directory
  into the agent's skills folder.
- **A plain chatbot:** paste the body of
  [teacher-aristotle/SKILL.md](teacher-aristotle/SKILL.md) into the chat or a
  system prompt. With no file tools, the tutor prints a state block at the end
  of a session; paste it back after `resume from:` to continue.

The install script can also do this for you: add `| sh -s -- --skill-only`.

## How scoring works

| Your answer | Score change |
|---|---|
| Correct, no hint | +10 |
| Correct on the first hard question of a unit you half know | +20 |
| Correct after a hint | +5 |
| Partly correct | Part of +10, and a gap opens |
| Wrong, or "I don't know" | -10, and a gap opens |
| Wrong on a scheduled review (skill) | -20, and a gap opens |

A score is also held below a limit until you have shown more than recall:

| To pass | You must |
|---|---|
| 59 | Apply the idea to a new case, with no hint |
| 79 | Have no open gap, and answer correctly on another day or when the unit was not in focus |
| 94 | Handle an edge case and explain the idea as if to a beginner |

So 95-100 means you can teach it, 80-94 that you work independently, 60-79 that
you can do it with help. The full rules are in
[teacher-aristotle/SKILL.md](teacher-aristotle/SKILL.md).

## What else the tutor does

- **Teaches from your material.** Give the skill a file or a chapter and the
  course follows that source.
- **Checks its own facts.** The skill verifies uncertain points against code,
  documentation or search before it marks an answer, and lists its sources.
- **Moves at your speed.** A unit you half know opens with one hard question
  instead of the full lesson. A unit you keep failing is split into smaller
  ones.
- **Fits your time and temper.** Set a session length and a tone: `strict`,
  `balanced` or `gentle`. Stop at any point and pick up later.
- **Makes you explain.** A unit ends with you explaining it in your own words.
- **Leaves you something to keep.** A one-page cheat sheet and Anki flashcards.
- **Prepares for interviews.** With that goal, the course ends with a mock
  interview question.

### Skill commands

Say these at any point in a session.

| Say | Effect |
|-----|--------|
| `show progress` | Show the skill map |
| `summary` | Map, what you have learned, strong and weak points |
| `harder` / `easier` | Change difficulty |
| `strict` / `balanced` / `gentle` | Change tone |
| `just tell me` | Get the answer to the current question (-5) |
| `skip` | Leave the current unit for later |
| `test out` | Try to pass the next module with one hard question |
| `cheat sheet` | Write or update the one-page summary |
| `cards` | Export flashcards as CSV |
| `my profile` | Show the habits the tutor has recorded |
| `enough for today` | Save, show the map, and give the next review date |
| `save state` | Write the state file, or print it |
| `resume from:` + block | Continue from a saved block |

## Your data

- **It stays on your machine.** The web studio keeps everything in one SQLite
  file under `~/.teacher-aristotle/`; the skill keeps one JSON file per topic
  in the same directory. There is no account and no telemetry.
- **What leaves it.** Each tutor request goes to the AI provider you chose, with
  the course outline, your scores and the recent messages of the current unit.
  Nothing else is sent anywhere unless you turn on Git sync.
- **Backups.** The web studio takes a verified backup every day, and before a
  migration or a restore. Git sync, if you enable it, pushes a readable copy to a private
  repository of your own every hour and refuses a public GitHub repository. API keys are
  never part of a backup export or a sync.

## Limits

- **One learner, one machine.** The web studio has no login. It listens on your
  own machine only; do not expose it to a network you do not trust.
- **The model decides whether an answer was right.** The score rules are fixed,
  but the judgement is the model's and it can be wrong. The web studio lets you
  undo the last grade.
- **macOS and Linux.** Windows is not tested.
- **The skill and the web studio do not share progress.** The web studio imports
  the skill's course files when it starts; after that the two go their own way.

## Repository layout

| Path | What it is |
|------|------------|
| `teacher-aristotle/` | The agent skill: `SKILL.md` and `scripts/state.py` |
| `tests/` | Tests for the skill's scoring script and tutor scenarios |
| `webapp-rs/` | The web studio: Rust backend, embedded HTML, CSS and JavaScript |
| `install.sh` | Installer for the web studio and, optionally, the skill |
| `Formula/` | Homebrew formula |
| `site/` | The project page, published with GitHub Pages |
| `.github/workflows/` | CI for the web studio, releases and the Pages deploy |

## Contributing

Issues and pull requests are welcome. [CONTRIBUTING.md](CONTRIBUTING.md) says
how to set up, which checks to run for each part, and what a pull request
should contain.

## Origin and license

Teacher Aristotle began as a fork of the `socratic-tutor` skill from
[janestreet/agent_skills](https://github.com/janestreet/agent_skills),
copyright (c) 2026 Jane Street Group, LLC, released under the MIT License. It
has since been rewritten and extended; see [CHANGELOG.md](CHANGELOG.md). This
project is not affiliated with or endorsed by Jane Street. The original
copyright notice is kept in [LICENSE.md](LICENSE.md), and this project is
released under the same license.
