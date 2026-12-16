# Teacher Aristotle Web Studio

A local, single-user web app for mastery learning. It is one Rust binary (axum, bundled SQLite, embedded HTML/CSS/JS) that serves a browser UI on your own machine and stores everything in one SQLite file. An AI provider (Gemini API, the Claude CLI, or the Claude API) acts as the tutor. There is no account system and no cloud component beyond the AI calls you configure.

Features:

- Hierarchical courses: any course can hold sub-courses to any depth.
- Level check first, then outline: a course is created empty, a five-question level check follows, and the outline is built for your level. Unfinished checks are resumable.
- Tutor chat with scoring: mastery scores, caps, spaced-review dates and knowledge gaps are synced to the database from tutor replies.
- Automatic stage switching: focus moves to the next unmastered unit when the target is reached with no open gaps.
- Spaced review (1, 3, 7, 14, 30 day ladder), a vocabulary bank and Anki CSV export.
- Pomodoro timer, daily habits and a one-year activity heatmap.
- Per-task model selection: separate provider and model for tutor chat, planning and everything else.
- Placement check, edit-course dialog, themes and reading modes.
- Edit your own messages: correct an older one, or send the last one again with new text.
- Backups, restore and JSON export from Settings -> Data.

## Requirements

- macOS or Linux.
- A Rust toolchain that supports edition 2024 (Rust 1.88 or newer). Install with [rustup](https://rustup.rs).
- A C compiler is usually needed because SQLite is compiled from source (Xcode command line tools on macOS, `build-essential` or equivalent on Linux).
- One AI provider, see below. The app starts without one, but the tutor and course generation will fail.

## Install

With Homebrew (builds from source; no separate Rust install needed):

```bash
brew tap bakhod1r/teacher-aristotle https://github.com/bakhod1r/teacher-aristotle
brew trust bakhod1r/teacher-aristotle
brew install teacher-aristotle
brew services start teacher-aristotle
```

`brew trust` is needed on Homebrew 7 and newer, which refuses to load a third-party tap until you approve it; on an older Homebrew, leave that line out.

`brew services` keeps the app running and starts it at login; its log is `$(brew --prefix)/var/log/teacher-aristotle-web.log`. Update with `brew upgrade teacher-aristotle && brew services restart teacher-aristotle`.

With the install script:

```bash
curl -fsSL https://raw.githubusercontent.com/bakhod1r/teacher-aristotle/main/install.sh | sh
```

It downloads the release binary for your platform (macOS or Linux, Apple silicon/arm64 or x86_64), checks it against the release's `SHA256SUMS` and installs it to `~/.local/bin/teacher-aristotle-web`. When there is no binary for the platform it builds from source with `cargo`. Options go after `sh -s --`: `--prefix DIR`, `--version v0.6.1`, `--from-source`, `--skill` (also install the agent skill), `--skill-only`, `--help`. Run the same command again to update.

Use only one way of running it at login: `brew services`, or the LaunchAgent from `scripts/install-macos.sh` described below. Both use port 3847.

## Build and run

```bash
cd webapp-rs
cargo build --release
./target/release/teacher-aristotle-web
```

Open http://teacher-aristotle.localhost:3847 (or start with `--open` and the browser opens it for you).

That name always points at your own machine; `http://127.0.0.1:3847` is the same app. Stay with one address, because browsers keep unsent chat drafts per address.

### A short address

Start with `--short-url` and the app also answers on port 80, so the address is just `http://teacher-aristotle.localhost`. After the first visit, typing `teacher-aristotle` in the address bar is enough: the browser completes it. `brew services` and `scripts/install-macos.sh` turn this on.

Without root, port 80 can only be opened on all network interfaces, so the app does that and then refuses every connection that does not come from this machine. Other devices on your network get `403`. If another program already uses port 80, the app prints a warning and keeps working on port 3847. On Linux, binding port 80 usually needs extra privileges, so there the flag only prints that warning. The macOS firewall, when it is on, may ask whether to allow incoming connections; either answer works, because only local connections are served.

To open it as plain `http://teacher-aristotle/`, with no suffix, add the name to your hosts file once:

```bash
echo "127.0.0.1 teacher-aristotle" | sudo tee -a /etc/hosts
```

Type the trailing slash the first time, otherwise the browser treats a single word as a search.

The HTML, CSS and JS in `static/` are embedded in the binary with `include_str!`. After editing anything in `static/`, rebuild.

### Command-line flags

| Flag | Default | Meaning |
| --- | --- | --- |
| `--host <addr>` | `127.0.0.1` | Address to bind. Must be an IP address (parsed together with the port). |
| `--port <port>` | `3847` | TCP port. |
| `--db <path>` | see below | SQLite database file. Overrides `TEACHER_ARISTOTLE_DB`. |
| `--no-backup` | backups on | Disable automatic backups. |
| `--open` | off | Open the app in the default browser after starting. |
| `--short-url` | off | Also answer on port 80, for this machine only, so the address needs no port. |
| `-h`, `--help` | | Print usage and exit. |
| `-V`, `--version` | | Print version and exit. |

Unknown flags are an error (exit code 2). The port is bound before the database is opened, so a second instance on a taken port exits without touching your data.

### Environment variables

| Variable | Default | Meaning |
| --- | --- | --- |
| `TEACHER_ARISTOTLE_DB` | unset | Database file path (the `--db` flag wins). |
| `TEACHER_ARISTOTLE_DIR` | `~/.teacher-aristotle` | Data directory, used when no database path is given. The database is `<dir>/aristotle.db`. |
| `TEACHER_ARISTOTLE_TODAY` | unset | Override today's date (`YYYY-MM-DD`). For testing only. |
| `GEMINI_API_KEY`, `GOOGLE_API_KEY` | unset | Gemini key (see providers). |
| `ANTHROPIC_API_KEY` | unset | Claude API key. |

Default database: `~/.teacher-aristotle/aristotle.db`.

## Choosing an AI provider

Configure providers in Settings. The app picks a default automatically if you have not chosen one: Gemini if a key is found, else the Claude CLI if installed, else the Claude API if a key is found.

| Provider | Needs | Notes |
| --- | --- | --- |
| Gemini API | A Gemini API key | Default model `gemini-3.8-flash`. The model list is fetched live from Google when a key is set. |
| Claude CLI | The `claude` executable, already logged in | Found on `PATH`, else `/opt/homebrew/bin/claude`. Models: `sonnet` (default), `opus`, `haiku`. |
| Claude API | An Anthropic API key | Default model `claude-sonnet-5-5`. |

How the Claude CLI is run: `claude -p --output-format text --system-prompt <prompt> --safe-mode --tools "" --no-session-persistence`, plus `--model <model>`. The conversation goes in through stdin. Tools are disabled and your own CLAUDE.md, hooks, skills and MCP servers are skipped. A call times out after 120 seconds.

Key lookup order, first match wins:

1. Environment variable.
2. A `.env` file in the current directory, its parent directory, `~/.teacher-aristotle/.env`, or `~/.env` (lines like `GEMINI_API_KEY=...`).
3. The key saved in Settings.

Per-task selection: in Settings -> AI you can choose a provider and model separately for three roles. `learn` is tutor chat, `plan` is course, goal and placement generation, and `default` is everything else. A role set to "Use default" follows the default choice.

Where keys are stored: a key saved in Settings is written as plain text into the `settings` table of the local SQLite database. The app does not encrypt it. On unix the database file, its `-wal`/`-shm` files and every backup file are set to mode 0600, and the default data directory and the backups directory to 0700 (a directory you pass with `--db` is left as it is). The JSON export never includes API keys. Database backups do include them. Treat backup files like secrets.

## Data

Everything lives in the database file, by default `~/.teacher-aristotle/aristotle.db`. Courses, scores, gaps, chat history, habits, Pomodoro sessions, UI preferences and provider settings are all in it. SQLite runs in WAL mode, so you may see `-wal` and `-shm` files next to it while the app runs.

Legacy import: on every start the app looks for `*.json` course files (except `profile.json`) in the data directory (`~/.teacher-aristotle`, or `TEACHER_ARISTOTLE_DIR`) and imports each one once.

### Backups

Backups are verified SQLite copies (integrity check) stored in `backups/` next to the database file, for example `~/.teacher-aristotle/backups/`. File names look like `aristotle-20260101-120000-auto.db`.

| Kind | Created | Kept |
| --- | --- | --- |
| `auto` | At startup if there is none or the newest is older than 20 hours, then every 24 hours while running | 14 newest |
| `manual` | "Back up now" in Settings -> Data | 10 newest |
| `pre-migration` | Before a destructive schema migration of an old database | 5 newest |
| `pre-restore` | Before every restore | 5 newest |

`--no-backup` disables the automatic ones only. Manual backups, restore safety backups and pre-migration backups still happen.

### Restore

Settings -> Data lists all backups with Download, Restore and Delete. Restore replaces the current data with the chosen backup after taking a `pre-restore` backup of the current state, so you can undo it by restoring that one.

### JSON export

Settings -> Data -> Export JSON downloads `teacher-aristotle-export-YYYY-MM-DD.json` with courses, modules, units, gaps, terms, evidence, messages, goals, habits, Pomodoro sessions and UI preferences. API keys are excluded. It is a portable record, not something the app can import back; use backups for restoring.

### Move to another machine

1. Stop the app on both machines.
2. Copy either the newest file from `backups/` or the `aristotle.db` file (plus any `aristotle.db-wal` if present; a backup is a single self-contained file and is the safer choice).
3. On the new machine, place it at `~/.teacher-aristotle/aristotle.db`, or point to it with `--db`.
4. Start the app.

### Git sync

Settings -> Data -> Git sync pushes a readable copy of the data to a Git repository of your own. The working clone is `sync-repo/` next to the database. Each course is one `.json` file under `courses/` (the copy that Restore reads) and one `.md` page beside it for reading in the browser: skill map, gaps, terms and chat threads. The repository `README.md` lists all courses with progress, open gaps and last message. Next to them are `goals.json`, `habits.json`, `pomodoro.json`, `prefs.json` and `meta.json`. API keys and other settings are never written.

- The app runs `git` itself, so `git` must be installed and able to push without a prompt (a credential helper such as `gh auth setup-git`, or an SSH key).
- With "Sync automatically every hour" on, a run happens one minute after start and then hourly. A run with no changes makes no commit. `--no-backup` turns the automatic runs off.
- Use a private repository: chat messages and scores are plain JSON. A public github.com repository is refused.
- On another machine, set the same URL and choose "Restore from Git". It takes a `pre-restore` backup, then replaces all courses and progress with the copy from the repository. Provider settings and API keys on that machine stay as they are.
- A repository that already holds data from another machine is not overwritten: the app asks you to restore first. Two machines syncing in turn must restore before they push.

## Security model

This is a single-user tool with no authentication. By default it listens on `127.0.0.1` only.

Every request goes through a guard that checks the `Host` and `Origin` headers, to block DNS rebinding and cross-site requests from other web pages:

- `Host` must be `localhost`, `127.0.0.1`, `[::1]`, or exactly the address you bound with `--host`. Anything else gets 403.
- If an `Origin` header is present it must match `Host`, otherwise 403.

With `--host 0.0.0.0` (or `::`) the guard also accepts `Host` values that are private IPv4 addresses (10.x, 172.16-31.x, 192.168.x), link-local addresses (169.254.x), or `*.local` names. This lets other devices on your LAN open the UI. It does not add a login. Anyone who can reach the port can read and change all data and use your configured API keys. Do not bind to a public interface, do not port-forward it, and do not run it on an untrusted network. Public hostnames and public IPs are still rejected, so a reverse proxy that forwards a public `Host` header will get 403.

## Run at login on macOS

The quick way: `scripts/install-macos.sh` builds the app, installs the binary under `~/.teacher-aristotle/bin`, writes the LaunchAgent and starts (or restarts) it. Run it again after every update. The manual steps it performs are below.

Use a copy of the binary so rebuilding does not replace the file launchd is running.

```bash
mkdir -p "$HOME/.teacher-aristotle/bin" "$HOME/.teacher-aristotle/logs"
cp target/release/teacher-aristotle-web "$HOME/.teacher-aristotle/bin/"
```

launchd does not expand `$HOME` inside a plist, so generate the file with your shell (the heredoc is unquoted on purpose):

```bash
cat > "$HOME/Library/LaunchAgents/com.teacher-aristotle.web.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>com.teacher-aristotle.web</string>
  <key>ProgramArguments</key>
  <array>
    <string>$HOME/.teacher-aristotle/bin/teacher-aristotle-web</string>
    <string>--host</string>
    <string>127.0.0.1</string>
    <string>--port</string>
    <string>3847</string>
  </array>
  <key>EnvironmentVariables</key>
  <dict>
    <key>PATH</key>
    <string>/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin</string>
  </dict>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <dict>
    <key>SuccessfulExit</key>
    <false/>
  </dict>
  <key>StandardOutPath</key>
  <string>$HOME/.teacher-aristotle/logs/web.log</string>
  <key>StandardErrorPath</key>
  <string>$HOME/.teacher-aristotle/logs/web.log</string>
</dict>
</plist>
EOF
```

Manage it:

```bash
# start and enable
launchctl bootstrap gui/$(id -u) "$HOME/Library/LaunchAgents/com.teacher-aristotle.web.plist"
# restart
launchctl kickstart -k gui/$(id -u)/com.teacher-aristotle.web
# stop and disable
launchctl bootout gui/$(id -u)/com.teacher-aristotle.web
```

Update routine:

```bash
cd webapp-rs
cargo build --release
cp target/release/teacher-aristotle-web "$HOME/.teacher-aristotle/bin/teacher-aristotle-web.new"
mv -f "$HOME/.teacher-aristotle/bin/teacher-aristotle-web.new" "$HOME/.teacher-aristotle/bin/teacher-aristotle-web"
launchctl kickstart -k gui/$(id -u)/com.teacher-aristotle.web
```

Replace the binary with a rename, not by copying over it: on Apple silicon macOS can kill (signal 9) a binary whose file was overwritten in place.

The PATH entry matters because launchd gives agents a minimal PATH, and the app finds the Claude CLI through it (it also tries `/opt/homebrew/bin/claude`). If `claude` lives elsewhere, add its directory.

## Development

Contribution rules and the pull request checklist are in [../CONTRIBUTING.md](../CONTRIBUTING.md).

```bash
cargo test
cargo clippy --all-targets -- -D warnings
node --check static/app.js
node scripts/markdown-test.js
cargo build --release && scripts/smoke.sh
```

`scripts/smoke.sh` starts the built binary on a throwaway port with a temporary database and an empty home directory, then drives the HTTP API end to end without any AI provider: courses, level check draft, scoring, auto-advance, undo, edit, backups, export and Git sync against a local bare repository. CI runs all of the above on every push.

Layout:

- `Cargo.toml`: package `teacher-aristotle-web`, dependencies.
- `src/main.rs`: CLI parsing, HTTP routes, the Host/Origin guard, backup and export endpoints.
- `src/sync.rs`: Git sync (JSON export files, git commands, restore from the repository).
- `scripts/`: `install-macos.sh`, `smoke.sh` and `markdown-test.js` (tests of the chat Markdown renderer).
- `src/db.rs`: SQLite schema and migrations, scoring engine, courses, habits, Pomodoro, dashboard, legacy JSON import.
- `src/ai.rs`: provider detection, key lookup, Gemini, Claude CLI and Claude API calls, prompts, placement and level checks.
- `src/backup.rs`: backups, retention, restore, JSON export.
- `static/index.html`, `static/app.js`, `static/styles.css`: the UI, embedded into the binary.

Run a scratch instance that cannot touch your real data. Use a different port, a database in a throwaway directory, and no automatic backups:

```bash
mkdir -p /tmp/aristotle-scratch
./target/release/teacher-aristotle-web --port 3999 --db /tmp/aristotle-scratch/test.db --no-backup
```

Note that the legacy JSON import still scans `~/.teacher-aristotle/*.json` (read only) and API keys from env or `.env` files still apply.

## Troubleshooting

**Port already in use.** The app prints `cannot bind ... (is another instance running?)` and exits with code 1 before opening the database. Stop the other instance (under launchd: `launchctl bootout gui/$(id -u)/com.teacher-aristotle.web`) or pick another `--port`. With the LaunchAgent above, a taken port makes the process exit non-zero, so launchd keeps retrying; check `~/.teacher-aristotle/logs/web.log`.

**Claude CLI not found.** The error is "Claude CLI is not installed on this machine." The app looks for `claude` on `PATH`, then `/opt/homebrew/bin/claude`. Under launchd, add its directory to the plist `PATH`. Also make sure `claude` is logged in when run from a normal terminal.

**Provider not configured.** Errors read "GEMINI_API_KEY not found" or "ANTHROPIC_API_KEY not found". Set the key in Settings, in an environment variable, or in a `.env` file (see lookup order above). Settings shows the source the app found. If the failing task uses a per-task override, check Settings -> AI for that role.

**403 "Forbidden host" or "Cross-origin requests are not allowed".** You opened the UI through a hostname the guard does not accept (a public name, a proxy, or a LAN address while bound to `127.0.0.1`). Use `http://127.0.0.1:<port>`, or bind `0.0.0.0` for LAN use.

**Restoring after a bad change.** Open Settings -> Data, pick a backup, and restore. A `pre-restore` backup is created first. If the app will not start or the UI is unusable: stop it, copy a file from `~/.teacher-aristotle/backups/` over `~/.teacher-aristotle/aristotle.db`, delete any leftover `aristotle.db-wal` and `aristotle.db-shm` files next to it, and start the app again.
