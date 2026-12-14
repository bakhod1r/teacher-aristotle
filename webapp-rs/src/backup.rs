//! Safe SQLite backups (online backup API), retention, restore and full JSON export.

use crate::db::AristotleDB;
use chrono::{Local, NaiveDateTime};
use rusqlite::backup::Backup;
use rusqlite::types::ValueRef;
use rusqlite::{Connection, OpenFlags};
use serde_json::{Map, Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const KINDS: [&str; 4] = ["auto", "manual", "pre-migration", "pre-restore"];
const AUTO_MAX_AGE_HOURS: i64 = 20;

/// How many backups of each kind are kept.
pub fn retention(kind: &str) -> usize {
    match kind {
        "auto" => 14,
        "manual" => 10,
        // Each restore makes one; a generous limit keeps the state from before a series of tries.
        "pre-restore" => 30,
        _ => 5,
    }
}

#[derive(Debug)]
pub enum BackupError {
    BadName,
    NotFound,
    Other(String),
}

impl std::fmt::Display for BackupError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BadName => write!(f, "Invalid backup name"),
            Self::NotFound => write!(f, "Backup not found"),
            Self::Other(s) => write!(f, "{s}"),
        }
    }
}

impl From<String> for BackupError {
    fn from(s: String) -> Self {
        Self::Other(s)
    }
}

/// `<directory of the db file>/backups`
pub fn backup_dir(db_path: &Path) -> PathBuf {
    let parent = match db_path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    };
    parent.join("backups")
}

/// Parses `aristotle-YYYYMMDD-HHMMSS-<kind>.db` into (timestamp, kind). Exact pattern only.
pub fn parse_name(name: &str) -> Option<(NaiveDateTime, &'static str)> {
    let rest = name.strip_prefix("aristotle-")?.strip_suffix(".db")?;
    let (date, rest) = rest.split_once('-')?;
    let (time, kind) = rest.split_once('-')?;
    if date.len() != 8 || time.len() != 6 || !date.bytes().all(|b| b.is_ascii_digit()) || !time.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let kind = KINDS.iter().copied().find(|k| *k == kind)?;
    let ts = NaiveDateTime::parse_from_str(&format!("{date}{time}"), "%Y%m%d%H%M%S").ok()?;
    Some((ts, kind))
}

/// Validated path of a backup inside `dir`.
pub fn resolve(dir: &Path, name: &str) -> Result<PathBuf, BackupError> {
    parse_name(name).ok_or(BackupError::BadName)?;
    Ok(dir.join(name))
}

fn info_json(name: &str, size: u64) -> Option<Value> {
    let (ts, kind) = parse_name(name)?;
    Some(json!({
        "name": name,
        "kind": kind,
        "created_at": ts.format("%Y-%m-%dT%H:%M:%S").to_string(),
        "size_bytes": size,
    }))
}

/// All backups, newest first.
pub fn list(dir: &Path) -> Vec<Value> {
    let mut items: Vec<(NaiveDateTime, String, u64)> = Vec::new();
    if let Ok(rd) = fs::read_dir(dir) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if let Some((ts, _)) = parse_name(&name)
                && let Ok(md) = e.metadata()
                && md.is_file()
            {
                items.push((ts, name, md.len()));
            }
        }
    }
    items.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    items.iter().filter_map(|(_, n, s)| info_json(n, *s)).collect()
}

fn integrity_ok(path: &Path) -> Result<(), String> {
    let c = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(|e| format!("cannot open backup: {e}"))?;
    let rows: Vec<String> = c
        .prepare("PRAGMA integrity_check")
        .and_then(|mut s| s.query_map([], |r| r.get::<_, String>(0))?.collect())
        .map_err(|e| format!("integrity check failed: {e}"))?;
    if rows.len() == 1 && rows[0] == "ok" {
        Ok(())
    } else {
        Err(format!("integrity check reported: {}", rows.join("; ")))
    }
}

/// Deletes backups beyond the retention limit for every kind, never touching `protect`.
pub fn prune(dir: &Path, protect: Option<&str>) {
    let all = list(dir); // newest first
    for kind in KINDS {
        let of_kind: Vec<&Value> = all.iter().filter(|v| v["kind"] == kind).collect();
        for v in of_kind.into_iter().skip(retention(kind)) {
            let Some(name) = v["name"].as_str() else { continue };
            if Some(name) == protect || parse_name(name).is_none() {
                continue;
            }
            if let Err(e) = fs::remove_file(dir.join(name)) {
                eprintln!("[aristotle-rs] warning: could not prune backup {name}: {e}");
            }
        }
    }
}

/// Creates a verified backup of `src` (a live connection) in `dir`. Returns the item JSON.
pub fn create_from_conn(src: &Connection, dir: &Path, kind: &str, protect: Option<&str>) -> Result<Value, String> {
    if !KINDS.contains(&kind) {
        return Err(format!("unknown backup kind: {kind}"));
    }
    fs::create_dir_all(dir).map_err(|e| format!("cannot create backup dir: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // Backups contain API keys: keep them private.
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    }
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let partial = dir.join(format!(
        ".partial-{}-{}.tmp",
        std::process::id(),
        SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let _ = fs::remove_file(&partial);
    let cleanup = |partial: &Path| {
        let _ = fs::remove_file(partial);
        for sfx in ["-wal", "-shm", "-journal"] {
            let mut o = partial.as_os_str().to_owned();
            o.push(sfx);
            let _ = fs::remove_file(PathBuf::from(o));
        }
    };
    let written = (|| -> Result<(), String> {
        {
            let mut dst = Connection::open(&partial).map_err(|e| format!("cannot create backup file: {e}"))?;
            {
                let bk = Backup::new(src, &mut dst).map_err(|e| format!("backup init failed: {e}"))?;
                bk.run_to_completion(256, Duration::from_millis(0), None).map_err(|e| format!("backup failed: {e}"))?;
            }
            // Single self-contained file: no -wal/-shm side files.
            dst.query_row("PRAGMA journal_mode = DELETE", [], |_| Ok(())).map_err(|e| format!("backup finalize failed: {e}"))?;
        }
        integrity_ok(&partial)
    })();
    if let Err(e) = written {
        cleanup(&partial);
        return Err(e);
    }
    // Publish under a free name; hard_link fails if the name exists (bump the second and retry).
    let mut ts = Local::now().naive_local();
    let mut published: Option<String> = None;
    for _ in 0..120 {
        let n = format!("aristotle-{}-{kind}.db", ts.format("%Y%m%d-%H%M%S"));
        match fs::hard_link(&partial, dir.join(&n)) {
            Ok(()) => {
                published = Some(n);
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => ts += chrono::Duration::seconds(1),
            Err(e) => {
                cleanup(&partial);
                return Err(format!("cannot finalize backup: {e}"));
            }
        }
    }
    cleanup(&partial);
    let name = published.ok_or_else(|| "no free backup file name".to_string())?;
    let final_path = dir.join(&name);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Err(e) = fs::set_permissions(&final_path, fs::Permissions::from_mode(0o600)) {
            eprintln!("Warning: could not restrict permissions on {}: {e}", final_path.display());
        }
    }
    prune(dir, protect.or(Some(&name)));
    let size = fs::metadata(&final_path).map(|m| m.len()).unwrap_or(0);
    info_json(&name, size).ok_or_else(|| "internal: bad backup name".to_string())
}

/// Backup of the live database held by `db`.
pub fn create(db: &AristotleDB, kind: &str) -> Result<Value, String> {
    let dir = backup_dir(&db.db_path);
    db.with_conn(|c| create_from_conn(c, &dir, kind, None))?
}

/// True when there is no `auto` backup, or the newest one is older than 20 hours.
pub fn auto_due(dir: &Path) -> bool {
    let newest = list(dir).into_iter().find(|v| v["kind"] == "auto");
    let Some(v) = newest else { return true };
    let Some(ts) = v["created_at"].as_str().and_then(|s| NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S").ok()) else {
        return true;
    };
    Local::now().naive_local() - ts > chrono::Duration::hours(AUTO_MAX_AGE_HOURS)
}

pub fn delete(dir: &Path, name: &str) -> Result<(), BackupError> {
    let p = resolve(dir, name)?;
    if !p.is_file() {
        return Err(BackupError::NotFound);
    }
    fs::remove_file(&p).map_err(|e| BackupError::Other(format!("cannot delete backup: {e}")))
}

/// Restores backup `name` into the live connection. Returns (safety backup name, course count).
pub fn restore(db: &AristotleDB, name: &str) -> Result<(String, i64), BackupError> {
    let dir = backup_dir(&db.db_path);
    let path = resolve(&dir, name)?;
    if !path.is_file() {
        return Err(BackupError::NotFound);
    }
    integrity_ok(&path).map_err(BackupError::Other)?;
    let src = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(|e| BackupError::Other(e.to_string()))?;
    let safety = db.with_conn(|conn| -> Result<String, String> {
        // Held under the connection mutex for the whole operation.
        let safety = create_from_conn(conn, &dir, "pre-restore", Some(name))?;
        let safety_name = safety["name"].as_str().unwrap_or_default().to_string();
        {
            let bk = Backup::new(&src, conn).map_err(|e| format!("restore init failed: {e}"))?;
            bk.run_to_completion(256, Duration::from_millis(0), None).map_err(|e| format!("restore failed: {e}"))?;
        }
        conn.execute_batch("PRAGMA foreign_keys = ON;").map_err(|e| format!("pragma failed: {e}"))?;
        conn.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(())).map_err(|e| format!("pragma failed: {e}"))?;
        Ok(safety_name)
    })??;
    drop(src);
    db.init_schema()?;
    db.migrate_zero_start();
    let courses = db.with_conn(|c| c.query_row("SELECT COUNT(*) FROM courses", [], |r| r.get::<_, i64>(0)).unwrap_or(0))?;
    Ok((safety, courses))
}

// ---------- Export ----------

pub(crate) fn rows_json(conn: &Connection, sql: &str, p: &[&dyn rusqlite::ToSql]) -> Vec<Value> {
    let Ok(mut stmt) = conn.prepare(sql) else { return Vec::new() };
    let cols: Vec<String> = stmt.column_names().iter().map(|s| (*s).to_string()).collect();
    let Ok(rows) = stmt.query_map(p, |r| {
        let mut m = Map::new();
        for (i, c) in cols.iter().enumerate() {
            let v = match r.get_ref(i)? {
                ValueRef::Null => Value::Null,
                ValueRef::Integer(n) => json!(n),
                ValueRef::Real(f) => json!(f),
                ValueRef::Text(t) => json!(String::from_utf8_lossy(t)),
                ValueRef::Blob(_) => Value::Null,
            };
            m.insert(c.clone(), v);
        }
        Ok(Value::Object(m))
    }) else {
        return Vec::new();
    };
    rows.flatten().collect()
}

/// Settings keys that hold secrets (never exported). The export only reads `ui_prefs`
/// from the settings table; any pref key that looks secret is dropped as well.
pub const EXCLUDED_SETTINGS: [&str; 2] = ["gemini_api_key", "anthropic_api_key"];

fn looks_secret(k: &str) -> bool {
    let k = k.to_ascii_lowercase();
    ["api_key", "apikey", "token", "secret", "password"].iter().any(|s| k.contains(s)) || EXCLUDED_SETTINGS.contains(&k.as_str())
}

pub fn export_all(db: &AristotleDB) -> Result<Value, String> {
    db.with_conn(|c| {
        let mut courses = rows_json(
            c,
            "SELECT c.*, p.slug AS parent_slug FROM courses c LEFT JOIN courses p ON p.id = c.parent_id ORDER BY c.id",
            &[],
        );
        for course in &mut courses {
            let id = course["id"].as_i64().unwrap_or(-1);
            let p: [&dyn rusqlite::ToSql; 1] = [&id];
            let sub = |table: &str, order: &str| rows_json(c, &format!("SELECT * FROM {table} WHERE course_id = ?1 ORDER BY {order}"), &p);
            let settings = json!({
                "goal": course["goal"], "target": course["target"], "tone": course["tone"],
                "minutes": course["minutes"], "focus_unit": course["focus_unit"], "status": course["status"],
            });
            if let Some(o) = course.as_object_mut() {
                o.insert("settings".into(), settings);
                o.insert("modules".into(), json!(sub("modules", "no")));
                o.insert("units".into(), json!(sub("units", "id")));
                o.insert("gaps".into(), json!(sub("gaps", "id")));
                o.insert("terms".into(), json!(sub("terms", "id")));
                o.insert("evidence".into(), json!(sub("evidence", "id")));
                o.insert("messages".into(), json!(sub("messages", "id")));
                o.insert("score_events".into(), json!(sub("score_events", "id")));
            }
        }
        let prefs_raw: Option<String> = c.query_row("SELECT value FROM settings WHERE key = 'ui_prefs'", [], |r| r.get(0)).ok();
        let mut prefs = prefs_raw.and_then(|s| serde_json::from_str::<Value>(&s).ok()).and_then(|v| v.as_object().cloned()).unwrap_or_default();
        prefs.retain(|k, _| !looks_secret(k));
        json!({
            "format": "teacher-aristotle-export",
            "version": 1,
            "exported_at": Local::now().format("%Y-%m-%dT%H:%M:%S").to_string(),
            "app_version": env!("CARGO_PKG_VERSION"),
            "courses": courses,
            "goals": rows_json(c, "SELECT * FROM goals ORDER BY id", &[]),
            "habits": rows_json(c, "SELECT * FROM habits ORDER BY id", &[]),
            "habit_logs": rows_json(c, "SELECT * FROM habit_logs ORDER BY id", &[]),
            "pomodoro_sessions": rows_json(c, "SELECT * FROM pomodoro_sessions ORDER BY id", &[]),
            "prefs": prefs,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{ModuleSeed, UnitSeed};
    use std::sync::atomic::{AtomicU64, Ordering};

    fn tmp_dir() -> PathBuf {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let d = std::env::temp_dir().join(format!("aristotle_bk_{}_{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn open(dir: &Path) -> AristotleDB {
        AristotleDB::open(Some(dir.join("aristotle.db"))).unwrap()
    }

    fn course(db: &AristotleDB, topic: &str) {
        db.create_course(topic, "", 80, "balanced", 45, None, &[]).unwrap();
    }

    #[test]
    fn creates_valid_listed_backup() {
        let d = tmp_dir();
        let db = open(&d);
        course(&db, "Alpha");
        let b = create(&db, "manual").unwrap();
        let name = b["name"].as_str().unwrap();
        assert_eq!(b["kind"], "manual");
        assert!(b["size_bytes"].as_u64().unwrap() > 0);
        assert!(parse_name(name).is_some());
        let l = list(&backup_dir(&db.db_path));
        assert_eq!(l.len(), 1);
        assert_eq!(l[0]["name"], name);
        let c = Connection::open_with_flags(backup_dir(&db.db_path).join(name), OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        assert_eq!(c.query_row("SELECT COUNT(*) FROM courses", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
    }

    #[test]
    fn retention_keeps_newest_per_kind() {
        let d = tmp_dir();
        let bd = d.join("backups");
        fs::create_dir_all(&bd).unwrap();
        for i in 0..20 {
            for kind in KINDS {
                fs::write(bd.join(format!("aristotle-202601{:02}-120000-{kind}.db", i + 1)), b"x").unwrap();
            }
        }
        fs::write(bd.join("notes.txt"), b"keep").unwrap();
        prune(&bd, None);
        let l = list(&bd);
        for kind in KINDS {
            let names: Vec<&str> = l.iter().filter(|v| v["kind"] == kind).map(|v| v["name"].as_str().unwrap()).collect();
            assert_eq!(names.len(), retention(kind).min(20), "{kind}");
            assert!(names[0].contains("20260120"), "newest kept first");
        }
        assert!(bd.join("notes.txt").exists());
    }

    #[test]
    fn name_validation() {
        let d = tmp_dir();
        for bad in [
            "../x", "/etc/passwd", "..", "", "aristotle-20260101-120000-auto.db/../x", "aristotle-20260101-120000-evil.db",
            "aristotle-2026010-120000-auto.db", "aristotle-20260101-120000-auto.db.partial", "aristotle-20269901-120000-auto.db",
            "../aristotle-20260101-120000-auto.db", "aristotle-20260101-120000-auto.db\0",
        ] {
            assert!(matches!(resolve(&d, bad), Err(BackupError::BadName)), "{bad:?}");
        }
        assert!(resolve(&d, "aristotle-20260101-120000-pre-restore.db").is_ok());
    }

    #[test]
    fn restore_brings_back_data_and_makes_safety_backup() {
        let d = tmp_dir();
        let db = open(&d);
        course(&db, "Alpha");
        let b = create(&db, "manual").unwrap();
        let name = b["name"].as_str().unwrap().to_string();
        db.delete_course("alpha").unwrap();
        course(&db, "Beta");
        assert!(db.get_course_detail("alpha").is_none());
        let (safety, n) = restore(&db, &name).unwrap();
        assert_eq!(n, 1);
        assert!(db.get_course_detail("alpha").is_some());
        assert!(db.get_course_detail("beta").is_none());
        assert!(safety.ends_with("-pre-restore.db"));
        // The safety backup holds the pre-restore state (Beta, no Alpha).
        let c = Connection::open_with_flags(backup_dir(&db.db_path).join(&safety), OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        assert_eq!(c.query_row("SELECT COUNT(*) FROM courses WHERE slug='beta'", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
        assert!(matches!(restore(&db, "../x"), Err(BackupError::BadName)));
        assert!(matches!(restore(&db, "aristotle-20200101-000000-manual.db"), Err(BackupError::NotFound)));
        // Live connection still works after restore.
        course(&db, "Gamma");
        assert!(db.get_course_detail("gamma").is_some());
    }

    #[test]
    fn export_has_courses_and_no_secrets() {
        let d = tmp_dir();
        let db = open(&d);
        let units = vec![UnitSeed { name: "U1".into(), score: None }, UnitSeed { name: "U2".into(), score: None }];
        db.create_course("Alpha", "", 80, "balanced", 45, None, &[ModuleSeed { name: "M1".into(), diag: None, units }]).unwrap();
        db.set_setting("gemini_api_key", "SECRET-GEM").unwrap();
        db.set_setting("anthropic_api_key", "SECRET-ANT").unwrap();
        db.set_setting("ui_prefs", r#"{"theme":"galaxy","my_token":"SECRET-TOK"}"#).unwrap();
        let e = export_all(&db).unwrap();
        assert_eq!(e["format"], "teacher-aristotle-export");
        assert_eq!(e["version"], 1);
        assert_eq!(e["courses"][0]["slug"], "alpha");
        assert_eq!(e["courses"][0]["units"].as_array().unwrap().len(), 2);
        assert_eq!(e["courses"][0]["modules"].as_array().unwrap().len(), 1);
        assert_eq!(e["prefs"]["theme"], "galaxy");
        let s = e.to_string();
        assert!(!s.contains("SECRET") && !s.contains("api_key"));
    }

    #[test]
    fn pre_migration_backup_on_old_schema() {
        let d = tmp_dir();
        let p = d.join("aristotle.db");
        {
            let c = Connection::open(&p).unwrap();
            c.execute_batch(
                "CREATE TABLE goals (id INTEGER PRIMARY KEY AUTOINCREMENT, title TEXT NOT NULL, description TEXT DEFAULT '', target_date TEXT DEFAULT '', status TEXT DEFAULT 'active', created_at TEXT NOT NULL);
                 CREATE TABLE courses (id INTEGER PRIMARY KEY AUTOINCREMENT, slug TEXT UNIQUE NOT NULL, topic TEXT NOT NULL, category TEXT DEFAULT 'General', goal TEXT DEFAULT '', goal_id INTEGER, parent_id INTEGER, target INTEGER DEFAULT 80, tone TEXT DEFAULT 'balanced', minutes INTEGER DEFAULT 45, focus_unit TEXT DEFAULT NULL, status TEXT DEFAULT 'active', created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
                 INSERT INTO courses(slug, topic, created_at, updated_at) VALUES ('old', 'Old', 'x', 'x');",
            )
            .unwrap();
        }
        let db = AristotleDB::open(Some(p.clone())).unwrap();
        let l = list(&backup_dir(&p));
        assert_eq!(l.len(), 1);
        assert_eq!(l[0]["kind"], "pre-migration");
        let c = Connection::open_with_flags(backup_dir(&p).join(l[0]["name"].as_str().unwrap()), OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        // The backup still has the old column and data.
        assert_eq!(c.query_row("SELECT category FROM courses WHERE slug='old'", [], |r| r.get::<_, String>(0)).unwrap(), "General");
        drop(db);
        // Reopen: no new destructive migration, no new backup.
        AristotleDB::open(Some(p.clone())).unwrap();
        assert_eq!(list(&backup_dir(&p)).len(), 1);
    }

    #[test]
    fn fresh_db_makes_no_migration_backup_and_auto_due() {
        let d = tmp_dir();
        let db = open(&d);
        assert!(list(&backup_dir(&db.db_path)).is_empty());
        assert!(auto_due(&backup_dir(&db.db_path)));
        create(&db, "auto").unwrap();
        assert!(!auto_due(&backup_dir(&db.db_path)));
    }
}
