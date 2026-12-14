# Teacher Aristotle — Mastery Learning Studio Features

A native **Rust + SQLite** personal learning studio built around the **Teacher Aristotle** divide-and-conquer mastery pedagogy, designed with **UI/UX Pro Max**.

---

## Implemented Features

### 1. Native Rust Backend & Single-Binary Architecture (`webapp-rs/`)
- **Runtime:** Pure Rust (`axum` + `tokio` + `rusqlite` bundled SQLite + `reqwest` with `rustls`).
- **Embedded Frontend:** HTML, CSS, and JS assets are compiled directly into the release binary (`include_str!`), so `teacher-aristotle-web` runs as a standalone binary from anywhere.
- **SQLite Persistence (`~/.teacher-aristotle/aristotle.db`):**
  - Stores courses, goals, modules, units, mastery scores, caps, spaced-review dates, open/closed gaps, vocabulary terms, chat history, daily habits, habit logs, Pomodoro sessions, and provider settings.
  - Automatically imports legacy `~/.teacher-aristotle/*.json` courses on first launch.

### 2. Multi-Course Learning & Progress Dashboard
- **Parallel Learning:** Track and switch between multiple active courses simultaneously.
- **KPI Command Strip:**
  - Overall Mastery `%` with animated SVG progress ring
  - Active Courses count & how many reached their target
  - Spaced Reviews Due Today count
  - Open Knowledge Gaps count
- **Course Progress Cards:** Visual progress bar with target marker, mastery level (`Level 0–5`), per-module mini bars, due review & gap badges, and one-click continuation.
- **Learning Plan Creation:**
  - **Single Course:** Create a course from a topic, an optional parent course and an optional specific goal. Session length is set per course in Settings → Course.

### 3. Multi-Provider AI Tutor Chat & Live Model Selection
- **Supported Providers:**
  - **Gemini API:** Model list is fetched live from Google when a key is set. Auto-reads `GEMINI_API_KEY` / `GOOGLE_API_KEY` from environment, `.env`, `~/.teacher-aristotle/.env`, or Settings (`gemini-2.5-flash`, `gemini-2.5-pro`, `gemini-2.0-flash`).
  - **Claude (Local CLI):** Connects directly to local `claude` CLI using existing authentication (`sonnet`, `opus`, `haiku`).
  - **Claude API:** Optional `ANTHROPIC_API_KEY` support (`claude-sonnet-5-5`, `claude-opus-5-5`, `claude-haiku-5-5`).
- **Live Switching:** Switch AI Provider & Model directly in the Course Studio header, in the Create Learning Plan modal, or in Settings.
- **Per-Task Model Routing:** In Settings → AI, pick a provider and model per task: Learning (tutor chat), Planning (course/goal generation), and Default (everything else). "Use default" inherits the Default choice.
- **Automatic Mastery Sync:** Tutor replies follow the Teacher Aristotle structure (`## Answer`, `## Concept`, `## Question`) and automatically sync scores, caps (`59 / 79 / 94 / 100`), spaced review ladder (`1, 3, 7, 14, 30 days`), gaps (closed after 2 consecutive correct answers), and new terms into SQLite.
- **Quick Tutor Chips:** One-click prompts (`Continue Unit`, `Quiz Me`, `Explain Simpler`, `Teach-back`, `Summary`).

### 4. Course Study Studio & Inspector Panel
- **Interactive Skill Map:** Click any unit to focus, view `held:` mastery limits and `due` dates, or split untested modules into units.
- **Gaps & Session Timer:** View open/closed gaps (`0/2`, `1/2`) alongside a session countdown timer.
- **Vocabulary / Terms Bank:** View and add plain-language definitions for key terms.
- **Quick Score Controls:** Manual scoring buttons (`+10 Check`, `+10 Apply`, `+20 Fast`, `+10 Review`, `+10 Teach-back`, `+5 Hint`, `-10 Wrong`, `-5 Tell`) enforcing all scoring rules.
- **Draggable Min/Max Resizer:** Drag the vertical divider between Chat and the Inspector panel (`260px`–`620px`), or click the pill handle / double-click to minimize/maximize the side panel (persisted in `localStorage`).

### 5. Productivity & Consistency Tools
- **Pomodoro Focus Timer:** `15m` Quick Sprint, `25m` Pomodoro, and `90m` Deep Work presets with circular SVG countdown ring, Start/Pause/Reset, and automatic SQLite logging of daily focus sessions.
- **Daily Habit Tracker:** Starter study habits + add/delete custom habits, one-click daily check-in with `checkPop` animation, live streak counter (`Xd`), and 7-day completion dot strip saved in SQLite.

### 6. UI/UX Pro Max Polish, Themes & Reading Modes
- **Design System:** Persisted in [MASTER.md](design-system/teacher-aristotle/MASTER.md) and [tokens.css](design-system/teacher-aristotle/tokens.css) (`Space Grotesk`, `DM Sans`, `JetBrains Mono`, crisp SVG icons, accessible contrast, visible focus rings).
- **Minimal Sticky Header & Smooth Animated Sidebar:**
  - Clean glassmorphic sticky header with animated 3-bar sidebar toggle, context breadcrumb, `+ New`, and `Settings (⚙️)`.
  - Smooth slide-open/close sidebar (`280ms cubic-bezier`) with active left accent bars and live inline progress bars for every course.
- **4 Curated Themes (in Settings):** `Violet` (Light), `Dark` (Midnight), `Paper` (Warm Parchment), and `Forest` (Emerald Focus).
- **Bionic Reading Mode:** Bold-prefixes words in tutor explanations for faster scanning across English, Uzbek, and Russian (preserves `code` and `<pre>` blocks untouched).
- **Focus Mode:** Distraction-free centered reading layout hiding sidebars and inspector (`Esc` to exit).
- **GPU-Composited Animations:** Staggered card entrances, smooth modal/toast pop-ins, tactile button press feedback, live AI status pulse, and full `prefers-reduced-motion` support.

---

### 7. Course Hierarchy, Adaptive Setup, Export & Activity
- **Hierarchical Courses:** Any course can hold sub-courses to any depth. Sidebar shows a collapsible tree with a `+` on each row; dashboard cards list their sub-courses; the studio has a breadcrumb and a Sub-courses block. A parent's percentage is the average of everything inside it; empty "folder" courses do not drag down overall stats. Move a course from Settings → Course → Parent course. Deleting a parent keeps its sub-courses.
- **Level First:** Creating a single course generates nothing; the course is created empty at once. A five-question level check about the topic follows, and the outline (modules and units) is then built for that level, compressing what you already know. "Skip" builds a beginner outline instead.
- **Resumable Level Check:** Questions and answers of an unfinished level or placement check are stored in SQLite per course. Closing the dialog or reloading keeps them; the studio and sidebar show how many are answered and how many are left, and "Start over" discards the draft.
- **Automatic Stage Switching:** When the focus unit reaches the course target with no open gaps, the focus moves to the next unmastered unit by itself; the skill map highlights it and the chat records the change. When a module is finished and the next one has no units, AI builds them and focus moves there.
- **Resume Strip:** The dashboard shows a "Continue where you left off" strip for unfinished level checks, waiting tutor questions and due reviews. Stage changes are announced in the app (toast and a chat line); there are no desktop notifications.
- **Sidebar Course Tree:** Compact tree rows with progress, due-review dot and a three-dots menu (add sub-course, level/placement check, course settings, delete).
- **Edit Course:** A dialog with explicit Save/Cancel to rename a course, change its goal, and rename, reorder, move, add or delete modules and units. Units keep their progress when moved; everything is saved in one atomic request.
- **Backups & Export:** A verified SQLite backup is taken daily and before any destructive migration (kept in `backups/` next to the database, pruned by kind). Settings → Data lists backups with Back up now, Download, Restore (a safety backup is made first) and Delete, plus a JSON export without API keys.
- **Safe Startup:** `--help`, `--version`, strict flag parsing, and the port is bound before the database is opened, so a second instance never touches the data.
- **Separate Chats:** Each course keeps its own pending request, typing indicator and unsent draft; a late response never paints over another course.
- **Undo Grade:** The most recent tutor grade of a course can be taken back from its chat badge; score, review dates, gaps and focus return to the state before that answer.
- **Private Files:** On unix the database, its WAL files and backups are mode 0600 and the data directory 0700.
- **One Chat Per Unit:** Each unit has its own conversation; clicking a unit in the skill map switches the chat to it, and "All" shows the whole course history. Only the current unit's last six messages are sent to the AI.
- **Smaller Prompts:** The tutor prompt lists units in full only for the current module, gaps only for the current unit, and replies are kept short (1200-token cap on the API providers). Each chat call logs its prompt, history and reply sizes.
- **Git Sync:** A readable JSON copy of the data (one file per course, plus habits, focus sessions and preferences; never API keys) is committed to a private Git repository, together with Markdown pages for reading (a course list in `README.md` and one page per course with its skill map, gaps, terms and chat), and pushed every hour when something changed. Settings → Data has the repository URL, Sync now and Restore from Git. The app refuses to push to a public GitHub repository or over another machine's history.
- **Placement Check:** After a course is created (or from the studio's `Placement check` button) the app asks one open question per module, grades the answers, sets starting scores, and generates sub-courses for every module scored below 50 (up to four, weakest first). Re-running it never duplicates sub-courses.
- **Reading Settings Panel:** Floating button (bottom-right) opens one panel for 12 themes, reading font, size, margin, bold, bionic, focus, and full screen, with reset. All UI preferences are stored in SQLite (`/api/prefs`).
- **One Timer:** The course session timer is merged into the Pomodoro; the studio header shows the same timer, sized by the course's session length, and logs focus time to the course it was started in.
- **No Categories:** The parent course is the only grouping; a top-level course plays the role a category used to.
- **AI Adaptive Setup:** Four short questions (goal, level, daily time, teaching style) generate a parent course with sub-courses, a target mastery, study habits, a Pomodoro preset, and a theme.
- **Automatic Language:** No language picker. The tutor replies in the language the student writes in; course and module titles follow the language of the topic or goal text.
- **Anki Export:** Terms tab → `Export to Anki (CSV)` downloads terms and open gaps as `Front,Back,Tags`.
- **Study Activity Heatmap:** One-year GitHub-style calendar on the dashboard combining Pomodoros, habit check-ins, and scored answers, with current streak.
- **Local-Only Guard:** The API rejects cross-site requests and foreign `Host` headers. With `--host 0.0.0.0` it also accepts private LAN addresses.

---

## Running & Testing (Rust)

```bash
cd webapp-rs
cargo test
cargo build --release
./target/release/teacher-aristotle-web --host 127.0.0.1 --port 3847
```

Open **http://127.0.0.1:3847** in your browser.
