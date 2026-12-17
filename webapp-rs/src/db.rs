use chrono::{Duration, Local, NaiveDate};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Score events kept per course for undo.
pub const MAX_SCORE_EVENTS: i64 = 50;

/// Why `undo_last_grade` refused.
#[derive(Debug)]
pub enum UndoError {
    CourseNotFound,
    NothingToUndo,
    Mismatch,
    Stale,
    Db(String),
}

/// Why `rewind_exchange` / `edit_message_text` refused.
#[derive(Debug)]
pub enum MessageError {
    CourseNotFound,
    MessageNotFound,
    /// Only the learner's own messages can be edited.
    NotUser,
    /// The text is empty or too long.
    BadText(&'static str),
    /// The message is not the last one the learner sent in its thread.
    NotLatest,
    /// The reply was graded and a later grade depends on it, so the grade cannot be taken back.
    GradeLocked,
    Db(String),
}

/// Longest message the learner can send or edit, in characters.
pub const MAX_MESSAGE_CHARS: usize = 20_000;

pub const LADDER: [i64; 5] = [1, 3, 7, 14, 30];

pub fn default_home() -> PathBuf {
    if let Ok(d) = std::env::var("TEACHER_ARISTOTLE_DIR")
        && !d.trim().is_empty() {
            return PathBuf::from(d);
        }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home).join(".teacher-aristotle")
}

pub fn default_db_path() -> PathBuf {
    if let Ok(p) = std::env::var("TEACHER_ARISTOTLE_DB")
        && !p.trim().is_empty() {
            return PathBuf::from(p);
        }
    default_home().join("aristotle.db")
}

/// Restricts the database file and its `-wal`/`-shm` siblings to the owner (unix only).
/// Failures only log a warning.
pub fn harden_db_files(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for sfx in ["", "-wal", "-shm"] {
            let mut o = path.as_os_str().to_owned();
            o.push(sfx);
            let f = PathBuf::from(o);
            if f.exists()
                && let Err(e) = fs::set_permissions(&f, fs::Permissions::from_mode(0o600))
            {
                eprintln!("Warning: could not restrict permissions on {}: {e}", f.display());
            }
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

pub fn today_date() -> NaiveDate {
    if let Ok(forced) = std::env::var("TEACHER_ARISTOTLE_TODAY")
        && let Ok(d) = NaiveDate::parse_from_str(forced.trim(), "%Y-%m-%d") {
            return d;
        }
    Local::now().date_naive()
}

pub fn today_iso() -> String {
    today_date().format("%Y-%m-%d").to_string()
}

pub fn now_iso() -> String {
    Local::now().format("%Y-%m-%dT%H:%M:%S").to_string()
}

pub fn half_up(x: f64) -> i64 {
    (x + 0.5).floor() as i64
}

pub fn slugify(text: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in text.trim().chars() {
        if ch.is_alphanumeric() {
            out.extend(ch.to_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "course".to_string()
    } else {
        trimmed
    }
}

pub fn level_label(score: Option<f64>) -> (i64, &'static str) {
    let Some(raw) = score else {
        return (0, "Not tested");
    };
    let s = half_up(raw);
    if s < 20 {
        (0, "Unaware")
    } else if s < 40 {
        (1, "Heard of it")
    } else if s < 60 {
        (2, "Can follow along")
    } else if s < 80 {
        (3, "Can do with help")
    } else if s < 95 {
        (4, "Independent")
    } else {
        (5, "Can teach it")
    }
}

fn held_label(cap: i64) -> Option<&'static str> {
    match cap {
        59 => Some("held: apply"),
        79 => Some("held: review"),
        94 => Some("held: edge + teach-back"),
        _ => None,
    }
}

fn unit_cap(apply_ok: bool, offfocus_ok: bool, edge_ok: bool, teach_ok: bool, open_gaps: i64) -> i64 {
    if !apply_ok {
        59
    } else if open_gaps > 0 || !offfocus_ok {
        79
    } else if !(edge_ok && teach_ok) {
        94
    } else {
        100
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModuleSeed {
    pub name: String,
    pub diag: Option<i64>,
    #[serde(default)]
    pub units: Vec<UnitSeed>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UnitSeed {
    pub name: String,
    pub score: Option<i64>,
}

struct TreeNode {
    slug: String,
    topic: String,
    target: i64,
    parent_id: Option<i64>,
    overall: i64,
    has_modules: bool,
}

/// Snapshot of the course hierarchy, built in two queries for all courses.
struct CourseTree {
    nodes: HashMap<i64, TreeNode>,
    children: HashMap<i64, Vec<i64>>,
    /// course id -> (answered, total, mode) of the in-progress placement check.
    diag: HashMap<i64, (i64, i64, String)>,
    /// course id -> (role, created_at) of the last chat message.
    last_msg: HashMap<i64, (String, String)>,
}

/// Number of answers that are not skipped and have non-blank text.
fn count_answered(answers: &Value) -> i64 {
    answers.as_array().map_or(0, |a| {
        a.iter()
            .filter(|x| {
                !x["skipped"].as_bool().unwrap_or(false) && x["answer"].as_str().is_some_and(|t| !t.trim().is_empty())
            })
            .count() as i64
    })
}

/// Why a draft update failed.
#[derive(Debug, PartialEq)]
pub enum DraftError {
    NotFound(String),
    Invalid(String),
    Db(String),
}

/// Which chat messages `clear_messages` removes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ClearScope {
    All,
    /// One unit's thread (unit DB id).
    Unit(i64),
    /// Messages without a live unit (NULL or dangling id).
    Orphans,
}

const MAX_TREE_DEPTH: usize = 32;

impl CourseTree {
    fn load(conn: &Connection) -> Self {
        // Per-module score: mean of unit scores, else diagnostic score, else 0.
        let mut mod_scores: HashMap<i64, Vec<f64>> = HashMap::new();
        if let Ok(mut stmt) = conn.prepare(
            "SELECT m.course_id, (SELECT AVG(u.score) FROM units u WHERE u.module_id = m.id), m.diag_score FROM modules m",
        ) && let Ok(rows) = stmt.query_map([], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, Option<f64>>(1)?, r.get::<_, Option<i64>>(2)?))
        }) {
            for (cid, avg, diag) in rows.flatten() {
                mod_scores
                    .entry(cid)
                    .or_default()
                    .push(avg.or(diag.map(|d| d as f64)).unwrap_or(0.0));
            }
        }
        let mut nodes = HashMap::new();
        let mut children: HashMap<i64, Vec<i64>> = HashMap::new();
        if let Ok(mut stmt) = conn.prepare("SELECT id, slug, topic, parent_id, target FROM courses ORDER BY id ASC")
            && let Ok(rows) = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<i64>>(3)?,
                    r.get::<_, Option<i64>>(4)?.unwrap_or(80),
                ))
            })
        {
            for (id, slug, topic, parent_id, target) in rows.flatten() {
                let scores = mod_scores.remove(&id).unwrap_or_default();
                let overall = if scores.is_empty() {
                    0
                } else {
                    half_up(scores.iter().sum::<f64>() / scores.len() as f64)
                };
                if let Some(p) = parent_id {
                    children.entry(p).or_default().push(id);
                }
                nodes.insert(id, TreeNode { slug, topic, target, parent_id, overall, has_modules: !scores.is_empty() });
            }
        }
        let mut diag = HashMap::new();
        if let Ok(mut stmt) = conn.prepare("SELECT course_id, mode, questions, answers FROM diagnostic_drafts")
            && let Ok(rows) = stmt.query_map([], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?))
            })
        {
            for (cid, mode, q, a) in rows.flatten() {
                let total = serde_json::from_str::<Value>(&q).ok().and_then(|v| v.as_array().map(Vec::len)).unwrap_or(0);
                let Ok(av) = serde_json::from_str::<Value>(&a) else { continue };
                let has_mod = nodes.get(&cid).is_some_and(|n: &TreeNode| n.has_modules);
                if total == 0 || (mode == "topic") == has_mod || !matches!(mode.as_str(), "topic" | "modules") {
                    continue;
                }
                diag.insert(cid, (count_answered(&av), total as i64, mode));
            }
        }
        // Last message of each course's current focus-unit thread (no focus unit: the "no live unit" thread).
        let mut last_msg = HashMap::new();
        if let Ok(mut stmt) = conn.prepare(
            r#"WITH f AS (
                   SELECT c.id AS cid, u.id AS uid FROM courses c
                   LEFT JOIN units u ON u.course_id = c.id AND u.unit_code = c.focus_unit
               )
               SELECT m.course_id, m.role, m.created_at FROM messages m JOIN f ON f.cid = m.course_id
               WHERE m.id = (
                   SELECT MAX(m2.id) FROM messages m2
                   WHERE m2.course_id = m.course_id
                     AND ((f.uid IS NOT NULL AND m2.unit_id = f.uid)
                       OR (f.uid IS NULL AND (m2.unit_id IS NULL OR m2.unit_id NOT IN (SELECT id FROM units))))
               )"#,
        ) && let Ok(rows) = stmt.query_map([], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))
        }) {
            for (cid, role, at) in rows.flatten() {
                last_msg.insert(cid, (role, at));
            }
        }
        Self { nodes, children, diag, last_msg }
    }

    /// Ancestor ids, nearest parent first. Cycle-safe and capped.
    fn ancestors(&self, id: i64) -> Vec<i64> {
        let mut out = Vec::new();
        let mut cur = self.nodes.get(&id).and_then(|n| n.parent_id);
        while let Some(p) = cur {
            if out.len() >= MAX_TREE_DEPTH || p == id || out.contains(&p) {
                break;
            }
            out.push(p);
            cur = self.nodes.get(&p).and_then(|n| n.parent_id);
        }
        out
    }

    fn rollup(&self, id: i64) -> i64 {
        let mut seen = vec![id];
        let mut stack = vec![id];
        let mut sum = 0i64;
        let mut n = 0i64;
        while let Some(cur) = stack.pop() {
            if let Some(node) = self.nodes.get(&cur)
                && node.has_modules
            {
                sum += node.overall;
                n += 1;
            }
            for &c in self.children.get(&cur).map(Vec::as_slice).unwrap_or(&[]) {
                if !seen.contains(&c) {
                    seen.push(c);
                    stack.push(c);
                }
            }
        }
        if n == 0 { 0 } else { half_up(sum as f64 / n as f64) }
    }

    fn child_count(&self, id: i64) -> usize {
        self.children.get(&id).map_or(0, Vec::len)
    }

    fn fields(&self, id: i64) -> Vec<(String, Value)> {
        let Some(node) = self.nodes.get(&id) else { return vec![] };
        let mut chain = self.ancestors(id);
        chain.reverse();
        let path: Vec<Value> = chain
            .iter()
            .filter_map(|a| self.nodes.get(a))
            .map(|n| json!({ "slug": n.slug, "topic": n.topic }))
            .collect();
        let kids: Vec<Value> = self
            .children
            .get(&id)
            .map(Vec::as_slice)
            .unwrap_or(&[])
            .iter()
            .filter_map(|c| self.nodes.get(c).map(|n| (*c, n)))
            .map(|(c, n)| {
                json!({
                    "slug": n.slug,
                    "topic": n.topic,
                    "overall": n.overall,
                    "rollup": self.rollup(c),
                    "target": n.target,
                    "child_count": self.child_count(c),
                })
            })
            .collect();
        let parent_slug = node.parent_id.and_then(|p| self.nodes.get(&p)).map(|p| p.slug.clone());
        let diag_progress = self
            .diag
            .get(&id)
            .map(|(a, t, m)| json!({ "answered": a, "total": t, "mode": m }));
        let last = self.last_msg.get(&id);
        vec![
            ("pending_question".into(), json!(last.is_some_and(|(r, _)| r == "assistant"))),
            ("last_message_at".into(), json!(last.map(|(_, t)| t.clone()))),
            ("diag_progress".into(), json!(diag_progress)),
            ("parent_slug".into(), json!(parent_slug)),
            ("depth".into(), json!(path.len())),
            ("path".into(), json!(path)),
            ("child_count".into(), json!(kids.len())),
            ("children".into(), json!(kids)),
            ("rollup".into(), json!(self.rollup(id))),
            ("is_container".into(), json!(!node.has_modules && !kids.is_empty())),
            ("needs_outline".into(), json!(!node.has_modules && kids.is_empty())),
        ]
    }
}

/// Why `add_outline` did not write anything.
#[derive(Debug, PartialEq)]
pub enum OutlineError {
    NotFound,
    HasOutline,
    Db(String),
}

/// Why `edit_course` wrote nothing.
#[derive(Debug, PartialEq)]
pub enum EditError {
    NotFound,
    Invalid(String),
    Db(String),
}

/// Unit code to focus after an outline insert: the first unit of the first module whose stored
/// `diag` is below 60 (missing counts as 0), else the very first unit.
pub fn pick_focus_unit(modules: &[ModuleSeed]) -> Option<String> {
    let code = |mi: usize| format!("{}.1", mi + 1);
    modules
        .iter()
        .position(|m| !m.units.is_empty() && m.diag.unwrap_or(0) < 60)
        .map(code)
        .or_else(|| modules.iter().position(|m| !m.units.is_empty()).map(code))
}

/// Error text of `split_module` when the module is not empty.
pub const MODULE_HAS_UNITS: &str = "This module already has units";

pub struct AristotleDB {
    pub db_path: PathBuf,
    conn: Mutex<Connection>,
}

impl AristotleDB {
    /// Runs `f` with exclusive access to the live connection.
    pub(crate) fn with_conn<R>(&self, f: impl FnOnce(&mut Connection) -> R) -> Result<R, String> {
        let mut conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        Ok(f(&mut conn))
    }

    pub fn open(db_path: Option<PathBuf>) -> Result<Self, String> {
        let path = db_path.unwrap_or_else(default_db_path);
        if let Some(parent) = path.parent() {
            let created = !parent.as_os_str().is_empty() && !parent.exists();
            fs::create_dir_all(parent).map_err(|e| format!("Failed creating DB dir: {e}"))?;
            #[cfg(unix)]
            if created || parent == default_home() {
                use std::os::unix::fs::PermissionsExt;
                if let Err(e) = fs::set_permissions(parent, fs::Permissions::from_mode(0o700)) {
                    eprintln!("Warning: could not restrict permissions on {}: {e}", parent.display());
                }
            }
            #[cfg(not(unix))]
            let _ = created;
        }
        let conn = Connection::open(&path).map_err(|e| format!("Failed opening SQLite: {e}"))?;
        conn.execute_batch("PRAGMA foreign_keys = ON; PRAGMA journal_mode = WAL;")
            .map_err(|e| format!("PRAGMA failed: {e}"))?;

        let db = Self {
            db_path: path,
            conn: Mutex::new(conn),
        };
        db.init_schema()?;
        db.migrate_zero_start();
        harden_db_files(&db.db_path);
        Ok(db)
    }

    /// One-time data migration: units used to start at 10%. Units nobody has answered yet
    /// (still 10, no flags, no review date, no recorded answer) move to 0, as do the matching
    /// placeholder module scores. Guarded by a settings flag so it never runs twice.
    pub(crate) fn migrate_zero_start(&self) {
        if self.get_setting("migration_zero_start", "") == "1" {
            return;
        }
        let Ok(conn) = self.conn.lock() else { return };
        let res = conn.execute_batch(
            "BEGIN;
             UPDATE units SET score = 0
              WHERE score = 10 AND wrong_count = 0 AND apply_ok = 0 AND offfocus_ok = 0 AND edge_ok = 0 AND teach_ok = 0
                AND interval_days IS NULL AND due_date IS NULL
                AND id NOT IN (SELECT unit_id FROM score_events)
                AND NOT EXISTS (SELECT 1 FROM evidence e WHERE e.course_id = units.course_id
                                 AND e.entry LIKE '%' || units.unit_code || '%');
             UPDATE modules SET diag_score = 0 WHERE diag_score = 10;
             INSERT INTO settings(key, value) VALUES ('migration_zero_start', '1')
               ON CONFLICT(key) DO UPDATE SET value = excluded.value;
             COMMIT;",
        );
        if let Err(e) = res {
            let _ = conn.execute_batch("ROLLBACK;");
            eprintln!("[aristotle-rs] warning: zero-start migration failed: {e}");
        }
    }

    pub(crate) fn init_schema(&self) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        conn.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS goals (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                title TEXT NOT NULL,
                description TEXT DEFAULT '',
                target_date TEXT DEFAULT '',
                status TEXT DEFAULT 'active',
                created_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS courses (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                slug TEXT UNIQUE NOT NULL,
                topic TEXT NOT NULL,
                goal TEXT DEFAULT '',
                goal_id INTEGER REFERENCES goals(id) ON DELETE SET NULL,
                parent_id INTEGER REFERENCES courses(id) ON DELETE SET NULL,
                target INTEGER DEFAULT 80,
                tone TEXT DEFAULT 'balanced',
                minutes INTEGER DEFAULT 45,
                focus_unit TEXT DEFAULT NULL,
                status TEXT DEFAULT 'active',
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS modules (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                course_id INTEGER NOT NULL REFERENCES courses(id) ON DELETE CASCADE,
                no INTEGER NOT NULL,
                name TEXT NOT NULL,
                diag_score INTEGER DEFAULT NULL,
                UNIQUE(course_id, no)
            );

            CREATE TABLE IF NOT EXISTS units (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                course_id INTEGER NOT NULL REFERENCES courses(id) ON DELETE CASCADE,
                module_id INTEGER NOT NULL REFERENCES modules(id) ON DELETE CASCADE,
                unit_code TEXT NOT NULL,
                name TEXT NOT NULL,
                score INTEGER DEFAULT 0,
                interval_days INTEGER DEFAULT NULL,
                due_date TEXT DEFAULT NULL,
                wrong_count INTEGER DEFAULT 0,
                apply_ok INTEGER DEFAULT 0,
                offfocus_ok INTEGER DEFAULT 0,
                edge_ok INTEGER DEFAULT 0,
                teach_ok INTEGER DEFAULT 0,
                UNIQUE(course_id, unit_code)
            );

            CREATE TABLE IF NOT EXISTS gaps (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                course_id INTEGER NOT NULL REFERENCES courses(id) ON DELETE CASCADE,
                unit_code TEXT NOT NULL,
                text TEXT NOT NULL,
                opened_at TEXT NOT NULL,
                hits INTEGER DEFAULT 0,
                status TEXT DEFAULT 'open',
                closed_at TEXT DEFAULT NULL
            );

            CREATE TABLE IF NOT EXISTS terms (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                course_id INTEGER NOT NULL REFERENCES courses(id) ON DELETE CASCADE,
                term TEXT NOT NULL,
                meaning TEXT NOT NULL,
                UNIQUE(course_id, term)
            );

            CREATE TABLE IF NOT EXISTS diagnostic_drafts (
                course_id INTEGER PRIMARY KEY REFERENCES courses(id) ON DELETE CASCADE,
                mode TEXT NOT NULL,
                questions TEXT NOT NULL,
                answers TEXT NOT NULL,
                idx INTEGER NOT NULL DEFAULT 0,
                updated_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS evidence (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                course_id INTEGER NOT NULL REFERENCES courses(id) ON DELETE CASCADE,
                entry TEXT NOT NULL,
                created_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS score_events (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                course_id INTEGER NOT NULL REFERENCES courses(id) ON DELETE CASCADE,
                unit_id INTEGER NOT NULL,
                message_id INTEGER,
                snapshot TEXT NOT NULL,
                created_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS messages (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                course_id INTEGER NOT NULL REFERENCES courses(id) ON DELETE CASCADE,
                role TEXT NOT NULL,
                content TEXT NOT NULL,
                provider TEXT DEFAULT '',
                model TEXT DEFAULT '',
                meta_json TEXT DEFAULT '{}',
                created_at TEXT NOT NULL,
                unit_id INTEGER
            );

            CREATE TABLE IF NOT EXISTS settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS habits (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                title TEXT NOT NULL,
                color TEXT DEFAULT '#7C3AED',
                created_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS habit_logs (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                habit_id INTEGER NOT NULL REFERENCES habits(id) ON DELETE CASCADE,
                log_date TEXT NOT NULL,
                UNIQUE(habit_id, log_date)
            );

            CREATE TABLE IF NOT EXISTS pomodoro_sessions (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                course_slug TEXT DEFAULT '',
                mode TEXT DEFAULT 'focus',
                duration_minutes INTEGER DEFAULT 25,
                completed_at TEXT NOT NULL
            );
            "#,
        )
        .map_err(|e| format!("Schema init error: {e}"))?;

        // Migrate databases created before course hierarchy existed.
        let has_parent = {
            let mut stmt = conn
                .prepare("PRAGMA table_info(courses)")
                .map_err(|e| format!("Schema init error: {e}"))?;
            let names: Vec<String> = stmt
                .query_map([], |r| r.get::<_, String>(1))
                .map_err(|e| format!("Schema init error: {e}"))?
                .flatten()
                .collect();
            names.iter().any(|n| n == "parent_id")
        };
        if !has_parent {
            conn.execute(
                "ALTER TABLE courses ADD COLUMN parent_id INTEGER REFERENCES courses(id) ON DELETE SET NULL",
                [],
            )
            .map_err(|e| format!("Schema migration error: {e}"))?;
        }

        // Per-unit chat threads: nullable unit id (units.id), no backfill.
        let msg_has_unit = conn
            .prepare("PRAGMA table_info(messages)")
            .and_then(|mut stmt| {
                let names: Vec<String> = stmt.query_map([], |r| r.get::<_, String>(1))?.flatten().collect();
                Ok(names.iter().any(|n| n == "unit_id"))
            })
            .unwrap_or(false);
        if !msg_has_unit {
            conn.execute("ALTER TABLE messages ADD COLUMN unit_id INTEGER", [])
                .map_err(|e| format!("Schema migration error: {e}"))?;
        }

        // Legacy columns that were removed from the schema. Dropping them is destructive, so a
        // verified `pre-migration` backup is taken first; if that fails the columns are left alone.
        let has_col = |col: &str| {
            conn.prepare("PRAGMA table_info(courses)")
                .and_then(|mut stmt| {
                    let names: Vec<String> = stmt.query_map([], |r| r.get::<_, String>(1))?.flatten().collect();
                    Ok(names.iter().any(|n| n == col))
                })
                .unwrap_or(false)
        };
        let legacy: Vec<&str> = ["category", "language"].into_iter().filter(|c| has_col(c)).collect();
        if !legacy.is_empty() {
            let dir = crate::backup::backup_dir(&self.db_path);
            match crate::backup::create_from_conn(&conn, &dir, "pre-migration", None) {
                Ok(b) => {
                    println!("[aristotle-rs] Pre-migration backup: {}", b["name"].as_str().unwrap_or(""));
                    for col in legacy {
                        if let Err(e) = conn.execute(&format!("ALTER TABLE courses DROP COLUMN {col}"), []) {
                            eprintln!("Warning: could not drop legacy courses.{col} column: {e}");
                        }
                    }
                }
                Err(e) => eprintln!("Warning: pre-migration backup failed ({e}); leaving legacy courses columns in place"),
            }
        }

        let hcount: i64 = conn
            .query_row("SELECT COUNT(*) FROM habits", [], |r| r.get(0))
            .unwrap_or(0);
        if hcount == 0 {
            let ts = now_iso();
            for (title, color) in [
                ("25m Deep Study Session", "#7C3AED"),
                ("Clear Due Spaced Reviews", "#0891B2"),
                ("Explain 1 Concept in Own Words", "#059669"),
            ] {
                let _ = conn.execute(
                    "INSERT INTO habits(title, color, created_at) VALUES (?1, ?2, ?3)",
                    params![title, color, ts],
                );
            }
        }
        Ok(())
    }

    // ---------- Settings ----------

    pub fn get_setting(&self, key: &str, default: &str) -> String {
        let Ok(conn) = self.conn.lock() else {
            return default.to_string();
        };
        conn.query_row("SELECT value FROM settings WHERE key = ?1", params![key], |r| r.get::<_, String>(0))
            .optional()
            .ok()
            .flatten()
            .unwrap_or_else(|| default.to_string())
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        conn.execute(
            "INSERT INTO settings(key, value) VALUES(?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    // ---------- Import Legacy JSON ----------

    pub fn import_legacy_json_dir(&self, dir: Option<&Path>) -> Vec<String> {
        let src_dir = dir.map(PathBuf::from).unwrap_or_else(default_home);
        let Ok(entries) = fs::read_dir(&src_dir) else {
            return vec![];
        };
        let mut imported = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) != Some("json") {
                continue;
            }
            if path.file_name().and_then(|s| s.to_str()) == Some("profile.json") {
                continue;
            }
            let Some(slug) = path.file_stem().and_then(|s| s.to_str()).map(|s| s.to_string()) else {
                continue;
            };
            let marker = format!("imported:{slug}");
            if !self.get_setting(&marker, "").is_empty() {
                continue;
            }
            if self.course_exists(&slug) {
                let _ = self.set_setting(&marker, "1");
                continue;
            }
            let Ok(raw) = fs::read_to_string(&path) else { continue };
            let Ok(data) = serde_json::from_str::<Value>(&raw) else { continue };
            if data.get("topic").is_none() || data.get("modules").is_none() {
                continue;
            }
            if self.import_course_value(&slug, &data).is_ok() {
                let _ = self.set_setting(&marker, "1");
                imported.push(slug);
            }
        }
        imported
    }

    fn course_exists(&self, slug: &str) -> bool {
        let Ok(conn) = self.conn.lock() else { return false };
        conn.query_row("SELECT 1 FROM courses WHERE slug = ?1", params![slug], |r| r.get::<_, i64>(0))
            .optional()
            .ok()
            .flatten()
            .is_some()
    }

    fn import_course_value(&self, slug: &str, data: &Value) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        let updated = data
            .get("updated")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .unwrap_or_else(today_iso);
        conn.execute(
            r#"INSERT INTO courses(slug, topic, goal, target, tone, minutes, focus_unit, status, created_at, updated_at)
               VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'active', ?8, ?8)"#,
            params![
                slug,
                data.get("topic").and_then(|v| v.as_str()).unwrap_or(slug),
                data.get("goal").and_then(|v| v.as_str()).unwrap_or(""),
                data.get("target").and_then(|v| v.as_i64()).unwrap_or(80),
                data.get("tone").and_then(|v| v.as_str()).unwrap_or("balanced"),
                data.get("minutes").and_then(|v| v.as_i64()).unwrap_or(45),
                data.get("focus").and_then(|v| v.as_str()),
                updated,
            ],
        )
        .map_err(|e| e.to_string())?;
        let cid = conn.last_insert_rowid();

        if let Some(mods) = data.get("modules").and_then(|v| v.as_array()) {
            for m in mods {
                let no = m.get("no").and_then(|v| v.as_i64()).unwrap_or(1);
                let name = m.get("name").and_then(|v| v.as_str()).unwrap_or("Module");
                let diag = m.get("diag").and_then(|v| v.as_i64());
                conn.execute(
                    "INSERT INTO modules(course_id, no, name, diag_score) VALUES (?1, ?2, ?3, ?4)",
                    params![cid, no, name, diag],
                )
                .map_err(|e| e.to_string())?;
                let mid = conn.last_insert_rowid();
                if let Some(units) = m.get("units").and_then(|v| v.as_array()) {
                    for u in units {
                        conn.execute(
                            r#"INSERT INTO units(course_id, module_id, unit_code, name, score, interval_days, due_date,
                                                 wrong_count, apply_ok, offfocus_ok, edge_ok, teach_ok)
                               VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)"#,
                            params![
                                cid,
                                mid,
                                u.get("id").and_then(|v| v.as_str()).unwrap_or("1.1"),
                                u.get("name").and_then(|v| v.as_str()).unwrap_or("Unit"),
                                u.get("score").and_then(|v| v.as_i64()).unwrap_or(10),
                                u.get("interval").and_then(|v| v.as_i64()),
                                u.get("due").and_then(|v| v.as_str()),
                                u.get("wrong").and_then(|v| v.as_i64()).unwrap_or(0),
                                if u.get("apply_ok").and_then(|v| v.as_bool()).unwrap_or(false) { 1 } else { 0 },
                                if u.get("offfocus_ok").and_then(|v| v.as_bool()).unwrap_or(false) { 1 } else { 0 },
                                if u.get("edge_ok").and_then(|v| v.as_bool()).unwrap_or(false) { 1 } else { 0 },
                                if u.get("teach_ok").and_then(|v| v.as_bool()).unwrap_or(false) { 1 } else { 0 },
                            ],
                        )
                        .map_err(|e| e.to_string())?;
                    }
                }
            }
        }
        if let Some(gaps) = data.get("gaps").and_then(|v| v.as_array()) {
            for g in gaps {
                let _ = conn.execute(
                    "INSERT INTO gaps(course_id, unit_code, text, opened_at, hits, status, closed_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![
                        cid,
                        g.get("unit").and_then(|v| v.as_str()).unwrap_or("1.1"),
                        g.get("text").and_then(|v| v.as_str()).unwrap_or(""),
                        g.get("opened").and_then(|v| v.as_str()).unwrap_or(&updated),
                        g.get("hits").and_then(|v| v.as_i64()).unwrap_or(0),
                        g.get("status").and_then(|v| v.as_str()).unwrap_or("open"),
                        g.get("closed").and_then(|v| v.as_str()),
                    ],
                );
            }
        }
        if let Some(terms) = data.get("terms").and_then(|v| v.as_array()) {
            for t in terms {
                let _ = conn.execute(
                    "INSERT OR REPLACE INTO terms(course_id, term, meaning) VALUES (?1, ?2, ?3)",
                    params![
                        cid,
                        t.get("term").and_then(|v| v.as_str()).unwrap_or(""),
                        t.get("meaning").and_then(|v| v.as_str()).unwrap_or(""),
                    ],
                );
            }
        }
        if let Some(evs) = data.get("evidence").and_then(|v| v.as_array()) {
            for ev in evs {
                if let Some(s) = ev.as_str() {
                    let _ = conn.execute(
                        "INSERT INTO evidence(course_id, entry, created_at) VALUES (?1, ?2, ?3)",
                        params![cid, s, updated],
                    );
                }
            }
        }
        Ok(())
    }

    // ---------- Goals & Courses ----------

    pub fn create_goal(&self, title: &str, description: &str, target_date: &str) -> Result<Value, String> {
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        let ts = now_iso();
        conn.execute(
            "INSERT INTO goals(title, description, target_date, status, created_at) VALUES (?1, ?2, ?3, 'active', ?4)",
            params![title.trim(), description.trim(), target_date.trim(), ts],
        )
        .map_err(|e| e.to_string())?;
        let id = conn.last_insert_rowid();
        Ok(json!({
            "id": id,
            "title": title.trim(),
            "description": description.trim(),
            "target_date": target_date.trim(),
            "status": "active",
            "created_at": ts,
        }))
    }

    fn unique_slug_locked(conn: &Connection, base: &str) -> String {
        let clean = slugify(base);
        let mut candidate = clean.clone();
        let mut idx = 2;
        while conn
            .query_row("SELECT 1 FROM courses WHERE slug = ?1", params![candidate], |r| r.get::<_, i64>(0))
            .optional()
            .ok()
            .flatten()
            .is_some()
        {
            candidate = format!("{clean}-{idx}");
            idx += 1;
        }
        candidate
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create_course(
        &self,
        topic: &str,
        goal: &str,
        target: i64,
        tone: &str,
        minutes: i64,
        goal_id: Option<i64>,
        modules: &[ModuleSeed],
    ) -> Result<Value, String> {
        self.create_course_in(topic, goal, target, tone, minutes, goal_id, None, modules)
    }

    /// Looks up the id of a course by slug.
    pub fn course_id_by_slug(&self, slug: &str) -> Option<i64> {
        let conn = self.conn.lock().ok()?;
        conn.query_row("SELECT id FROM courses WHERE slug = ?1", params![slug], |r| r.get::<_, i64>(0))
            .optional()
            .ok()?
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create_course_in(
        &self,
        topic: &str,
        goal: &str,
        target: i64,
        tone: &str,
        minutes: i64,
        goal_id: Option<i64>,
        parent_id: Option<i64>,
        modules: &[ModuleSeed],
    ) -> Result<Value, String> {
        let slug = {
            let guard = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
            let tx = guard.unchecked_transaction().map_err(|e| e.to_string())?;
            let conn: &Connection = &tx;
            let final_slug = Self::unique_slug_locked(conn, topic);
            let ts = now_iso();
            conn.execute(
                r#"INSERT INTO courses(slug, topic, goal, goal_id, parent_id, target, tone, minutes, focus_unit, status, created_at, updated_at)
                   VALUES (?1, ?2, ?3, ?4, ?9, ?5, ?6, ?7, NULL, 'active', ?8, ?8)"#,
                params![
                    final_slug,
                    topic.trim(),
                    goal.trim(),
                    goal_id,
                    target.clamp(50, 100),
                    tone,
                    minutes.clamp(5, 240),
                    ts,
                    parent_id,
                ],
            )
            .map_err(|e| e.to_string())?;
            let cid = conn.last_insert_rowid();
            let mut first_unit: Option<String> = None;

            for (idx, m) in modules.iter().enumerate() {
                let no = (idx + 1) as i64;
                conn.execute(
                    "INSERT INTO modules(course_id, no, name, diag_score) VALUES (?1, ?2, ?3, ?4)",
                    params![cid, no, m.name.trim(), m.diag],
                )
                .map_err(|e| e.to_string())?;
                let mid = conn.last_insert_rowid();
                for (uidx, u) in m.units.iter().enumerate() {
                    let ucode = format!("{no}.{}", uidx + 1);
                    if first_unit.is_none() {
                        first_unit = Some(ucode.clone());
                    }
                    let sc = u.score.or(m.diag).unwrap_or(0);
                    conn.execute(
                        "INSERT INTO units(course_id, module_id, unit_code, name, score) VALUES (?1, ?2, ?3, ?4, ?5)",
                        params![cid, mid, ucode, u.name.trim(), sc],
                    )
                    .map_err(|e| e.to_string())?;
                }
            }
            if let Some(ref fu) = first_unit {
                let _ = conn.execute("UPDATE courses SET focus_unit = ?1 WHERE id = ?2", params![fu, cid]);
            }
            let _ = conn.execute(
                "INSERT INTO evidence(course_id, entry, created_at) VALUES (?1, ?2, ?3)",
                params![cid, format!("{} course created", today_iso()), ts],
            );
            tx.commit().map_err(|e| e.to_string())?;
            final_slug
        };
        self.get_course_detail(&slug)
            .ok_or_else(|| "Failed to load created course".to_string())
    }

    /// Inserts a whole outline into an EMPTY course in one transaction and sets the focus unit
    /// (see `pick_focus_unit`). Refuses (writing nothing) when the course already has modules.
    /// `evidence` rows are stored verbatim.
    pub fn add_outline(&self, slug: &str, modules: &[ModuleSeed], evidence: &[String]) -> Result<(), OutlineError> {
        let db_err = |e: rusqlite::Error| OutlineError::Db(e.to_string());
        let guard = self.conn.lock().map_err(|_| OutlineError::Db("DB lock poisoned".into()))?;
        let tx = guard.unchecked_transaction().map_err(db_err)?;
        let conn: &Connection = &tx;
        let cid: i64 = conn
            .query_row("SELECT id FROM courses WHERE slug = ?1", params![slug], |r| r.get(0))
            .optional()
            .map_err(db_err)?
            .ok_or(OutlineError::NotFound)?;
        let existing: i64 = conn
            .query_row("SELECT COUNT(*) FROM modules WHERE course_id = ?1", params![cid], |r| r.get(0))
            .map_err(db_err)?;
        if existing > 0 {
            return Err(OutlineError::HasOutline);
        }
        let ts = now_iso();
        for (idx, m) in modules.iter().enumerate() {
            let no = (idx + 1) as i64;
            conn.execute(
                "INSERT INTO modules(course_id, no, name, diag_score) VALUES (?1, ?2, ?3, ?4)",
                params![cid, no, m.name.trim(), m.diag],
            )
            .map_err(db_err)?;
            let mid = conn.last_insert_rowid();
            for (uidx, u) in m.units.iter().enumerate() {
                let sc = u.score.or(m.diag).unwrap_or(0);
                conn.execute(
                    "INSERT INTO units(course_id, module_id, unit_code, name, score) VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![cid, mid, format!("{no}.{}", uidx + 1), u.name.trim(), sc],
                )
                .map_err(db_err)?;
            }
        }
        conn.execute(
            "UPDATE courses SET focus_unit = ?1, updated_at = ?2 WHERE id = ?3",
            params![pick_focus_unit(modules), ts, cid],
        )
        .map_err(db_err)?;
        for e in evidence {
            conn.execute(
                "INSERT INTO evidence(course_id, entry, created_at) VALUES (?1, ?2, ?3)",
                params![cid, e, ts],
            )
            .map_err(db_err)?;
        }
        conn.execute("DELETE FROM diagnostic_drafts WHERE course_id = ?1", params![cid])
            .map_err(db_err)?;
        tx.commit().map_err(db_err)
    }

    /// Upserts the in-progress placement check: all answers start skipped, idx 0.
    pub fn save_diag_draft(&self, slug: &str, mode: &str, questions: &Value) -> Result<(), String> {
        let n = questions.as_array().map_or(0, Vec::len);
        let answers: Vec<Value> = (0..n).map(|_| json!({ "answer": "", "skipped": true })).collect();
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        let cid: i64 = conn
            .query_row("SELECT id FROM courses WHERE slug = ?1", params![slug], |r| r.get(0))
            .map_err(|_| format!("Course not found: {slug}"))?;
        conn.execute(
            "INSERT INTO diagnostic_drafts(course_id, mode, questions, answers, idx, updated_at) VALUES (?1, ?2, ?3, ?4, 0, ?5)
             ON CONFLICT(course_id) DO UPDATE SET mode = ?2, questions = ?3, answers = ?4, idx = 0, updated_at = ?5",
            params![cid, mode, questions.to_string(), json!(answers).to_string(), now_iso()],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// The stored draft, or None. Stale drafts (mode no longer matches the course, unparsable, empty) are deleted.
    /// Returns Err(NotFound) when the course is missing.
    pub fn get_diag_draft(&self, slug: &str) -> Result<Option<Value>, DraftError> {
        let conn = self.conn.lock().map_err(|_| DraftError::Db("DB lock poisoned".into()))?;
        let cid: i64 = conn
            .query_row("SELECT id FROM courses WHERE slug = ?1", params![slug], |r| r.get(0))
            .optional()
            .map_err(|e| DraftError::Db(e.to_string()))?
            .ok_or_else(|| DraftError::NotFound("Course not found".into()))?;
        let row = conn
            .query_row(
                "SELECT mode, questions, answers, idx, updated_at FROM diagnostic_drafts WHERE course_id = ?1",
                params![cid],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, i64>(3)?, r.get::<_, String>(4)?)),
            )
            .optional()
            .map_err(|e| DraftError::Db(e.to_string()))?;
        let Some((mode, q, a, idx, ts)) = row else { return Ok(None) };
        let has_mod: i64 = conn
            .query_row("SELECT COUNT(*) FROM modules WHERE course_id = ?1", params![cid], |r| r.get(0))
            .unwrap_or(0);
        let parsed = serde_json::from_str::<Value>(&q)
            .ok()
            .filter(|v| v.as_array().is_some_and(|x| !x.is_empty()))
            .zip(serde_json::from_str::<Value>(&a).ok().filter(Value::is_array));
        let valid_mode = (mode == "topic" && has_mod == 0) || (mode == "modules" && has_mod > 0);
        let Some((qv, av)) = parsed.filter(|_| valid_mode) else {
            let _ = conn.execute("DELETE FROM diagnostic_drafts WHERE course_id = ?1", params![cid]);
            return Ok(None);
        };
        let total = qv.as_array().map_or(0, Vec::len);
        Ok(Some(json!({
            "mode": mode,
            "questions": qv,
            "answers": av,
            "idx": idx.clamp(0, total as i64 - 1),
            "answered": count_answered(&av),
            "total": total,
            "updated_at": ts,
        })))
    }

    /// Updates answers and idx of an existing draft. Returns (answered, total).
    pub fn update_diag_draft(&self, slug: &str, answers: &Value, idx: i64) -> Result<(i64, i64), DraftError> {
        let conn = self.conn.lock().map_err(|_| DraftError::Db("DB lock poisoned".into()))?;
        let cid: i64 = conn
            .query_row("SELECT id FROM courses WHERE slug = ?1", params![slug], |r| r.get(0))
            .optional()
            .map_err(|e| DraftError::Db(e.to_string()))?
            .ok_or_else(|| DraftError::NotFound("Course not found".into()))?;
        let q: String = conn
            .query_row("SELECT questions FROM diagnostic_drafts WHERE course_id = ?1", params![cid], |r| r.get(0))
            .optional()
            .map_err(|e| DraftError::Db(e.to_string()))?
            .ok_or_else(|| DraftError::NotFound("No draft for this course".into()))?;
        let total = serde_json::from_str::<Value>(&q).ok().and_then(|v| v.as_array().map(Vec::len)).unwrap_or(0);
        let arr = answers
            .as_array()
            .filter(|a| a.len() == total && total > 0)
            .ok_or_else(|| DraftError::Invalid(format!("answers must be a list of exactly {total} items")))?;
        let clean: Vec<Value> = arr
            .iter()
            .map(|x| {
                let text = crate::ai::truncate_chars(x["answer"].as_str().unwrap_or(""), 4000);
                json!({ "answer": text, "skipped": x["skipped"].as_bool().unwrap_or(false) })
            })
            .collect();
        let clean = Value::Array(clean);
        conn.execute(
            "UPDATE diagnostic_drafts SET answers = ?1, idx = ?2, updated_at = ?3 WHERE course_id = ?4",
            params![clean.to_string(), idx.clamp(0, total as i64 - 1), now_iso(), cid],
        )
        .map_err(|e| DraftError::Db(e.to_string()))?;
        Ok((count_answered(&clean), total as i64))
    }

    /// Idempotent. Returns false when the course does not exist.
    pub fn delete_diag_draft(&self, slug: &str) -> Result<bool, String> {
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        conn.execute(
            "DELETE FROM diagnostic_drafts WHERE course_id = (SELECT id FROM courses WHERE slug = ?1)",
            params![slug],
        )
        .map_err(|e| e.to_string())?;
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM courses WHERE slug = ?1", params![slug], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        Ok(n > 0)
    }

    /// Topics of the direct children of a course.
    pub fn child_topics(&self, parent_id: i64) -> Vec<String> {
        let Ok(conn) = self.conn.lock() else { return vec![] };
        let Ok(mut stmt) = conn.prepare("SELECT topic FROM courses WHERE parent_id = ?1") else { return vec![] };
        stmt.query_map(params![parent_id], |r| r.get::<_, String>(0))
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default()
    }

    /// Applies placement scores `(module_no, score)` in one transaction: sets `diag_score`, caps existing
    /// unit scores at 59 (placement cannot prove application) and records one evidence row per module.
    pub fn apply_placement(&self, slug: &str, scores: &[(i64, i64)]) -> Result<(), String> {
        let guard = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        let tx = guard.unchecked_transaction().map_err(|e| e.to_string())?;
        let conn: &Connection = &tx;
        let cid: i64 = conn
            .query_row("SELECT id FROM courses WHERE slug = ?1", params![slug], |r| r.get(0))
            .map_err(|_| format!("Course not found: {slug}"))?;
        let ts = now_iso();
        for &(no, raw) in scores {
            let score = raw.clamp(0, 100);
            let mid: i64 = conn
                .query_row("SELECT id FROM modules WHERE course_id = ?1 AND no = ?2", params![cid, no], |r| r.get(0))
                .map_err(|_| format!("Module {no} not found"))?;
            conn.execute("UPDATE modules SET diag_score = ?1 WHERE id = ?2", params![score, mid])
                .map_err(|e| e.to_string())?;
            conn.execute("UPDATE units SET score = ?1 WHERE module_id = ?2", params![score.min(59), mid])
                .map_err(|e| e.to_string())?;
            conn.execute(
                "INSERT INTO evidence(course_id, entry, created_at) VALUES (?1, ?2, ?3)",
                params![cid, format!("{} module {no} placement: {score}", today_iso()), ts],
            )
            .map_err(|e| e.to_string())?;
        }
        conn.execute("UPDATE courses SET updated_at = ?1 WHERE id = ?2", params![ts, cid])
            .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())
    }

    #[cfg(test)]
    fn export_evidence_for_test(&self, slug: &str) -> Vec<String> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare("SELECT e.entry FROM evidence e JOIN courses c ON c.id = e.course_id WHERE c.slug = ?1")
            .unwrap();
        stmt.query_map(params![slug], |r| r.get::<_, String>(0)).unwrap().flatten().collect()
    }

    pub fn delete_course(&self, slug: &str) -> Result<bool, String> {
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        let n = conn
            .execute("DELETE FROM courses WHERE slug = ?1", params![slug])
            .map_err(|e| e.to_string())?;
        Ok(n > 0)
    }

    // ---------- Catalog: nested catalogs holding course outlines ----------

    fn catalog_init(conn: &Connection) -> Result<(), String> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS catalogs (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL,
                parent_id INTEGER,
                created_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS catalog_courses (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                catalog_id INTEGER NOT NULL,
                topic TEXT NOT NULL,
                goal TEXT NOT NULL DEFAULT '',
                modules_json TEXT NOT NULL,
                created_at TEXT NOT NULL
            );",
        )
        .map_err(|e| e.to_string())?;
        // Manual order among sibling catalogs; older databases get the column added once.
        let has_position = conn
            .prepare("SELECT 1 FROM pragma_table_info('catalogs') WHERE name = 'position'")
            .and_then(|mut st| st.exists([]))
            .map_err(|e| e.to_string())?;
        if !has_position {
            conn.execute_batch(
                "ALTER TABLE catalogs ADD COLUMN position INTEGER NOT NULL DEFAULT 0;
                 UPDATE catalogs SET position = id;",
            )
            .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    /// Puts sibling catalogs in the given order. All ids must exist and share one parent.
    pub fn catalog_reorder(&self, ids: &[i64]) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        Self::catalog_init(&conn)?;
        if ids.is_empty() {
            return Err("No catalogs given".into());
        }
        let mut seen = std::collections::HashSet::new();
        let mut parent: Option<Option<i64>> = None;
        for id in ids {
            if !seen.insert(*id) {
                return Err("Duplicate catalog id".into());
            }
            let p: Option<i64> = conn
                .query_row("SELECT parent_id FROM catalogs WHERE id = ?1", params![id], |r| r.get(0))
                .optional()
                .map_err(|e| e.to_string())?
                .ok_or_else(|| "Catalog not found".to_string())?;
            match parent {
                None => parent = Some(p),
                Some(q) if q != p => return Err("Catalogs must share the same parent".into()),
                _ => {}
            }
        }
        let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
        for (i, id) in ids.iter().enumerate() {
            tx.execute("UPDATE catalogs SET position = ?1 WHERE id = ?2", params![i as i64, id])
                .map_err(|e| e.to_string())?;
        }
        tx.commit().map_err(|e| e.to_string())
    }

    /// All catalogs (flat, with `parent_id`) and all catalog courses (with `catalog_id`).
    pub fn catalog_list(&self) -> Value {
        let Ok(conn) = self.conn.lock() else { return json!({ "catalogs": [], "courses": [] }) };
        if Self::catalog_init(&conn).is_err() {
            return json!({ "catalogs": [], "courses": [] });
        }
        let catalogs: Vec<Value> = conn
            .prepare("SELECT id, name, parent_id FROM catalogs ORDER BY position ASC, id ASC")
            .and_then(|mut st| {
                st.query_map([], |r| {
                    Ok(json!({ "id": r.get::<_, i64>(0)?, "name": r.get::<_, String>(1)?, "parent_id": r.get::<_, Option<i64>>(2)? }))
                })
                .map(|rows| rows.flatten().collect())
            })
            .unwrap_or_default();
        let courses: Vec<Value> = conn
            .prepare("SELECT id, catalog_id, topic, goal, modules_json FROM catalog_courses ORDER BY id ASC")
            .and_then(|mut st| {
                st.query_map([], |r| {
                    let mj: String = r.get(4)?;
                    Ok(json!({
                        "id": r.get::<_, i64>(0)?,
                        "catalog_id": r.get::<_, i64>(1)?,
                        "topic": r.get::<_, String>(2)?,
                        "goal": r.get::<_, String>(3)?,
                        "modules": serde_json::from_str::<Value>(&mj).unwrap_or_else(|_| json!([])),
                    }))
                })
                .map(|rows| rows.flatten().collect())
            })
            .unwrap_or_default();
        json!({ "catalogs": catalogs, "courses": courses })
    }

    pub fn catalog_create(&self, name: &str, parent_id: Option<i64>) -> Result<Value, String> {
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        Self::catalog_init(&conn)?;
        if let Some(pid) = parent_id {
            let ok: bool = conn
                .query_row("SELECT 1 FROM catalogs WHERE id = ?1", params![pid], |_| Ok(true))
                .optional()
                .map_err(|e| e.to_string())?
                .unwrap_or(false);
            if !ok {
                return Err("Parent catalog not found".into());
            }
        }
        conn.execute(
            "INSERT INTO catalogs(name, parent_id, created_at, position)
             VALUES (?1, ?2, ?3, (SELECT COALESCE(MAX(position), 0) + 1 FROM catalogs WHERE parent_id IS ?2))",
            params![name, parent_id, now_iso()],
        )
        .map_err(|e| e.to_string())?;
        Ok(json!({ "id": conn.last_insert_rowid(), "name": name, "parent_id": parent_id }))
    }

    /// Deletes a catalog with every catalog inside it and all their courses.
    pub fn catalog_delete(&self, id: i64) -> Result<bool, String> {
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        Self::catalog_init(&conn)?;
        let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
        let mut ids = vec![id];
        let mut i = 0;
        while i < ids.len() {
            let kids: Vec<i64> = tx
                .prepare("SELECT id FROM catalogs WHERE parent_id = ?1")
                .and_then(|mut st| st.query_map(params![ids[i]], |r| r.get::<_, i64>(0)).map(|r| r.flatten().collect()))
                .map_err(|e| e.to_string())?;
            ids.extend(kids);
            i += 1;
        }
        let mut removed = 0;
        for cid in &ids {
            tx.execute("DELETE FROM catalog_courses WHERE catalog_id = ?1", params![cid])
                .map_err(|e| e.to_string())?;
            removed += tx
                .execute("DELETE FROM catalogs WHERE id = ?1", params![cid])
                .map_err(|e| e.to_string())?;
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(removed > 0)
    }

    pub fn catalog_course_add(&self, catalog_id: i64, topic: &str, goal: &str, modules: &Value) -> Result<Value, String> {
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        Self::catalog_init(&conn)?;
        let ok: bool = conn
            .query_row("SELECT 1 FROM catalogs WHERE id = ?1", params![catalog_id], |_| Ok(true))
            .optional()
            .map_err(|e| e.to_string())?
            .unwrap_or(false);
        if !ok {
            return Err("Catalog not found".into());
        }
        conn.execute(
            "INSERT INTO catalog_courses(catalog_id, topic, goal, modules_json, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![catalog_id, topic, goal, modules.to_string(), now_iso()],
        )
        .map_err(|e| e.to_string())?;
        Ok(json!({ "id": conn.last_insert_rowid(), "catalog_id": catalog_id, "topic": topic, "goal": goal, "modules": modules }))
    }

    pub fn catalog_course_delete(&self, id: i64) -> Result<bool, String> {
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        Self::catalog_init(&conn)?;
        let n = conn
            .execute("DELETE FROM catalog_courses WHERE id = ?1", params![id])
            .map_err(|e| e.to_string())?;
        Ok(n > 0)
    }

    pub fn get_course_detail(&self, slug: &str) -> Option<Value> {
        self.course_detail_inner(slug, true)
    }

    fn course_detail_inner(&self, slug: &str, with_messages: bool) -> Option<Value> {
        self.course_detail_with_tree(slug, with_messages, None)
    }

    fn course_detail_with_tree(&self, slug: &str, with_messages: bool, tree: Option<&CourseTree>) -> Option<Value> {
        let conn = self.conn.lock().ok()?;
        let t_iso = today_iso();

        let (cid, mut course_map) = conn
            .query_row(
                r#"SELECT id, slug, topic, goal, goal_id, target, tone, minutes, focus_unit, status, created_at, updated_at, parent_id
                   FROM courses WHERE slug = ?1"#,
                params![slug],
                |r| {
                    let id: i64 = r.get(0)?;
                    let obj = json!({
                        "id": id,
                        "slug": r.get::<_, String>(1)?,
                        "topic": r.get::<_, String>(2)?,
                        "goal": r.get::<_, String>(3)?,
                        "goal_id": r.get::<_, Option<i64>>(4)?,
                        "target": r.get::<_, i64>(5)?,
                        "tone": r.get::<_, String>(6)?,
                        "minutes": r.get::<_, i64>(7)?,
                        "focus_unit": r.get::<_, Option<String>>(8)?,
                        "status": r.get::<_, String>(9)?,
                        "created_at": r.get::<_, String>(10)?,
                        "updated_at": r.get::<_, String>(11)?,
                        "parent_id": r.get::<_, Option<i64>>(12)?,
                    });
                    Ok((id, obj))
                },
            )
            .optional()
            .ok()??;

        let target = course_map["target"].as_i64().unwrap_or(80);

        // Gaps
        let mut gaps = Vec::new();
        let mut open_gaps_by_unit: HashMap<String, i64> = HashMap::new();
        let mut open_gap_count = 0i64;
        if let Ok(mut stmt) = conn.prepare(
            "SELECT id, unit_code, text, opened_at, hits, status, closed_at FROM gaps WHERE course_id = ?1 ORDER BY id DESC",
        )
            && let Ok(rows) = stmt.query_map(params![cid], |r| {
                let ucode: String = r.get(1)?;
                let status: String = r.get(5)?;
                Ok((
                    ucode.clone(),
                    status.clone(),
                    json!({
                        "id": r.get::<_, i64>(0)?,
                        "unit_code": ucode,
                        "text": r.get::<_, String>(2)?,
                        "opened_at": r.get::<_, String>(3)?,
                        "hits": r.get::<_, i64>(4)?,
                        "status": status,
                        "closed_at": r.get::<_, Option<String>>(6)?,
                    }),
                ))
            }) {
                for (ucode, status, g) in rows.flatten() {
                    if status == "open" {
                        *open_gaps_by_unit.entry(ucode).or_insert(0) += 1;
                        open_gap_count += 1;
                    }
                    gaps.push(g);
                }
            }

        // Thread sizes per live unit (one query, no N+1).
        let mut thread_sizes: HashMap<i64, i64> = HashMap::new();
        if let Ok(mut stmt) = conn
            .prepare("SELECT unit_id, COUNT(*) FROM messages WHERE course_id = ?1 AND unit_id IS NOT NULL GROUP BY unit_id")
            && let Ok(rows) = stmt.query_map(params![cid], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))) {
                thread_sizes.extend(rows.flatten());
            }

        // Units
        let mut units_by_mod: HashMap<i64, Vec<Value>> = HashMap::new();
        let mut due_units = Vec::new();
        let mut total_units = 0i64;
        let mut mastered_units = 0i64;
        if let Ok(mut stmt) = conn.prepare(
            r#"SELECT id, module_id, unit_code, name, score, interval_days, due_date, wrong_count, apply_ok, offfocus_ok, edge_ok, teach_ok
               FROM units WHERE course_id = ?1
               ORDER BY CAST(substr(unit_code, 1, instr(unit_code, '.') - 1) AS INTEGER),
                        CAST(substr(unit_code, instr(unit_code, '.') + 1) AS INTEGER), id"#,
        )
            && let Ok(rows) = stmt.query_map(params![cid], |r| {
                let mid: i64 = r.get(1)?;
                let ucode: String = r.get(2)?;
                let score: i64 = r.get(4)?;
                let due: Option<String> = r.get(6)?;
                let apply_ok = r.get::<_, i64>(8)? != 0;
                let offfocus_ok = r.get::<_, i64>(9)? != 0;
                let edge_ok = r.get::<_, i64>(10)? != 0;
                let teach_ok = r.get::<_, i64>(11)? != 0;
                let og = *open_gaps_by_unit.get(&ucode).unwrap_or(&0);
                let lim = unit_cap(apply_ok, offfocus_ok, edge_ok, teach_ok, og);
                let held = if score >= lim && lim < 100 { held_label(lim) } else { None };
                let is_due = due.as_deref().map(|d| d <= t_iso.as_str()).unwrap_or(false);
                let (lvl, lbl) = level_label(Some(score as f64));
                let uid: i64 = r.get(0)?;
                Ok((
                    mid,
                    is_due,
                    score,
                    json!({
                        "id": uid,
                        "message_count": thread_sizes.get(&uid).copied().unwrap_or(0),
                        "module_id": mid,
                        "unit_code": ucode,
                        "name": r.get::<_, String>(3)?,
                        "score": score,
                        "interval_days": r.get::<_, Option<i64>>(5)?,
                        "due_date": due,
                        "wrong_count": r.get::<_, i64>(7)?,
                        "apply_ok": apply_ok,
                        "offfocus_ok": offfocus_ok,
                        "edge_ok": edge_ok,
                        "teach_ok": teach_ok,
                        "open_gaps": og,
                        "cap": lim,
                        "held": held,
                        "is_due": is_due,
                        "level": lvl,
                        "level_label": lbl,
                    }),
                ))
            }) {
                for (mid, is_due, sc, u) in rows.flatten() {
                    total_units += 1;
                    if sc >= target {
                        mastered_units += 1;
                    }
                    if is_due {
                        due_units.push(u.clone());
                    }
                    units_by_mod.entry(mid).or_default().push(u);
                }
            }

        // Modules
        let mut modules = Vec::new();
        let mut mod_scores = Vec::new();
        if let Ok(mut stmt) = conn.prepare("SELECT id, no, name, diag_score FROM modules WHERE course_id = ?1 ORDER BY no ASC")
            && let Ok(rows) = stmt.query_map(params![cid], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<i64>>(3)?,
                ))
            }) {
                for (mid, no, name, diag) in rows.flatten() {
                    let munits = units_by_mod.remove(&mid).unwrap_or_default();
                    let mscore_opt: Option<f64> = if !munits.is_empty() {
                        let sum: f64 = munits.iter().map(|u| u["score"].as_f64().unwrap_or(0.0)).sum();
                        Some(sum / munits.len() as f64)
                    } else {
                        diag.map(|d| d as f64)
                    };
                    mod_scores.push(mscore_opt.unwrap_or(0.0));
                    modules.push(json!({
                        "id": mid,
                        "no": no,
                        "name": name,
                        "diag_score": diag,
                        "score": mscore_opt.map(half_up),
                        "units": munits,
                    }));
                }
            }

        let overall_raw = if mod_scores.is_empty() {
            0.0
        } else {
            mod_scores.iter().sum::<f64>() / mod_scores.len() as f64
        };
        let overall = half_up(overall_raw);
        let (lvl, lbl) = level_label(Some(overall_raw));

        // Terms
        let mut terms = Vec::new();
        if let Ok(mut stmt) = conn.prepare("SELECT id, term, meaning FROM terms WHERE course_id = ?1 ORDER BY id ASC")
            && let Ok(rows) = stmt.query_map(params![cid], |r| {
                Ok(json!({
                    "id": r.get::<_, i64>(0)?,
                    "term": r.get::<_, String>(1)?,
                    "meaning": r.get::<_, String>(2)?,
                }))
            }) {
                terms.extend(rows.flatten());
            }

        // Messages
        let mut messages = Vec::new();
        let message_count: i64 = if with_messages {
            0
        } else {
            conn.query_row("SELECT COUNT(*) FROM messages WHERE course_id = ?1", params![cid], |r| r.get(0))
                .unwrap_or(0)
        };
        if with_messages
            && let Ok(mut stmt) = conn.prepare(
                "SELECT m.id, m.role, m.content, m.provider, m.model, m.meta_json, m.created_at, m.unit_id, u.unit_code
                 FROM messages m LEFT JOIN units u ON u.id = m.unit_id AND u.course_id = m.course_id
                 WHERE m.course_id = ?1 ORDER BY m.id ASC",
            )
                && let Ok(rows) = stmt.query_map(params![cid], |r| {
                    Ok(json!({
                        "id": r.get::<_, i64>(0)?,
                        "role": r.get::<_, String>(1)?,
                        "content": r.get::<_, String>(2)?,
                        "provider": r.get::<_, String>(3)?,
                        "model": r.get::<_, String>(4)?,
                        "meta_json": r.get::<_, String>(5)?,
                        "created_at": r.get::<_, String>(6)?,
                        "unit_id": r.get::<_, Option<i64>>(7)?,
                        "unit_code": r.get::<_, Option<String>>(8)?,
                    }))
                }) {
                    messages.extend(rows.flatten());
                }

        if let Some(obj) = course_map.as_object_mut() {
            let last_grade: Option<i64> = conn
                .query_row("SELECT message_id FROM score_events WHERE course_id = ?1 ORDER BY id DESC LIMIT 1", params![cid], |r| r.get(0))
                .optional()
                .ok()
                .flatten()
                .flatten();
            obj.insert("last_grade_message_id".into(), json!(last_grade));
            let focus_unit_id = modules
                .iter()
                .filter_map(|m| m["units"].as_array())
                .flatten()
                .find(|u| u["unit_code"].as_str().is_some() && u["unit_code"].as_str() == obj.get("focus_unit").and_then(Value::as_str))
                .and_then(|u| u["id"].as_i64());
            obj.insert("focus_unit_id".into(), json!(focus_unit_id));
            obj.insert("modules".into(), json!(modules));
            obj.insert("gaps".into(), json!(gaps));
            obj.insert("open_gap_count".into(), json!(open_gap_count));
            obj.insert("due_count".into(), json!(due_units.len()));
            obj.insert("due_units".into(), json!(due_units));
            obj.insert("terms".into(), json!(terms));
            if with_messages {
                obj.insert("messages".into(), json!(messages));
            } else {
                obj.insert("message_count".into(), json!(message_count));
            }
            obj.insert("overall".into(), json!(overall));
            obj.insert("level".into(), json!(lvl));
            obj.insert("level_label".into(), json!(lbl));
            obj.insert("total_units".into(), json!(total_units));
            obj.insert("mastered_units".into(), json!(mastered_units));
            let owned;
            let t = match tree {
                Some(t) => t,
                None => {
                    owned = CourseTree::load(&conn);
                    &owned
                }
            };
            for (k, v) in t.fields(cid) {
                obj.insert(k, v);
            }
        }

        Some(course_map)
    }

    pub fn list_courses(&self) -> Vec<Value> {
        let mut tree_opt = None;
        let slugs: Vec<String> = {
            let Ok(conn) = self.conn.lock() else { return vec![] };
            tree_opt.replace(CourseTree::load(&conn));
            let mut stmt = match conn.prepare("SELECT slug FROM courses ORDER BY updated_at DESC, id DESC") {
                Ok(s) => s,
                Err(_) => return vec![],
            };
            stmt.query_map([], |r| r.get::<_, String>(0))
                .ok()
                .map(|it| it.flatten().collect())
                .unwrap_or_default()
        };
        slugs
            .into_iter()
            .filter_map(|s| self.course_detail_with_tree(&s, false, tree_opt.as_ref()))
            .collect()
    }

    pub fn set_focus(&self, slug: &str, unit_code: &str) -> Result<Value, String> {
        {
            let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
            let cid: i64 = conn
                .query_row("SELECT id FROM courses WHERE slug = ?1", params![slug], |r| r.get(0))
                .map_err(|_| format!("Course not found: {slug}"))?;
            let exists: Option<i64> = conn
                .query_row(
                    "SELECT 1 FROM units WHERE course_id = ?1 AND unit_code = ?2",
                    params![cid, unit_code],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| e.to_string())?;
            if exists.is_none() {
                return Err(format!("Unit not found: {unit_code}"));
            }
            conn.execute(
                "UPDATE courses SET focus_unit = ?1, updated_at = ?2 WHERE id = ?3",
                params![unit_code, now_iso(), cid],
            )
            .map_err(|e| e.to_string())?;
        }
        self.get_course_detail(slug).ok_or_else(|| "Course not found".into())
    }

    pub fn split_module(&self, slug: &str, module_no: i64, unit_names: &[String], focus: bool) -> Result<Value, String> {
        {
            let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
            let (cid, focus_unit): (i64, Option<String>) = conn
                .query_row("SELECT id, focus_unit FROM courses WHERE slug = ?1", params![slug], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .map_err(|_| format!("Course not found: {slug}"))?;
            let (mid, diag): (i64, Option<i64>) = conn
                .query_row(
                    "SELECT id, diag_score FROM modules WHERE course_id = ?1 AND no = ?2",
                    params![cid, module_no],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .map_err(|_| format!("Module {module_no} not found"))?;
            let existing: i64 = conn
                .query_row("SELECT COUNT(*) FROM units WHERE module_id = ?1", params![mid], |r| r.get(0))
                .unwrap_or(0);
            if existing > 0 {
                return Err(MODULE_HAS_UNITS.to_string());
            }
            let base = diag.unwrap_or(0);
            let mut first_code: Option<String> = None;
            for (idx, uname) in unit_names.iter().enumerate() {
                let ucode = format!("{module_no}.{}", existing + idx as i64 + 1);
                if first_code.is_none() {
                    first_code = Some(ucode.clone());
                }
                conn.execute(
                    "INSERT INTO units(course_id, module_id, unit_code, name, score) VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![cid, mid, ucode, uname.trim(), base],
                )
                .map_err(|e| e.to_string())?;
            }
            if focus_unit.is_none() || focus {
                if let Some(fc) = first_code {
                    let _ = conn.execute(
                        "UPDATE courses SET focus_unit = ?1, updated_at = ?2 WHERE id = ?3",
                        params![fc, now_iso(), cid],
                    );
                }
            } else {
                let _ = conn.execute("UPDATE courses SET updated_at = ?1 WHERE id = ?2", params![now_iso(), cid]);
            }
        }
        self.get_course_detail(slug).ok_or_else(|| "Course not found".into())
    }

    pub fn add_term(&self, slug: &str, term: &str, meaning: &str) -> Result<Value, String> {
        {
            let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
            let cid: i64 = conn
                .query_row("SELECT id FROM courses WHERE slug = ?1", params![slug], |r| r.get(0))
                .map_err(|_| format!("Course not found: {slug}"))?;
            conn.execute(
                "INSERT OR REPLACE INTO terms(course_id, term, meaning) VALUES (?1, ?2, ?3)",
                params![cid, term.trim(), meaning.trim()],
            )
            .map_err(|e| e.to_string())?;
            let _ = conn.execute("UPDATE courses SET updated_at = ?1 WHERE id = ?2", params![now_iso(), cid]);
        }
        self.get_course_detail(slug).ok_or_else(|| "Course not found".into())
    }

    /// Atomic course edit: topic, goal and/or the complete outline (see `PUT /api/courses/{slug}/edit`).
    /// Validation errors are `Err(Invalid)`; nothing is written unless everything succeeds.
    pub fn edit_course(&self, slug: &str, body: &Value) -> Result<Value, EditError> {
        let db_err = |e: rusqlite::Error| EditError::Db(e.to_string());
        let bad = |m: &str| EditError::Invalid(m.to_string());

        // ---- parse + validate (no DB access) ----
        let topic = match body.get("topic") {
            None | Some(Value::Null) => None,
            Some(v) => {
                let t = v.as_str().ok_or_else(|| bad("topic must be a string"))?.trim().to_string();
                if t.is_empty() || t.chars().count() > 120 {
                    return Err(bad("Topic must be 1 to 120 characters"));
                }
                Some(t)
            }
        };
        let goal = match body.get("goal") {
            None | Some(Value::Null) => None,
            Some(v) => {
                let g = v.as_str().ok_or_else(|| bad("goal must be a string"))?.trim().to_string();
                if g.chars().count() > 300 {
                    return Err(bad("Goal must be at most 300 characters"));
                }
                Some(g)
            }
        };
        type EditUnit = (Option<i64>, String);
        type EditModule = (Option<i64>, String, Vec<EditUnit>);
        let mut outline: Option<Vec<EditModule>> = None;
        if let Some(mv) = body.get("modules").filter(|v| !v.is_null()) {
            let arr = mv.as_array().ok_or_else(|| bad("modules must be an array"))?;
            if arr.len() > 20 {
                return Err(bad("At most 20 modules"));
            }
            let parse_id = |v: &Value, what: &str| -> Result<Option<i64>, EditError> {
                match v.get("id") {
                    None | Some(Value::Null) => Ok(None),
                    Some(i) => i.as_i64().map(Some).ok_or_else(|| EditError::Invalid(format!("Invalid {what} id"))),
                }
            };
            let parse_name = |v: &Value, what: &str| -> Result<String, EditError> {
                let n = v.get("name").and_then(Value::as_str).unwrap_or("").trim().to_string();
                if n.is_empty() {
                    return Err(EditError::Invalid(format!("Every {what} needs a name")));
                }
                if n.chars().count() > 120 {
                    return Err(EditError::Invalid(format!("A {what} name is longer than 120 characters")));
                }
                Ok(n)
            };
            let (mut seen_m, mut seen_u) = (HashSet::new(), HashSet::new());
            let mut out = Vec::new();
            for m in arr {
                let mid = parse_id(m, "module")?;
                if let Some(i) = mid
                    && !seen_m.insert(i)
                {
                    return Err(EditError::Invalid(format!("Duplicate module id {i}")));
                }
                let name = parse_name(m, "module")?;
                let uarr: &[Value] = match m.get("units") {
                    None | Some(Value::Null) => &[],
                    Some(u) => u.as_array().ok_or_else(|| bad("units must be an array"))?,
                };
                if uarr.len() > 12 {
                    return Err(bad("At most 12 units per module"));
                }
                let mut units = Vec::new();
                for u in uarr {
                    let uid = parse_id(u, "unit")?;
                    if let Some(i) = uid
                        && !seen_u.insert(i)
                    {
                        return Err(EditError::Invalid(format!("Duplicate unit id {i}")));
                    }
                    units.push((uid, parse_name(u, "unit")?));
                }
                out.push((mid, name, units));
            }
            outline = Some(out);
        }

        // ---- write ----
        {
            let guard = self.conn.lock().map_err(|_| EditError::Db("DB lock poisoned".into()))?;
            let tx = guard.unchecked_transaction().map_err(db_err)?;
            let conn: &Connection = &tx;
            let (cid, target, focus): (i64, i64, Option<String>) = conn
                .query_row("SELECT id, target, focus_unit FROM courses WHERE slug = ?1", params![slug], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })
                .optional()
                .map_err(db_err)?
                .ok_or(EditError::NotFound)?;
            let ts = now_iso();
            if let Some(t) = &topic {
                conn.execute("UPDATE courses SET topic = ?1 WHERE id = ?2", params![t, cid]).map_err(db_err)?;
            }
            if let Some(g) = &goal {
                conn.execute("UPDATE courses SET goal = ?1 WHERE id = ?2", params![g, cid]).map_err(db_err)?;
            }
            if let Some(mods) = &outline {
                // Unit codes / ids may shift: old snapshots are no longer safe to restore.
                conn.execute("DELETE FROM score_events WHERE course_id = ?1", params![cid]).map_err(db_err)?;
                let col = |sql: &str| -> Result<HashMap<i64, String>, rusqlite::Error> {
                    let mut st = conn.prepare(sql)?;
                    let rows = st.query_map(params![cid], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
                    rows.collect()
                };
                let old_mods = col("SELECT id, name FROM modules WHERE course_id = ?1").map_err(db_err)?;
                let old_units = col("SELECT id, unit_code FROM units WHERE course_id = ?1").map_err(db_err)?;
                for (mid, _, units) in mods {
                    if let Some(i) = mid
                        && !old_mods.contains_key(i)
                    {
                        return Err(EditError::Invalid(format!("Module {i} does not belong to this course")));
                    }
                    for (uid, _) in units {
                        if let Some(i) = uid
                            && !old_units.contains_key(i)
                        {
                            return Err(EditError::Invalid(format!("Unit {i} does not belong to this course")));
                        }
                    }
                }
                let kept_units: HashSet<i64> = mods.iter().flat_map(|m| m.2.iter().filter_map(|u| u.0)).collect();

                // Pass A: park every existing row on temporary unique values.
                conn.execute("UPDATE units SET unit_code = '~' || id WHERE course_id = ?1", params![cid]).map_err(db_err)?;
                conn.execute("UPDATE modules SET no = -id WHERE course_id = ?1", params![cid]).map_err(db_err)?;
                // Gaps of deleted units go away.
                for (uid, code) in &old_units {
                    if !kept_units.contains(uid) {
                        conn.execute("DELETE FROM gaps WHERE course_id = ?1 AND unit_code = ?2", params![cid, code])
                            .map_err(db_err)?;
                    }
                }
                // Pass B: final module/unit rows.
                let mut remap: Vec<(String, String)> = Vec::new();
                let mut order: Vec<(String, i64)> = Vec::new(); // (new code, unit id) in outline order
                for (mi, (mid, name, units)) in mods.iter().enumerate() {
                    let no = (mi + 1) as i64;
                    let module_id = if let Some(i) = mid {
                        conn.execute("UPDATE modules SET no = ?1, name = ?2 WHERE id = ?3", params![no, name, i]).map_err(db_err)?;
                        *i
                    } else {
                        conn.execute(
                            "INSERT INTO modules(course_id, no, name, diag_score) VALUES (?1, ?2, ?3, NULL)",
                            params![cid, no, name],
                        )
                        .map_err(db_err)?;
                        conn.last_insert_rowid()
                    };
                    for (ui, (uid, uname)) in units.iter().enumerate() {
                        let code = format!("{no}.{}", ui + 1);
                        let unit_id = if let Some(i) = uid {
                            conn.execute(
                                "UPDATE units SET module_id = ?1, unit_code = ?2, name = ?3 WHERE id = ?4",
                                params![module_id, code, uname, i],
                            )
                            .map_err(db_err)?;
                            remap.push((old_units[i].clone(), code.clone()));
                            *i
                        } else {
                            conn.execute(
                                "INSERT INTO units(course_id, module_id, unit_code, name, score) VALUES (?1, ?2, ?3, ?4, 0)",
                                params![cid, module_id, code, uname],
                            )
                            .map_err(db_err)?;
                            conn.last_insert_rowid()
                        };
                        order.push((code, unit_id));
                    }
                }
                // Delete what is not listed (units first, then modules).
                for uid in old_units.keys().filter(|i| !kept_units.contains(i)) {
                    conn.execute("DELETE FROM units WHERE id = ?1", params![uid]).map_err(db_err)?;
                }
                let kept_mods: HashSet<i64> = mods.iter().filter_map(|m| m.0).collect();
                for mid in old_mods.keys().filter(|i| !kept_mods.contains(i)) {
                    conn.execute("DELETE FROM modules WHERE id = ?1", params![mid]).map_err(db_err)?;
                }
                // Gaps: old code -> new code in two passes so swaps cannot collide.
                for (old, new) in &remap {
                    conn.execute(
                        "UPDATE gaps SET unit_code = '~' || ?1 WHERE course_id = ?2 AND unit_code = ?3",
                        params![new, cid, old],
                    )
                    .map_err(db_err)?;
                }
                conn.execute(
                    "UPDATE gaps SET unit_code = substr(unit_code, 2) WHERE course_id = ?1 AND unit_code LIKE '~%'",
                    params![cid],
                )
                .map_err(db_err)?;
                // Focus.
                let survived = focus.as_ref().and_then(|f| remap.iter().find(|(o, _)| o == f).map(|(_, n)| n.clone()));
                let new_focus = if survived.is_some() {
                    survived
                } else {
                    let mut pick = None;
                    for (code, id) in &order {
                        let sc: i64 = conn
                            .query_row("SELECT score FROM units WHERE id = ?1", params![id], |r| r.get(0))
                            .map_err(db_err)?;
                        if sc < target {
                            pick = Some(code.clone());
                            break;
                        }
                    }
                    pick.or_else(|| order.first().map(|o| o.0.clone()))
                };
                conn.execute("UPDATE courses SET focus_unit = ?1 WHERE id = ?2", params![new_focus, cid]).map_err(db_err)?;
                if old_mods.is_empty() != mods.is_empty() {
                    conn.execute("DELETE FROM diagnostic_drafts WHERE course_id = ?1", params![cid]).map_err(db_err)?;
                }
            }
            conn.execute("UPDATE courses SET updated_at = ?1 WHERE id = ?2", params![ts, cid]).map_err(db_err)?;
            tx.commit().map_err(db_err)?;
        }
        self.get_course_detail(slug).ok_or(EditError::NotFound)
    }

    pub fn update_course_settings(
        &self,
        slug: &str,
        tone: Option<&str>,
        target: Option<i64>,
        minutes: Option<i64>,
        parent: Option<&str>,
    ) -> Result<Value, String> {
        {
            let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
            let cid: i64 = conn
                .query_row("SELECT id FROM courses WHERE slug = ?1", params![slug], |r| r.get(0))
                .map_err(|_| format!("Course not found: {slug}"))?;
            // Validate the re-parenting first so a rejected request changes nothing.
            let new_parent: Option<Option<i64>> = match parent.map(str::trim) {
                None => None,
                Some("") => Some(None),
                Some(pslug) => {
                    let pid: i64 = conn
                        .query_row("SELECT id FROM courses WHERE slug = ?1", params![pslug], |r| r.get(0))
                        .map_err(|_| format!("Parent course not found: {pslug}"))?;
                    if pid == cid {
                        return Err("A course cannot be its own parent".into());
                    }
                    if CourseTree::load(&conn).ancestors(pid).contains(&cid) {
                        return Err("Cannot move a course under one of its own descendants".into());
                    }
                    Some(Some(pid))
                }
            };
            if let Some(np) = new_parent {
                let _ = conn.execute("UPDATE courses SET parent_id = ?1 WHERE id = ?2", params![np, cid]);
            }
            if let Some(t) = tone
                && matches!(t, "strict" | "balanced" | "gentle") {
                    let _ = conn.execute("UPDATE courses SET tone = ?1 WHERE id = ?2", params![t, cid]);
                }
            if let Some(tgt) = target {
                let _ = conn.execute("UPDATE courses SET target = ?1 WHERE id = ?2", params![tgt.clamp(50, 100), cid]);
            }
            if let Some(m) = minutes {
                let _ = conn.execute("UPDATE courses SET minutes = ?1 WHERE id = ?2", params![m.clamp(5, 240), cid]);
            }
            let _ = conn.execute("UPDATE courses SET updated_at = ?1 WHERE id = ?2", params![now_iso(), cid]);
        }
        self.get_course_detail(slug).ok_or_else(|| "Course not found".into())
    }

    // ---------- Mastery Scoring Engine ----------

    #[allow(clippy::too_many_arguments)]
    pub fn record_answer(
        &self,
        slug: &str,
        unit_code: &str,
        result: &str,
        kind: &str,
        note: &str,
        gap_text: Option<&str>,
        gap_id: Option<i64>,
    ) -> Result<Value, String> {
        let (before, after, notes, mastered_before, event_id) = {
            let guard = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
            let tx = guard.unchecked_transaction().map_err(|e| e.to_string())?;
            let conn: &Connection = &tx;
            let (cid, focus_before): (i64, Option<String>) = conn
                .query_row("SELECT id, focus_unit FROM courses WHERE slug = ?1", params![slug], |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(|_| format!("Course not found: {slug}"))?;
            let (uid, before, mut interval, mut due, mut wrong_count, mut apply_ok, mut offfocus_ok, mut edge_ok, mut teach_ok): (
                i64,
                i64,
                Option<i64>,
                Option<String>,
                i64,
                bool,
                bool,
                bool,
                bool,
            ) = conn
                .query_row(
                    r#"SELECT id, score, interval_days, due_date, wrong_count, apply_ok, offfocus_ok, edge_ok, teach_ok
                       FROM units WHERE course_id = ?1 AND unit_code = ?2"#,
                    params![cid, unit_code],
                    |r| {
                        Ok((
                            r.get(0)?,
                            r.get(1)?,
                            r.get(2)?,
                            r.get(3)?,
                            r.get(4)?,
                            r.get::<_, i64>(5)? != 0,
                            r.get::<_, i64>(6)? != 0,
                            r.get::<_, i64>(7)? != 0,
                            r.get::<_, i64>(8)? != 0,
                        ))
                    },
                )
                .map_err(|_| format!("Unit {unit_code} not found"))?;

            let unit_before = json!({
                "score": before, "interval_days": interval, "due_date": due, "wrong_count": wrong_count,
                "apply_ok": apply_ok, "offfocus_ok": offfocus_ok, "edge_ok": edge_ok, "teach_ok": teach_ok,
            });
            let mut opened_gaps: Vec<i64> = Vec::new();
            let mut modified_gaps: Vec<Value> = Vec::new();
            let mut evidence_ids: Vec<i64> = Vec::new();

            let good = matches!(result, "correct" | "fast");
            let mut effective_kind = kind.to_string();
            let delta: i64 = if result == "correct" {
                10
            } else if result == "fast" {
                if effective_kind == "check" {
                    effective_kind = "apply".to_string();
                }
                20
            } else if result == "hint" {
                5
            } else if let Some(rest) = result.strip_prefix("partial:") {
                let parts: Vec<&str> = rest.split('/').collect();
                if parts.len() != 2 {
                    return Err("Invalid partial:K/N".into());
                }
                let k: i64 = parts[0].parse().map_err(|_| "Invalid K".to_string())?;
                let n: i64 = parts[1].parse().map_err(|_| "Invalid N".to_string())?;
                if !(0 < k && k < n) {
                    return Err("partial:K/N requires 0 < K < N".into());
                }
                half_up(10.0 * (k as f64) / (n as f64))
            } else if result == "wrong" {
                if effective_kind == "review" { -20 } else { -10 }
            } else if result == "tell" {
                -5
            } else {
                return Err(format!("Unknown result: {result}"));
            };

            if good && matches!(effective_kind.as_str(), "apply" | "lab" | "surprise" | "review" | "edge") {
                apply_ok = true;
            }
            if good && matches!(effective_kind.as_str(), "surprise" | "review") {
                offfocus_ok = true;
            }
            if good && effective_kind == "edge" {
                edge_ok = true;
            }
            if good && effective_kind == "teachback" {
                teach_ok = true;
            }

            let t_dt = today_date();
            let t_iso = t_dt.format("%Y-%m-%d").to_string();
            let mut notes = Vec::new();
            let needs_gap = result == "wrong" || result.starts_with("partial:");

            // Open gaps of this unit, oldest first: (id, text).
            let open_list: Vec<(i64, String)> = {
                let mut stmt = conn
                    .prepare("SELECT id, text FROM gaps WHERE course_id = ?1 AND unit_code = ?2 AND status = 'open' ORDER BY id ASC")
                    .map_err(|e| e.to_string())?;
                stmt.query_map(params![cid, unit_code], |r| Ok((r.get(0)?, r.get(1)?)))
                    .map_err(|e| e.to_string())?
                    .flatten()
                    .collect()
            };
            // The gap this answer advances (good) or resets (bad).
            let mut target_gap: Option<i64> = gap_id;
            if gap_id.is_none() {
                if good {
                    target_gap = open_list.first().map(|g| g.0);
                } else if needs_gap {
                    let supplied = gap_text.map(str::trim).filter(|s| !s.is_empty());
                    let matching = supplied
                        .and_then(|t| open_list.iter().find(|g| g.1.trim().eq_ignore_ascii_case(t)))
                        .map(|g| g.0);
                    if matching.is_some() {
                        target_gap = matching;
                    } else if supplied.is_none() && !open_list.is_empty() {
                        target_gap = open_list.first().map(|g| g.0);
                    } else {
                        let gtxt = supplied
                            .or_else(|| if !note.trim().is_empty() { Some(note.trim()) } else { None })
                            .unwrap_or("Needs deeper explanation");
                        conn.execute(
                            "INSERT INTO gaps(course_id, unit_code, text, opened_at, hits, status) VALUES (?1, ?2, ?3, ?4, 0, 'open')",
                            params![cid, unit_code, gtxt, t_iso],
                        )
                        .map_err(|e| e.to_string())?;
                        opened_gaps.push(conn.last_insert_rowid());
                        notes.push(format!("gap #{} opened", conn.last_insert_rowid()));
                    }
                }
            }

            if let Some(gid) = target_gap {
                let gap_opt: Option<(i64, String, Option<String>)> = conn
                    .query_row(
                        "SELECT hits, status, closed_at FROM gaps WHERE id = ?1 AND course_id = ?2 AND unit_code = ?3 AND status = 'open'",
                        params![gid, cid, unit_code],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()
                    .unwrap_or(None);
                if let Some((hits, gstatus, gclosed)) = gap_opt {
                    modified_gaps.push(json!({ "id": gid, "hits": hits, "status": gstatus, "closed_at": gclosed }));
                    if good {
                        let next_hits = hits + 1;
                        if next_hits >= 2 {
                            let _ = conn.execute(
                                "UPDATE gaps SET hits = ?1, status = 'closed', closed_at = ?2 WHERE id = ?3",
                                params![next_hits, t_iso, gid],
                            );
                            notes.push(format!("gap #{gid} closed"));
                        } else {
                            let _ = conn.execute("UPDATE gaps SET hits = ?1 WHERE id = ?2", params![next_hits, gid]);
                            notes.push(format!("gap #{gid}: 1 of 2"));
                        }
                    } else {
                        let _ = conn.execute("UPDATE gaps SET hits = 0 WHERE id = ?1", params![gid]);
                        notes.push(format!("gap #{gid}: reset to 0 of 2"));
                    }
                }
            }

            if result == "wrong" {
                wrong_count += 1;
                if wrong_count >= 3 {
                    notes.push("3 wrong answers: consider splitting unit".into());
                }
            }

            let open_gaps: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM gaps WHERE course_id = ?1 AND unit_code = ?2 AND status = 'open'",
                    params![cid, unit_code],
                    |r| r.get(0),
                )
                .unwrap_or(0);

            let course_target: i64 = conn
                .query_row("SELECT target FROM courses WHERE id = ?1", params![cid], |r| r.get(0))
                .unwrap_or(80);
            let mastered_before = before >= course_target && open_list.is_empty();

            let lim = unit_cap(apply_ok, offfocus_ok, edge_ok, teach_ok, open_gaps);
            let upper = if delta > 0 { lim.max(before) } else { 100 };
            let after = (before + delta).min(upper).max(0);
            if delta > 0 && before + delta > after {
                notes.push(format!("held at {after} ({})", held_label(lim).unwrap_or("")));
            }

            if effective_kind == "review" {
                if good {
                    let pos = interval.and_then(|iv| LADDER.iter().position(|&x| x == iv));
                    let next_iv = match pos {
                        Some(i) => LADDER[(i + 1).min(LADDER.len() - 1)],
                        None => LADDER[0],
                    };
                    interval = Some(next_iv);
                    let next_due = (t_dt + Duration::days(next_iv)).format("%Y-%m-%d").to_string();
                    notes.push(format!("review passed, next {next_due}"));
                    due = Some(next_due);
                } else {
                    interval = Some(1);
                    let next_due = (t_dt + Duration::days(1)).format("%Y-%m-%d").to_string();
                    notes.push(format!("review failed, next {next_due}"));
                    due = Some(next_due);
                }
            } else if interval.is_none() && after >= 60 {
                interval = Some(1);
                let next_due = (t_dt + Duration::days(1)).format("%Y-%m-%d").to_string();
                notes.push(format!("first review {next_due}"));
                due = Some(next_due);
            }

            conn.execute(
                r#"UPDATE units SET score = ?1, interval_days = ?2, due_date = ?3, wrong_count = ?4,
                                    apply_ok = ?5, offfocus_ok = ?6, edge_ok = ?7, teach_ok = ?8
                   WHERE id = ?9"#,
                params![
                    after,
                    interval,
                    due,
                    wrong_count,
                    if apply_ok { 1 } else { 0 },
                    if offfocus_ok { 1 } else { 0 },
                    if edge_ok { 1 } else { 0 },
                    if teach_ok { 1 } else { 0 },
                    uid,
                ],
            )
            .map_err(|e| e.to_string())?;
            if conn
                .execute(
                    "INSERT INTO evidence(course_id, entry, created_at) VALUES (?1, ?2, ?3)",
                    params![
                        cid,
                        format!("{t_iso} {unit_code} {before}->{after} ({effective_kind}, {result}): {note}"),
                        now_iso(),
                    ],
                )
                .is_ok()
            {
                evidence_ids.push(conn.last_insert_rowid());
            }
            let _ = conn.execute("UPDATE courses SET updated_at = ?1 WHERE id = ?2", params![now_iso(), cid]);
            let snapshot = json!({
                "unit": unit_before,
                "opened_gaps": opened_gaps,
                "gaps": modified_gaps,
                "evidence": evidence_ids,
                "focus_unit": focus_before,
            });
            conn.execute(
                "INSERT INTO score_events(course_id, unit_id, message_id, snapshot, created_at) VALUES (?1, ?2, NULL, ?3, ?4)",
                params![cid, uid, snapshot.to_string(), now_iso()],
            )
            .map_err(|e| e.to_string())?;
            let event_id = conn.last_insert_rowid();
            conn.execute(
                "DELETE FROM score_events WHERE course_id = ?1 AND id NOT IN
                   (SELECT id FROM score_events WHERE course_id = ?1 ORDER BY id DESC LIMIT ?2)",
                params![cid, MAX_SCORE_EVENTS],
            )
            .map_err(|e| e.to_string())?;
            tx.commit().map_err(|e| e.to_string())?;
            (before, after, notes, mastered_before, event_id)
        };

        let course = self.get_course_detail(slug).ok_or_else(|| "Course not found".to_string())?;
        Ok(json!({
            "unit_code": unit_code,
            "before": before,
            "after": after,
            "delta": after - before,
            "notes": notes,
            "mastered_before": mastered_before,
            "event_id": event_id,
            "course": course,
        }))
    }

    /// Links a score event to the assistant message that carries its grade.
    pub fn set_event_message(&self, event_id: i64, message_id: i64) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        conn.execute("UPDATE score_events SET message_id = ?1 WHERE id = ?2", params![message_id, event_id])
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Takes back the most recent grade of the course (see `UndoError` for refusals).
    pub fn undo_last_grade(&self, slug: &str, message_id: Option<i64>) -> Result<Value, UndoError> {
        let db_err = |e: rusqlite::Error| UndoError::Db(e.to_string());
        let undone = {
            let guard = self.conn.lock().map_err(|_| UndoError::Db("DB lock poisoned".into()))?;
            let tx = guard.unchecked_transaction().map_err(db_err)?;
            let conn: &Connection = &tx;
            let cid: i64 = conn
                .query_row("SELECT id FROM courses WHERE slug = ?1", params![slug], |r| r.get(0))
                .optional()
                .map_err(db_err)?
                .ok_or(UndoError::CourseNotFound)?;
            let (eid, uid, ev_msg, snap_txt): (i64, i64, Option<i64>, String) = conn
                .query_row(
                    "SELECT id, unit_id, message_id, snapshot FROM score_events WHERE course_id = ?1 ORDER BY id DESC LIMIT 1",
                    params![cid],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()
                .map_err(db_err)?
                .ok_or(UndoError::NothingToUndo)?;
            if let Some(m) = message_id
                && ev_msg != Some(m)
            {
                return Err(UndoError::Mismatch);
            }
            let snap: Value = serde_json::from_str(&snap_txt).unwrap_or(Value::Null);
            let unit = &snap["unit"];
            let current: Option<(String, i64)> = conn
                .query_row("SELECT unit_code, score FROM units WHERE id = ?1 AND course_id = ?2", params![uid, cid], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .optional()
                .map_err(db_err)?;
            let Some((code, score_now)) = current.filter(|_| unit.is_object()) else {
                conn.execute("DELETE FROM score_events WHERE id = ?1", params![eid]).map_err(db_err)?;
                tx.commit().map_err(db_err)?;
                return Err(UndoError::Stale);
            };
            let flag = |k: &str| i64::from(unit[k].as_bool().unwrap_or(false));
            conn.execute(
                r#"UPDATE units SET score = ?1, interval_days = ?2, due_date = ?3, wrong_count = ?4,
                                    apply_ok = ?5, offfocus_ok = ?6, edge_ok = ?7, teach_ok = ?8
                   WHERE id = ?9"#,
                params![
                    unit["score"].as_i64().unwrap_or(0),
                    unit["interval_days"].as_i64(),
                    unit["due_date"].as_str(),
                    unit["wrong_count"].as_i64().unwrap_or(0),
                    flag("apply_ok"),
                    flag("offfocus_ok"),
                    flag("edge_ok"),
                    flag("teach_ok"),
                    uid,
                ],
            )
            .map_err(db_err)?;
            for id in snap["opened_gaps"].as_array().into_iter().flatten().filter_map(Value::as_i64) {
                conn.execute("DELETE FROM gaps WHERE id = ?1 AND course_id = ?2", params![id, cid]).map_err(db_err)?;
            }
            for g in snap["gaps"].as_array().into_iter().flatten() {
                conn.execute(
                    "UPDATE gaps SET hits = ?1, status = ?2, closed_at = ?3 WHERE id = ?4 AND course_id = ?5",
                    params![
                        g["hits"].as_i64().unwrap_or(0),
                        g["status"].as_str().unwrap_or("open"),
                        g["closed_at"].as_str(),
                        g["id"].as_i64(),
                        cid
                    ],
                )
                .map_err(db_err)?;
            }
            for id in snap["evidence"].as_array().into_iter().flatten().filter_map(Value::as_i64) {
                conn.execute("DELETE FROM evidence WHERE id = ?1 AND course_id = ?2", params![id, cid]).map_err(db_err)?;
            }
            if let Some(f) = snap["focus_unit"].as_str() {
                let exists: bool = conn
                    .query_row("SELECT 1 FROM units WHERE course_id = ?1 AND unit_code = ?2", params![cid, f], |_| Ok(()))
                    .optional()
                    .map_err(db_err)?
                    .is_some();
                if exists {
                    conn.execute("UPDATE courses SET focus_unit = ?1 WHERE id = ?2", params![f, cid]).map_err(db_err)?;
                }
            }
            conn.execute("DELETE FROM score_events WHERE id = ?1", params![eid]).map_err(db_err)?;
            if let Some(mid) = ev_msg {
                let meta_txt: Option<String> = conn
                    .query_row("SELECT meta_json FROM messages WHERE id = ?1 AND course_id = ?2", params![mid, cid], |r| r.get(0))
                    .optional()
                    .map_err(db_err)?;
                if let Some(txt) = meta_txt {
                    let mut meta: Value = serde_json::from_str(&txt).unwrap_or_else(|_| json!({}));
                    if let Some(o) = meta.as_object_mut() {
                        if let Some(sc) = o.get_mut("score").and_then(Value::as_object_mut) {
                            sc.insert("undone".into(), json!(true));
                        }
                        o.remove("advance");
                        conn.execute("UPDATE messages SET meta_json = ?1 WHERE id = ?2", params![meta.to_string(), mid])
                            .map_err(db_err)?;
                    }
                }
            }
            conn.execute("UPDATE courses SET updated_at = ?1 WHERE id = ?2", params![now_iso(), cid]).map_err(db_err)?;
            tx.commit().map_err(db_err)?;
            json!({
                "unit": code,
                "score_before_undo": score_now,
                "score_after_undo": unit["score"].as_i64().unwrap_or(0),
                "message_id": ev_msg,
            })
        };
        let course = self.get_course_detail(slug).ok_or(UndoError::CourseNotFound)?;
        Ok(json!({ "undone": undone, "course": course }))
    }

    /// After an answer on `unit_code`: when it is the focus unit and just became mastered
    /// (`mastered_before` false), moves the focus on. Returns the `advance` object, or `None`
    /// when nothing advanced.
    pub fn advance_focus(&self, slug: &str, unit_code: &str, mastered_before: bool) -> Result<Option<Value>, String> {
        if mastered_before {
            return Ok(None);
        }
        let guard = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        let tx = guard.unchecked_transaction().map_err(|e| e.to_string())?;
        let (cid, target, focus): (i64, i64, Option<String>) = tx
            .query_row("SELECT id, target, focus_unit FROM courses WHERE slug = ?1", params![slug], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .map_err(|_| format!("Course not found: {slug}"))?;
        if focus.as_deref() != Some(unit_code) {
            return Ok(None);
        }
        // Walk order: modules by no, units by id; empty modules appear as a single item.
        struct Item {
            code: Option<String>,
            name: String,
            module_no: i64,
            score: i64,
        }
        let mut items: Vec<Item> = Vec::new();
        {
            let mut stmt = tx
                .prepare(
                    "SELECT m.no, m.name, u.unit_code, u.name, u.score FROM modules m
                     LEFT JOIN units u ON u.module_id = m.id WHERE m.course_id = ?1 ORDER BY m.no ASC, u.id ASC",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(params![cid], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, Option<String>>(2)?,
                        r.get::<_, Option<String>>(3)?,
                        r.get::<_, Option<i64>>(4)?,
                    ))
                })
                .map_err(|e| e.to_string())?;
            for (no, mname, code, uname, score) in rows.flatten() {
                match code {
                    Some(c) => items.push(Item { code: Some(c), name: uname.unwrap_or_default(), module_no: no, score: score.unwrap_or(0) }),
                    None => items.push(Item { code: None, name: mname, module_no: no, score: 0 }),
                }
            }
        }
        let Some(pos) = items.iter().position(|i| i.code.as_deref() == Some(unit_code)) else {
            return Ok(None);
        };
        let open_gaps: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM gaps WHERE course_id = ?1 AND unit_code = ?2 AND status = 'open'",
                params![cid, unit_code],
                |r| r.get(0),
            )
            .unwrap_or(0);
        if items[pos].score < target || open_gaps > 0 {
            return Ok(None);
        }
        let from = &items[pos];
        let module_done = items.iter().filter(|i| i.module_no == from.module_no && i.code.is_some()).all(|i| i.score >= target);
        let pending = |i: &Item| i.code.is_none() || i.score < target;
        let next = items[pos + 1..].iter().chain(items[..pos].iter()).find(|i| pending(i));
        let (mut to, mut to_name, mut split_no, mut split_name, mut course_done) = (None, None, None, None, false);
        match next {
            Some(i) if i.code.is_none() => {
                split_no = Some(i.module_no);
                split_name = Some(i.name.clone());
            }
            Some(i) => {
                to = i.code.clone();
                to_name = Some(i.name.clone());
            }
            None => course_done = true,
        }
        if let Some(code) = &to {
            tx.execute(
                "UPDATE courses SET focus_unit = ?1, updated_at = ?2 WHERE id = ?3",
                params![code, now_iso(), cid],
            )
            .map_err(|e| e.to_string())?;
        }
        let out = json!({
            "from": unit_code,
            "from_name": from.name,
            "to": to,
            "to_name": to_name,
            "module_done": module_done,
            "module_no": from.module_no,
            "course_done": course_done,
            "split_module": split_no,
            "split_module_name": split_name,
        });
        tx.commit().map_err(|e| e.to_string())?;
        Ok(Some(out))
    }

    // ---------- Chat Messages ----------

    #[allow(clippy::too_many_arguments)]
    pub fn add_message(
        &self,
        slug: &str,
        role: &str,
        content: &str,
        provider: &str,
        model: &str,
        meta: &Value,
        unit_id: Option<i64>,
    ) -> Result<Value, String> {
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        let cid: i64 = conn
            .query_row("SELECT id FROM courses WHERE slug = ?1", params![slug], |r| r.get(0))
            .map_err(|_| format!("Course not found: {slug}"))?;
        let ts = now_iso();
        let meta_json = serde_json::to_string(meta).unwrap_or_else(|_| "{}".into());
        conn.execute(
            "INSERT INTO messages(course_id, role, content, provider, model, meta_json, created_at, unit_id) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![cid, role, content, provider, model, meta_json, ts, unit_id],
        )
        .map_err(|e| e.to_string())?;
        let id = conn.last_insert_rowid();
        let _ = conn.execute("UPDATE courses SET updated_at = ?1 WHERE id = ?2", params![ts, cid]);
        let unit_code: Option<String> = unit_id.and_then(|u| {
            conn.query_row("SELECT unit_code FROM units WHERE id = ?1 AND course_id = ?2", params![u, cid], |r| r.get(0)).ok()
        });
        Ok(json!({
            "id": id,
            "role": role,
            "content": content,
            "provider": provider,
            "model": model,
            "meta_json": meta_json,
            "created_at": ts,
            "unit_id": unit_id,
            "unit_code": unit_code,
        }))
    }

    /// Changes the text of one of the learner's messages in place. Replies and grades are untouched.
    pub fn edit_message_text(&self, slug: &str, message_id: i64, text: &str) -> Result<Value, MessageError> {
        let text = text.trim();
        if text.is_empty() {
            return Err(MessageError::BadText("Message cannot be empty"));
        }
        if text.chars().count() > MAX_MESSAGE_CHARS {
            return Err(MessageError::BadText("Message is too long"));
        }
        let db_err = |e: rusqlite::Error| MessageError::Db(e.to_string());
        let conn = self.conn.lock().map_err(|_| MessageError::Db("DB lock poisoned".into()))?;
        let cid: i64 = conn
            .query_row("SELECT id FROM courses WHERE slug = ?1", params![slug], |r| r.get(0))
            .optional()
            .map_err(db_err)?
            .ok_or(MessageError::CourseNotFound)?;
        let (role, old, meta_txt): (String, String, String) = conn
            .query_row(
                "SELECT role, content, meta_json FROM messages WHERE id = ?1 AND course_id = ?2",
                params![message_id, cid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(db_err)?
            .ok_or(MessageError::MessageNotFound)?;
        if role != "user" {
            return Err(MessageError::NotUser);
        }
        let ts = now_iso();
        if old != text {
            let mut meta: Value = serde_json::from_str(&meta_txt).unwrap_or_else(|_| json!({}));
            if !meta.is_object() {
                meta = json!({});
            }
            meta["edited_at"] = json!(ts);
            conn.execute(
                "UPDATE messages SET content = ?1, meta_json = ?2 WHERE id = ?3",
                params![text, meta.to_string(), message_id],
            )
            .map_err(db_err)?;
            let _ = conn.execute("UPDATE courses SET updated_at = ?1 WHERE id = ?2", params![ts, cid]);
        }
        Ok(json!({ "id": message_id, "content": text, "changed": old != text }))
    }

    /// Withdraws the last exchange of a thread so the learner can answer again: removes this
    /// message (it must be the last one the learner sent in its thread) and the tutor's reply to
    /// it, and takes the reply's grade back when it had one. Terms the reply saved stay.
    /// Returns the removed ids, the unit of the thread and the original text.
    pub fn rewind_exchange(&self, slug: &str, message_id: i64) -> Result<Value, MessageError> {
        let db_err = |e: rusqlite::Error| MessageError::Db(e.to_string());
        let (cid, text, unit_id, reply) = {
            let conn = self.conn.lock().map_err(|_| MessageError::Db("DB lock poisoned".into()))?;
            let cid: i64 = conn
                .query_row("SELECT id FROM courses WHERE slug = ?1", params![slug], |r| r.get(0))
                .optional()
                .map_err(db_err)?
                .ok_or(MessageError::CourseNotFound)?;
            let (role, text, unit_id): (String, String, Option<i64>) = conn
                .query_row(
                    "SELECT role, content, unit_id FROM messages WHERE id = ?1 AND course_id = ?2",
                    params![message_id, cid],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()
                .map_err(db_err)?
                .ok_or(MessageError::MessageNotFound)?;
            if role != "user" {
                return Err(MessageError::NotUser);
            }
            let mut stmt = conn
                .prepare("SELECT id, role, meta_json FROM messages WHERE course_id = ?1 AND id > ?2 AND unit_id IS ?3 ORDER BY id")
                .map_err(db_err)?;
            let later: Vec<(i64, String, String)> = stmt
                .query_map(params![cid, message_id, unit_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .map_err(db_err)?
                .flatten()
                .collect();
            if later.len() > 1 || later.first().is_some_and(|(_, r, _)| r != "assistant") {
                return Err(MessageError::NotLatest);
            }
            (cid, text, unit_id, later.into_iter().next())
        };

        let mut removed = vec![message_id];
        let mut undone = false;
        if let Some((reply_id, _, meta_txt)) = &reply {
            removed.push(*reply_id);
            let meta: Value = serde_json::from_str(meta_txt).unwrap_or(Value::Null);
            let graded = meta["score"].is_object() && meta["score"]["undone"].as_bool() != Some(true);
            if graded {
                match self.undo_last_grade(slug, Some(*reply_id)) {
                    Ok(_) => undone = true,
                    Err(UndoError::Mismatch) => return Err(MessageError::GradeLocked),
                    // The grade's unit or event is already gone: nothing left to take back.
                    Err(UndoError::Stale | UndoError::NothingToUndo) => {}
                    Err(UndoError::CourseNotFound) => return Err(MessageError::CourseNotFound),
                    Err(UndoError::Db(e)) => return Err(MessageError::Db(e)),
                }
            }
        }
        {
            let conn = self.conn.lock().map_err(|_| MessageError::Db("DB lock poisoned".into()))?;
            for id in &removed {
                conn.execute("DELETE FROM messages WHERE id = ?1 AND course_id = ?2", params![id, cid]).map_err(db_err)?;
            }
            let _ = conn.execute("UPDATE courses SET updated_at = ?1 WHERE id = ?2", params![now_iso(), cid]);
        }
        Ok(json!({ "removed": removed, "undone": undone, "unit_id": unit_id, "text": text }))
    }

    pub fn clear_messages(&self, slug: &str, scope: ClearScope) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        if let Ok(cid) = conn.query_row("SELECT id FROM courses WHERE slug = ?1", params![slug], |r| r.get::<_, i64>(0)) {
            let _ = match scope {
                ClearScope::All => conn.execute("DELETE FROM messages WHERE course_id = ?1", params![cid]),
                ClearScope::Unit(u) => {
                    conn.execute("DELETE FROM messages WHERE course_id = ?1 AND unit_id = ?2", params![cid, u])
                }
                ClearScope::Orphans => conn.execute(
                    "DELETE FROM messages WHERE course_id = ?1 AND (unit_id IS NULL OR unit_id NOT IN (SELECT id FROM units WHERE course_id = ?1))",
                    params![cid],
                ),
            };
        }
        Ok(())
    }

    // ---------- Habits & Pomodoro ----------

    pub fn list_habits(&self) -> Vec<Value> {
        let Ok(conn) = self.conn.lock() else { return vec![] };
        let t = today_date();
        let t_iso = t.format("%Y-%m-%d").to_string();
        let last7: Vec<NaiveDate> = (0..7).rev().map(|i| t - Duration::days(i)).collect();

        let mut logs_by_habit: HashMap<i64, HashSet<String>> = HashMap::new();
        if let Ok(mut stmt) = conn.prepare("SELECT habit_id, log_date FROM habit_logs")
            && let Ok(rows) = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))) {
                for (hid, d) in rows.flatten() {
                    logs_by_habit.entry(hid).or_default().insert(d);
                }
            }

        let mut out = Vec::new();
        if let Ok(mut stmt) = conn.prepare("SELECT id, title, color, created_at FROM habits ORDER BY id ASC")
            && let Ok(rows) = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            }) {
                for (id, title, color, created_at) in rows.flatten() {
                    let dates = logs_by_habit.get(&id);
                    let has_date = |iso: &str| dates.map(|s| s.contains(iso)).unwrap_or(false);
                    let completed_today = has_date(&t_iso);
                    let mut streak = 0i64;
                    let mut cursor = if completed_today { t } else { t - Duration::days(1) };
                    while has_date(&cursor.format("%Y-%m-%d").to_string()) {
                        streak += 1;
                        cursor -= Duration::days(1);
                    }
                    let days_json: Vec<Value> = last7
                        .iter()
                        .map(|d| {
                            let iso = d.format("%Y-%m-%d").to_string();
                            let lbl = d.format("%a").to_string().chars().next().unwrap_or('D').to_string();
                            json!({ "date": iso, "label": lbl, "done": has_date(&iso) })
                        })
                        .collect();
                    out.push(json!({
                        "id": id,
                        "title": title,
                        "color": color,
                        "created_at": created_at,
                        "completed_today": completed_today,
                        "streak": streak,
                        "total_days": dates.map(|s| s.len()).unwrap_or(0),
                        "last_7_days": days_json,
                    }));
                }
            }
        out
    }

    pub fn create_habit(&self, title: &str, color: &str) -> Result<Value, String> {
        if title.trim().is_empty() {
            return Err("Habit title is required".into());
        }
        {
            let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
            conn.execute(
                "INSERT INTO habits(title, color, created_at) VALUES (?1, ?2, ?3)",
                params![title.trim(), if color.trim().is_empty() { "#7C3AED" } else { color.trim() }, now_iso()],
            )
            .map_err(|e| e.to_string())?;
        }
        Ok(json!({ "habits": self.list_habits() }))
    }

    pub fn toggle_habit(&self, habit_id: i64, date_opt: Option<&str>) -> Result<Value, String> {
        let d_iso = date_opt.map(|s| s.to_string()).unwrap_or_else(today_iso);
        {
            let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
            let existing: Option<i64> = conn
                .query_row(
                    "SELECT id FROM habit_logs WHERE habit_id = ?1 AND log_date = ?2",
                    params![habit_id, d_iso],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| e.to_string())?;
            if let Some(lid) = existing {
                conn.execute("DELETE FROM habit_logs WHERE id = ?1", params![lid])
                    .map_err(|e| e.to_string())?;
            } else {
                conn.execute(
                    "INSERT INTO habit_logs(habit_id, log_date) VALUES (?1, ?2)",
                    params![habit_id, d_iso],
                )
                .map_err(|e| e.to_string())?;
            }
        }
        Ok(json!({ "habits": self.list_habits() }))
    }

    pub fn delete_habit(&self, habit_id: i64) -> Result<Value, String> {
        {
            let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
            conn.execute("DELETE FROM habits WHERE id = ?1", params![habit_id])
                .map_err(|e| e.to_string())?;
        }
        Ok(json!({ "habits": self.list_habits() }))
    }

    pub fn log_pomodoro(&self, mode: &str, duration_minutes: i64, course_slug: &str) -> Result<Value, String> {
        let mode = if matches!(mode, "sprint" | "focus" | "deep") { mode } else { "focus" };
        {
            let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
            conn.execute(
                "INSERT INTO pomodoro_sessions(course_slug, mode, duration_minutes, completed_at) VALUES (?1, ?2, ?3, ?4)",
                params![course_slug, mode, duration_minutes.max(1), now_iso()],
            )
            .map_err(|e| e.to_string())?;
        }
        Ok(self.get_pomodoro_stats())
    }

    pub fn get_pomodoro_stats(&self) -> Value {
        let Ok(conn) = self.conn.lock() else {
            return json!({"today_count": 0, "today_minutes": 0, "total_count": 0, "total_minutes": 0});
        };
        let prefix = format!("{}%", today_iso());
        let (tc, tm): (i64, i64) = conn
            .query_row(
                "SELECT COUNT(*), COALESCE(SUM(duration_minutes), 0) FROM pomodoro_sessions WHERE mode IN ('sprint', 'focus', 'deep') AND completed_at LIKE ?1",
                params![prefix],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap_or((0, 0));
        let (all_c, all_m): (i64, i64) = conn
            .query_row(
                "SELECT COUNT(*), COALESCE(SUM(duration_minutes), 0) FROM pomodoro_sessions WHERE mode IN ('sprint', 'focus', 'deep')",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap_or((0, 0));
        json!({
            "today_count": tc,
            "today_minutes": tm,
            "total_count": all_c,
            "total_minutes": all_m,
        })
    }

    // ---------- Export & activity ----------

    /// Anki export rows: (terms as (term, meaning), open gaps as (unit_code, unit_name, text)).
    #[allow(clippy::type_complexity)]
    pub fn export_rows(&self, slug: &str) -> Option<(Vec<(String, String)>, Vec<(String, String, String)>)> {
        let conn = self.conn.lock().ok()?;
        let cid: i64 = conn
            .query_row("SELECT id FROM courses WHERE slug = ?1", params![slug], |r| r.get(0))
            .optional()
            .ok()??;
        let mut terms = Vec::new();
        if let Ok(mut stmt) = conn.prepare("SELECT term, meaning FROM terms WHERE course_id = ?1 ORDER BY id ASC")
            && let Ok(rows) = stmt.query_map(params![cid], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))) {
                terms.extend(rows.flatten());
            }
        let mut gaps = Vec::new();
        if let Ok(mut stmt) = conn.prepare(
            "SELECT g.unit_code, COALESCE(u.name, ''), g.text FROM gaps g \
             LEFT JOIN units u ON u.course_id = g.course_id AND u.unit_code = g.unit_code \
             WHERE g.course_id = ?1 AND g.status = 'open' ORDER BY g.id ASC",
        )
            && let Ok(rows) = stmt.query_map(params![cid], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))
            }) {
                gaps.extend(rows.flatten());
            }
        Some((terms, gaps))
    }

    /// Per-day activity for the last `days` days (clamped 7..=730), oldest first, zeros included.
    pub fn get_activity(&self, days: i64) -> Value {
        let days = days.clamp(7, 730);
        let today = today_date();
        let start = today - Duration::days(days - 1);
        let start_iso = start.format("%Y-%m-%d").to_string();
        let mut raw: HashMap<String, [i64; 4]> = HashMap::new(); // focus_min, habits, answers, sessions
        if let Ok(conn) = self.conn.lock() {
            let mut run = |sql: &str, slot: usize, with_minutes: bool| {
                if let Ok(mut stmt) = conn.prepare(sql)
                    && let Ok(rows) = stmt.query_map(params![start_iso], |r| {
                        Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?))
                    }) {
                        for (d, n, m) in rows.flatten() {
                            let e = raw.entry(d).or_default();
                            e[slot] += n;
                            if with_minutes {
                                e[0] += m;
                            }
                        }
                    }
            };
            run(
                "SELECT substr(completed_at,1,10) d, COUNT(*), COALESCE(SUM(duration_minutes),0) FROM pomodoro_sessions \
                 WHERE mode IN ('sprint','focus','deep') AND substr(completed_at,1,10) >= ?1 GROUP BY d",
                3,
                true,
            );
            run(
                "SELECT log_date, COUNT(*), 0 FROM habit_logs WHERE log_date >= ?1 GROUP BY log_date",
                1,
                false,
            );
            run(
                "SELECT substr(created_at,1,10) d, COUNT(*), 0 FROM evidence \
                 WHERE entry NOT LIKE '%course created' AND substr(created_at,1,10) >= ?1 GROUP BY d",
                2,
                false,
            );
        }
        build_activity(days, today, &raw)
    }

    // ---------- Dashboard ----------

    pub fn get_dashboard(&self) -> Value {
        let courses = self.list_courses();
        let habits = self.list_habits();
        let pomodoro = self.get_pomodoro_stats();

        let is_container = |c: &Value| c["is_container"].as_bool().unwrap_or(false);
        let learnable: Vec<&Value> = courses.iter().filter(|c| !is_container(c)).collect();
        let active_courses = learnable.len();
        let overall_mastery = if active_courses > 0 {
            let sum: f64 = learnable.iter().map(|c| c["overall"].as_f64().unwrap_or(0.0)).sum();
            half_up(sum / active_courses as f64)
        } else {
            0
        };
        let mastered_courses = learnable
            .iter()
            .filter(|c| c["overall"].as_i64().unwrap_or(0) >= c["target"].as_i64().unwrap_or(80))
            .count();
        let reviews_due: i64 = courses.iter().map(|c| c["due_count"].as_i64().unwrap_or(0)).sum();
        let open_gaps: i64 = courses.iter().map(|c| c["open_gap_count"].as_i64().unwrap_or(0)).sum();
        let terms_learned: usize = courses
            .iter()
            .map(|c| c["terms"].as_array().map(|a| a.len()).unwrap_or(0))
            .sum();

        json!({
            "stats": {
                "overall_mastery": overall_mastery,
                "active_courses": active_courses,
                "mastered_courses": mastered_courses,
                "reviews_due": reviews_due,
                "open_gaps": open_gaps,
                "terms_learned": terms_learned,
            },
            "courses": courses,
            "habits": habits,
            "pomodoro": pomodoro,
        })
    }
}

/// Builds the activity JSON from per-date `[focus_minutes, habits, answers, sessions]` counters.
pub fn build_activity(days: i64, today: NaiveDate, raw: &HashMap<String, [i64; 4]>) -> Value {
    let mut out = Vec::new();
    let mut totals = Vec::new();
    for i in (0..days).rev() {
        let d = today - Duration::days(i);
        let iso = d.format("%Y-%m-%d").to_string();
        let c = raw.get(&iso).copied().unwrap_or([0; 4]);
        let total = c[1] + c[2] + c[3];
        totals.push(total);
        out.push(json!({
            "date": iso, "focus_minutes": c[0], "habits": c[1], "answers": c[2], "total": total,
        }));
    }
    let active_days = totals.iter().filter(|t| **t > 0).count();
    let mut idx = totals.len();
    if idx > 0 && totals[idx - 1] == 0 {
        idx -= 1;
    }
    let mut streak = 0;
    while idx > 0 && totals[idx - 1] > 0 {
        streak += 1;
        idx -= 1;
    }
    json!({ "days": out, "streak": streak, "active_days": active_days })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_db() -> AristotleDB {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let p = std::env::temp_dir().join(format!(
            "aristotle_rust_test_{}_{}_{}.db",
            std::process::id(),
            SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        AristotleDB::open(Some(p)).unwrap()
    }

    fn seed_empty(db: &AristotleDB) -> String {
        db.create_course("Draft Topic", "", 80, "balanced", 45, None, &[]).unwrap()["slug"].as_str().unwrap().to_string()
    }

    fn qs(n: usize) -> Value {
        json!((0..n).map(|i| json!({ "id": i + 1, "module_no": 0, "question": format!("q{i}") })).collect::<Vec<_>>())
    }

    fn one_module() -> Vec<ModuleSeed> {
        vec![ModuleSeed { name: "M".into(), diag: Some(10), units: vec![UnitSeed { name: "U".into(), score: None }] }]
    }

    #[test]
    fn draft_upsert_and_get() {
        let db = temp_db();
        let slug = seed_empty(&db);
        assert_eq!(db.get_diag_draft(&slug).unwrap(), None);
        db.save_diag_draft(&slug, "topic", &qs(3)).unwrap();
        let d = db.get_diag_draft(&slug).unwrap().unwrap();
        assert_eq!(d["mode"], "topic");
        assert_eq!(d["total"], 3);
        assert_eq!(d["answered"], 0);
        assert_eq!(d["idx"], 0);
        assert_eq!(d["answers"][0], json!({ "answer": "", "skipped": true }));
        db.save_diag_draft(&slug, "topic", &qs(2)).unwrap();
        assert_eq!(db.get_diag_draft(&slug).unwrap().unwrap()["total"], 2);
        assert!(matches!(db.get_diag_draft("nope"), Err(DraftError::NotFound(_))));
    }

    #[test]
    fn draft_update_validates_length_and_clamps() {
        let db = temp_db();
        let slug = seed_empty(&db);
        assert!(matches!(db.update_diag_draft(&slug, &json!([]), 0), Err(DraftError::NotFound(_))));
        db.save_diag_draft(&slug, "topic", &qs(2)).unwrap();
        assert!(matches!(db.update_diag_draft(&slug, &json!([{"answer":"a","skipped":false}]), 0), Err(DraftError::Invalid(_))));
        let long = "x".repeat(5000);
        let a = json!([{"answer": long, "skipped": false}, {"answer": "", "skipped": true}]);
        assert_eq!(db.update_diag_draft(&slug, &a, 99).unwrap(), (1, 2));
        let d = db.get_diag_draft(&slug).unwrap().unwrap();
        assert_eq!(d["idx"], 1);
        assert_eq!(d["answers"][0]["answer"].as_str().unwrap().chars().count(), 4000);
    }

    #[test]
    fn draft_answered_count() {
        let db = temp_db();
        let slug = seed_empty(&db);
        db.save_diag_draft(&slug, "topic", &qs(4)).unwrap();
        let a = json!([
            {"answer":"yes","skipped":false},
            {"answer":"   ","skipped":false},
            {"answer":"typed","skipped":true},
            {"answer":"ok","skipped":false}
        ]);
        assert_eq!(db.update_diag_draft(&slug, &a, 2).unwrap(), (2, 4));
        assert_eq!(db.get_diag_draft(&slug).unwrap().unwrap()["answered"], 2);
    }

    #[test]
    fn draft_removed_on_course_delete_and_explicit_delete() {
        let db = temp_db();
        let slug = seed_empty(&db);
        db.save_diag_draft(&slug, "topic", &qs(1)).unwrap();
        assert!(db.delete_diag_draft(&slug).unwrap());
        assert!(db.delete_diag_draft(&slug).unwrap());
        assert_eq!(db.get_diag_draft(&slug).unwrap(), None);
        assert!(!db.delete_diag_draft("nope").unwrap());
        db.save_diag_draft(&slug, "topic", &qs(1)).unwrap();
        assert!(db.delete_course(&slug).unwrap());
        let n: i64 = db.conn.lock().unwrap().query_row("SELECT COUNT(*) FROM diagnostic_drafts", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0);
    }

    #[test]
    fn draft_removed_by_add_outline_and_stale_mode() {
        let db = temp_db();
        let slug = seed_empty(&db);
        db.save_diag_draft(&slug, "topic", &qs(1)).unwrap();
        db.add_outline(&slug, &one_module(), &[]).unwrap();
        let n: i64 = db.conn.lock().unwrap().query_row("SELECT COUNT(*) FROM diagnostic_drafts", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0);
        // stale: topic draft on a course with modules
        db.save_diag_draft(&slug, "topic", &qs(1)).unwrap();
        assert_eq!(db.get_diag_draft(&slug).unwrap(), None);
    }

    #[test]
    fn diag_progress_in_detail_and_list() {
        let db = temp_db();
        let slug = seed_empty(&db);
        assert!(db.get_course_detail(&slug).unwrap()["diag_progress"].is_null());
        db.save_diag_draft(&slug, "topic", &qs(3)).unwrap();
        db.update_diag_draft(&slug, &json!([{"answer":"a","skipped":false},{"answer":"","skipped":true},{"answer":"","skipped":true}]), 0).unwrap();
        let want = json!({ "answered": 1, "total": 3, "mode": "topic" });
        assert_eq!(db.get_course_detail(&slug).unwrap()["diag_progress"], want);
        let list = db.list_courses();
        assert_eq!(list[0]["diag_progress"], want);
    }

    #[test]
    fn test_scoring_caps_and_gaps() {
        let db = temp_db();
        let c = db
            .create_course(
                "Rust Async",
                "Backend",
                80,
                "balanced",
                45,
                None,
                &[ModuleSeed {
                    name: "Futures".into(),
                    diag: Some(50),
                    units: vec![UnitSeed {
                        name: "Poll & Waker".into(),
                        score: Some(50),
                    }],
                }],
            )
            .unwrap();
        let slug = c["slug"].as_str().unwrap();

        let r1 = db.record_answer(slug, "1.1", "correct", "check", "ok", None, None).unwrap();
        assert_eq!(r1["after"].as_i64().unwrap(), 59);

        let r2 = db.record_answer(slug, "1.1", "correct", "apply", "applied", None, None).unwrap();
        assert_eq!(r2["after"].as_i64().unwrap(), 69);

        let r3 = db
            .record_answer(slug, "1.1", "wrong", "check", "missed", Some("Confused Pin"), None)
            .unwrap();
        assert_eq!(r3["after"].as_i64().unwrap(), 59);
        assert_eq!(r3["course"]["open_gap_count"].as_i64().unwrap(), 1);
    }

    fn one_unit_course(db: &AristotleDB, score: i64) -> String {
        let c = db
            .create_course(
                "Gap Test", "", 80, "balanced", 45, None,
                &[ModuleSeed {
                    name: "M".into(),
                    diag: Some(score),
                    units: vec![UnitSeed { name: "U".into(), score: Some(score) }],
                }],
            )
            .unwrap();
        c["slug"].as_str().unwrap().to_string()
    }

    #[test]
    fn test_gap_closes_without_gap_id() {
        let db = temp_db();
        let slug = one_unit_course(&db, 75);
        // Unlock apply + off-focus so only the gap can hold the cap at 79.
        let r = db.record_answer(&slug, "1.1", "correct", "surprise", "", None, None).unwrap();
        assert_eq!(r["after"].as_i64().unwrap(), 85);
        let r = db.record_answer(&slug, "1.1", "wrong", "check", "missed", Some("Confused Pin"), None).unwrap();
        assert_eq!(r["after"].as_i64().unwrap(), 75);
        assert_eq!(r["course"]["open_gap_count"].as_i64().unwrap(), 1);
        let r = db.record_answer(&slug, "1.1", "correct", "check", "", None, None).unwrap();
        assert_eq!(r["after"].as_i64().unwrap(), 79, "held by open gap");
        assert_eq!(r["course"]["open_gap_count"].as_i64().unwrap(), 1);
        let r = db.record_answer(&slug, "1.1", "correct", "check", "", None, None).unwrap();
        assert_eq!(r["course"]["open_gap_count"].as_i64().unwrap(), 0, "gap closed");
        assert_eq!(r["after"].as_i64().unwrap(), 89);
    }

    #[test]
    fn test_repeated_wrong_no_duplicate_gaps() {
        let db = temp_db();
        let slug = one_unit_course(&db, 50);
        db.record_answer(&slug, "1.1", "wrong", "check", "n1", Some("Confused Pin"), None).unwrap();
        db.record_answer(&slug, "1.1", "wrong", "check", "n2", None, None).unwrap();
        db.record_answer(&slug, "1.1", "wrong", "check", "n3", Some("confused pin"), None).unwrap();
        let r = db.record_answer(&slug, "1.1", "partial:1/2", "check", "n4", Some(""), None).unwrap();
        assert_eq!(r["course"]["gaps"].as_array().unwrap().len(), 1);
        // A distinct gap text does open a second gap.
        let r = db.record_answer(&slug, "1.1", "wrong", "check", "n5", Some("Other gap"), None).unwrap();
        assert_eq!(r["course"]["gaps"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn test_wrong_resets_hits() {
        let db = temp_db();
        let slug = one_unit_course(&db, 50);
        db.record_answer(&slug, "1.1", "wrong", "check", "", Some("g"), None).unwrap();
        let r = db.record_answer(&slug, "1.1", "correct", "check", "", None, None).unwrap();
        assert_eq!(r["course"]["gaps"][0]["hits"].as_i64().unwrap(), 1);
        let r = db.record_answer(&slug, "1.1", "wrong", "check", "", None, None).unwrap();
        assert_eq!(r["course"]["gaps"][0]["hits"].as_i64().unwrap(), 0);
        assert_eq!(r["course"]["gaps"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn test_slugify_unicode() {
        assert_eq!(slugify("Rust Async!"), "rust-async");
        assert_eq!(slugify("Квантовая Механика"), "квантовая-механика");
        assert_eq!(slugify("  !!! "), "course");
        let db = temp_db();
        let a = db.create_course("Алгебра", "", 80, "balanced", 45, None, &[]).unwrap();
        let b = db.create_course("Геометрия", "", 80, "balanced", 45, None, &[]).unwrap();
        assert_eq!(a["slug"].as_str().unwrap(), "алгебра");
        assert_eq!(b["slug"].as_str().unwrap(), "геометрия");
    }

    #[test]
    fn test_import_not_repeated_after_delete() {
        let db = temp_db();
        let dir = std::env::temp_dir().join(format!(
            "aristotle_import_{}",
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("legacy-one.json"),
            r#"{"topic":"Legacy","modules":[{"no":1,"name":"M","units":[{"id":"1.1","name":"U"}]}]}"#,
        )
        .unwrap();
        assert_eq!(db.import_legacy_json_dir(Some(&dir)), vec!["legacy-one".to_string()]);
        assert!(db.delete_course("legacy-one").unwrap());
        assert!(db.import_legacy_json_dir(Some(&dir)).is_empty());
        assert!(db.get_course_detail("legacy-one").is_none());
    }

    #[test]
    fn test_list_courses_message_count() {
        let db = temp_db();
        let slug = one_unit_course(&db, 50);
        db.add_message(&slug, "user", "hi", "", "", &json!({}), None).unwrap();
        db.add_message(&slug, "assistant", "yo", "p", "m", &json!({}), None).unwrap();
        let list = db.list_courses();
        assert_eq!(list[0]["message_count"].as_i64().unwrap(), 2);
        assert!(list[0].get("messages").is_none());
        assert_eq!(db.get_course_detail(&slug).unwrap()["messages"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn test_pomodoro_modes() {
        let db = temp_db();
        db.log_pomodoro("sprint", 15, "").unwrap();
        db.log_pomodoro("deep", 50, "").unwrap();
        let s = db.log_pomodoro("bogus", 25, "").unwrap();
        assert_eq!(s["total_count"].as_i64().unwrap(), 3);
        assert_eq!(s["total_minutes"].as_i64().unwrap(), 90);
    }

    #[test]
    fn test_habits_and_pomodoro() {
        let db = temp_db();
        let habits = db.list_habits();
        assert!(habits.len() >= 3);
        let hid = habits[0]["id"].as_i64().unwrap();
        let res = db.toggle_habit(hid, None).unwrap();
        let first = &res["habits"].as_array().unwrap()[0];
        assert!(first["completed_today"].as_bool().unwrap());
        assert_eq!(first["streak"].as_i64().unwrap(), 1);

        let pomo = db.log_pomodoro("focus", 25, "rust-async").unwrap();
        assert_eq!(pomo["today_count"].as_i64().unwrap(), 1);
        assert_eq!(pomo["today_minutes"].as_i64().unwrap(), 25);
    }

    #[test]
    fn test_build_activity_streak() {
        let today = NaiveDate::from_ymd_opt(2026, 3, 10).unwrap();
        let mut raw = HashMap::new();
        raw.insert("2026-03-09".to_string(), [25, 1, 2, 1]);
        raw.insert("2026-03-08".to_string(), [0, 1, 0, 0]);
        raw.insert("2026-03-05".to_string(), [0, 0, 1, 0]);
        let v = build_activity(7, today, &raw);
        let days = v["days"].as_array().unwrap();
        assert_eq!(days.len(), 7);
        assert_eq!(days[0]["date"], "2026-03-04");
        assert_eq!(days[6]["date"], "2026-03-10");
        assert_eq!(days[5]["total"], 4);
        assert_eq!(days[5]["focus_minutes"], 25);
        assert_eq!(v["streak"], 2);
        assert_eq!(v["active_days"], 3);
    }

    #[test]
    fn test_activity_and_export_db() {
        let db = temp_db();
        let c = db
            .create_course("T", "", 80, "balanced", 45, None, &[ModuleSeed {
                name: "M".into(),
                diag: Some(50),
                units: vec![UnitSeed { name: "U".into(), score: Some(50) }],
            }])
            .unwrap();
        let slug = c["slug"].as_str().unwrap();
        db.add_term(slug, "a, b", "смысл").unwrap();
        db.record_answer(slug, "1.1", "wrong", "check", "missed", Some("gap!"), None).unwrap();
        let (terms, gaps) = db.export_rows(slug).unwrap();
        assert_eq!(terms.len(), 1);
        assert_eq!(gaps.len(), 1);
        assert_eq!(gaps[0].1, "U");
        assert!(db.export_rows("nope").is_none());
        db.log_pomodoro("focus", 25, slug).unwrap();
        let a = db.get_activity(7);
        assert_eq!(a["days"].as_array().unwrap().len(), 7);
        assert!(a["streak"].as_i64().unwrap() >= 1);
    }

    fn mk(db: &AristotleDB, topic: &str, parent: Option<i64>, score: Option<i64>) -> Value {
        let mods: Vec<ModuleSeed> = score
            .map(|sc| {
                vec![ModuleSeed {
                    name: "M".into(),
                    diag: Some(sc),
                    units: vec![UnitSeed { name: "U".into(), score: Some(sc) }],
                }]
            })
            .unwrap_or_default();
        db.create_course_in(topic, "", 80, "balanced", 45, None, parent, &mods)
            .unwrap()
    }

    #[test]
    fn test_hierarchy_fields_and_rollup() {
        let db = temp_db();
        let root = mk(&db, "Root", None, None);
        let rid = root["id"].as_i64().unwrap();
        let a = mk(&db, "Kid A", Some(rid), Some(40));
        let b = mk(&db, "Kid B", Some(rid), Some(80));
        let aid = a["id"].as_i64().unwrap();
        let grand = mk(&db, "Grand", Some(aid), Some(60));
        assert_eq!(grand["depth"], 2);
        assert_eq!(grand["parent_slug"], "kid-a");
        assert_eq!(grand["path"], json!([{"slug":"root","topic":"Root"},{"slug":"kid-a","topic":"Kid A"}]));
        assert_eq!(grand["rollup"], grand["overall"]);
        let root = db.get_course_detail("root").unwrap();
        assert_eq!(root["depth"], 0);
        assert_eq!(root["path"], json!([]));
        assert_eq!(root["child_count"], 2);
        assert_eq!(root["is_container"], true);
        assert_eq!(root["overall"], 0);
        // (40 + 60 + 80) / 3 = 60
        assert_eq!(root["rollup"], 60);
        let kids = root["children"].as_array().unwrap();
        assert_eq!(kids[0]["slug"], "kid-a");
        assert_eq!(kids[0]["overall"], 40);
        assert_eq!(kids[0]["rollup"], 50);
        assert_eq!(kids[0]["child_count"], 1);
        assert_eq!(kids[1]["slug"], b["slug"]);
        assert_eq!(kids[1]["rollup"], 80);
        assert_eq!(kids[1]["target"], 80);
        // list_courses agrees
        let l = db.list_courses();
        let lr = l.iter().find(|c| c["slug"] == "root").unwrap();
        assert_eq!(lr["rollup"], 60);
    }

    #[test]
    fn test_parent_cycles_detach_and_delete() {
        let db = temp_db();
        let r = mk(&db, "Root", None, Some(50));
        let a = mk(&db, "Kid", r["id"].as_i64(), Some(50));
        let _g = mk(&db, "Grand", a["id"].as_i64(), Some(50));
        let set = |slug: &str, p: &str| db.update_course_settings(slug, None, None, None, Some(p));
        assert!(set("root", "root").unwrap_err().contains("own parent"));
        assert!(set("root", "grand").unwrap_err().contains("descendants"));
        assert!(set("root", "nope").unwrap_err().contains("not found"));
        let d = set("grand", "").unwrap();
        assert!(d["parent_id"].is_null());
        assert_eq!(d["depth"], 0);
        let moved = set("grand", "root").unwrap();
        assert_eq!(moved["parent_slug"], "root");
        db.delete_course("root").unwrap();
        for s in ["kid", "grand"] {
            let c = db.get_course_detail(s).unwrap();
            assert!(c["parent_id"].is_null());
            assert_eq!(c["depth"], 0);
        }
    }

    #[test]
    fn test_dashboard_excludes_containers_and_has_no_categories() {
        let db = temp_db();
        let r = mk(&db, "Folder", None, None);
        assert_eq!(db.course_id_by_slug("folder"), r["id"].as_i64());
        assert!(db.course_id_by_slug("nope").is_none());
        assert!(r.get("category").is_none());
        mk(&db, "Leaf", r["id"].as_i64(), Some(100));
        let d = db.get_dashboard();
        assert_eq!(d["stats"]["active_courses"], 1);
        assert_eq!(d["stats"]["overall_mastery"], 100);
        assert_eq!(d["stats"]["mastered_courses"], 1);
        assert!(d.get("categories").is_none());
        assert_eq!(d["courses"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn test_migration_adds_parent_id() {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let p = std::env::temp_dir().join(format!("aristotle_mig_{}_{nanos}.db", std::process::id()));
        {
            let c = Connection::open(&p).unwrap();
            c.execute_batch(
                "CREATE TABLE goals (id INTEGER PRIMARY KEY AUTOINCREMENT, title TEXT NOT NULL, description TEXT DEFAULT '', target_date TEXT DEFAULT '', status TEXT DEFAULT 'active', created_at TEXT NOT NULL);
                 CREATE TABLE courses (id INTEGER PRIMARY KEY AUTOINCREMENT, slug TEXT UNIQUE NOT NULL, topic TEXT NOT NULL, category TEXT DEFAULT 'General', language TEXT DEFAULT 'English', goal TEXT DEFAULT '', goal_id INTEGER REFERENCES goals(id) ON DELETE SET NULL, target INTEGER DEFAULT 80, tone TEXT DEFAULT 'balanced', minutes INTEGER DEFAULT 45, focus_unit TEXT DEFAULT NULL, status TEXT DEFAULT 'active', created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
                 INSERT INTO courses(slug, topic, created_at, updated_at) VALUES ('old', 'Old', 'x', 'x');",
            )
            .unwrap();
        }
        let db = AristotleDB::open(Some(p.clone())).unwrap();
        let c = db.get_course_detail("old").unwrap();
        assert!(c["parent_id"].is_null());
        assert_eq!(c["depth"], 0);
        let child = mk(&db, "New", c["id"].as_i64(), Some(10));
        assert_eq!(child["parent_slug"], "old");
        drop(db);
        // reopening is a no-op
        AristotleDB::open(Some(p)).unwrap();
    }

    #[test]
    fn test_migration_drops_category_column() {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let p = std::env::temp_dir().join(format!("aristotle_migcat_{}_{nanos}.db", std::process::id()));
        {
            let c = Connection::open(&p).unwrap();
            c.execute_batch(
                "CREATE TABLE goals (id INTEGER PRIMARY KEY AUTOINCREMENT, title TEXT NOT NULL, description TEXT DEFAULT '', target_date TEXT DEFAULT '', status TEXT DEFAULT 'active', created_at TEXT NOT NULL);
                 CREATE TABLE courses (id INTEGER PRIMARY KEY AUTOINCREMENT, slug TEXT UNIQUE NOT NULL, topic TEXT NOT NULL, category TEXT DEFAULT 'General', language TEXT DEFAULT 'English', goal TEXT DEFAULT '', goal_id INTEGER REFERENCES goals(id) ON DELETE SET NULL, parent_id INTEGER REFERENCES courses(id) ON DELETE SET NULL, target INTEGER DEFAULT 80, tone TEXT DEFAULT 'balanced', minutes INTEGER DEFAULT 45, focus_unit TEXT DEFAULT NULL, status TEXT DEFAULT 'active', created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
                 INSERT INTO courses(slug, topic, category, language, goal, target, tone, minutes, created_at, updated_at) VALUES ('old', 'Old', 'Legacy', 'French', 'g', 90, 'strict', 30, 'x', 'x');",
            )
            .unwrap();
        }
        let has_cat = |p: &PathBuf| {
            let c = Connection::open(p).unwrap();
            let mut st = c.prepare("PRAGMA table_info(courses)").unwrap();
            let v: Vec<String> = st.query_map([], |r| r.get::<_, String>(1)).unwrap().flatten().collect();
            v.iter().any(|n| n == "category")
        };
        assert!(has_cat(&p));
        let db = AristotleDB::open(Some(p.clone())).unwrap();
        assert!(!has_cat(&p));
        let c = db.get_course_detail("old").unwrap();
        assert_eq!(c["topic"], "Old");
        assert_eq!(c["goal"], "g");
        assert_eq!(c["target"], 90);
        assert_eq!(c["tone"], "strict");
        assert_eq!(c["minutes"], 30);
        assert!(c.get("category").is_none());
        let n = mk(&db, "Fresh", c["id"].as_i64(), Some(10));
        assert_eq!(n["parent_slug"], "old");
        drop(db);
        let db = AristotleDB::open(Some(p.clone())).unwrap();
        assert!(!has_cat(&p));
        assert_eq!(db.get_course_detail("old").unwrap()["topic"], "Old");
        assert!(db.get_course_detail("fresh").is_some());
    }

    #[test]
    fn test_migration_drops_language_column() {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let p = std::env::temp_dir().join(format!("aristotle_miglang_{}_{nanos}.db", std::process::id()));
        {
            let c = Connection::open(&p).unwrap();
            c.execute_batch(
                "CREATE TABLE goals (id INTEGER PRIMARY KEY AUTOINCREMENT, title TEXT NOT NULL, description TEXT DEFAULT '', target_date TEXT DEFAULT '', status TEXT DEFAULT 'active', created_at TEXT NOT NULL);
                 CREATE TABLE courses (id INTEGER PRIMARY KEY AUTOINCREMENT, slug TEXT UNIQUE NOT NULL, topic TEXT NOT NULL, category TEXT DEFAULT 'General', language TEXT DEFAULT 'English', goal TEXT DEFAULT '', goal_id INTEGER REFERENCES goals(id) ON DELETE SET NULL, parent_id INTEGER REFERENCES courses(id) ON DELETE SET NULL, target INTEGER DEFAULT 80, tone TEXT DEFAULT 'balanced', minutes INTEGER DEFAULT 45, focus_unit TEXT DEFAULT NULL, status TEXT DEFAULT 'active', created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
                 INSERT INTO courses(slug, topic, category, language, goal, target, tone, minutes, created_at, updated_at) VALUES ('old', 'Old', 'Legacy', 'French', 'g', 90, 'strict', 30, 'x', 'x');",
            )
            .unwrap();
        }
        let cols = |p: &PathBuf| -> Vec<String> {
            let c = Connection::open(p).unwrap();
            let mut st = c.prepare("PRAGMA table_info(courses)").unwrap();
            st.query_map([], |r| r.get::<_, String>(1)).unwrap().flatten().collect()
        };
        assert!(cols(&p).iter().any(|n| n == "language"));
        let db = AristotleDB::open(Some(p.clone())).unwrap();
        let after = cols(&p);
        assert!(!after.iter().any(|n| n == "language" || n == "category"));
        let c = db.get_course_detail("old").unwrap();
        assert_eq!(c["topic"], "Old");
        assert_eq!(c["goal"], "g");
        assert_eq!(c["target"], 90);
        assert_eq!(c["tone"], "strict");
        assert_eq!(c["minutes"], 30);
        assert!(c.get("language").is_none());
        let n = mk(&db, "Fresh", c["id"].as_i64(), Some(10));
        assert_eq!(n["parent_slug"], "old");
        assert!(n.get("language").is_none());
        drop(db);
        let db = AristotleDB::open(Some(p.clone())).unwrap();
        assert_eq!(cols(&p), after);
        assert_eq!(db.get_course_detail("old").unwrap()["topic"], "Old");
        assert!(db.get_course_detail("fresh").is_some());
    }

    #[test]
    fn test_apply_placement_and_subcourses() {
        let db = temp_db();
        let mods = vec![
            ModuleSeed { name: "M1".into(), diag: Some(10), units: vec![UnitSeed { name: "U1".into(), score: Some(95) }, UnitSeed { name: "U2".into(), score: Some(20) }] },
            ModuleSeed { name: "M2".into(), diag: None, units: vec![] },
        ];
        let c = db.create_course_in("Root", "", 80, "balanced", 45, None, None, &mods).unwrap();
        let slug = c["slug"].as_str().unwrap();
        db.apply_placement(slug, &[(1, 120), (2, 35)]).unwrap();
        let d = db.get_course_detail(slug).unwrap();
        let m = d["modules"].as_array().unwrap();
        assert_eq!(m[0]["diag_score"], 100);
        assert_eq!(m[1]["diag_score"], 35);
        assert_eq!(m[0]["units"][0]["score"], 59);
        assert_eq!(m[0]["units"][1]["score"], 59);
        let ev = db.export_evidence_for_test(slug);
        assert!(ev.iter().any(|e| e.ends_with("module 1 placement: 100")));
        assert!(ev.iter().any(|e| e.ends_with("module 2 placement: 35")));
        assert!(db.apply_placement(slug, &[(9, 1)]).is_err());
        assert!(db.apply_placement("nope", &[(1, 1)]).is_err());

        // sub-courses under the parent, second run skips duplicates
        let pid = c["id"].as_i64().unwrap();
        for run in 0..2 {
            let existing = db.child_topics(pid);
            if !crate::ai::topic_exists(&existing, " FIX m2 ") {
                db.create_course_in("Fix M2", "Close the gap: x", 80, "balanced", 45, None, Some(pid), &crate::ai::fallback_course_modules("M2")).unwrap();
            } else {
                assert_eq!(run, 1);
            }
        }
        assert_eq!(db.child_topics(pid), vec!["Fix M2".to_string()]);
        let d = db.get_course_detail(slug).unwrap();
        assert_eq!(d["children"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn test_add_outline_rules_and_refusal() {
        let db = temp_db();
        let parent = mk(&db, "Parent", None, None);
        let pid = parent["id"].as_i64().unwrap();
        let c = db
            .create_course_in("Kid", "g", 80, "balanced", 45, None, Some(pid), &[])
            .unwrap();
        let slug = c["slug"].as_str().unwrap();
        let u = |n: &str, s: i64| UnitSeed { name: n.into(), score: Some(s) };
        let mods = vec![
            ModuleSeed { name: "A".into(), diag: Some(80), units: vec![u("a1", 59), u("a2", 59)] },
            ModuleSeed { name: "B".into(), diag: Some(10), units: vec![u("b1", 10), u("b2", 10)] },
            ModuleSeed { name: "C".into(), diag: Some(10), units: vec![] },
        ];
        db.add_outline(slug, &mods, &["2026-01-01 level check: beginner".into()]).unwrap();
        let d = db.get_course_detail(slug).unwrap();
        let m = d["modules"].as_array().unwrap();
        assert_eq!(m.len(), 3);
        assert_eq!(m[0]["diag_score"], 80);
        assert_eq!(m[0]["units"][0]["score"], 59);
        assert_eq!(m[1]["units"][1]["unit_code"], "2.2");
        assert_eq!(m[1]["units"][1]["score"], 10);
        assert_eq!(d["focus_unit"], "2.1");
        assert_eq!(d["parent_slug"], "parent");
        assert_eq!(d["depth"], 1);
        assert_eq!(d["needs_outline"], false);
        assert!(db.export_evidence_for_test(slug).iter().any(|e| e.ends_with("level check: beginner")));
        assert_eq!(db.add_outline(slug, &mods, &[]), Err(OutlineError::HasOutline));
        assert_eq!(db.get_course_detail(slug).unwrap()["modules"].as_array().unwrap().len(), 3);
        assert_eq!(db.add_outline("nope", &mods, &[]), Err(OutlineError::NotFound));
    }

    #[test]
    fn test_pick_focus_unit() {
        let m = |diag: i64, n: usize| ModuleSeed {
            name: "m".into(),
            diag: Some(diag),
            units: (0..n).map(|i| UnitSeed { name: format!("u{i}"), score: None }).collect(),
        };
        assert_eq!(pick_focus_unit(&[m(70, 2), m(10, 0), m(30, 3)]), Some("3.1".into()));
        assert_eq!(pick_focus_unit(&[m(90, 2), m(60, 2)]), Some("1.1".into()));
        assert_eq!(pick_focus_unit(&[m(10, 0)]), None);
    }

    #[test]
    fn test_needs_outline_flag() {
        let db = temp_db();
        let empty = mk(&db, "Empty", None, None);
        assert_eq!(empty["needs_outline"], true);
        assert_eq!(empty["is_container"], false);
        let full = mk(&db, "Full", None, Some(10));
        assert_eq!(full["needs_outline"], false);
        let pid = empty["id"].as_i64().unwrap();
        mk(&db, "Child", Some(pid), Some(10));
        let cont = db.get_course_detail("empty").unwrap();
        assert_eq!(cont["is_container"], true);
        assert_eq!(cont["needs_outline"], false);
        let listed = db.list_courses();
        assert!(listed.iter().all(|c| c["needs_outline"].is_boolean()));
    }

    // ---------- auto-advance / split / pending ----------

    fn adv_course(db: &AristotleDB, mods: &[(&str, &[i64])]) -> String {
        let seeds: Vec<ModuleSeed> = mods
            .iter()
            .map(|(n, us)| ModuleSeed {
                name: (*n).into(),
                diag: Some(10),
                units: us.iter().enumerate().map(|(i, sc)| UnitSeed { name: format!("{n}-u{i}"), score: Some(*sc) }).collect(),
            })
            .collect();
        let c = db.create_course("Adv", "", 80, "balanced", 45, None, &seeds).unwrap();
        c["slug"].as_str().unwrap().to_string()
    }

    /// Answers `fast`/`review` (+20, lifts the caps) then advances like the handlers do.
    fn answer_adv(db: &AristotleDB, slug: &str, code: &str) -> Option<Value> {
        let r = db.record_answer(slug, code, "fast", "review", "", None, None).unwrap();
        db.advance_focus(slug, code, r["mastered_before"].as_bool().unwrap()).unwrap()
    }

    #[test]
    fn advance_within_module() {
        let db = temp_db();
        let slug = adv_course(&db, &[("A", &[70, 10, 10])]);
        assert_eq!(db.get_course_detail(&slug).unwrap()["focus_unit"], "1.1");
        let a = answer_adv(&db, &slug, "1.1").unwrap();
        assert_eq!(a["from"], "1.1");
        assert_eq!(a["to"], "1.2");
        assert_eq!(a["to_name"], "A-u1");
        assert_eq!(a["module_done"], false);
        assert_eq!(a["module_no"], 1);
        assert_eq!(a["course_done"], false);
        assert!(a["split_module"].is_null() && a["split_module_name"].is_null());
        assert_eq!(db.get_course_detail(&slug).unwrap()["focus_unit"], "1.2");
    }

    #[test]
    fn advance_across_modules() {
        let db = temp_db();
        let slug = adv_course(&db, &[("A", &[70]), ("B", &[10, 10])]);
        let a = answer_adv(&db, &slug, "1.1").unwrap();
        assert_eq!(a["to"], "2.1");
        assert_eq!(a["module_done"], true);
        assert_eq!(a["module_no"], 1);
    }

    #[test]
    fn advance_wraps_to_earlier_unit() {
        let db = temp_db();
        let slug = adv_course(&db, &[("A", &[10, 90]), ("B", &[70])]);
        db.set_focus(&slug, "2.1").unwrap();
        let a = answer_adv(&db, &slug, "2.1").unwrap();
        assert_eq!(a["to"], "1.1");
        assert_eq!(a["module_done"], true);
        assert_eq!(db.get_course_detail(&slug).unwrap()["focus_unit"], "1.1");
    }

    #[test]
    fn advance_reports_empty_module() {
        let db = temp_db();
        let slug = adv_course(&db, &[("A", &[70]), ("B", &[]), ("C", &[10])]);
        let a = answer_adv(&db, &slug, "1.1").unwrap();
        assert!(a["to"].is_null() && a["to_name"].is_null());
        assert_eq!(a["split_module"], 2);
        assert_eq!(a["split_module_name"], "B");
        assert_eq!(a["course_done"], false);
        assert_eq!(db.get_course_detail(&slug).unwrap()["focus_unit"], "1.1");
    }

    #[test]
    fn advance_course_done() {
        let db = temp_db();
        let slug = adv_course(&db, &[("A", &[90]), ("B", &[70])]);
        db.set_focus(&slug, "2.1").unwrap();
        let a = answer_adv(&db, &slug, "2.1").unwrap();
        assert_eq!(a["course_done"], true);
        assert!(a["to"].is_null());
        assert!(a["split_module"].is_null());
        assert_eq!(a["module_done"], true);
        assert_eq!(db.get_course_detail(&slug).unwrap()["focus_unit"], "2.1");
    }

    #[test]
    fn no_advance_when_not_focus_or_already_mastered_or_gap_open() {
        let db = temp_db();
        let slug = adv_course(&db, &[("A", &[10, 70, 90])]);
        // answered unit 1.2 is not the focus (1.1)
        assert!(answer_adv(&db, &slug, "1.2").is_none());
        assert_eq!(db.get_course_detail(&slug).unwrap()["focus_unit"], "1.1");
        // focus unit already mastered before the answer
        db.set_focus(&slug, "1.3").unwrap();
        assert!(answer_adv(&db, &slug, "1.3").is_none());
        // open gap blocks mastery: wrong opens a gap, then a good answer reaching target keeps it open (1 of 2)
        let slug2 = adv_course(&db, &[("A", &[70, 10])]);
        db.record_answer(&slug2, "1.1", "partial:1/2", "check", "x", Some("gap"), None).unwrap();
        db.conn.lock().unwrap().execute("UPDATE units SET score = 78 WHERE unit_code = '1.1' AND course_id = (SELECT id FROM courses WHERE slug = ?1)", params![slug2]).unwrap();
        let r = db.record_answer(&slug2, "1.1", "fast", "review", "", None, None).unwrap();
        assert_eq!(r["after"], 79, "open gap caps the score below target");
        db.conn.lock().unwrap().execute("UPDATE units SET score = 90 WHERE unit_code = '1.1'", []).unwrap();
        assert!(db.advance_focus(&slug2, "1.1", r["mastered_before"].as_bool().unwrap()).unwrap().is_none());
        assert_eq!(db.get_course_detail(&slug2).unwrap()["focus_unit"], "1.1");
    }

    #[test]
    fn pending_question_and_last_message_at() {
        let db = temp_db();
        let slug = adv_course(&db, &[("A", &[10])]);
        let d = db.get_course_detail(&slug).unwrap();
        assert_eq!(d["pending_question"], false);
        assert!(d["last_message_at"].is_null());
        let fu = d["focus_unit_id"].as_i64();
        db.add_message(&slug, "user", "hi", "", "", &json!({}), fu).unwrap();
        let m = db.add_message(&slug, "assistant", "q?", "", "", &json!({}), fu).unwrap();
        let d = db.get_course_detail(&slug).unwrap();
        assert_eq!(d["pending_question"], true);
        assert_eq!(d["last_message_at"], m["created_at"]);
        let l = db.list_courses();
        assert_eq!(l[0]["pending_question"], true);
        assert_eq!(l[0]["last_message_at"], m["created_at"]);
        db.add_message(&slug, "user", "a", "", "", &json!({}), fu).unwrap();
        assert_eq!(db.list_courses()[0]["pending_question"], false);
    }

    #[test]
    fn split_module_focus_and_conflict() {
        let db = temp_db();
        let slug = adv_course(&db, &[("A", &[10]), ("B", &[])]);
        let names = vec!["x".to_string(), "y".to_string(), "z".to_string()];
        // focus=false keeps the existing focus
        let c = db.split_module(&slug, 2, &names, false).unwrap();
        assert_eq!(c["focus_unit"], "1.1");
        assert_eq!(c["modules"][1]["units"].as_array().unwrap().len(), 3);
        // module with units is refused and unchanged
        assert_eq!(db.split_module(&slug, 2, &names, true), Err(MODULE_HAS_UNITS.to_string()));
        assert_eq!(db.get_course_detail(&slug).unwrap()["modules"][1]["units"].as_array().unwrap().len(), 3);
        // focus=true overrides an existing focus
        let slug2 = adv_course(&db, &[("A", &[10]), ("B", &[])]);
        let c = db.split_module(&slug2, 2, &names, true).unwrap();
        assert_eq!(c["focus_unit"], "2.1");
    }

    fn gap(db: &AristotleDB, slug: &str, code: &str) {
        db.conn.lock().unwrap().execute(
            "INSERT INTO gaps(course_id, unit_code, text, opened_at) VALUES ((SELECT id FROM courses WHERE slug = ?1), ?2, 'g', 'now')",
            params![slug, code],
        ).unwrap();
    }
    fn gap_codes(db: &AristotleDB, slug: &str) -> Vec<String> {
        let d = db.get_course_detail(slug).unwrap();
        let mut v: Vec<String> = d["gaps"].as_array().unwrap().iter().map(|g| g["unit_code"].as_str().unwrap().to_string()).collect();
        v.sort();
        v
    }
    /// course "A:[u0,u1] B:[u0]" with scores 90, 20, 30 and ids.
    fn edit_course_fixture(db: &AristotleDB) -> (String, Value) {
        let slug = adv_course(db, &[("A", &[90, 20]), ("B", &[30])]);
        let d = db.get_course_detail(&slug).unwrap();
        (slug, d)
    }
    fn ids(d: &Value) -> (i64, i64, i64, i64, i64) {
        let m = &d["modules"];
        (
            m[0]["id"].as_i64().unwrap(),
            m[1]["id"].as_i64().unwrap(),
            m[0]["units"][0]["id"].as_i64().unwrap(),
            m[0]["units"][1]["id"].as_i64().unwrap(),
            m[1]["units"][0]["id"].as_i64().unwrap(),
        )
    }

    #[test]
    fn edit_topic_goal_only_and_limits() {
        let db = temp_db();
        let (slug, d) = edit_course_fixture(&db);
        assert!(d["modules"][0]["id"].is_i64() && d["modules"][0]["units"][0]["id"].is_i64());
        let c = db.edit_course(&slug, &json!({"topic": "  New  ", "goal": " g "})).unwrap();
        assert_eq!((c["topic"].as_str(), c["goal"].as_str(), c["slug"].as_str()), (Some("New"), Some("g"), Some(slug.as_str())));
        assert_eq!(c["modules"].as_array().unwrap().len(), 2);
        assert_eq!(c["focus_unit"], d["focus_unit"]);
        let inv = |b: Value| matches!(db.edit_course(&slug, &b), Err(EditError::Invalid(_)));
        assert!(inv(json!({"topic": "  "})));
        assert!(inv(json!({"topic": "x".repeat(121)})));
        assert!(inv(json!({"goal": "x".repeat(301)})));
        assert!(inv(json!({"modules": [{"name": " "}]})));
        assert!(inv(json!({"modules": [{"name": "x".repeat(121)}]})));
        assert!(inv(json!({"modules": [{"name": "m", "units": [{"name": ""}]}]})));
        let many: Vec<Value> = (0..21).map(|i| json!({"name": format!("m{i}")})).collect();
        assert!(inv(json!({"modules": many})));
        let un: Vec<Value> = (0..13).map(|i| json!({"name": format!("u{i}")})).collect();
        assert!(inv(json!({"modules": [{"name": "m", "units": un}]})));
        let ok: Vec<Value> = (0..12).map(|i| json!({"name": format!("u{i}")})).collect();
        db.edit_course(&slug, &json!({"modules": [{"name": "m", "units": ok}, {"name": "empty"}]})).unwrap();
        assert_eq!(db.edit_course("nope", &json!({})), Err(EditError::NotFound));
        assert_eq!(db.get_course_detail(&slug).unwrap()["topic"], "New");
    }

    #[test]
    fn edit_reorder_remaps_gaps_and_focus() {
        let db = temp_db();
        let (slug, d) = edit_course_fixture(&db);
        let (ma, mb, a0, a1, b0) = ids(&d);
        db.set_focus(&slug, "1.2").unwrap();
        gap(&db, &slug, "1.2");
        gap(&db, &slug, "2.1");
        let c = db.edit_course(&slug, &json!({"modules": [
            {"id": mb, "name": "B2", "units": [{"id": b0, "name": "b"}]},
            {"id": ma, "name": "A", "units": [{"id": a1, "name": "a1"}, {"id": a0, "name": "a0"}]},
        ]})).unwrap();
        assert_eq!(c["modules"][0]["name"], "B2");
        assert_eq!(c["modules"][1]["units"][0]["unit_code"], "2.1");
        assert_eq!(c["modules"][1]["units"][0]["id"], a1);
        assert_eq!(c["modules"][1]["units"][0]["score"], 20);
        assert_eq!(c["modules"][1]["units"][1]["score"], 90);
        assert_eq!(c["focus_unit"], "2.1");
        assert_eq!(gap_codes(&db, &slug), vec!["1.1".to_string(), "2.1".to_string()]);
        let g = c["gaps"].as_array().unwrap();
        assert!(g.iter().all(|x| x["unit_code"] == "1.1" || x["unit_code"] == "2.1"));
    }

    #[test]
    fn edit_swap_units_collision_and_move_keeps_score() {
        let db = temp_db();
        let (slug, d) = edit_course_fixture(&db);
        let (ma, mb, a0, a1, b0) = ids(&d);
        gap(&db, &slug, "1.1");
        // swap a0/a1
        let c = db.edit_course(&slug, &json!({"modules": [
            {"id": ma, "name": "A", "units": [{"id": a1, "name": "a1"}, {"id": a0, "name": "a0"}]},
            {"id": mb, "name": "B", "units": [{"id": b0, "name": "b"}]},
        ]})).unwrap();
        assert_eq!(c["modules"][0]["units"][0]["id"], a1);
        assert_eq!(gap_codes(&db, &slug), vec!["1.2".to_string()]);
        // move a0 (score 90, now 1.2) into module B at the front
        db.conn.lock().unwrap().execute("UPDATE units SET due_date = '2030-01-01', apply_ok = 1 WHERE id = ?1", params![a0]).unwrap();
        let c = db.edit_course(&slug, &json!({"modules": [
            {"id": ma, "name": "A", "units": [{"id": a1, "name": "a1"}]},
            {"id": mb, "name": "B", "units": [{"id": a0, "name": "a0"}, {"id": b0, "name": "b"}]},
        ]})).unwrap();
        let u = &c["modules"][1]["units"][0];
        assert_eq!((u["id"].as_i64(), u["unit_code"].as_str(), u["score"].as_i64()), (Some(a0), Some("2.1"), Some(90)));
        assert_eq!(u["due_date"], "2030-01-01");
        assert_eq!(u["apply_ok"], true);
        assert_eq!(gap_codes(&db, &slug), vec!["2.1".to_string()]);
    }

    #[test]
    fn edit_delete_unit_with_gaps_repicks_focus_and_adds_new() {
        let db = temp_db();
        let (slug, d) = edit_course_fixture(&db);
        let (ma, _mb, a0, _a1, b0) = ids(&d);
        db.set_focus(&slug, "1.2").unwrap();
        gap(&db, &slug, "1.2");
        gap(&db, &slug, "2.1");
        // drop a1 (focus, gap) and module B except b0 moved; add new module/units
        let c = db.edit_course(&slug, &json!({"modules": [
            {"id": ma, "name": "A", "units": [{"id": a0, "name": "a0"}, {"name": "new"}]},
            {"id": null, "name": "Fresh", "units": [{"name": "f1"}, {"id": b0, "name": "b"}]},
        ]})).unwrap();
        assert_eq!(c["modules"].as_array().unwrap().len(), 2);
        // a0 score 90 >= 80, new unit score 0 -> focus 1.2
        assert_eq!(c["modules"][0]["units"][1]["score"], 0);
        assert_eq!(c["modules"][0]["units"][1]["unit_code"], "1.2");
        assert_eq!(c["focus_unit"], "1.2");
        assert_eq!(gap_codes(&db, &slug), vec!["2.2".to_string()]);
        assert_eq!(c["modules"][1]["no"], 2);
        // all units deleted -> focus NULL, module with zero units ok
        let c = db.edit_course(&slug, &json!({"modules": [{"id": ma, "name": "A"}]})).unwrap();
        assert!(c["focus_unit"].is_null());
        assert!(c["gaps"].as_array().unwrap().is_empty());
    }

    #[test]
    fn edit_rejects_foreign_and_duplicate_ids_atomically() {
        let db = temp_db();
        let (slug, d) = edit_course_fixture(&db);
        let (ma, _mb, a0, _a1, _b0) = ids(&d);
        let other = adv_course(&db, &[("X", &[10])]);
        let od = db.get_course_detail(&other).unwrap();
        let (xm, xu) = (od["modules"][0]["id"].as_i64().unwrap(), od["modules"][0]["units"][0]["id"].as_i64().unwrap());
        let before = db.get_course_detail(&slug).unwrap();
        for b in [
            json!({"topic": "Changed", "modules": [{"id": xm, "name": "m"}]}),
            json!({"topic": "Changed", "modules": [{"id": ma, "name": "m", "units": [{"id": xu, "name": "u"}]}]}),
            json!({"topic": "Changed", "modules": [{"id": ma, "name": "m"}, {"id": ma, "name": "m"}]}),
            json!({"topic": "Changed", "modules": [{"id": ma, "name": "m", "units": [{"id": a0, "name": "u"}, {"id": a0, "name": "u"}]}]}),
            json!({"topic": "Changed", "modules": [{"id": 99999, "name": "m"}]}),
        ] {
            assert!(matches!(db.edit_course(&slug, &b), Err(EditError::Invalid(_))), "{b}");
        }
        assert_eq!(db.get_course_detail(&slug).unwrap(), before);
        assert_eq!(db.get_course_detail(&other).unwrap(), od);
    }

    #[test]
    fn edit_outline_into_empty_course_and_draft() {
        let db = temp_db();
        let c = db.create_course("Empty", "", 80, "balanced", 45, None, &[]).unwrap();
        let slug = c["slug"].as_str().unwrap().to_string();
        db.conn.lock().unwrap().execute(
            "INSERT INTO diagnostic_drafts(course_id, mode, questions, answers, idx, updated_at) VALUES (?1, 'm', '[]', '[]', 0, 'now')",
            params![c["id"].as_i64().unwrap()],
        ).unwrap();
        let draft = |db: &AristotleDB| -> i64 { db.conn.lock().unwrap().query_row("SELECT COUNT(*) FROM diagnostic_drafts", [], |r| r.get(0)).unwrap() };
        db.edit_course(&slug, &json!({"topic": "Empty2"})).unwrap();
        assert_eq!(draft(&db), 1);
        let c = db.edit_course(&slug, &json!({"modules": [{"name": "M1", "units": [{"name": "u1"}, {"name": "u2"}]}]})).unwrap();
        assert_eq!(c["modules"][0]["units"][1]["unit_code"], "1.2");
        assert_eq!(c["focus_unit"], "1.1");
        assert_eq!(draft(&db), 0);
    }

    // ---------- undo ----------

    fn unit_row(db: &AristotleDB, slug: &str, code: &str) -> (i64, Option<i64>, Option<String>, i64, i64, i64, i64, i64) {
        db.conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT score, interval_days, due_date, wrong_count, apply_ok, offfocus_ok, edge_ok, teach_ok FROM units
                 WHERE unit_code = ?2 AND course_id = (SELECT id FROM courses WHERE slug = ?1)",
                params![slug, code],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?)),
            )
            .unwrap()
    }
    fn event_count(db: &AristotleDB) -> i64 {
        db.conn.lock().unwrap().query_row("SELECT COUNT(*) FROM score_events", [], |r| r.get(0)).unwrap()
    }
    fn evidence_count(db: &AristotleDB) -> i64 {
        db.conn.lock().unwrap().query_row("SELECT COUNT(*) FROM evidence", [], |r| r.get(0)).unwrap()
    }

    #[test]
    fn undo_restores_score_flags_and_due() {
        let db = temp_db();
        let slug = one_unit_course(&db, 50);
        let before = unit_row(&db, &slug, "1.1");
        let ev0 = evidence_count(&db);
        db.record_answer(&slug, "1.1", "fast", "review", "", None, None).unwrap();
        let mid = unit_row(&db, &slug, "1.1");
        assert_ne!(before, mid);
        let r = db.undo_last_grade(&slug, None).unwrap();
        assert_eq!(unit_row(&db, &slug, "1.1"), before);
        assert_eq!(r["undone"]["unit"], "1.1");
        assert_eq!(r["undone"]["score_before_undo"], mid.0);
        assert_eq!(r["undone"]["score_after_undo"], 50);
        assert!(r["undone"]["message_id"].is_null());
        assert_eq!(evidence_count(&db), ev0);
        assert_eq!(event_count(&db), 0);
        assert!(matches!(db.undo_last_grade(&slug, None), Err(UndoError::NothingToUndo)));
    }

    #[test]
    fn undo_removes_gap_opened_by_wrong() {
        let db = temp_db();
        let slug = one_unit_course(&db, 50);
        let r = db.record_answer(&slug, "1.1", "wrong", "check", "n", Some("g1"), None).unwrap();
        assert_eq!(r["course"]["open_gap_count"], 1);
        db.undo_last_grade(&slug, None).unwrap();
        assert_eq!(gap_codes(&db, &slug).len(), 0);
        assert_eq!(unit_row(&db, &slug, "1.1").3, 0);
    }

    #[test]
    fn undo_reopens_gap_closed_by_answer() {
        let db = temp_db();
        let slug = one_unit_course(&db, 50);
        db.record_answer(&slug, "1.1", "wrong", "check", "", Some("g1"), None).unwrap();
        db.record_answer(&slug, "1.1", "correct", "check", "", None, None).unwrap();
        db.record_answer(&slug, "1.1", "correct", "check", "", None, None).unwrap();
        let d = db.get_course_detail(&slug).unwrap();
        assert_eq!(d["open_gap_count"], 0);
        db.undo_last_grade(&slug, None).unwrap();
        let (hits, status, closed): (i64, String, Option<String>) = db
            .conn
            .lock()
            .unwrap()
            .query_row("SELECT hits, status, closed_at FROM gaps", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap();
        assert_eq!((hits, status.as_str(), closed), (1, "open", None));
        // Second undo walks back one more event.
        db.undo_last_grade(&slug, None).unwrap();
        let hits: i64 = db.conn.lock().unwrap().query_row("SELECT hits FROM gaps", [], |r| r.get(0)).unwrap();
        assert_eq!(hits, 0);
        assert_eq!(event_count(&db), 1);
    }

    #[test]
    fn undo_after_advance_restores_focus() {
        let db = temp_db();
        let slug = adv_course(&db, &[("A", &[75, 20])]);
        let focus0 = db.get_course_detail(&slug).unwrap()["focus_unit"].clone();
        let adv = answer_adv(&db, &slug, focus0.as_str().unwrap());
        let moved = db.get_course_detail(&slug).unwrap()["focus_unit"].clone();
        assert!(adv.is_some());
        assert_ne!(moved, focus0);
        let r = db.undo_last_grade(&slug, None).unwrap();
        assert_eq!(r["course"]["focus_unit"], focus0);
    }

    #[test]
    fn undo_message_mismatch_changes_nothing() {
        let db = temp_db();
        let slug = one_unit_course(&db, 50);
        let r = db.record_answer(&slug, "1.1", "correct", "check", "", None, None).unwrap();
        let m = db.add_message(&slug, "assistant", "x", "", "", &json!({"score": {"unit": "1.1"}, "advance": {"to": "1.2"}}), None).unwrap();
        db.set_event_message(r["event_id"].as_i64().unwrap(), m["id"].as_i64().unwrap()).unwrap();
        let snap = unit_row(&db, &slug, "1.1");
        assert!(matches!(db.undo_last_grade(&slug, Some(999)), Err(UndoError::Mismatch)));
        assert_eq!(unit_row(&db, &slug, "1.1"), snap);
        assert_eq!(event_count(&db), 1);
        assert_eq!(db.get_course_detail(&slug).unwrap()["last_grade_message_id"], m["id"]);
        let u = db.undo_last_grade(&slug, m["id"].as_i64()).unwrap();
        assert_eq!(u["undone"]["message_id"], m["id"]);
        let meta: String = db
            .conn
            .lock()
            .unwrap()
            .query_row("SELECT meta_json FROM messages WHERE id = ?1", params![m["id"].as_i64()], |r| r.get(0))
            .unwrap();
        let meta: Value = serde_json::from_str(&meta).unwrap();
        assert_eq!(meta["score"]["undone"], true);
        assert!(meta.get("advance").is_none());
        assert!(db.get_course_detail(&slug).unwrap()["last_grade_message_id"].is_null());
    }

    #[test]
    fn undo_events_pruned_to_50() {
        let db = temp_db();
        let slug = one_unit_course(&db, 10);
        for _ in 0..55 {
            db.record_answer(&slug, "1.1", "tell", "check", "", None, None).unwrap();
        }
        assert_eq!(event_count(&db), 50);
    }

    #[test]
    fn edit_course_clears_events() {
        let db = temp_db();
        let (slug, d) = edit_course_fixture(&db);
        db.record_answer(&slug, "1.1", "correct", "check", "", None, None).unwrap();
        assert_eq!(event_count(&db), 1);
        db.edit_course(&slug, &json!({ "topic": "T2" })).unwrap();
        assert_eq!(event_count(&db), 1);
        let (m1, m2, u1, u2, u3) = ids(&d);
        let body = json!({ "modules": [
            { "id": m2, "name": "B", "units": [{ "id": u3, "name": "B-u0" }] },
            { "id": m1, "name": "A", "units": [{ "id": u1, "name": "A-u0" }, { "id": u2, "name": "A-u1" }] },
        ]});
        db.edit_course(&slug, &body).unwrap();
        assert_eq!(event_count(&db), 0);
        assert!(db.get_course_detail(&slug).unwrap()["last_grade_message_id"].is_null());
    }

    #[cfg(unix)]
    #[test]
    fn db_file_is_private_on_unix() {
        use std::os::unix::fs::PermissionsExt;
        let db = temp_db();
        let mode = fs::metadata(&db.db_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    // ---------- editing sent messages ----------

    /// One question-and-reply exchange in a thread; a graded reply is linked to its score event.
    fn exchange(db: &AristotleDB, slug: &str, unit_id: Option<i64>, code: Option<&str>, result: &str) -> (i64, i64) {
        let u = db.add_message(slug, "user", "my answer", "", "", &json!({}), unit_id).unwrap();
        let mut meta = json!({});
        let mut event = None;
        if let Some(code) = code {
            let r = db.record_answer(slug, code, result, "check", "", None, None).unwrap();
            meta = json!({ "score": { "unit": code, "before": r["before"], "after": r["after"], "delta": r["delta"] } });
            event = r["event_id"].as_i64();
        }
        let a = db.add_message(slug, "assistant", "reply", "p", "m", &meta, unit_id).unwrap();
        if let Some(e) = event {
            db.set_event_message(e, a["id"].as_i64().unwrap()).unwrap();
        }
        (u["id"].as_i64().unwrap(), a["id"].as_i64().unwrap())
    }

    fn message_ids(db: &AristotleDB, slug: &str) -> Vec<i64> {
        db.get_course_detail(slug).unwrap()["messages"].as_array().unwrap().iter().filter_map(|m| m["id"].as_i64()).collect()
    }

    #[test]
    fn rewind_removes_exchange_and_takes_the_grade_back() {
        let db = temp_db();
        let slug = one_unit_course(&db, 50);
        let before = unit_row(&db, &slug, "1.1");
        let uid = db.get_course_detail(&slug).unwrap()["focus_unit_id"].as_i64();
        let (u, a) = exchange(&db, &slug, uid, Some("1.1"), "correct");
        assert_ne!(unit_row(&db, &slug, "1.1"), before);
        let r = db.rewind_exchange(&slug, u).unwrap();
        assert_eq!(r["removed"], json!([u, a]));
        assert_eq!(r["undone"], true);
        assert_eq!(r["text"], "my answer");
        assert_eq!(unit_row(&db, &slug, "1.1"), before);
        assert!(message_ids(&db, &slug).is_empty());
        assert_eq!(event_count(&db), 0);
    }

    #[test]
    fn rewind_ungraded_reply_and_missing_reply() {
        let db = temp_db();
        let slug = one_unit_course(&db, 50);
        let uid = db.get_course_detail(&slug).unwrap()["focus_unit_id"].as_i64();
        let before = unit_row(&db, &slug, "1.1");
        let (u, _) = exchange(&db, &slug, uid, None, "");
        let r = db.rewind_exchange(&slug, u).unwrap();
        assert_eq!(r["undone"], false);
        assert_eq!(unit_row(&db, &slug, "1.1"), before);
        // A message whose reply never arrived.
        let lone = db.add_message(&slug, "user", "x", "", "", &json!({}), uid).unwrap();
        let r = db.rewind_exchange(&slug, lone["id"].as_i64().unwrap()).unwrap();
        assert_eq!(r["removed"], json!([lone["id"]]));
        assert!(message_ids(&db, &slug).is_empty());
    }

    #[test]
    fn rewind_refuses_older_messages_and_other_roles() {
        let db = temp_db();
        let slug = one_unit_course(&db, 50);
        let uid = db.get_course_detail(&slug).unwrap()["focus_unit_id"].as_i64();
        let (u1, a1) = exchange(&db, &slug, uid, None, "");
        let (u2, _) = exchange(&db, &slug, uid, None, "");
        assert!(matches!(db.rewind_exchange(&slug, u1), Err(MessageError::NotLatest)));
        assert!(matches!(db.rewind_exchange(&slug, a1), Err(MessageError::NotUser)));
        assert!(matches!(db.rewind_exchange(&slug, 9999), Err(MessageError::MessageNotFound)));
        assert!(matches!(db.rewind_exchange("nope", u2), Err(MessageError::CourseNotFound)));
        assert_eq!(message_ids(&db, &slug).len(), 4);
        db.rewind_exchange(&slug, u2).unwrap();
        // The earlier exchange is now the latest one.
        db.rewind_exchange(&slug, u1).unwrap();
        assert!(message_ids(&db, &slug).is_empty());
    }

    #[test]
    fn rewind_refuses_when_a_later_grade_depends_on_it() {
        let db = temp_db();
        let slug = adv_course(&db, &[("A", &[20, 20])]);
        let d = db.get_course_detail(&slug).unwrap();
        let (id1, id2) = (uid(&d, "1.1"), uid(&d, "1.2"));
        let (u1, _) = exchange(&db, &slug, Some(id1), Some("1.1"), "correct");
        let (u2, _) = exchange(&db, &slug, Some(id2), Some("1.2"), "correct");
        let snap = (unit_row(&db, &slug, "1.1"), unit_row(&db, &slug, "1.2"));
        assert!(matches!(db.rewind_exchange(&slug, u1), Err(MessageError::GradeLocked)));
        assert_eq!((unit_row(&db, &slug, "1.1"), unit_row(&db, &slug, "1.2")), snap);
        assert_eq!(message_ids(&db, &slug).len(), 4);
        // The newest grade can go, and then the older one is free as well.
        db.rewind_exchange(&slug, u2).unwrap();
        db.rewind_exchange(&slug, u1).unwrap();
        assert!(message_ids(&db, &slug).is_empty());
    }

    #[test]
    fn rewind_only_looks_at_its_own_thread() {
        let db = temp_db();
        let slug = adv_course(&db, &[("A", &[20, 20])]);
        let d = db.get_course_detail(&slug).unwrap();
        let (id1, id2) = (uid(&d, "1.1"), uid(&d, "1.2"));
        let (u1, _) = exchange(&db, &slug, Some(id1), None, "");
        exchange(&db, &slug, Some(id2), None, "");
        db.rewind_exchange(&slug, u1).unwrap();
        assert_eq!(message_ids(&db, &slug).len(), 2);
    }

    #[test]
    fn edit_message_text_changes_only_user_messages() {
        let db = temp_db();
        let slug = one_unit_course(&db, 50);
        let uid = db.get_course_detail(&slug).unwrap()["focus_unit_id"].as_i64();
        let (u, a) = exchange(&db, &slug, uid, Some("1.1"), "correct");
        let score = unit_row(&db, &slug, "1.1");
        let r = db.edit_message_text(&slug, u, "  better answer \n").unwrap();
        assert_eq!((r["content"].as_str(), r["changed"].as_bool()), (Some("better answer"), Some(true)));
        let d = db.get_course_detail(&slug).unwrap();
        let m = d["messages"].as_array().unwrap().iter().find(|m| m["id"].as_i64() == Some(u)).unwrap();
        assert_eq!(m["content"], "better answer");
        let meta: Value = serde_json::from_str(m["meta_json"].as_str().unwrap()).unwrap();
        assert!(meta["edited_at"].is_string());
        // Same text again is a no-op; the grade and the reply are untouched.
        assert_eq!(db.edit_message_text(&slug, u, "better answer").unwrap()["changed"], false);
        assert_eq!(unit_row(&db, &slug, "1.1"), score);
        assert!(matches!(db.edit_message_text(&slug, a, "x"), Err(MessageError::NotUser)));
        assert!(matches!(db.edit_message_text(&slug, u, "   "), Err(MessageError::BadText(_))));
        assert!(matches!(db.edit_message_text(&slug, u, &"x".repeat(MAX_MESSAGE_CHARS + 1)), Err(MessageError::BadText(_))));
        assert!(matches!(db.edit_message_text(&slug, 9999, "x"), Err(MessageError::MessageNotFound)));
        assert!(matches!(db.edit_message_text("nope", u, "x"), Err(MessageError::CourseNotFound)));
    }

    // ---------- per-unit chat threads ----------

    fn uid(d: &Value, code: &str) -> i64 {
        d["modules"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|m| m["units"].as_array().unwrap().clone())
            .find(|u| u["unit_code"] == code)
            .unwrap()["id"]
            .as_i64()
            .unwrap()
    }

    fn say(db: &AristotleDB, slug: &str, role: &str, text: &str, unit: Option<i64>) -> Value {
        db.add_message(slug, role, text, "", "", &json!({}), unit).unwrap()
    }

    #[test]
    fn migration_adds_unit_id_and_keeps_rows() {
        let db = temp_db();
        let slug = adv_course(&db, &[("A", &[10])]);
        say(&db, &slug, "user", "old", None);
        db.conn.lock().unwrap().execute("ALTER TABLE messages DROP COLUMN unit_id", []).unwrap();
        let db2 = AristotleDB::open(Some(db.db_path.clone())).unwrap();
        let db3 = AristotleDB::open(Some(db.db_path.clone())).unwrap(); // idempotent
        drop(db3);
        let d = db2.get_course_detail(&slug).unwrap();
        let m = d["messages"].as_array().unwrap();
        assert_eq!(m.len(), 1);
        assert_eq!(m[0]["content"], "old");
        assert!(m[0]["unit_id"].is_null() && m[0]["unit_code"].is_null());
    }

    #[test]
    fn detail_thread_fields_and_clear_scopes() {
        let db = temp_db();
        let slug = adv_course(&db, &[("A", &[10, 10]), ("B", &[10])]);
        let d = db.get_course_detail(&slug).unwrap();
        let (u1, u2) = (uid(&d, "1.1"), uid(&d, "1.2"));
        assert_eq!(d["focus_unit_id"], u1);
        say(&db, &slug, "user", "a", Some(u1));
        say(&db, &slug, "assistant", "b", Some(u1));
        say(&db, &slug, "user", "c", Some(u2));
        say(&db, &slug, "user", "orphan", None);
        let d = db.get_course_detail(&slug).unwrap();
        let m = d["messages"].as_array().unwrap();
        assert_eq!((m[0]["unit_id"].as_i64(), m[0]["unit_code"].as_str()), (Some(u1), Some("1.1")));
        assert_eq!(m[2]["unit_code"], "1.2");
        assert!(m[3]["unit_id"].is_null());
        let counts: Vec<i64> = d["modules"].as_array().unwrap().iter().flat_map(|m| m["units"].as_array().unwrap().clone()).map(|u| u["message_count"].as_i64().unwrap()).collect();
        assert_eq!(counts, vec![2, 1, 0]);

        db.clear_messages(&slug, ClearScope::Unit(u1)).unwrap();
        let d = db.get_course_detail(&slug).unwrap();
        assert_eq!(d["messages"].as_array().unwrap().len(), 2);
        db.clear_messages(&slug, ClearScope::Orphans).unwrap();
        let d = db.get_course_detail(&slug).unwrap();
        assert_eq!(d["messages"].as_array().unwrap().len(), 1);
        assert_eq!(d["messages"][0]["content"], "c");
        db.clear_messages(&slug, ClearScope::All).unwrap();
        assert!(db.get_course_detail(&slug).unwrap()["messages"].as_array().unwrap().is_empty());
    }

    #[test]
    fn edit_renumber_keeps_threads_and_deleted_unit_is_orphan() {
        let db = temp_db();
        let (slug, d) = edit_course_fixture(&db);
        let (m1, m2, a, b, c) = ids(&d);
        say(&db, &slug, "user", "on b", Some(b));
        say(&db, &slug, "user", "on c", Some(c));
        // swap units a and b; drop c
        db.edit_course(
            &slug,
            &json!({"modules": [
                {"id": m1, "name": "A", "units": [{"id": b, "name": "b"}, {"id": a, "name": "a"}]},
                {"id": m2, "name": "B", "units": []}
            ]}),
        )
        .unwrap();
        let d = db.get_course_detail(&slug).unwrap();
        let m = d["messages"].as_array().unwrap();
        assert_eq!(m[0]["unit_code"], "1.1"); // b is now 1.1
        assert_eq!(m[0]["unit_id"], b);
        assert!(m[1]["unit_code"].is_null()); // c deleted: dangling id
        assert_eq!(m[1]["unit_id"], c);
    }

    #[test]
    fn pending_question_follows_focus_thread() {
        let db = temp_db();
        let slug = adv_course(&db, &[("A", &[10, 10])]);
        let d = db.get_course_detail(&slug).unwrap();
        let (u1, u2) = (uid(&d, "1.1"), uid(&d, "1.2"));
        say(&db, &slug, "assistant", "q1?", Some(u1));
        assert_eq!(db.get_course_detail(&slug).unwrap()["pending_question"], true);
        say(&db, &slug, "user", "other", Some(u2));
        // focus is 1.1: its thread still ends with the assistant, though the newest course message is a user one
        assert_eq!(db.get_course_detail(&slug).unwrap()["pending_question"], true);
        assert_eq!(db.list_courses()[0]["pending_question"], true);
        db.set_focus(&slug, "1.2").unwrap();
        assert_eq!(db.get_course_detail(&slug).unwrap()["pending_question"], false);
        assert_eq!(db.list_courses()[0]["pending_question"], false);
    }

    #[test]
    fn export_includes_unit_id() {
        let db = temp_db();
        let slug = adv_course(&db, &[("A", &[10])]);
        let u = uid(&db.get_course_detail(&slug).unwrap(), "1.1");
        say(&db, &slug, "user", "x", Some(u));
        let ex = crate::backup::export_all(&db).unwrap();
        assert_eq!(ex["courses"][0]["messages"][0]["unit_id"], u);
    }

    #[test]
    fn zero_start_migration_resets_only_untouched_units() {
        let db = temp_db();
        let seeds = vec![ModuleSeed { name: "M".into(), diag: Some(10), units: vec![
            UnitSeed { name: "untouched".into(), score: Some(10) },
            UnitSeed { name: "answered".into(), score: Some(10) },
            UnitSeed { name: "placed".into(), score: Some(45) },
        ] }];
        let c = db.create_course("Zero", "", 80, "balanced", 45, None, &seeds).unwrap();
        let slug = c["slug"].as_str().unwrap();
        db.record_answer(slug, "1.2", "wrong", "check", "n", Some("g"), None).unwrap();
        db.record_answer(slug, "1.2", "correct", "check", "n", None, None).unwrap();
        db.set_setting("migration_zero_start", "0").unwrap();
        db.migrate_zero_start();
        let d = db.get_course_detail(slug).unwrap();
        let scores: Vec<i64> = d["modules"][0]["units"].as_array().unwrap().iter().map(|u| u["score"].as_i64().unwrap()).collect();
        assert_eq!(scores[0], 0);
        assert_eq!(scores[2], 45);
        let answered = scores[1];
        assert_eq!(d["modules"][0]["diag_score"], 0);
        // Flag set: a later unit that legitimately reaches 10 is left alone.
        db.migrate_zero_start();
        let d2 = db.get_course_detail(slug).unwrap();
        assert_eq!(d2["modules"][0]["units"][1]["score"].as_i64().unwrap(), answered);
    }
}
