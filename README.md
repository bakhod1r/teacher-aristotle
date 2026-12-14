# Teacher Aristotle

[![webapp-rs](https://github.com/bakhod1r/teacher-aristotle/actions/workflows/webapp-rs.yml/badge.svg)](https://github.com/bakhod1r/teacher-aristotle/actions/workflows/webapp-rs.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE.md)

Project page: https://bakhod1r.github.io/teacher-aristotle/

A personal tutor that keeps score. It comes in two forms that share the same
teaching method:

- **Agent skill** ([teacher-aristotle/](teacher-aristotle/)): a `SKILL.md` and a
  small state script. The tutor runs inside Claude Code or another agent, in
  your terminal.
- **Web studio** ([webapp-rs/](webapp-rs/)): a local Rust app with a browser
  UI, a skill map, one chat thread per unit, backups and Git sync. See
  [Web studio](#web-studio).

Either one teaches a topic of
your choice by divide and conquer: the topic is split into modules and small
units, and each unit gets a short concept followed by questions. Every answer is
scored, wrong answers open gaps that are worked on before moving ahead, and
units come back for review on set dates.

## What it does

- **Divides the topic.** 3-7 modules, each split into 3-6 one-idea units when
  you reach it. A unit you keep failing is split again.
- **Scores every answer.** Each unit has a score from 0 to 100: +10 for a
  correct answer, part credit for a partly correct one, -10 for a wrong one,
  -20 for a failed review.
- **Works on gaps.** A wrong or incomplete answer is recorded as a gap. The
  tutor gives the full answer, then stays on the point with new questions until
  you answer correctly twice in a row.
- **Remembers your progress.** Scores, evidence, gaps, and terms are saved to
  `~/.teacher-aristotle/<topic>.json` by a small script that also does the
  arithmetic, so a course continues across sessions and the numbers are never
  guessed.
- **Keeps replies readable.** Each reply is split into Answer, Concept, and
  Question. New terms are explained in plain words and then reused.
- **Moves at your speed.** A unit you already half know opens with one hard
  question; technical modules include a hands-on lab.
- **Reviews on real dates.** Each unit comes back after 1, 3, 7, 14, then 30
  days. A failed review lowers the score and restarts the ladder.
- **Scores the same way every time.** Score changes, limits, and the progress
  percentages have fixed rules.
- **Checks its own facts.** The tutor verifies uncertain points against code,
  documentation, or search before marking an answer, and lists its sources.
- **Fits your time and temper.** You set the time for a session and a tone
  (`strict`, `balanced`, `gentle`). The tutor watches the clock, and you can
  stop at any point and pick up later.
- **Makes you explain.** Each unit ends with you explaining it in your own
  words; the tutor also keeps a profile of your habits and shapes questions to
  them.
- **Leaves you something to keep.** A one-page cheat sheet, Anki flashcards,
  and an optional daily reminder when a review is due.
- **Teaches from your material.** Give it a file or a chapter and the course
  follows that source.
- **Prepares for interviews.** If that is your goal, the course ends with a
  mock interview question.
- **Teaches in your language.** It follows the language you write in. Trigger
  phrases are included for English, Uzbek, and Russian.

## Install the agent skill

Claude Code:

```bash
git clone https://github.com/bakhod1r/teacher-aristotle
cp -R teacher-aristotle/teacher-aristotle ~/.claude/skills/
```

The skill needs Python 3 for its state script; without a shell it falls back to
a state block in chat.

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

## Web studio

![The web studio: skill map on the left, tutor chat on the right](site/assets/studio.png)

The same method as a local web app: one Rust binary that serves a browser UI on
`127.0.0.1` and keeps everything in one SQLite file on your machine. The tutor
is an AI provider you choose (Gemini API, the Claude CLI, or the Claude API).

Homebrew (macOS and Linux; builds from source, Homebrew brings its own Rust):

```bash
brew tap bakhod1r/teacher-aristotle https://github.com/bakhod1r/teacher-aristotle
brew install teacher-aristotle
brew services start teacher-aristotle   # run now and at login
```

Install script (downloads the release binary for your machine and checks its
SHA-256; builds from source when there is no binary for your platform):

```bash
curl -fsSL https://raw.githubusercontent.com/bakhod1r/teacher-aristotle/main/install.sh | sh
teacher-aristotle-web
```

The script installs to `~/.local/bin`. Add `| sh -s -- --skill` to install the
agent skill as well, or `--help` to see every option.

From source (Rust 1.88 or newer):

```bash
git clone https://github.com/bakhod1r/teacher-aristotle
cd teacher-aristotle/webapp-rs
cargo build --release
./target/release/teacher-aristotle-web
```

Then open http://teacher-aristotle.localhost:3847. Started with `--short-url`
(the Homebrew service does this) the address needs no port:
http://teacher-aristotle.localhost. After the first visit, typing
`teacher-aristotle` in the address bar is enough for the browser to complete it.
Providers, backups, Git sync, running at login and the security model are in
[webapp-rs/README.md](webapp-rs/README.md); the full feature list is in
[FEATURES.md](FEATURES.md).

The skill and the web studio keep separate state. The web studio imports
existing `~/.teacher-aristotle/<topic>.json` courses once, on first start.

## Repository layout

| Path | What it is |
|------|------------|
| `teacher-aristotle/` | The agent skill: `SKILL.md` and `scripts/state.py` |
| `tests/` | Tests for the skill's scoring script and tutor scenarios |
| `webapp-rs/` | The web studio (Rust backend, embedded HTML/CSS/JS) |
| `design-system/` | Design tokens and rules the web studio UI follows |
| `install.sh` | Installer for the web studio and, optionally, the skill |
| `Formula/` | Homebrew formula |
| `site/` | The project page, published with GitHub Pages |
| `.github/workflows/` | CI for the web studio, releases and the Pages deploy |

## Contributing

Issues and pull requests are welcome. [CONTRIBUTING.md](CONTRIBUTING.md) says
how to set up, which checks to run for each part of the repository, and what a
pull request should contain.

## Origin and license

Teacher Aristotle began as a fork of the `socratic-tutor` skill from
[janestreet/agent_skills](https://github.com/janestreet/agent_skills),
copyright (c) 2026 Jane Street Group, LLC, released under the MIT License. It
has since been rewritten and extended; see [CHANGELOG.md](CHANGELOG.md). This
project is not affiliated with or endorsed by Jane Street. The original
copyright notice is kept in [LICENSE.md](LICENSE.md), and this project is
released under the same license.
