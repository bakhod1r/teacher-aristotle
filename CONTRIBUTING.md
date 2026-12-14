# Contributing to Teacher Aristotle

Thank you for helping. Bug reports, fixes, new features and documentation
changes are all welcome.

The repository holds two things that share one teaching method:

- the **agent skill** in `teacher-aristotle/` (a `SKILL.md` and a Python state
  script), tested from `tests/`;
- the **web studio** in `webapp-rs/` (Rust backend, embedded HTML/CSS/JS).

Most changes touch only one of them. Run the checks for the part you changed.

## Reporting a bug or proposing a feature

Open an issue at https://github.com/bakhod1r/teacher-aristotle/issues.

For a bug, include:

- which part (skill or web studio) and its version (`teacher-aristotle-web --version`
  for the web studio);
- your operating system, and the AI provider and model if a tutor reply is involved;
- the steps that lead to the problem, what you expected and what happened instead;
- the relevant lines of `~/.teacher-aristotle/logs/web.log` if the web studio
  runs under launchd.

Remove API keys and anything private from logs and screenshots before posting.

For a larger feature, open an issue before writing code, so the approach can be
agreed first.

**Security problems:** do not post the details in public. If the repository's
Security tab offers "Report a vulnerability", use it. Otherwise open an issue
that says only that you have a security report, and wait for a private way to
send the details.

## Working on the web studio

You need Rust 1.88 or newer, a C compiler, Node.js (only for a syntax check),
`git` and `python3` (the smoke test uses both).

```bash
cd webapp-rs
cargo build --release
```

### Never test against your own data

Started without flags, the binary opens `~/.teacher-aristotle/aristotle.db`,
runs schema migrations on it and takes port 3847. While developing, always give
it a throwaway database and another port:

```bash
mkdir -p /tmp/aristotle-scratch
./target/release/teacher-aristotle-web --port 3999 --db /tmp/aristotle-scratch/test.db --no-backup
```

### Checks

Run all of these from `webapp-rs/` before opening a pull request. CI runs the
same list on every push and pull request.

```bash
node --check static/app.js
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release
scripts/smoke.sh
```

`scripts/smoke.sh` starts the release binary with a temporary home directory
and database and drives the HTTP API end to end. It needs no AI provider.

### Things to know

- Files in `static/` are embedded with `include_str!`. Rebuild after every
  edit, or the browser keeps showing the old UI.
- The UI is plain HTML, CSS and JavaScript: no framework, no bundler, no
  dependency loaded from the network. Please keep it that way.
- Colours, spacing and type come from `design-system/teacher-aristotle/`. Use
  the existing CSS variables instead of new raw values, and check a UI change in
  a light theme, a dark theme and at a width of about 390px.
- A schema change goes into `init_schema` in `src/db.rs` as a migration that is
  safe to run again on a database that already has it, with a test.
- A change to scoring, caps, gaps or review dates needs a unit test in
  `src/db.rs`. Scoring is done in code, never by the model.
- The server listens on localhost only and checks the Host and Origin headers.
  Do not add CORS headers or a way around that check.
- API keys live only in the `settings` table. They must never appear in logs,
  backups meant for sharing, the JSON export or the Git sync files.
- A new HTTP endpoint should get a check in `scripts/smoke.sh`.

`webapp-rs/README.md` has the layout of the source files.

## Working on the agent skill

You need Python 3. The state script uses only the standard library.

```bash
python3 tests/test_state.py
```

This checks the scoring script and takes a few seconds.

```bash
python3 tests/run_scenarios.py
```

This drives the **installed** skill through real `claude -p` sessions in a
temporary state directory. It uses your Claude account and takes a few minutes,
so copy your changed `teacher-aristotle/` directory into `~/.claude/skills/`
first. [tests/scenarios.md](tests/scenarios.md) lists the tutor behaviours to
check by hand after editing `SKILL.md`.

Keep `SKILL.md` and `scripts/state.py` in step: the skill tells the model which
script commands exist, so a renamed or removed command must change in both.

## Pull requests

- Branch from `main` and keep one topic per pull request.
- Say what changed and why, which checks you ran, and what you did not test.
  For the skill, say which scenarios you ran.
- Add a screenshot for a visible UI change.
- Update the documentation the change affects: `README.md`,
  `webapp-rs/README.md`, `FEATURES.md`, and `CHANGELOG.md` for anything a user
  would notice.
- Write code, comments, commit messages and documentation in English.
- Commit messages: a short imperative summary line ("Add restore from Git"),
  then a body if the reason is not obvious.
- Do not commit databases, `.env` files, API keys, or screenshots that show
  your own courses.

## Releasing (maintainers)

1. Set the new version in `webapp-rs/Cargo.toml`, run `cargo build` so
   `Cargo.lock` follows, and add a `CHANGELOG.md` entry. Merge to `main`.
2. Tag that commit and push the tag: `git tag v0.6.2 && git push origin v0.6.2`.
   The tag must equal the crate version with a `v` in front.
3. The `release` workflow builds the binaries, publishes the GitHub release with
   `SHA256SUMS`, and commits the new `url` and `sha256` to
   `Formula/teacher-aristotle.rb` on `main`.

`install.sh` and Homebrew serve the new version as soon as the workflow ends.

## License

By contributing you agree that your contribution is released under the MIT
License in [LICENSE.md](LICENSE.md).
