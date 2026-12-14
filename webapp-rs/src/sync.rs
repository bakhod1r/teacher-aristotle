//! Git sync: a readable JSON copy of the learning data, pushed to a private Git repository,
//! and a restore that rebuilds the data tables from that copy. API keys are never written.

use crate::backup;
use crate::db::{AristotleDB, now_iso};
use rusqlite::Connection;
use serde_json::{Map, Value, json};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::process::Command;

pub const FORMAT: &str = "teacher-aristotle-sync";
pub const VERSION: i64 = 1;
const GIT_TIMEOUT: Duration = Duration::from_secs(60);

/// Tables owned by a course (all have `course_id`), parents before children.
const COURSE_TABLES: [&str; 8] =
    ["modules", "units", "gaps", "terms", "diagnostic_drafts", "evidence", "score_events", "messages"];
/// Every data table in insert order. `settings` is deliberately absent.
const ALL_TABLES: [&str; 13] = [
    "goals",
    "courses",
    "modules",
    "units",
    "gaps",
    "terms",
    "diagnostic_drafts",
    "evidence",
    "score_events",
    "messages",
    "habits",
    "habit_logs",
    "pomodoro_sessions",
];

pub fn sync_dir(db_path: &Path) -> PathBuf {
    db_path.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from(".")).join("sync-repo")
}

// ---------- Remote URL ----------

/// Accepts `https://host/path`, `git@host:owner/repo` and absolute local paths. Rejects
/// option-like values, whitespace, embedded credentials and helper transports.
pub fn validate_remote(url: &str) -> Result<(), String> {
    let u = url.trim();
    if u.is_empty() {
        return Err("Repository URL is empty".into());
    }
    if u != url || u.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("Repository URL must not contain spaces".into());
    }
    if u.starts_with('-') || u.contains("::") {
        return Err("Unsupported repository URL".into());
    }
    if let Some(rest) = u.strip_prefix("https://") {
        let host = rest.split('/').next().unwrap_or("");
        if host.is_empty() || !rest.contains('/') {
            return Err("Repository URL needs a host and a path".into());
        }
        if host.contains('@') {
            return Err("Do not put a user name or token in the URL; use your Git credential helper".into());
        }
        return Ok(());
    }
    if let Some(rest) = u.strip_prefix("git@") {
        return match rest.split_once(':') {
            Some((host, path)) if !host.is_empty() && !path.is_empty() && !host.contains('/') => Ok(()),
            _ => Err("SSH URL must look like git@host:owner/repo.git".into()),
        };
    }
    if u.starts_with('/') && !u.contains("://") {
        return Ok(());
    }
    Err("Use an https:// URL, git@host:owner/repo, or an absolute path".into())
}

/// `(owner, repo)` when the URL points at github.com (any case, `www.`, explicit port).
pub fn github_repo(url: &str) -> Option<(String, String)> {
    let (host, path) = if let Some(rest) = url.strip_prefix("https://") {
        rest.split_once('/')?
    } else {
        url.strip_prefix("git@")?.split_once(':')?
    };
    let host = host.to_ascii_lowercase();
    let host = host.split(':').next().unwrap_or("");
    let host = host.strip_prefix("www.").unwrap_or(host);
    if host != "github.com" {
        return None;
    }
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let (owner, repo) = path.split_once('/')?;
    if owner.is_empty() || repo.is_empty() || repo.contains('/') {
        return None;
    }
    Some((owner.to_string(), repo.to_string()))
}

/// Hides credentials that may appear in git output (`https://user:token@host`).
pub fn redact(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find("://") {
        let (head, tail) = rest.split_at(i + 3);
        out.push_str(head);
        let end = tail.find(|c: char| c.is_whitespace() || c == '/').unwrap_or(tail.len());
        match tail[..end].rfind('@') {
            Some(at) => {
                out.push_str("***@");
                out.push_str(&tail[at + 1..end]);
            }
            None => out.push_str(&tail[..end]),
        }
        rest = &tail[end..];
    }
    out.push_str(rest);
    out.chars().take(300).collect()
}

// ---------- Export to files ----------

/// File name of a course: its slug, or `course-<id>` when the slug is unusable. Slugs that look
/// like that fallback are also replaced, so two courses can never share a file.
fn file_stem(slug: &str, id: i64) -> String {
    let ok = !slug.is_empty() && slug.chars().count() <= 80 && slug.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_');
    let looks_like_fallback = slug.strip_prefix("course-").is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
    if ok && !looks_like_fallback { slug.to_string() } else { format!("course-{id}") }
}

fn pretty(v: &Value) -> String {
    let mut s = serde_json::to_string_pretty(v).unwrap_or_else(|_| "{}".into());
    s.push('\n');
    s
}

/// Writes only when the content differs, so untouched files keep their mtime.
fn write_if_changed(path: &Path, content: &str) -> Result<(), String> {
    if fs::read_to_string(path).map(|c| c == content).unwrap_or(false) {
        return Ok(());
    }
    fs::write(path, content).map_err(|e| format!("write {}: {e}", path.display()))
}

/// The whole export as `(relative path, content)`, without `meta.json`.
pub fn build_files(conn: &Connection) -> Vec<(String, String)> {
    let mut files = Vec::new();
    let mut index = Vec::new();
    let courses = backup::rows_json(
        conn,
        "SELECT c.*, p.slug AS parent_slug FROM courses c LEFT JOIN courses p ON p.id = c.parent_id ORDER BY c.id",
        &[],
    );
    for c in courses {
        let id = c["id"].as_i64().unwrap_or(0);
        let stem = file_stem(c["slug"].as_str().unwrap_or(""), id);
        let mut doc = Map::new();
        doc.insert("course".into(), c);
        for t in COURSE_TABLES {
            let order = if t == "diagnostic_drafts" { "course_id" } else { "id" };
            let rows = backup::rows_json(conn, &format!("SELECT * FROM {t} WHERE course_id = ?1 ORDER BY {order}"), &[&id]);
            doc.insert(t.into(), Value::Array(rows));
        }
        let doc = Value::Object(doc);
        index.push(index_row(&doc, &stem));
        files.push((format!("courses/{stem}.md"), course_markdown(&doc)));
        files.push((format!("courses/{stem}.json"), pretty(&doc)));
    }
    let rows = |sql: &str| Value::Array(backup::rows_json(conn, sql, &[]));
    files.push(("goals.json".into(), pretty(&json!({ "goals": rows("SELECT * FROM goals ORDER BY id") }))));
    files.push((
        "habits.json".into(),
        pretty(&json!({
            "habits": rows("SELECT * FROM habits ORDER BY id"),
            "habit_logs": rows("SELECT * FROM habit_logs ORDER BY id"),
        })),
    ));
    files.push((
        "pomodoro.json".into(),
        pretty(&json!({ "pomodoro_sessions": rows("SELECT * FROM pomodoro_sessions ORDER BY id") })),
    ));
    let prefs: Value = conn
        .query_row("SELECT value FROM settings WHERE key = 'ui_prefs'", [], |r| r.get::<_, String>(0))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_else(|| json!({}));
    files.push(("prefs.json".into(), pretty(&json!({ "ui_prefs": prefs }))));
    files.push(("README.md".into(), readme_markdown(&index)));
    files
}

// ---------- Readable Markdown ----------

/// One-line text that is safe inside a Markdown table cell or heading.
fn md_line(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    flat.replace('\\', "\\\\").replace('|', "\\|").replace('<', "&lt;")
}

/// `2026-12-14T10:20:30` -> `2026-12-14 10:20`.
fn short_time(iso: &str) -> String {
    iso.chars().take(16).map(|c| if c == 'T' { ' ' } else { c }).collect()
}

fn course_percent(doc: &Value) -> i64 {
    let units = arr(doc, "units");
    if units.is_empty() {
        return 0;
    }
    let sum: i64 = units.iter().map(|u| u["score"].as_i64().unwrap_or(0)).sum();
    (sum as f64 / units.len() as f64).round() as i64
}

fn open_gaps(doc: &Value) -> usize {
    arr(doc, "gaps").iter().filter(|g| g["status"].as_str() == Some("open")).count()
}

fn index_row(doc: &Value, stem: &str) -> String {
    let c = &doc["course"];
    let last = arr(doc, "messages").last().and_then(|m| m["created_at"].as_str()).map(short_time).unwrap_or_else(|| "-".into());
    format!(
        "| [{}](courses/{stem}.md) | {}% | {}% | {} | {} | {} |\n",
        md_line(c["topic"].as_str().unwrap_or("")),
        course_percent(doc),
        c["target"].as_i64().unwrap_or(0),
        arr(doc, "units").len(),
        open_gaps(doc),
        last,
    )
}

fn readme_markdown(index: &[String]) -> String {
    let mut s = String::from(
        "# Teacher Aristotle data\n\nThis repository is written by the Teacher Aristotle web studio. It holds a copy of courses, progress, chat history, habits and focus sessions. API keys are never included.\n\nDo not edit it by hand: the app overwrites these files on every sync. To load this copy into the app use Settings -> Data -> Restore from Git. Restore reads the `.json` files; the `.md` files are for reading only.\n\n## Courses\n\n",
    );
    if index.is_empty() {
        s.push_str("No courses yet.\n");
    } else {
        s.push_str("| Course | Progress | Target | Units | Open gaps | Last message |\n| --- | --- | --- | --- | --- | --- |\n");
        for row in index {
            s.push_str(row);
        }
    }
    s
}

/// A readable page for one course: skill map, gaps, terms and the chat threads.
fn course_markdown(doc: &Value) -> String {
    let c = &doc["course"];
    let mut s = format!("# {}\n\n", md_line(c["topic"].as_str().unwrap_or("")));
    let goal = c["goal"].as_str().unwrap_or("").trim();
    if !goal.is_empty() {
        s.push_str(&format!("Goal: {}\n\n", md_line(goal)));
    }
    s.push_str(&format!(
        "Progress {}% of target {}%. Open gaps: {}. Status: {}.\n",
        course_percent(doc),
        c["target"].as_i64().unwrap_or(0),
        open_gaps(doc),
        md_line(c["status"].as_str().unwrap_or("")),
    ));
    let focus = c["focus_unit"].as_str().unwrap_or("");
    if !focus.is_empty() {
        s.push_str(&format!("Current unit: {}.\n", md_line(focus)));
    }

    s.push_str("\n## Skill map\n");
    let units = arr(doc, "units");
    for m in arr(doc, "modules") {
        s.push_str(&format!("\n### {}. {}\n\n", m["no"].as_i64().unwrap_or(0), md_line(m["name"].as_str().unwrap_or(""))));
        s.push_str("| Unit | Name | Score | Wrong | Next review |\n| --- | --- | --- | --- | --- |\n");
        for u in units.iter().filter(|u| u["module_id"] == m["id"]) {
            s.push_str(&format!(
                "| {} | {} | {}% | {} | {} |\n",
                md_line(u["unit_code"].as_str().unwrap_or("")),
                md_line(u["name"].as_str().unwrap_or("")),
                u["score"].as_i64().unwrap_or(0),
                u["wrong_count"].as_i64().unwrap_or(0),
                u["due_date"].as_str().map(md_line).unwrap_or_else(|| "-".into()),
            ));
        }
    }

    let gaps = arr(doc, "gaps");
    if !gaps.is_empty() {
        s.push_str("\n## Gaps\n\n| Unit | Gap | Status | Opened |\n| --- | --- | --- | --- |\n");
        for g in gaps {
            s.push_str(&format!(
                "| {} | {} | {} | {} |\n",
                md_line(g["unit_code"].as_str().unwrap_or("")),
                md_line(g["text"].as_str().unwrap_or("")),
                md_line(g["status"].as_str().unwrap_or("")),
                short_time(g["opened_at"].as_str().unwrap_or("")),
            ));
        }
    }

    let terms = arr(doc, "terms");
    if !terms.is_empty() {
        s.push_str("\n## Terms\n\n");
        for t in terms {
            s.push_str(&format!("- **{}**: {}\n", md_line(t["term"].as_str().unwrap_or("")), md_line(t["meaning"].as_str().unwrap_or(""))));
        }
    }

    let messages = arr(doc, "messages");
    if !messages.is_empty() {
        s.push_str("\n## Chat\n");
        // Threads in skill map order, then messages whose unit is gone or was never set.
        let mut threads: Vec<(String, Option<&Value>)> = units
            .iter()
            .map(|u| (format!("{} {}", md_line(u["unit_code"].as_str().unwrap_or("")), md_line(u["name"].as_str().unwrap_or(""))), Some(&u["id"])))
            .collect();
        threads.push(("General".into(), None));
        let known: Vec<&Value> = units.iter().map(|u| &u["id"]).collect();
        for (title, unit_id) in threads {
            let in_thread: Vec<&Value> = messages
                .iter()
                .filter(|m| match unit_id {
                    Some(id) => &m["unit_id"] == id,
                    None => !known.contains(&&m["unit_id"]),
                })
                .collect();
            if in_thread.is_empty() {
                continue;
            }
            s.push_str(&format!("\n### {title}\n"));
            for m in in_thread {
                let who = if m["role"].as_str() == Some("user") { "You" } else { "Tutor" };
                s.push_str(&format!(
                    "\n**{who}** ({})\n\n{}\n",
                    short_time(m["created_at"].as_str().unwrap_or("")),
                    // Quoted, so headings inside a reply do not break the page outline.
                    m["content"].as_str().unwrap_or("").trim().lines().map(|l| format!("> {l}").trim_end().to_string()).collect::<Vec<_>>().join("\n"),
                ));
            }
        }
    }
    s
}

/// Writes the export into `dir` and removes course files that no longer exist.
pub fn write_export(db: &AristotleDB, dir: &Path) -> Result<usize, String> {
    let files = db.with_conn(|c| build_files(c))?;
    let courses_dir = dir.join("courses");
    fs::create_dir_all(&courses_dir).map_err(|e| e.to_string())?;
    let mut keep = HashSet::new();
    let mut n = 0;
    for (rel, content) in &files {
        if let Some(name) = rel.strip_prefix("courses/") {
            keep.insert(name.to_string());
            n += usize::from(name.ends_with(".json"));
        }
        write_if_changed(&dir.join(rel), content)?;
    }
    if let Ok(rd) = fs::read_dir(&courses_dir) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if (name.ends_with(".json") || name.ends_with(".md")) && !keep.contains(&name) {
                let _ = fs::remove_file(e.path());
            }
        }
    }
    Ok(n)
}

fn write_meta(dir: &Path) -> Result<(), String> {
    let meta = json!({
        "format": FORMAT,
        "version": VERSION,
        "app_version": env!("CARGO_PKG_VERSION"),
        "exported_at": now_iso(),
    });
    fs::write(dir.join("meta.json"), pretty(&meta)).map_err(|e| e.to_string())
}

// ---------- Git ----------

pub async fn git_available() -> bool {
    Command::new("git").arg("--version").stdout(Stdio::null()).stderr(Stdio::null()).status().await.map(|s| s.success()).unwrap_or(false)
}

/// Runs `git -C dir args…`; Ok(stdout) on success, Err(redacted stderr) otherwise.
async fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(dir)
        .args(["-c", "user.name=Teacher Aristotle", "-c", "user.email=teacher-aristotle@localhost", "-c", "commit.gpgsign=false"])
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let out = match tokio::time::timeout(GIT_TIMEOUT, cmd.output()).await {
        Ok(Ok(o)) => o,
        Ok(Err(e)) => return Err(format!("could not run git: {e}")),
        Err(_) => return Err(format!("git {} timed out", args.first().copied().unwrap_or(""))),
    };
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        let msg = err.lines().rfind(|l| !l.trim().is_empty()).unwrap_or("git failed").trim().to_string();
        Err(redact(&msg))
    }
}

async fn ensure_repo(dir: &Path, remote: &str) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    }
    if !dir.join(".git").exists() {
        git(dir, &["init", "-q", "-b", "main"]).await?;
    }
    if git(dir, &["remote", "get-url", "origin"]).await.is_ok() {
        git(dir, &["remote", "set-url", "origin", remote]).await?;
    } else {
        git(dir, &["remote", "add", "origin", remote]).await?;
    }
    Ok(())
}

/// True when `origin/main` exists after a fetch (an empty remote has none).
async fn fetch_main(dir: &Path) -> bool {
    let _ = git(dir, &["fetch", "-q", "origin", "main"]).await;
    git(dir, &["rev-parse", "--verify", "-q", "origin/main"]).await.is_ok()
}

pub enum Outcome {
    Pushed(String),
    UpToDate(Option<String>),
}

/// One sync run: export, commit when something changed, push.
pub async fn run(db: &AristotleDB, dir: &Path, remote: &str) -> Result<Outcome, String> {
    validate_remote(remote)?;
    ensure_repo(dir, remote).await?;
    let has_local = git(dir, &["rev-parse", "--verify", "-q", "HEAD"]).await.is_ok();
    let has_remote = fetch_main(dir).await;
    if has_remote && !has_local {
        return Err("The repository already has data from another machine. Use Restore from Git first, or choose an empty repository.".into());
    }
    if has_remote && git(dir, &["merge-base", "--is-ancestor", "origin/main", "HEAD"]).await.is_err() {
        return Err("The repository has changes this machine does not have. Use Restore from Git first, or choose an empty repository.".into());
    }

    let n = write_export(db, dir)?;

    let dirty = !git(dir, &["status", "--porcelain"]).await?.is_empty();
    if dirty {
        write_meta(dir)?;
        git(dir, &["add", "-A"]).await?;
        let stamp = chrono::Local::now().format("%Y-%m-%d %H:%M").to_string();
        let msg = format!("Sync {stamp} - {n} course{}", if n == 1 { "" } else { "s" });
        git(dir, &["commit", "-q", "-m", &msg]).await?;
    }
    let head = git(dir, &["rev-parse", "--short", "HEAD"]).await.ok();
    let ahead = if has_remote {
        git(dir, &["rev-list", "--count", "origin/main..HEAD"]).await.map(|c| c != "0").unwrap_or(true)
    } else {
        head.is_some()
    };
    if !ahead {
        return Ok(Outcome::UpToDate(head));
    }
    git(dir, &["push", "-q", "origin", "HEAD:main"]).await?;
    let _ = git(dir, &["fetch", "-q", "origin", "main"]).await;
    Ok(Outcome::Pushed(head.unwrap_or_default()))
}

// ---------- Restore ----------

fn table_columns(conn: &Connection, table: &str) -> Vec<String> {
    let Ok(mut stmt) = conn.prepare(&format!("PRAGMA table_info({table})")) else { return Vec::new() };
    stmt.query_map([], |r| r.get::<_, String>(1)).map(|rows| rows.flatten().collect()).unwrap_or_default()
}

fn to_sql(v: &Value) -> rusqlite::types::Value {
    use rusqlite::types::Value as V;
    match v {
        Value::Null => V::Null,
        Value::Bool(b) => V::Integer(i64::from(*b)),
        Value::Number(n) => n.as_i64().map(V::Integer).unwrap_or_else(|| V::Real(n.as_f64().unwrap_or(0.0))),
        Value::String(s) => V::Text(s.clone()),
        other => V::Text(other.to_string()),
    }
}

fn insert_rows(conn: &Connection, table: &str, rows: &[Value]) -> Result<(), String> {
    let cols = table_columns(conn, table);
    for row in rows {
        let Some(obj) = row.as_object() else { continue };
        let used: Vec<&String> = cols.iter().filter(|c| obj.contains_key(*c)).collect();
        if used.is_empty() {
            continue;
        }
        let names = used.iter().map(|c| format!("\"{c}\"")).collect::<Vec<_>>().join(", ");
        let marks = (1..=used.len()).map(|i| format!("?{i}")).collect::<Vec<_>>().join(", ");
        let vals: Vec<rusqlite::types::Value> = used.iter().map(|c| to_sql(&obj[*c])).collect();
        conn.execute(&format!("INSERT INTO {table} ({names}) VALUES ({marks})"), rusqlite::params_from_iter(vals))
            .map_err(|e| format!("{table}: {e}"))?;
    }
    Ok(())
}

fn read_json(path: &Path) -> Result<Value, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}

fn arr<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key).and_then(|x| x.as_array()).map(Vec::as_slice).unwrap_or(&[])
}

/// Replaces every data table with the rows found in `dir`. Returns `(safety backup, courses)`.
pub fn import_dir(db: &AristotleDB, dir: &Path) -> Result<(String, i64), String> {
    let meta = read_json(&dir.join("meta.json")).map_err(|_| "This repository has no Teacher Aristotle data (meta.json is missing)".to_string())?;
    if meta["format"].as_str() != Some(FORMAT) {
        return Err("This repository does not hold Teacher Aristotle data".into());
    }
    if meta["version"].as_i64().unwrap_or(0) > VERSION {
        return Err("This copy was written by a newer version of the app. Update the app first.".into());
    }
    let mut course_docs = Vec::new();
    if let Ok(rd) = fs::read_dir(dir.join("courses")) {
        let mut paths: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "json")).collect();
        paths.sort();
        for p in paths {
            course_docs.push(read_json(&p)?);
        }
    }
    let goals = read_json(&dir.join("goals.json")).unwrap_or(Value::Null);
    let habits = read_json(&dir.join("habits.json")).unwrap_or(Value::Null);
    let pomo = read_json(&dir.join("pomodoro.json")).unwrap_or(Value::Null);
    let prefs = read_json(&dir.join("prefs.json")).unwrap_or(Value::Null);

    let backup_dir = backup::backup_dir(&db.db_path);
    let result = db.with_conn(|conn| -> Result<(String, i64), String> {
        let safety = backup::create_from_conn(conn, &backup_dir, "pre-restore", None)?;
        let safety_name = safety["name"].as_str().unwrap_or_default().to_string();
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        tx.execute_batch("PRAGMA defer_foreign_keys = ON;").map_err(|e| e.to_string())?;
        for t in ALL_TABLES.iter().rev() {
            tx.execute(&format!("DELETE FROM {t}"), []).map_err(|e| format!("{t}: {e}"))?;
        }
        insert_rows(&tx, "goals", arr(&goals, "goals"))?;
        // Parents may sort after their children, so all course rows go in before anything else.
        for doc in &course_docs {
            insert_rows(&tx, "courses", std::slice::from_ref(&doc["course"]))?;
        }
        for t in COURSE_TABLES {
            for doc in &course_docs {
                insert_rows(&tx, t, arr(doc, t))?;
            }
        }
        insert_rows(&tx, "habits", arr(&habits, "habits"))?;
        insert_rows(&tx, "habit_logs", arr(&habits, "habit_logs"))?;
        insert_rows(&tx, "pomodoro_sessions", arr(&pomo, "pomodoro_sessions"))?;
        if let Some(p) = prefs.get("ui_prefs").filter(|p| p.is_object()) {
            tx.execute(
                "INSERT INTO settings(key, value) VALUES ('ui_prefs', ?1) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                [p.to_string()],
            )
            .map_err(|e| e.to_string())?;
        }
        let n: i64 = tx.query_row("SELECT COUNT(*) FROM courses", [], |r| r.get(0)).map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;
        Ok((safety_name, n))
    })??;
    db.init_schema()?;
    Ok(result)
}

/// Brings the working clone to `origin/main` and imports it. Returns `(safety, courses, commit)`.
pub async fn restore(db: &AristotleDB, dir: &Path, remote: &str) -> Result<(String, i64, String), String> {
    validate_remote(remote)?;
    ensure_repo(dir, remote).await?;
    if !fetch_main(dir).await {
        return Err("The repository is empty or cannot be reached".into());
    }
    git(dir, &["reset", "-q", "--hard", "origin/main"]).await?;
    git(dir, &["clean", "-q", "-fd"]).await?;
    let commit = git(dir, &["rev-parse", "--short", "HEAD"]).await.unwrap_or_default();
    let (safety, n) = import_dir(db, dir)?;
    Ok((safety, n, commit))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static N: AtomicUsize = AtomicUsize::new(0);

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ta-sync-{tag}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn seeded(dir: &Path) -> AristotleDB {
        let db = AristotleDB::open(Some(dir.join("aristotle.db"))).unwrap();
        db.set_setting("gemini_api_key", "SECRET-GEMINI-123").unwrap();
        db.set_setting("anthropic_api_key", "SECRET-ANTHROPIC-456").unwrap();
        let units = |a: &str, b: &str| vec![crate::db::UnitSeed { name: a.into(), score: Some(10) }, crate::db::UnitSeed { name: b.into(), score: Some(10) }];
        let seeds = vec![
            crate::db::ModuleSeed { name: "Basics".into(), diag: None, units: units("One", "Two") },
            crate::db::ModuleSeed { name: "More".into(), diag: None, units: units("Three", "Four") },
        ];
        let c = db.create_course("Sync Alpha", "goal", 80, "balanced", 45, None, &seeds).unwrap();
        let slug = c["slug"].as_str().unwrap().to_string();
        db.record_answer(&slug, "1.1", "wrong", "check", "missed it", Some("a gap"), None).unwrap();
        db.add_term(&slug, "term", "meaning").unwrap();
        db.add_message(&slug, "user", "hello", "", "", &json!({}), None).unwrap();
        db.create_course("Sync Beta", "", 80, "balanced", 45, None, &seeds).unwrap();
        db
    }

    fn dump(db: &AristotleDB) -> Value {
        db.with_conn(|c| {
            let mut m = Map::new();
            for t in ALL_TABLES {
                let order = if t == "diagnostic_drafts" { "course_id" } else { "id" };
                m.insert(t.into(), Value::Array(backup::rows_json(c, &format!("SELECT * FROM {t} ORDER BY {order}"), &[])));
            }
            Value::Object(m)
        })
        .unwrap()
    }

    fn bare(dir: &Path) -> String {
        let r = dir.join("remote.git");
        let ok = std::process::Command::new("git").args(["init", "-q", "--bare", "-b", "main"]).arg(&r).status().map(|s| s.success()).unwrap_or(false);
        assert!(ok, "git is required for sync tests");
        r.to_string_lossy().to_string()
    }

    fn remote_log(remote: &str) -> Vec<String> {
        let out = std::process::Command::new("git").args(["--git-dir", remote, "log", "--format=%s", "main"]).output().unwrap();
        String::from_utf8_lossy(&out.stdout).lines().map(str::to_string).collect()
    }

    #[test]
    fn url_validation() {
        for ok in ["https://github.com/a/b.git", "https://gitlab.com/a/b", "git@github.com:a/b.git", "/tmp/x/remote.git"] {
            assert!(validate_remote(ok).is_ok(), "{ok}");
        }
        for bad in ["", " https://github.com/a/b", "--upload-pack=x", "ext::sh -c x", "https://user:tok@github.com/a/b", "file:///tmp/x", "http://github.com/a/b", "git@github.com", "relative/path", "https://github.com"] {
            assert!(validate_remote(bad).is_err(), "{bad}");
        }
        assert_eq!(github_repo("https://github.com/a/b.git"), Some(("a".into(), "b".into())));
        assert_eq!(github_repo("git@github.com:a/b"), Some(("a".into(), "b".into())));
        assert_eq!(github_repo("https://gitlab.com/a/b"), None);
        for u in ["https://www.github.com/a/b", "https://GitHub.com/a/b/", "git@GITHUB.COM:a/b.git", "https://github.com:443/a/b.git"] {
            assert_eq!(github_repo(u), Some(("a".into(), "b".into())), "{u}");
        }
        assert_eq!(file_stem("go-basics", 3), "go-basics");
        assert_eq!(file_stem("course-12", 5), "course-5");
        assert_eq!(file_stem(&"x".repeat(81), 12), "course-12");
        assert_eq!(file_stem("a/b", 7), "course-7");
        assert_eq!(md_line("a | b\nc <x>"), "a \\| b c &lt;x>");
    }

    #[test]
    fn redacts_credentials() {
        let r = redact("fatal: unable to access 'https://bob:ghp_secret@github.com/a/b.git/': 403");
        assert!(!r.contains("ghp_secret") && r.contains("https://***@github.com"), "{r}");
        assert_eq!(redact("plain error"), "plain error");
    }

    #[tokio::test]
    async fn sync_commits_only_changes_and_hides_secrets() {
        let d = tmp("run");
        let db = &seeded(&d);
        let remote = bare(&d);
        let repo = d.join("sync-repo");

        assert!(matches!(run(db, &repo, &remote).await.unwrap(), Outcome::Pushed(_)));
        assert_eq!(remote_log(&remote).len(), 1);
        assert!(matches!(run(db, &repo, &remote).await.unwrap(), Outcome::UpToDate(_)));
        assert_eq!(remote_log(&remote).len(), 1);

        db.record_answer("sync-alpha", "1.2", "correct", "check", "ok", None, None).unwrap();
        assert!(matches!(run(db, &repo, &remote).await.unwrap(), Outcome::Pushed(_)));
        let out = std::process::Command::new("git").args(["--git-dir", &remote, "show", "--name-only", "--format=", "main"]).output().unwrap();
        let changed: Vec<String> = String::from_utf8_lossy(&out.stdout).lines().filter(|l| !l.is_empty()).map(str::to_string).collect();
        // meta.json is absent when both syncs fall in the same second (its content is then identical).
        assert!(changed.contains(&"courses/sync-alpha.json".to_string()));
        assert!(changed.contains(&"courses/sync-alpha.md".to_string()));
        let allowed = ["courses/sync-alpha.json", "courses/sync-alpha.md", "README.md", "meta.json"];
        assert!(changed.iter().all(|f| allowed.contains(&f.as_str())), "{changed:?}");

        let page = fs::read_to_string(repo.join("courses/sync-alpha.md")).unwrap();
        assert!(page.starts_with("# Sync Alpha\n"), "{page}");
        assert!(page.contains("| 1.1 | One |") && page.contains("| 1.1 | a gap | open |"), "{page}");
        assert!(page.contains("- **term**: meaning") && page.contains("**You** (") && page.contains("\n> hello\n"), "{page}");
        let readme = fs::read_to_string(repo.join("README.md")).unwrap();
        assert!(readme.contains("| [Sync Alpha](courses/sync-alpha.md) |") && readme.contains("courses/sync-beta.md"), "{readme}");

        db.delete_course("sync-beta").unwrap();
        run(db, &repo, &remote).await.unwrap();
        assert!(!repo.join("courses/sync-beta.json").exists() && !repo.join("courses/sync-beta.md").exists());
        assert!(!fs::read_to_string(repo.join("README.md")).unwrap().contains("sync-beta"));

        let hist = std::process::Command::new("git").args(["--git-dir", &remote, "log", "-p", "main"]).output().unwrap();
        let hist = String::from_utf8_lossy(&hist.stdout);
        assert!(!hist.contains("SECRET-GEMINI-123") && !hist.contains("SECRET-ANTHROPIC-456") && !hist.contains("api_key"));
    }

    #[tokio::test]
    async fn restore_round_trip_keeps_keys_and_makes_backup() {
        let a = tmp("src");
        let db_a = &seeded(&a);
        let remote = bare(&a);
        run(db_a, &a.join("sync-repo"), &remote).await.unwrap();

        let b = tmp("dst");
        let db_b = &AristotleDB::open(Some(b.join("aristotle.db"))).unwrap();
        db_b.set_setting("gemini_api_key", "KEEP-ME").unwrap();
        db_b.create_course("Local Only", "", 80, "balanced", 45, None, &[]).unwrap();

        // A second machine with its own data must not overwrite the repository.
        assert!(run(db_b, &b.join("sync-repo"), &remote).await.is_err());

        let (safety, n, commit) = restore(db_b, &b.join("sync-repo"), &remote).await.unwrap();
        assert_eq!(n, 2);
        assert!(!commit.is_empty());
        assert!(backup::backup_dir(&db_b.db_path).join(&safety).is_file());
        assert_eq!(dump(db_a), dump(db_b));
        assert_eq!(db_b.get_setting("gemini_api_key", ""), "KEEP-ME");

        // After a restore this machine continues the same history.
        db_b.record_answer("sync-alpha", "2.1", "correct", "check", "ok", None, None).unwrap();
        assert!(matches!(run(db_b, &b.join("sync-repo"), &remote).await.unwrap(), Outcome::Pushed(_)));
        // The first machine is now behind and is told so instead of forking history.
        db_a.record_answer("sync-alpha", "2.2", "correct", "check", "ok", None, None).unwrap();
        assert!(run(db_a, &a.join("sync-repo"), &remote).await.is_err());
    }

    #[test]
    fn import_rejects_foreign_repo() {
        let d = tmp("bad");
        let db = AristotleDB::open(Some(d.join("aristotle.db"))).unwrap();
        db.create_course("Stay", "", 80, "balanced", 45, None, &[]).unwrap();
        let repo = d.join("repo");
        fs::create_dir_all(&repo).unwrap();
        assert!(import_dir(&db, &repo).is_err());
        fs::write(repo.join("meta.json"), r#"{"format":"other","version":1}"#).unwrap();
        assert!(import_dir(&db, &repo).is_err());
        assert_eq!(db.list_courses().len(), 1);
    }
}
