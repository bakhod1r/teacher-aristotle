mod ai;
mod backup;
mod db;
mod sync;

use crate::ai::{
    ChatTurn, DiagAnswer, OutlineOpts, build_thread_history, build_tutor_system_prompt, call_llm, chat_stats_line, generate_diagnostic_questions, generate_topic_questions,
    grade_and_design, grade_diagnostic, norm_stage, plan_evidence, plan_to_seeds, select_weak, stage_label, topic_exists,
    generate_course_outline, generate_goal_roadmap, generate_unit_names,
    get_providers_status, is_valid_provider, parse_aristotle_update, refresh_gemini_models,
};
use crate::db::{AristotleDB, ClearScope, DraftError, EditError, MODULE_HAS_UNITS, MessageError, ModuleSeed, OutlineError, UndoError, today_iso};
use axum::{
    Json, Router, body::Bytes,
    extract::{ConnectInfo, Path as AxumPath, Query, Request, State},
    http::{StatusCode, header},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{delete, get, post},
};
use reqwest::Client;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

const INDEX_HTML: &str = include_str!("../static/index.html");
const STYLES_CSS: &str = include_str!("../static/styles.css");
const APP_JS: &str = include_str!("../static/app.js");

struct AppState {
    db: AristotleDB,
    auto_backup: bool,
    http: Client,
    /// Held for the whole of a Git sync or restore, so only one runs at a time.
    sync_lock: tokio::sync::Mutex<()>,
    /// Remote URL last confirmed private, and when (re-checked after 24 hours).
    sync_private: std::sync::Mutex<Option<(String, std::time::Instant)>>,
}

type SharedState = Arc<AppState>;

fn err_resp(status: StatusCode, msg: impl Into<String>) -> Response {
    (status, Json(json!({ "error": msg.into() }))).into_response()
}

// ---------- Local-only guard (DNS rebinding + cross-site) ----------

/// Hostname part of a Host header value (port stripped, IPv6 keeps its brackets).
fn host_name(authority: &str) -> &str {
    let a = authority.trim();
    if a.starts_with('[') {
        match a.find(']') {
            Some(i) => &a[..=i],
            None => a,
        }
    } else {
        a.split(':').next().unwrap_or(a)
    }
}

/// A name that is easy to type and to find again in the address bar. Names under `.localhost`
/// always resolve to the loopback interface, so accepting it does not widen access.
const FRIENDLY_HOST: &str = "teacher-aristotle.localhost";
/// The same without a suffix, for people who add `127.0.0.1 teacher-aristotle` to /etc/hosts.
const BARE_HOST: &str = "teacher-aristotle";

/// Guards the extra port 80 listener. Without root that port can only be bound on all
/// interfaces, so every connection that does not come from this machine is refused here.
async fn loopback_only(ConnectInfo(peer): ConnectInfo<SocketAddr>, req: Request, next: Next) -> Response {
    if peer.ip().to_canonical().is_loopback() {
        next.run(req).await
    } else {
        (StatusCode::FORBIDDEN, "Local connections only").into_response()
    }
}

/// The address to show and open: the friendly name when the app listens on loopback.
fn public_url(host: &str, port: u16) -> String {
    match host {
        "127.0.0.1" | "localhost" => format!("http://{FRIENDLY_HOST}:{port}"),
        h if h.contains(':') && !h.starts_with('[') => format!("http://[{h}]:{port}"),
        h => format!("http://{h}:{port}"),
    }
}

/// Opens `url` in the default browser. Failure is only reported: the server keeps running.
fn open_browser(url: &str) {
    let opener = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
    let spawned = std::process::Command::new(opener)
        .arg(url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    if let Err(e) = spawned {
        eprintln!("[aristotle-rs] warning: could not open the browser ({opener}: {e}). Open {url} yourself.");
    }
}

/// Private / link-local IPv4 literal or an mDNS `.local` name.
fn is_lan_host(name: &str) -> bool {
    if name.ends_with(".local") && name.len() > ".local".len() {
        return true;
    }
    match name.parse::<std::net::Ipv4Addr>() {
        Ok(ip) => ip.is_private() || ip.is_link_local(),
        Err(_) => false,
    }
}

/// Returns an error message when the request must be rejected.
fn check_request_origin(host_hdr: Option<&str>, origin: Option<&str>, bind_host: &str) -> Result<(), &'static str> {
    let Some(host) = host_hdr else {
        return Err("Missing Host header");
    };
    let name = host_name(host).to_ascii_lowercase();
    let bind = bind_host.trim().to_ascii_lowercase();
    let bind = if bind.contains(':') && !bind.starts_with('[') { format!("[{bind}]") } else { bind };
    let wildcard = matches!(bind.as_str(), "0.0.0.0" | "::" | "[::]");
    if !(matches!(name.as_str(), "localhost" | "127.0.0.1" | "[::1]" | FRIENDLY_HOST | BARE_HOST)
        || name == bind
        || (wildcard && is_lan_host(&name)))
    {
        return Err("Forbidden host");
    }
    if let Some(origin) = origin {
        let rest = origin.split_once("://").map_or(origin, |(_, r)| r);
        let origin_authority = rest.split('/').next().unwrap_or(rest);
        if !origin_authority.eq_ignore_ascii_case(host.trim()) {
            return Err("Cross-origin requests are not allowed");
        }
    }
    Ok(())
}

async fn local_guard(State(bind_host): State<Arc<String>>, req: Request, next: Next) -> Response {
    let host_hdr = req.headers().get(header::HOST).and_then(|v| v.to_str().ok()).map(str::to_owned);
    let origin = req.headers().get(header::ORIGIN).map(|v| v.to_str().unwrap_or("null").to_owned());
    if let Err(msg) = check_request_origin(host_hdr.as_deref(), origin.as_deref(), &bind_host) {
        return err_resp(StatusCode::FORBIDDEN, msg);
    }
    next.run(req).await
}

// ---------- Static UI ----------

async fn serve_index() -> Html<&'static str> {
    Html(INDEX_HTML)
}

async fn serve_css() -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "text/css; charset=utf-8")], STYLES_CSS)
}

async fn serve_js() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "application/javascript; charset=utf-8")],
        APP_JS,
    )
}

// ---------- Core API ----------

async fn api_health() -> Json<Value> {
    Json(json!({ "ok": true, "runtime": "rust" }))
}

async fn api_dashboard(State(st): State<SharedState>) -> Json<Value> {
    Json(st.db.get_dashboard())
}

async fn api_providers(State(st): State<SharedState>) -> Json<Value> {
    refresh_gemini_models(&st.http, &st.db).await;
    Json(get_providers_status(&st.db))
}

async fn api_settings(State(st): State<SharedState>, Json(body): Json<Value>) -> Response {
    if let Some(p) = body.get("active_provider").and_then(|v| v.as_str())
        && matches!(p, "gemini" | "claude-cli" | "claude-api") {
            let _ = st.db.set_setting("active_provider", p);
        }
    if let Some(m) = body.get("gemini_model").and_then(|v| v.as_str())
        && !m.trim().is_empty() {
            let _ = st.db.set_setting("gemini_model", m.trim());
        }
    if let Some(m) = body.get("claude_cli_model").and_then(|v| v.as_str())
        && !m.trim().is_empty() {
            let _ = st.db.set_setting("claude_cli_model", m.trim());
        }
    if let Some(m) = body.get("claude_model").and_then(|v| v.as_str())
        && !m.trim().is_empty() {
            let _ = st.db.set_setting("claude_model", m.trim());
        }
    if let Some(k) = body.get("gemini_api_key").and_then(|v| v.as_str())
        && !k.trim().is_empty() {
            let _ = st.db.set_setting("gemini_api_key", k.trim());
        }
    if let Some(k) = body.get("anthropic_api_key").and_then(|v| v.as_str())
        && !k.trim().is_empty() {
            let _ = st.db.set_setting("anthropic_api_key", k.trim());
        }
    for (flag, key) in [
        ("clear_gemini_api_key", "gemini_api_key"),
        ("clear_anthropic_api_key", "anthropic_api_key"),
    ] {
        if body.get(flag).and_then(|v| v.as_bool()).unwrap_or(false) {
            let _ = st.db.set_setting(key, "");
        }
    }
    // Per-task overrides: {"roles": {"learn": {"provider": "...", "model": "..."}, "plan": {...}}}
    // An empty provider clears the override so the task follows the default provider again.
    for role in ["learn", "plan"] {
        let Some(cfg) = body.get("roles").and_then(|r| r.get(role)) else { continue };
        let p = cfg.get("provider").and_then(|v| v.as_str()).unwrap_or("").trim();
        let m = cfg.get("model").and_then(|v| v.as_str()).unwrap_or("").trim();
        if p.is_empty() {
            let _ = st.db.set_setting(&format!("{role}_provider"), "");
            let _ = st.db.set_setting(&format!("{role}_model"), "");
        } else if is_valid_provider(p) {
            let _ = st.db.set_setting(&format!("{role}_provider"), p);
            let _ = st.db.set_setting(&format!("{role}_model"), m);
        }
    }
    refresh_gemini_models(&st.http, &st.db).await;
    Json(get_providers_status(&st.db)).into_response()
}

// ---------- UI preferences (theme, reading settings, layout) ----------

const PREFS_KEY: &str = "ui_prefs";
const PREFS_MAX_KEYS: usize = 64;
const PREFS_MAX_BYTES: usize = 16 * 1024;

fn load_prefs(db: &AristotleDB) -> serde_json::Map<String, Value> {
    serde_json::from_str::<Value>(&db.get_setting(PREFS_KEY, "{}"))
        .ok()
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

/// Merges `patch` into `current`: scalars and small arrays of strings are stored, `null` deletes a key.
fn merge_prefs(mut current: serde_json::Map<String, Value>, patch: &serde_json::Map<String, Value>) -> Result<serde_json::Map<String, Value>, String> {
    for (k, v) in patch {
        let key_ok = !k.is_empty() && k.len() <= 48 && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !key_ok {
            return Err(format!("Invalid preference key: {k}"));
        }
        match v {
            Value::Null => {
                current.remove(k);
            }
            Value::Bool(_) | Value::Number(_) | Value::String(_) => {
                current.insert(k.clone(), v.clone());
            }
            Value::Array(items) if items.iter().all(|i| i.is_string()) => {
                current.insert(k.clone(), v.clone());
            }
            _ => return Err(format!("Unsupported value for preference: {k}")),
        }
    }
    if current.len() > PREFS_MAX_KEYS {
        return Err("Too many preferences".into());
    }
    Ok(current)
}

async fn api_get_prefs(State(st): State<SharedState>) -> Json<Value> {
    Json(json!({ "prefs": load_prefs(&st.db) }))
}

async fn api_set_prefs(State(st): State<SharedState>, Json(body): Json<Value>) -> Response {
    // {"reset": true} clears everything; {"prefs": {...}} merges.
    if body.get("reset").and_then(|v| v.as_bool()) == Some(true) {
        return match st.db.set_setting(PREFS_KEY, "{}") {
            Ok(()) => Json(json!({ "prefs": {} })).into_response(),
            Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e),
        };
    }
    let Some(patch) = body.get("prefs").and_then(|v| v.as_object()) else {
        return err_resp(StatusCode::BAD_REQUEST, "Expected {\"prefs\": {...}}");
    };
    let merged = match merge_prefs(load_prefs(&st.db), patch) {
        Ok(m) => m,
        Err(e) => return err_resp(StatusCode::BAD_REQUEST, e),
    };
    let raw = Value::Object(merged.clone()).to_string();
    if raw.len() > PREFS_MAX_BYTES {
        return err_resp(StatusCode::BAD_REQUEST, "Preferences are too large");
    }
    match st.db.set_setting(PREFS_KEY, &raw) {
        Ok(()) => Json(json!({ "prefs": merged })).into_response(),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

// ---------- Courses ----------

/// Catalog tree: nested catalogs (flat list with `parent_id`) and the course outlines inside them.
async fn api_catalog(State(st): State<SharedState>) -> Json<Value> {
    Json(st.db.catalog_list())
}

fn clean_text(body: &Value, key: &str, max: usize) -> String {
    body.get(key).and_then(|v| v.as_str()).unwrap_or("").trim().chars().take(max).collect()
}

async fn api_catalog_create(State(st): State<SharedState>, Json(body): Json<Value>) -> Response {
    let name = clean_text(&body, "name", 80);
    if name.is_empty() {
        return err_resp(StatusCode::BAD_REQUEST, "Catalog name is required");
    }
    let parent = body.get("parent_id").and_then(|v| v.as_i64());
    match st.db.catalog_create(&name, parent) {
        Ok(c) => (StatusCode::CREATED, Json(json!({ "catalog": c }))).into_response(),
        Err(e) => err_resp(StatusCode::BAD_REQUEST, e),
    }
}

/// Body: `{ "ids": [3, 1, 4] }` — sibling catalogs in their new order.
async fn api_catalog_reorder(State(st): State<SharedState>, Json(body): Json<Value>) -> Response {
    let ids: Vec<i64> = body
        .get("ids")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_i64()).collect())
        .unwrap_or_default();
    match st.db.catalog_reorder(&ids) {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err_resp(StatusCode::BAD_REQUEST, e),
    }
}

async fn api_catalog_delete(State(st): State<SharedState>, AxumPath(id): AxumPath<i64>) -> Response {
    match st.db.catalog_delete(id) {
        Ok(true) => Json(json!({ "ok": true })).into_response(),
        Ok(false) => err_resp(StatusCode::NOT_FOUND, "Catalog not found"),
        Err(e) => err_resp(StatusCode::BAD_REQUEST, e),
    }
}

/// Adds a course outline to a catalog. `modules` is `[{ "name": str, "units": [str] }]`.
async fn api_catalog_course_add(
    State(st): State<SharedState>,
    AxumPath(id): AxumPath<i64>,
    Json(body): Json<Value>,
) -> Response {
    let topic = clean_text(&body, "topic", 120);
    if topic.is_empty() {
        return err_resp(StatusCode::BAD_REQUEST, "Course name is required");
    }
    let mut modules = Vec::new();
    for m in body.get("modules").and_then(|v| v.as_array()).into_iter().flatten().take(30) {
        let name = clean_text(m, "name", 120);
        let units: Vec<String> = m
            .get("units")
            .and_then(|v| v.as_array())
            .into_iter()
            .flatten()
            .filter_map(|u| u.as_str())
            .map(|u| u.trim().chars().take(200).collect::<String>())
            .filter(|u| !u.is_empty())
            .take(40)
            .collect();
        if !name.is_empty() && !units.is_empty() {
            modules.push(json!({ "name": name, "units": units }));
        }
    }
    if modules.is_empty() {
        return err_resp(StatusCode::BAD_REQUEST, "Add at least one module with one unit");
    }
    match st
        .db
        .catalog_course_add(id, &topic, &clean_text(&body, "goal", 300), &Value::Array(modules))
    {
        Ok(c) => (StatusCode::CREATED, Json(json!({ "course": c }))).into_response(),
        Err(e) => err_resp(StatusCode::BAD_REQUEST, e),
    }
}

async fn api_catalog_course_delete(State(st): State<SharedState>, AxumPath(id): AxumPath<i64>) -> Response {
    match st.db.catalog_course_delete(id) {
        Ok(true) => Json(json!({ "ok": true })).into_response(),
        Ok(false) => err_resp(StatusCode::NOT_FOUND, "Catalog course not found"),
        Err(e) => err_resp(StatusCode::BAD_REQUEST, e),
    }
}

async fn api_list_courses(State(st): State<SharedState>) -> Json<Value> {
    Json(json!({ "courses": st.db.list_courses() }))
}

async fn api_create_course(State(st): State<SharedState>, Json(body): Json<Value>) -> Response {
    let topic = body.get("topic").and_then(|v| v.as_str()).unwrap_or("").trim();
    if topic.is_empty() {
        return err_resp(StatusCode::BAD_REQUEST, "Topic is required");
    }
    let goal = body.get("goal").and_then(|v| v.as_str()).unwrap_or("");
    let mut parent_id = None;
    if let Some(pslug) = body.get("parent").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()) {
        match st.db.course_id_by_slug(pslug) {
            Some(pid) => parent_id = Some(pid),
            None => return err_resp(StatusCode::BAD_REQUEST, format!("Parent course not found: {pslug}")),
        }
    }
    let target = body.get("target").and_then(|v| v.as_i64()).unwrap_or(80);
    let tone = body.get("tone").and_then(|v| v.as_str()).unwrap_or("balanced");
    let minutes = body.get("minutes").and_then(|v| v.as_i64()).unwrap_or(45);
    let provider = body.get("provider").and_then(|v| v.as_str());
    let model = body.get("model").and_then(|v| v.as_str());
    let auto_gen = body.get("auto_generate").and_then(|v| v.as_bool()).unwrap_or(true);

    let (modules, gen_source): (Vec<ModuleSeed>, String) = if let Some(mval) = body.get("modules") {
        if let Ok(parsed) = serde_json::from_value::<Vec<ModuleSeed>>(mval.clone()) {
            (parsed, "manual".into())
        } else if auto_gen {
            generate_course_outline(&st.http, &st.db, topic, goal, provider, model, OutlineOpts::default()).await
        } else {
            (vec![], "manual".into())
        }
    } else if auto_gen {
        generate_course_outline(&st.http, &st.db, topic, goal, provider, model, OutlineOpts::default()).await
    } else {
        (vec![], "manual".into())
    };

    match st
        .db
        .create_course_in(topic, goal, target, tone, minutes, None, parent_id, &modules)
    {
        Ok(course) => (
            StatusCode::CREATED,
            Json(json!({ "course": course, "generated_by": gen_source })),
        )
            .into_response(),
        Err(e) => err_resp(StatusCode::BAD_REQUEST, e),
    }
}

async fn api_get_course(State(st): State<SharedState>, AxumPath(slug): AxumPath<String>) -> Response {
    match st.db.get_course_detail(&slug) {
        Some(c) => Json(c).into_response(),
        None => err_resp(StatusCode::NOT_FOUND, "Course not found"),
    }
}

async fn api_patch_course(
    State(st): State<SharedState>,
    AxumPath(slug): AxumPath<String>,
    Json(body): Json<Value>,
) -> Response {
    let tone = body.get("tone").and_then(|v| v.as_str());
    let target = body.get("target").and_then(|v| v.as_i64());
    let minutes = body.get("minutes").and_then(|v| v.as_i64());
    let parent = body.get("parent").and_then(|v| v.as_str());
    match st
        .db
        .update_course_settings(&slug, tone, target, minutes, parent)
    {
        Ok(c) => Json(c).into_response(),
        Err(e) => err_resp(StatusCode::BAD_REQUEST, e),
    }
}

async fn api_edit_course(
    State(st): State<SharedState>,
    AxumPath(slug): AxumPath<String>,
    Json(body): Json<Value>,
) -> Response {
    match st.db.edit_course(&slug, &body) {
        Ok(c) => Json(c).into_response(),
        Err(EditError::NotFound) => err_resp(StatusCode::NOT_FOUND, "Course not found"),
        Err(EditError::Invalid(m)) => err_resp(StatusCode::BAD_REQUEST, m),
        Err(EditError::Db(m)) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, m),
    }
}

async fn api_delete_course(State(st): State<SharedState>, AxumPath(slug): AxumPath<String>) -> Response {
    match st.db.delete_course(&slug) {
        Ok(true) => Json(json!({ "deleted": true })).into_response(),
        Ok(false) => err_resp(StatusCode::NOT_FOUND, "Course not found"),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

async fn api_set_focus(
    State(st): State<SharedState>,
    AxumPath(slug): AxumPath<String>,
    Json(body): Json<Value>,
) -> Response {
    let unit_code = body.get("unit_code").and_then(|v| v.as_str()).unwrap_or("").trim();
    match st.db.set_focus(&slug, unit_code) {
        Ok(c) => Json(c).into_response(),
        Err(e) => err_resp(StatusCode::BAD_REQUEST, e),
    }
}

async fn api_split_module(
    State(st): State<SharedState>,
    AxumPath(slug): AxumPath<String>,
    Json(body): Json<Value>,
) -> Response {
    let module_no = body.get("module_no").and_then(|v| v.as_i64()).unwrap_or(1);
    let mut units: Vec<String> = body
        .get("units")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();

    let focus = body.get("focus").and_then(Value::as_bool).unwrap_or(false);

    let Some(course) = st.db.get_course_detail(&slug) else {
        return err_resp(StatusCode::NOT_FOUND, "Course not found");
    };
    let mods = course_modules(&course);
    let Some(mname) = mods.iter().find(|(no, _)| *no == module_no).map(|(_, n)| n.clone()) else {
        return err_resp(StatusCode::BAD_REQUEST, format!("Module {module_no} not found"));
    };
    let has_units = course["modules"]
        .as_array()
        .and_then(|a| a.iter().find(|m| m["no"].as_i64() == Some(module_no)))
        .and_then(|m| m["units"].as_array())
        .is_some_and(|u| !u.is_empty());
    if has_units {
        return err_resp(StatusCode::CONFLICT, MODULE_HAS_UNITS);
    }

    if units.is_empty() {
        let path: Vec<String> = course["path"]
            .as_array()
            .map(|p| p.iter().filter_map(|n| n["topic"].as_str().map(String::from)).collect())
            .unwrap_or_default();
        let others: Vec<String> = mods.iter().filter(|(no, _)| *no != module_no).map(|(_, n)| n.clone()).collect();
        units = generate_unit_names(&st.http, &st.db, course["topic"].as_str().unwrap_or(""), &path, &mname, &others).await;
    }

    match st.db.split_module(&slug, module_no, &units, focus) {
        Ok(c) => Json(c).into_response(),
        Err(e) if e == MODULE_HAS_UNITS => err_resp(StatusCode::CONFLICT, e),
        Err(e) => err_resp(StatusCode::BAD_REQUEST, e),
    }
}

async fn api_score(
    State(st): State<SharedState>,
    AxumPath(slug): AxumPath<String>,
    Json(body): Json<Value>,
) -> Response {
    let unit_code = body.get("unit_code").and_then(|v| v.as_str()).unwrap_or("").trim();
    let result = body.get("result").and_then(|v| v.as_str()).unwrap_or("correct").trim();
    let kind = body.get("kind").and_then(|v| v.as_str()).unwrap_or("check").trim();
    let note = body.get("note").and_then(|v| v.as_str()).unwrap_or("").trim();
    let gap_text = body.get("gap_text").and_then(|v| v.as_str());
    let gap_id = body.get("gap_id").and_then(|v| v.as_i64());

    match st
        .db
        .record_answer(&slug, unit_code, result, kind, note, gap_text, gap_id)
    {
        Ok(mut res) => {
            let mastered_before = res["mastered_before"].as_bool().unwrap_or(true);
            if let Some(o) = res.as_object_mut() {
                o.remove("mastered_before");
                o.remove("event_id");
            }
            if let Ok(Some(adv)) = st.db.advance_focus(&slug, unit_code, mastered_before) {
                res["advance"] = adv;
                if let Some(c) = st.db.get_course_detail(&slug) {
                    res["course"] = c;
                }
            }
            Json(res).into_response()
        }
        Err(e) => err_resp(StatusCode::BAD_REQUEST, e),
    }
}

async fn api_undo_grade(
    State(st): State<SharedState>,
    AxumPath(slug): AxumPath<String>,
    body: axum::body::Bytes,
) -> Response {
    let message_id = serde_json::from_slice::<Value>(&body).ok().and_then(|b| b.get("message_id").and_then(Value::as_i64));
    match st.db.undo_last_grade(&slug, message_id) {
        Ok(v) => Json(v).into_response(),
        Err(UndoError::CourseNotFound) => err_resp(StatusCode::NOT_FOUND, "Course not found"),
        Err(UndoError::NothingToUndo) => err_resp(StatusCode::NOT_FOUND, "Nothing to undo"),
        Err(UndoError::Mismatch) => err_resp(StatusCode::CONFLICT, "Only the most recent grade can be undone"),
        Err(UndoError::Stale) => err_resp(StatusCode::CONFLICT, "This grade can no longer be undone"),
        Err(UndoError::Db(m)) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, m),
    }
}

fn message_err(e: MessageError) -> Response {
    match e {
        MessageError::CourseNotFound => err_resp(StatusCode::NOT_FOUND, "Course not found"),
        MessageError::MessageNotFound => err_resp(StatusCode::NOT_FOUND, "Message not found"),
        MessageError::NotUser => err_resp(StatusCode::BAD_REQUEST, "Only your own messages can be edited"),
        MessageError::BadText(m) => err_resp(StatusCode::BAD_REQUEST, m),
        MessageError::NotLatest => err_resp(StatusCode::CONFLICT, "Only the last message you sent in a thread can be sent again"),
        MessageError::GradeLocked => {
            err_resp(StatusCode::CONFLICT, "The tutor's answer was graded and later grades depend on it, so it cannot be replaced")
        }
        MessageError::Db(m) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, m),
    }
}

/// Edits the text of one of the learner's messages in place; replies and grades stay as they are.
async fn api_edit_message(
    State(st): State<SharedState>,
    AxumPath((slug, id)): AxumPath<(String, i64)>,
    Json(body): Json<Value>,
) -> Response {
    let text = body.get("content").and_then(Value::as_str).unwrap_or("");
    match st.db.edit_message_text(&slug, id, text) {
        Ok(msg) => match st.db.get_course_detail(&slug) {
            Some(course) => Json(json!({ "message": msg, "course": course })).into_response(),
            None => err_resp(StatusCode::NOT_FOUND, "Course not found"),
        },
        Err(e) => message_err(e),
    }
}

/// Withdraws the last exchange of a thread (the learner's message, the tutor's reply and its grade)
/// so that the message can be written again and sent through `chat`.
async fn api_rewind_message(State(st): State<SharedState>, AxumPath((slug, id)): AxumPath<(String, i64)>) -> Response {
    match st.db.rewind_exchange(&slug, id) {
        Ok(r) => match st.db.get_course_detail(&slug) {
            Some(course) => Json(json!({ "rewound": r, "course": course })).into_response(),
            None => err_resp(StatusCode::NOT_FOUND, "Course not found"),
        },
        Err(e) => message_err(e),
    }
}

async fn api_add_term(
    State(st): State<SharedState>,
    AxumPath(slug): AxumPath<String>,
    Json(body): Json<Value>,
) -> Response {
    let term = body.get("term").and_then(|v| v.as_str()).unwrap_or("").trim();
    let meaning = body.get("meaning").and_then(|v| v.as_str()).unwrap_or("").trim();
    if term.is_empty() || meaning.is_empty() {
        return err_resp(StatusCode::BAD_REQUEST, "Both term and meaning are required");
    }
    match st.db.add_term(&slug, term, meaning) {
        Ok(c) => Json(c).into_response(),
        Err(e) => err_resp(StatusCode::BAD_REQUEST, e),
    }
}

/// Current code of the unit with this database id, if it still exists in the course.
fn unit_code_by_id(course: &Value, unit_id: i64) -> Option<String> {
    course["modules"].as_array()?.iter().find_map(|m| {
        m["units"].as_array()?.iter().find(|u| u["id"].as_i64() == Some(unit_id)).and_then(|u| u["unit_code"].as_str().map(str::to_string))
    })
}

async fn api_chat(
    State(st): State<SharedState>,
    AxumPath(slug): AxumPath<String>,
    Json(body): Json<Value>,
) -> Response {
    let Some(course) = st.db.get_course_detail(&slug) else {
        return err_resp(StatusCode::NOT_FOUND, "Course not found");
    };
    let user_text = body.get("message").and_then(|v| v.as_str()).unwrap_or("").trim();
    if user_text.is_empty() {
        return err_resp(StatusCode::BAD_REQUEST, "Message cannot be empty");
    }
    if user_text.chars().count() > crate::db::MAX_MESSAGE_CHARS {
        return err_resp(StatusCode::BAD_REQUEST, "Message is too long");
    }
    let provider = body.get("provider").and_then(|v| v.as_str());
    let model = body.get("model").and_then(|v| v.as_str());

    // Thread = messages of the focus unit at request time; stays fixed even if the answer auto-advances.
    let focus_unit_id = course["focus_unit_id"].as_i64();
    let mut history = build_thread_history(course["messages"].as_array().map_or(&[][..], Vec::as_slice), focus_unit_id);
    history.push(ChatTurn { role: "user".into(), content: user_text.into() });

    let system_prompt = build_tutor_system_prompt(&course);
    let (raw_reply, prov_used, model_used) =
        match call_llm(&st.http, &st.db, &system_prompt, &history, provider, model, false, "learn", Some(1200)).await {
            Ok(res) => res,
            Err(e) => return err_resp(StatusCode::BAD_GATEWAY, e),
        };
    println!(
        "{}",
        chat_stats_line(&slug, course["focus_unit"].as_str(), &system_prompt, &history, &raw_reply, &prov_used, &model_used)
    );

    // Persist the user message only now that the LLM call succeeded (no orphan on failure).
    let user_msg = match st.db.add_message(&slug, "user", user_text, "", "", &json!({}), focus_unit_id) {
        Ok(m) => m,
        Err(e) => return err_resp(StatusCode::INTERNAL_SERVER_ERROR, e),
    };

    let (clean_reply, update_opt) = parse_aristotle_update(&raw_reply);
    let mut applied = json!({});
    let mut event_id: Option<i64> = None;

    if let Some(upd) = update_opt {
        // The grade always belongs to the unit in focus when the question was asked; the unit named
        // by the model is used only when the course has no focus unit.
        // The model call can take a while and the outline may have been edited meanwhile, so the code
        // is looked up again by unit id; if that unit is gone the grade is dropped.
        let unit_code: Option<String> = match focus_unit_id {
            Some(id) => st.db.get_course_detail(&slug).and_then(|c| unit_code_by_id(&c, id)),
            None => upd.get("unit").and_then(|v| v.as_str()).map(str::to_string),
        };
        if let (Some(uc), Some(res_str)) = (unit_code.as_deref(), upd.get("result").and_then(|v| v.as_str())) {
            let kind = upd.get("kind").and_then(|v| v.as_str()).unwrap_or("check");
            let note = upd.get("note").and_then(|v| v.as_str()).unwrap_or("AI-graded answer");
            let gap = upd.get("gap").and_then(|v| v.as_str());
            let gap_id = upd.get("gap_id").and_then(|v| v.as_i64());
            if let Ok(sr) = st.db.record_answer(&slug, uc, res_str, kind, note, gap, gap_id) {
                applied["score"] = json!({
                    "unit": sr["unit_code"],
                    "before": sr["before"],
                    "after": sr["after"],
                    "delta": sr["delta"],
                    "notes": sr["notes"],
                });
                event_id = sr["event_id"].as_i64();
                let mastered_before = sr["mastered_before"].as_bool().unwrap_or(true);
                if let Ok(Some(adv)) = st.db.advance_focus(&slug, uc, mastered_before) {
                    applied["advance"] = adv;
                }
            }
        }
        if let Some(terms) = upd.get("terms").and_then(|v| v.as_array()) {
            let mut saved = Vec::new();
            for t in terms {
                if let (Some(tw), Some(tm)) = (t.get("term").and_then(|v| v.as_str()), t.get("meaning").and_then(|v| v.as_str()))
                    && st.db.add_term(&slug, tw, tm).is_ok() {
                        saved.push(tw.to_string());
                    }
            }
            if !saved.is_empty() {
                applied["terms"] = json!(saved);
            }
        }
    }

    let assistant_msg = match st
        .db
        .add_message(&slug, "assistant", &clean_reply, &prov_used, &model_used, &applied, focus_unit_id)
    {
        Ok(m) => m,
        Err(e) => return err_resp(StatusCode::INTERNAL_SERVER_ERROR, e),
    };
    if let (Some(eid), Some(mid)) = (event_id, assistant_msg["id"].as_i64()) {
        let _ = st.db.set_event_message(eid, mid);
    }
    let updated_course = st.db.get_course_detail(&slug).unwrap_or(course);
    Json(json!({
        "user_message": user_msg,
        "assistant_message": assistant_msg,
        "applied": applied,
        "course": updated_course,
    }))
    .into_response()
}

async fn api_clear_chat(State(st): State<SharedState>, AxumPath(slug): AxumPath<String>, body: Bytes) -> Json<Value> {
    let parsed: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let scope = if parsed["orphans"].as_bool() == Some(true) || parsed.get("unit_id").is_some_and(Value::is_null) {
        ClearScope::Orphans
    } else if let Some(u) = parsed["unit_id"].as_i64() {
        ClearScope::Unit(u)
    } else {
        ClearScope::All
    };
    let _ = st.db.clear_messages(&slug, scope);
    Json(json!({ "cleared": true }))
}

// ---------- Goals ----------

/// Creates the module-less container course that groups a goal's generated courses.
fn make_container(
    db: &AristotleDB,
    title: &str,
    target: i64,
    goal_id: Option<i64>,
) -> Option<Value> {
    db.create_course(title, "", target, "balanced", 45, goal_id, &[]).ok()
}

// ---------- Placement diagnostic ----------

fn course_modules(course: &Value) -> Vec<(i64, String)> {
    course["modules"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|m| Some((m["no"].as_i64()?, m["name"].as_str()?.to_string())))
                .collect()
        })
        .unwrap_or_default()
}

async fn api_diag_start(State(st): State<SharedState>, AxumPath(slug): AxumPath<String>) -> Response {
    let Some(course) = st.db.get_course_detail(&slug) else {
        return err_resp(StatusCode::NOT_FOUND, "Course not found");
    };
    let modules = course_modules(&course);
    let topic = course["topic"].as_str().unwrap_or("");
    if modules.is_empty() {
        let (questions, gen_by) =
            generate_topic_questions(&st.http, &st.db, topic, course["goal"].as_str().unwrap_or(""), &course_path(&course)).await;
        let saved = save_draft(&st, &slug, "topic", &questions);
        return Json(json!({ "mode": "topic", "questions": questions, "generated_by": gen_by, "draft_saved": saved })).into_response();
    }
    let (questions, gen_by) = generate_diagnostic_questions(&st.http, &st.db, topic, &modules).await;
    let saved = save_draft(&st, &slug, "modules", &questions);
    Json(json!({ "mode": "modules", "questions": questions, "generated_by": gen_by, "draft_saved": saved })).into_response()
}

/// Best-effort draft upsert; never fails the request.
fn save_draft(st: &SharedState, slug: &str, mode: &str, questions: &impl serde::Serialize) -> bool {
    let Ok(q) = serde_json::to_value(questions) else { return false };
    st.db.save_diag_draft(slug, mode, &q).is_ok()
}

fn draft_err(e: DraftError) -> Response {
    match e {
        DraftError::NotFound(m) => err_resp(StatusCode::NOT_FOUND, m),
        DraftError::Invalid(m) => err_resp(StatusCode::BAD_REQUEST, m),
        DraftError::Db(m) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, m),
    }
}

async fn api_diag_draft_get(State(st): State<SharedState>, AxumPath(slug): AxumPath<String>) -> Response {
    match st.db.get_diag_draft(&slug) {
        Ok(d) => Json(json!({ "draft": d })).into_response(),
        Err(e) => draft_err(e),
    }
}

async fn api_diag_draft_put(
    State(st): State<SharedState>,
    AxumPath(slug): AxumPath<String>,
    Json(body): Json<Value>,
) -> Response {
    let idx = body["idx"].as_i64().unwrap_or(0);
    match st.db.update_diag_draft(&slug, &body["answers"], idx) {
        Ok((answered, total)) => Json(json!({ "ok": true, "answered": answered, "total": total })).into_response(),
        Err(e) => draft_err(e),
    }
}

async fn api_diag_draft_delete(State(st): State<SharedState>, AxumPath(slug): AxumPath<String>) -> Response {
    match st.db.delete_diag_draft(&slug) {
        Ok(true) => Json(json!({ "ok": true })).into_response(),
        Ok(false) => err_resp(StatusCode::NOT_FOUND, "Course not found"),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

/// Ancestor topics joined as "A > B" (empty for a top-level course).
fn course_path(course: &Value) -> String {
    course["path"]
        .as_array()
        .map(|p| p.iter().filter_map(|n| n["topic"].as_str()).collect::<Vec<_>>().join(" > "))
        .unwrap_or_default()
}

fn outline_conflict() -> Response {
    err_resp(StatusCode::CONFLICT, "This course already has an outline")
}

fn outline_err(e: OutlineError) -> Response {
    match e {
        OutlineError::NotFound => err_resp(StatusCode::NOT_FOUND, "Course not found"),
        OutlineError::HasOutline => outline_conflict(),
        OutlineError::Db(m) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, m),
    }
}

/// Topic mode of `diagnostic/finish`: one call grades the answers and designs the outline.
async fn diag_finish_topic(st: &SharedState, slug: &str, course: &Value, mut answers: Vec<DiagAnswer>) -> Response {
    answers.retain(|a| a.module_no == 0);
    if answers.is_empty() {
        return err_resp(StatusCode::BAD_REQUEST, "No answers to grade");
    }
    answers.sort_by_key(|a| a.id);
    let topic = course["topic"].as_str().unwrap_or("");
    let (plan, gen_by) =
        grade_and_design(&st.http, &st.db, topic, course["goal"].as_str().unwrap_or(""), &course_path(course), &answers).await;
    let seeds = plan_to_seeds(&plan.modules);
    let evidence = plan_evidence(&today_iso(), &plan);
    if let Err(e) = st.db.add_outline(slug, &seeds, &evidence) {
        return outline_err(e);
    }
    let results: Vec<Value> = answers
        .iter()
        .map(|a| {
            let g = plan.grades.iter().find(|g| g.id == a.id);
            let score = g.map_or(10, |g| g.score);
            json!({
                "module_no": 0,
                "module": stage_label(&a.stage),
                "stage": norm_stage(&a.stage),
                "question": a.question,
                "score": score,
                "verdict": g.map_or("", |g| g.verdict.as_str()),
                "weak": score < ai::DIAG_WEAK_BELOW,
            })
        })
        .collect();
    let outline: Vec<Value> = plan
        .modules
        .iter()
        .zip(&seeds)
        .enumerate()
        .map(|(i, (m, s))| json!({ "no": i + 1, "name": m.name, "known": m.known.clamp(0, 100), "unit_count": s.units.len() }))
        .collect();
    Json(json!({
        "mode": "topic",
        "level": plan.level,
        "summary": plan.summary,
        "results": results,
        "outline": outline,
        "created": [],
        "course": st.db.get_course_detail(slug),
        "generated_by": gen_by,
    }))
    .into_response()
}

async fn api_course_outline(
    State(st): State<SharedState>,
    AxumPath(slug): AxumPath<String>,
    body: Option<Json<Value>>,
) -> Response {
    let Some(course) = st.db.get_course_detail(&slug) else {
        return err_resp(StatusCode::NOT_FOUND, "Course not found");
    };
    if !course_modules(&course).is_empty() {
        return outline_conflict();
    }
    let level = body
        .as_ref()
        .and_then(|b| b.get("level"))
        .and_then(|v| v.as_str())
        .map(|l| l.trim().to_ascii_lowercase())
        .filter(|l| matches!(l.as_str(), "beginner" | "intermediate" | "advanced"))
        .unwrap_or_else(|| "beginner".into());
    let opts = OutlineOpts { level: Some(&level), units_everywhere: true };
    let (seeds, gen_by) = generate_course_outline(
        &st.http,
        &st.db,
        course["topic"].as_str().unwrap_or(""),
        course["goal"].as_str().unwrap_or(""),
        None,
        None,
        opts,
    )
    .await;
    let evidence = [format!("{} outline generated ({level})", today_iso())];
    if let Err(e) = st.db.add_outline(&slug, &seeds, &evidence) {
        return outline_err(e);
    }
    Json(json!({ "course": st.db.get_course_detail(&slug), "generated_by": gen_by })).into_response()
}

async fn api_diag_finish(
    State(st): State<SharedState>,
    AxumPath(slug): AxumPath<String>,
    Json(body): Json<Value>,
) -> Response {
    let Some(course) = st.db.get_course_detail(&slug) else {
        return err_resp(StatusCode::NOT_FOUND, "Course not found");
    };
    let answers: Vec<DiagAnswer> = match body.get("answers").cloned().map(serde_json::from_value) {
        Some(Ok(a)) => a,
        _ => return err_resp(StatusCode::BAD_REQUEST, "answers must be a list of answers"),
    };
    let modules = course_modules(&course);
    if modules.is_empty() {
        return diag_finish_topic(&st, &slug, &course, answers).await;
    }
    // Topic-mode answers (module 0) sent to a course that has gained an outline meanwhile.
    if !answers.is_empty() && answers.iter().all(|a| a.module_no == 0) {
        return outline_conflict();
    }
    let answers: Vec<DiagAnswer> = answers.into_iter().filter(|a| modules.iter().any(|(n, _)| *n == a.module_no)).collect();
    if answers.is_empty() {
        return err_resp(StatusCode::BAD_REQUEST, "No answers to grade");
    }
    let assessed: Vec<(i64, String)> = modules
        .iter()
        .filter(|(n, _)| answers.iter().any(|a| a.module_no == *n))
        .cloned()
        .collect();
    let topic = course["topic"].as_str().unwrap_or("").to_string();
    let (grades, gen_by) = grade_diagnostic(&st.http, &st.db, &topic, &modules, &assessed, &answers).await;

    let scores: Vec<(i64, i64)> = grades.iter().map(|g| (g.module_no, g.score)).collect();
    if let Err(e) = st.db.apply_placement(&slug, &scores) {
        return err_resp(StatusCode::INTERNAL_SERVER_ERROR, e);
    }
    let _ = st.db.delete_diag_draft(&slug);

    let mut created = Vec::new();
    if let Some(pid) = st.db.course_id_by_slug(&slug) {
        let mut existing = st.db.child_topics(pid);
        let s = |k: &str, d: &str| course[k].as_str().unwrap_or(d).to_string();
        let tone = s("tone", "balanced");
        let minutes = course["minutes"].as_i64().unwrap_or(45);
        let target = course["target"].as_i64().unwrap_or(80);
        for g in select_weak(&grades) {
            let t = if g.focus_title.trim().is_empty() { g.module.clone() } else { g.focus_title.trim().to_string() };
            if topic_exists(&existing, &t) {
                continue;
            }
            let goal = format!("Close the gap: {}", g.verdict);
            if let Ok(c) = st.db.create_course_in(&t, &goal, target, &tone, minutes, None, Some(pid), &g.outline) {
                existing.push(t);
                created.push(c);
            }
        }
    }

    let results: Vec<Value> = grades
        .iter()
        .map(|g| json!({ "module_no": g.module_no, "module": g.module, "score": g.score, "verdict": g.verdict, "weak": g.score < ai::DIAG_WEAK_BELOW }))
        .collect();
    Json(json!({
        "mode": "modules",
        "results": results,
        "created": created,
        "course": st.db.get_course_detail(&slug),
        "generated_by": gen_by,
    }))
    .into_response()
}

// ---------- Anki export ----------

/// One CSV field with RFC 4180 quoting.
fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\r', '\n']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// Builds the Anki CSV (BOM + header + terms + open gaps), CRLF line endings.
/// RFC 5987 attr-char percent-encoding for a Content-Disposition `filename*` value.
fn percent_encode_utf8(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn build_anki_csv(terms: &[(String, String)], gaps: &[(String, String, String)]) -> String {
    let mut out = String::from("\u{feff}Front,Back,Tags\r\n");
    for (t, m) in terms {
        out.push_str(&format!("{},{},{}\r\n", csv_field(t), csv_field(m), "aristotle term"));
    }
    for (code, name, text) in gaps {
        let front = format!("Unit {code}: {name}");
        out.push_str(&format!("{},{},{}\r\n", csv_field(&front), csv_field(text), "aristotle gap"));
    }
    out
}

async fn api_export_csv(State(st): State<SharedState>, AxumPath(slug): AxumPath<String>) -> Response {
    let Some((terms, gaps)) = st.db.export_rows(&slug) else {
        return err_resp(StatusCode::NOT_FOUND, "Course not found");
    };
    let safe: String = slug
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    (
        [
            (header::CONTENT_TYPE, "text/csv; charset=utf-8".to_string()),
            // ASCII fallback name plus the real (possibly Cyrillic) name per RFC 6266 / 5987.
            (
                header::CONTENT_DISPOSITION,
                format!(
                    "attachment; filename=\"{safe}-anki.csv\"; filename*=UTF-8''{}-anki.csv",
                    percent_encode_utf8(&slug)
                ),
            ),
        ],
        build_anki_csv(&terms, &gaps),
    )
        .into_response()
}

// ---------- Activity ----------

async fn api_activity(State(st): State<SharedState>, Query(q): Query<HashMap<String, String>>) -> Json<Value> {
    let days = q.get("days").and_then(|d| d.parse::<i64>().ok()).unwrap_or(365);
    Json(st.db.get_activity(days))
}

// ---------- Onboarding ----------

/// (pomodoro mode, theme) recommendation.
fn recommend(minutes_per_day: i64, style: &str) -> (&'static str, &'static str) {
    let pomodoro = if minutes_per_day < 30 {
        "sprint"
    } else if minutes_per_day >= 90 {
        "deep"
    } else {
        "focus"
    };
    let theme = match style {
        "gentle" => "parchment",
        "strict" => "midnight",
        _ => "violet",
    };
    (pomodoro, theme)
}

fn level_target(level: &str) -> i64 {
    match level {
        "beginner" => 80,
        "advanced" => 90,
        _ => 85,
    }
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

async fn api_onboarding(State(st): State<SharedState>, Json(body): Json<Value>) -> Response {
    let goal = body.get("goal").and_then(|v| v.as_str()).unwrap_or("").trim();
    if goal.is_empty() {
        return err_resp(StatusCode::BAD_REQUEST, "Goal is required");
    }
    let pick = |key: &str, allowed: &[&'static str], default: &'static str| -> &'static str {
        let v = body.get(key).and_then(|v| v.as_str()).unwrap_or("").trim().to_ascii_lowercase();
        allowed.iter().find(|a| **a == v).copied().unwrap_or(default)
    };
    let level = pick("level", &["beginner", "intermediate", "advanced"], "intermediate");
    let style = pick("style", &["strict", "balanced", "gentle"], "balanced");
    let minutes_per_day = body.get("minutes_per_day").and_then(|v| v.as_i64()).unwrap_or(45);
    let minutes = minutes_per_day.clamp(5, 240);

    // Shown to the user on the goal card.
    let summary = format!("{} level · {minutes} min/day · {style} style", capitalize(level));
    // Sent to the planning model only.
    let desc = format!(
        "Level: {level}. Study time: {minutes} minutes per day. Teaching style: {style}. \
         Size the roadmap (number of courses, depth, pacing) for this level and daily time budget."
    );
    let goal_rec = match st.db.create_goal(goal, &summary, "") {
        Ok(g) => g,
        Err(e) => return err_resp(StatusCode::INTERNAL_SERVER_ERROR, e),
    };
    let gid = goal_rec["id"].as_i64();
    let (specs, gen_source) = generate_goal_roadmap(&st.http, &st.db, goal, &desc, None, None).await;

    let parent = make_container(&st.db, goal, level_target(level), gid);
    let parent_id = parent.as_ref().and_then(|p| p["id"].as_i64());
    let mut courses = Vec::new();
    for spec in specs {
        if let Ok(c) = st.db.create_course_in(
            &spec.topic,
            &spec.goal,
            level_target(level),
            style,
            minutes,
            gid,
            parent_id,
            &spec.modules,
        ) {
            courses.push(c);
        }
    }

    let existing: Vec<String> = st
        .db
        .list_habits()
        .iter()
        .filter_map(|h| h["title"].as_str().map(|t| t.trim().to_lowercase()))
        .collect();
    let mut habits = st.db.list_habits();
    for (title, color) in [
        (format!("Study {minutes_per_day} min today"), "#7C3AED"),
        ("Clear due spaced reviews".to_string(), "#0891B2"),
    ] {
        if !existing.contains(&title.to_lowercase())
            && let Ok(res) = st.db.create_habit(&title, color) {
                habits = res["habits"].as_array().cloned().unwrap_or(habits);
            }
    }

    let (pomodoro, theme) = recommend(minutes_per_day, style);
    (
        StatusCode::CREATED,
        Json(json!({
            "goal": goal_rec,
            "parent": parent,
            "courses": courses,
            "generated_by": gen_source,
            "habits": habits,
            "recommend": { "pomodoro": pomodoro, "theme": theme },
        })),
    )
        .into_response()
}

// ---------- Habits & Pomodoro ----------

async fn api_list_habits(State(st): State<SharedState>) -> Json<Value> {
    Json(json!({
        "habits": st.db.list_habits(),
        "pomodoro": st.db.get_pomodoro_stats(),
    }))
}

async fn api_create_habit(State(st): State<SharedState>, Json(body): Json<Value>) -> Response {
    let title = body.get("title").and_then(|v| v.as_str()).unwrap_or("");
    let color = body.get("color").and_then(|v| v.as_str()).unwrap_or("#7C3AED");
    match st.db.create_habit(title, color) {
        Ok(res) => (StatusCode::CREATED, Json(res)).into_response(),
        Err(e) => err_resp(StatusCode::BAD_REQUEST, e),
    }
}

async fn api_toggle_habit(
    State(st): State<SharedState>,
    AxumPath(id): AxumPath<i64>,
    body: Option<Json<Value>>,
) -> Response {
    let date_opt = body
        .as_ref()
        .and_then(|b| b.get("date"))
        .and_then(|v| v.as_str());
    match st.db.toggle_habit(id, date_opt) {
        Ok(res) => Json(res).into_response(),
        Err(e) => err_resp(StatusCode::BAD_REQUEST, e),
    }
}

async fn api_delete_habit(State(st): State<SharedState>, AxumPath(id): AxumPath<i64>) -> Response {
    match st.db.delete_habit(id) {
        Ok(res) => Json(res).into_response(),
        Err(e) => err_resp(StatusCode::BAD_REQUEST, e),
    }
}

async fn api_pomodoro_complete(State(st): State<SharedState>, Json(body): Json<Value>) -> Response {
    let mode = body.get("mode").and_then(|v| v.as_str()).unwrap_or("focus");
    let duration = body.get("duration_minutes").and_then(|v| v.as_i64()).unwrap_or(25);
    let slug = body.get("course_slug").and_then(|v| v.as_str()).unwrap_or("");
    match st.db.log_pomodoro(mode, duration, slug) {
        Ok(stats) => Json(json!({ "pomodoro": stats })).into_response(),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

// ---------- Main ----------

const USAGE: &str = "\
teacher-aristotle-web - Mastery Learning Studio (local web app)

USAGE:
    teacher-aristotle-web [OPTIONS]

OPTIONS:
    --host <addr>     Address to bind                 (default: 127.0.0.1)
    --port <port>     TCP port to listen on           (default: 3847)
    --db <path>       SQLite database file            (default: $TEACHER_ARISTOTLE_DB, else
                                                       $TEACHER_ARISTOTLE_DIR/aristotle.db,
                                                       else ~/.teacher-aristotle/aristotle.db)
    --no-backup       Disable automatic backups (for tests/scratch databases)
    --open            Open the app in the default browser after starting
    --short-url       Also answer on port 80, for this machine only, so the address
                      needs no port: http://teacher-aristotle.localhost
    -h, --help        Print this help and exit
    -V, --version     Print version and exit

ENVIRONMENT:
    TEACHER_ARISTOTLE_DB     Database path (the --db flag wins)
    TEACHER_ARISTOTLE_DIR    Data directory used when no DB path is given
    TEACHER_ARISTOTLE_TODAY  Override today's date (YYYY-MM-DD), for testing

BACKUPS:
    Stored in <db directory>/backups/ (auto, manual, pre-migration, pre-restore).
";

#[derive(Debug, PartialEq)]
struct Config {
    host: String,
    port: u16,
    db: Option<PathBuf>,
    backup: bool,
    open: bool,
    short_url: bool,
}

#[derive(Debug, PartialEq)]
enum Cli {
    Run(Config),
    Help,
    Version,
}

/// Parses command-line arguments (without argv[0]). `env_db` is the `TEACHER_ARISTOTLE_DB` fallback.
fn parse_args<I: IntoIterator<Item = String>>(args: I, env_db: Option<String>) -> Result<Cli, String> {
    let mut cfg = Config { host: "127.0.0.1".to_string(), port: 3847, db: None, backup: true, open: false, short_url: false };
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(Cli::Help),
            "-V" | "--version" => return Ok(Cli::Version),
            "--no-backup" => cfg.backup = false,
            "--open" => cfg.open = true,
            "--short-url" => cfg.short_url = true,
            "--host" => cfg.host = args.next().ok_or("--host requires a value")?,
            "--port" => {
                let v = args.next().ok_or("--port requires a value")?;
                cfg.port = v.parse::<u16>().map_err(|_| "--port must be an integer between 0 and 65535".to_string())?;
            }
            "--db" => {
                let v = args.next().ok_or("--db requires a value")?;
                if v.trim().is_empty() {
                    return Err("--db requires a non-empty path".to_string());
                }
                cfg.db = Some(PathBuf::from(v));
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    if cfg.db.is_none() {
        cfg.db = env_db.filter(|p| !p.trim().is_empty()).map(PathBuf::from);
    }
    Ok(Cli::Run(cfg))
}

fn die(msg: &str, code: i32) -> ! {
    eprintln!("[aristotle-rs] error: {msg}");
    std::process::exit(code);
}

#[tokio::main]
async fn main() {
    let cfg = match parse_args(std::env::args().skip(1), std::env::var("TEACHER_ARISTOTLE_DB").ok()) {
        Ok(Cli::Help) => {
            print!("{USAGE}");
            return;
        }
        Ok(Cli::Version) => {
            println!("teacher-aristotle-web {}", env!("CARGO_PKG_VERSION"));
            return;
        }
        Ok(Cli::Run(c)) => c,
        Err(e) => {
            eprintln!("[aristotle-rs] error: {e}\nTry 'teacher-aristotle-web --help' for usage.");
            std::process::exit(2);
        }
    };
    let host = cfg.host.clone();

    // 1. Bind first: a taken port must never touch the database.
    let addr: SocketAddr = match format!("{host}:{}", cfg.port).parse() {
        Ok(a) => a,
        Err(_) => {
            eprintln!("[aristotle-rs] error: invalid bind address {host}:{}\nTry 'teacher-aristotle-web --help' for usage.", cfg.port);
            std::process::exit(2);
        }
    };
    let listener = match tokio::net::TcpListener::bind(addr).await {
        Ok(l) => l,
        Err(e) => die(&format!("cannot bind {addr}: {e} (is another instance running?)"), 1),
    };

    // 2. Only now open the database and migrate.
    let db = match AristotleDB::open(cfg.db) {
        Ok(db) => db,
        Err(e) => die(&format!("cannot open database: {e}"), 1),
    };
    let imported = db.import_legacy_json_dir(None);
    if !imported.is_empty() {
        println!("[aristotle-rs] Imported legacy JSON courses: {}", imported.join(", "));
    }
    println!("[aristotle-rs] Teacher Aristotle {}", env!("CARGO_PKG_VERSION"));
    println!("[aristotle-rs] SQLite DB: {}", db.db_path.display());
    if cfg.backup {
        println!("[aristotle-rs] Backups: {} (automatic)", backup::backup_dir(&db.db_path).display());
    } else {
        println!("[aristotle-rs] Automatic backups disabled (--no-backup)");
    }

    let state = Arc::new(AppState {
        db,
        auto_backup: cfg.backup,
        http: Client::builder()
            .timeout(std::time::Duration::from_secs(60))
            .build()
            .expect("HTTP client"),
        sync_lock: tokio::sync::Mutex::new(()),
        sync_private: std::sync::Mutex::new(None),
    });

    if cfg.backup {
        // Git sync: one minute after start, then every hour. A run without changes makes no commit.
        let st = state.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
            loop {
                if st.db.get_setting("sync_enabled", "0") == "1" && !st.db.get_setting("sync_remote_url", "").is_empty() {
                    let _ = sync_once(&st).await;
                }
                tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
            }
        });
    }

    if cfg.backup {
        let st = state.clone();
        tokio::spawn(async move {
            let dir = backup::backup_dir(&st.db.db_path);
            let mut first = true;
            loop {
                let due = !first || backup::auto_due(&dir);
                first = false;
                if due {
                    let st2 = st.clone();
                    match tokio::task::spawn_blocking(move || backup::create(&st2.db, "auto")).await {
                        Ok(Ok(b)) => println!("[aristotle-rs] Automatic backup: {}", b["name"].as_str().unwrap_or("")),
                        Ok(Err(e)) => eprintln!("[aristotle-rs] warning: automatic backup failed: {e}"),
                        Err(e) => eprintln!("[aristotle-rs] warning: automatic backup task failed: {e}"),
                    }
                }
                tokio::time::sleep(std::time::Duration::from_secs(24 * 3600)).await;
            }
        });
    }

    let app = Router::new()
        .route("/", get(serve_index))
        .route("/index.html", get(serve_index))
        .route("/styles.css", get(serve_css))
        .route("/app.js", get(serve_js))
        .route("/api/health", get(api_health))
        .route("/api/dashboard", get(api_dashboard))
        .route("/api/providers", get(api_providers))
        .route("/api/settings", post(api_settings))
        .route("/api/prefs", get(api_get_prefs).post(api_set_prefs))
        .route("/api/catalog", get(api_catalog).post(api_catalog_create))
        .route("/api/catalog/reorder", post(api_catalog_reorder))
        .route("/api/catalog/{id}", delete(api_catalog_delete))
        .route("/api/catalog/{id}/courses", post(api_catalog_course_add))
        .route("/api/catalog/courses/{id}", delete(api_catalog_course_delete))
        .route("/api/courses", get(api_list_courses).post(api_create_course))
        .route(
            "/api/courses/{slug}",
            get(api_get_course).patch(api_patch_course).delete(api_delete_course),
        )
        .route("/api/courses/{slug}/edit", axum::routing::put(api_edit_course))
        .route("/api/courses/{slug}/focus", post(api_set_focus))
        .route("/api/courses/{slug}/split", post(api_split_module))
        .route("/api/courses/{slug}/score", post(api_score))
        .route("/api/courses/{slug}/undo-grade", post(api_undo_grade))
        .route("/api/courses/{slug}/terms", post(api_add_term))
        .route("/api/courses/{slug}/chat", post(api_chat).delete(api_clear_chat))
        .route("/api/courses/{slug}/chat/clear", post(api_clear_chat))
        .route("/api/courses/{slug}/messages/{id}", axum::routing::patch(api_edit_message))
        .route("/api/courses/{slug}/messages/{id}/rewind", post(api_rewind_message))
        .route("/api/courses/{slug}/diagnostic/start", post(api_diag_start))
        .route("/api/courses/{slug}/diagnostic/finish", post(api_diag_finish))
        .route(
            "/api/courses/{slug}/diagnostic/draft",
            get(api_diag_draft_get).put(api_diag_draft_put).delete(api_diag_draft_delete),
        )
        .route("/api/courses/{slug}/outline", post(api_course_outline))
        .route("/api/courses/{slug}/export.csv", get(api_export_csv))
        .route("/api/activity", get(api_activity))
        .route("/api/onboarding", post(api_onboarding))
        .route("/api/habits", get(api_list_habits).post(api_create_habit))
        .route("/api/habits/{id}/toggle", post(api_toggle_habit))
        .route("/api/habits/{id}", delete(api_delete_habit))
        .route("/api/pomodoro/complete", post(api_pomodoro_complete))
        .route("/api/backups", get(api_backups_list).post(api_backups_create))
        .route("/api/backups/restore", post(api_backups_restore))
        .route("/api/backups/{name}", delete(api_backups_delete))
        .route("/api/backups/{name}/download", get(api_backups_download))
        .route("/api/export.json", get(api_export_json))
        .route("/api/sync", get(api_sync_status))
        .route("/api/sync/config", post(api_sync_config))
        .route("/api/sync/run", post(api_sync_run))
        .route("/api/sync/restore", post(api_sync_restore))
        .layer(middleware::from_fn_with_state(Arc::new(host.clone()), local_guard))
        .with_state(state);

    let mut url = public_url(&host, addr.port());
    if cfg.short_url {
        match tokio::net::TcpListener::bind(("0.0.0.0", 80)).await {
            Ok(l80) => {
                let app80 = app.clone().layer(middleware::from_fn(loopback_only));
                tokio::spawn(async move {
                    if let Err(e) = axum::serve(l80, app80.into_make_service_with_connect_info::<SocketAddr>()).await {
                        eprintln!("[aristotle-rs] warning: port 80 listener stopped: {e}");
                    }
                });
                url = format!("http://{FRIENDLY_HOST}");
            }
            Err(e) => eprintln!("[aristotle-rs] warning: --short-url: cannot listen on port 80 ({e}); use the address below"),
        }
    }
    println!("[aristotle-rs] URL: {url}");
    if url != format!("http://{addr}") {
        println!("[aristotle-rs] Also at: http://{addr}");
    }
    if cfg.open {
        open_browser(&url);
    }
    if let Err(e) = axum::serve(listener, app).await {
        die(&format!("server error: {e}"), 1);
    }
}

// ---------- Git sync ----------

async fn sync_status_json(st: &SharedState) -> Value {
    let get = |k: &str| {
        let v = st.db.get_setting(k, "");
        if v.is_empty() { Value::Null } else { json!(v) }
    };
    json!({
        "enabled": st.db.get_setting("sync_enabled", "0") == "1",
        "remote_url": st.db.get_setting("sync_remote_url", ""),
        "running": st.sync_lock.try_lock().is_err(),
        "last_at": get("sync_last_at"),
        "last_status": get("sync_last_status"),
        "last_error": get("sync_last_error"),
        "last_commit": get("sync_last_commit"),
        "dir": sync::sync_dir(&st.db.db_path).display().to_string(),
        "git_available": sync::git_available().await,
        "interval_minutes": 60,
    })
}

/// A github.com repository that answers an anonymous API request is public: refuse to push to it.
/// Refuses github.com repositories that are public, or whose visibility cannot be confirmed.
/// An anonymous API request answers 200 for a public repository and 404 for a private one.
async fn check_remote_private(st: &SharedState, remote: &str) -> Result<(), String> {
    let Some((owner, repo)) = sync::github_repo(remote) else { return Ok(()) };
    const DAY: std::time::Duration = std::time::Duration::from_secs(24 * 3600);
    if let Ok(g) = st.sync_private.lock()
        && matches!(&*g, Some((u, at)) if u == remote && at.elapsed() < DAY)
    {
        return Ok(());
    }
    let url = format!("https://api.github.com/repos/{owner}/{repo}");
    let req = st.http.get(url).header("User-Agent", "teacher-aristotle").timeout(std::time::Duration::from_secs(10));
    match req.send().await.map(|r| r.status()) {
        Ok(StatusCode::NOT_FOUND) => {
            if let Ok(mut g) = st.sync_private.lock() {
                *g = Some((remote.to_string(), std::time::Instant::now()));
            }
            Ok(())
        }
        Ok(s) if s.is_success() => Err("This repository is public. Use a private repository for your learning data.".into()),
        _ => Err("Could not confirm that the repository is private (GitHub did not answer). Nothing was pushed; try again later.".into()),
    }
}

/// One guarded sync run; records the outcome in settings. Err = (status, message).
async fn sync_once(st: &SharedState) -> Result<(), (StatusCode, String)> {
    let remote = st.db.get_setting("sync_remote_url", "");
    if remote.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "Set a repository URL first".into()));
    }
    let Ok(_guard) = st.sync_lock.try_lock() else {
        return Err((StatusCode::CONFLICT, "A sync is already running".into()));
    };
    let result = match check_remote_private(st, &remote).await {
        Err(e) => Err(e),
        Ok(()) => sync::run(&st.db, &sync::sync_dir(&st.db.db_path), &remote).await,
    };
    let _ = st.db.set_setting("sync_last_at", &db::now_iso());
    match result {
        Ok(outcome) => {
            let (status, commit) = match outcome {
                sync::Outcome::Pushed(c) => ("ok", c),
                sync::Outcome::UpToDate(c) => ("up_to_date", c.unwrap_or_default()),
            };
            let _ = st.db.set_setting("sync_last_status", status);
            let _ = st.db.set_setting("sync_last_error", "");
            let _ = st.db.set_setting("sync_last_commit", &commit);
            if status == "ok" {
                println!("[aristotle-rs] Git sync: pushed {commit}");
            }
            Ok(())
        }
        Err(e) => {
            let _ = st.db.set_setting("sync_last_status", "error");
            let _ = st.db.set_setting("sync_last_error", &e);
            eprintln!("[aristotle-rs] warning: git sync failed: {e}");
            Err((StatusCode::BAD_GATEWAY, e))
        }
    }
}

async fn api_sync_status(State(st): State<SharedState>) -> Json<Value> {
    Json(sync_status_json(&st).await)
}

async fn api_sync_config(State(st): State<SharedState>, Json(body): Json<Value>) -> Response {
    let url = body.get("remote_url").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    let enabled = body.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false);
    if url.is_empty() {
        if enabled {
            return err_resp(StatusCode::BAD_REQUEST, "Set a repository URL before turning sync on");
        }
    } else if let Err(e) = sync::validate_remote(&url) {
        return err_resp(StatusCode::BAD_REQUEST, e);
    }
    let _ = st.db.set_setting("sync_remote_url", &url);
    let _ = st.db.set_setting("sync_enabled", if enabled { "1" } else { "0" });
    Json(sync_status_json(&st).await).into_response()
}

async fn api_sync_run(State(st): State<SharedState>) -> Response {
    match sync_once(&st).await {
        // A failed run is still reported through the status object (last_status = "error").
        Ok(()) | Err((StatusCode::BAD_GATEWAY, _)) => Json(sync_status_json(&st).await).into_response(),
        Err((code, msg)) => err_resp(code, msg),
    }
}

async fn api_sync_restore(State(st): State<SharedState>) -> Response {
    let remote = st.db.get_setting("sync_remote_url", "");
    if remote.is_empty() {
        return err_resp(StatusCode::BAD_REQUEST, "Set a repository URL first");
    }
    let Ok(_guard) = st.sync_lock.try_lock() else {
        return err_resp(StatusCode::CONFLICT, "A sync is already running");
    };
    match sync::restore(&st.db, &sync::sync_dir(&st.db.db_path), &remote).await {
        Ok((safety, courses, commit)) => {
            Json(json!({ "ok": true, "courses": courses, "safety_backup": safety, "commit": commit })).into_response()
        }
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

// ---------- Backups & export ----------

fn backup_err(e: backup::BackupError) -> Response {
    match e {
        backup::BackupError::BadName => err_resp(StatusCode::BAD_REQUEST, "Invalid backup name"),
        backup::BackupError::NotFound => err_resp(StatusCode::NOT_FOUND, "Backup not found"),
        backup::BackupError::Other(m) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, m),
    }
}

async fn api_backups_list(State(st): State<SharedState>) -> Json<Value> {
    let dir = backup::backup_dir(&st.db.db_path);
    Json(json!({
        "dir": dir.display().to_string(),
        "auto_enabled": st.auto_backup,
        "backups": backup::list(&dir),
    }))
}

async fn api_backups_create(State(st): State<SharedState>) -> Response {
    let st2 = st.clone();
    match tokio::task::spawn_blocking(move || backup::create(&st2.db, "manual")).await {
        Ok(Ok(b)) => Json(json!({ "backup": b })).into_response(),
        Ok(Err(e)) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn api_backups_restore(State(st): State<SharedState>, Json(body): Json<Value>) -> Response {
    let name = body.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let st2 = st.clone();
    let n2 = name.clone();
    match tokio::task::spawn_blocking(move || backup::restore(&st2.db, &n2)).await {
        Ok(Ok((safety, courses))) => {
            Json(json!({ "ok": true, "restored": name, "safety_backup": safety, "courses": courses })).into_response()
        }
        Ok(Err(e)) => backup_err(e),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn api_backups_delete(State(st): State<SharedState>, AxumPath(name): AxumPath<String>) -> Response {
    match backup::delete(&backup::backup_dir(&st.db.db_path), &name) {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => backup_err(e),
    }
}

async fn api_backups_download(State(st): State<SharedState>, AxumPath(name): AxumPath<String>) -> Response {
    let dir = backup::backup_dir(&st.db.db_path);
    let path = match backup::resolve(&dir, &name) {
        Ok(p) => p,
        Err(e) => return backup_err(e),
    };
    match tokio::fs::read(&path).await {
        Ok(bytes) => (
            [
                (header::CONTENT_TYPE, "application/vnd.sqlite3".to_string()),
                (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{name}\"")),
            ],
            bytes,
        )
            .into_response(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => backup_err(backup::BackupError::NotFound),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn api_export_json(State(st): State<SharedState>) -> Response {
    match backup::export_all(&st.db) {
        Ok(v) => {
            let fname = format!("teacher-aristotle-export-{}.json", chrono::Local::now().format("%Y-%m-%d"));
            (
                [
                    (header::CONTENT_TYPE, "application/json".to_string()),
                    (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{fname}\"")),
                ],
                serde_json::to_string_pretty(&v).unwrap_or_default(),
            )
                .into_response()
        }
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn prefs_merge_rules() {
        let cur = serde_json::Map::new();
        let patch = json!({"theme": "galaxy", "read_size": 5, "bold": true, "collapsed": ["a", "b"]});
        let m = merge_prefs(cur, patch.as_object().unwrap()).unwrap();
        assert_eq!(m["theme"], "galaxy");
        assert_eq!(m["collapsed"], json!(["a", "b"]));
        let m = merge_prefs(m, json!({"theme": null}).as_object().unwrap()).unwrap();
        assert!(!m.contains_key("theme"));
        assert!(merge_prefs(m.clone(), json!({"bad key": 1}).as_object().unwrap()).is_err());
        assert!(merge_prefs(m, json!({"x": {"nested": 1}}).as_object().unwrap()).is_err());
    }

    use super::*;

    fn pa(v: &[&str]) -> Result<Cli, String> {
        parse_args(v.iter().map(|s| (*s).to_string()), None)
    }

    #[test]
    fn cli_parsing() {
        assert_eq!(pa(&["--help"]), Ok(Cli::Help));
        assert_eq!(pa(&["--port", "1", "-V"]), Ok(Cli::Version));
        assert!(pa(&["--bogus"]).is_err());
        assert!(pa(&["--db"]).is_err());
        assert!(pa(&["--port", "x"]).is_err());
        let Ok(Cli::Run(c)) = pa(&["--db", "a.db", "--no-backup", "--port", "9"]) else { panic!() };
        assert_eq!((c.port, c.backup, c.db), (9, false, Some(PathBuf::from("a.db"))));
        let Ok(Cli::Run(c)) = parse_args(Vec::<String>::new(), Some("env.db".into())) else { panic!() };
        assert_eq!(c.db, Some(PathBuf::from("env.db")));
        let Ok(Cli::Run(c)) = parse_args(["--db".to_string(), "flag.db".to_string()], Some("env.db".into())) else { panic!() };
        assert_eq!(c.db, Some(PathBuf::from("flag.db")));
    }

    #[test]
    fn guard_allows_local_and_same_origin() {
        assert!(check_request_origin(Some("localhost:3847"), None, "127.0.0.1").is_ok());
        let friendly = "teacher-aristotle.localhost:3847";
        assert!(check_request_origin(Some(friendly), Some("http://teacher-aristotle.localhost:3847"), "127.0.0.1").is_ok());
        assert!(check_request_origin(Some("Teacher-Aristotle.LOCALHOST:3847"), None, "127.0.0.1").is_ok());
        assert!(check_request_origin(Some(friendly), Some("http://evil.localhost:3847"), "127.0.0.1").is_err());
        assert!(check_request_origin(Some("teacher-aristotle"), Some("http://teacher-aristotle"), "127.0.0.1").is_ok());
        assert!(check_request_origin(Some("teacher-aristotle.localhost"), Some("http://teacher-aristotle.localhost"), "127.0.0.1").is_ok());
        for bad in ["evil.localhost:3847", "teacher-aristotle.evil.example", "teacher-aristotle.localhost.evil.example", "x.teacher-aristotle.localhost"] {
            assert!(check_request_origin(Some(bad), None, "127.0.0.1").is_err(), "{bad}");
        }
        assert_eq!(public_url("127.0.0.1", 3847), "http://teacher-aristotle.localhost:3847");
        assert_eq!(public_url("0.0.0.0", 80), "http://0.0.0.0:80");
        assert_eq!(public_url("::1", 3847), "http://[::1]:3847");
        assert!(check_request_origin(Some("127.0.0.1:3847"), Some("http://127.0.0.1:3847"), "127.0.0.1").is_ok());
        assert!(check_request_origin(Some("[::1]:3847"), Some("http://[::1]:3847"), "127.0.0.1").is_ok());
        assert!(check_request_origin(Some("myhost.lan:3847"), Some("http://myhost.lan:3847"), "myhost.lan").is_ok());
        assert!(check_request_origin(Some("[::1]:1"), None, "::1").is_ok());
    }

    #[test]
    fn guard_rejects_rebinding_and_cross_site() {
        assert!(check_request_origin(Some("evil.example"), None, "127.0.0.1").is_err());
        assert!(check_request_origin(Some("evil.example:3847"), Some("http://evil.example:3847"), "127.0.0.1").is_err());
        assert!(check_request_origin(Some("localhost:3847"), Some("https://evil.example"), "127.0.0.1").is_err());
        assert!(check_request_origin(Some("localhost:3847"), Some("http://localhost:9999"), "127.0.0.1").is_err());
        assert!(check_request_origin(Some("localhost:3847"), Some("null"), "127.0.0.1").is_err());
        assert!(check_request_origin(None, None, "127.0.0.1").is_err());
    }

    #[test]
    fn guard_lan_when_bound_to_wildcard() {
        for h in ["192.168.1.20:3847", "10.0.0.5", "172.16.3.4:1", "172.31.255.1", "169.254.1.1", "phone.local:3847"] {
            assert!(check_request_origin(Some(h), None, "0.0.0.0").is_ok(), "{h}");
            assert!(check_request_origin(Some(h), None, "::").is_ok(), "{h}");
            assert!(check_request_origin(Some(h), None, "127.0.0.1").is_err(), "{h}");
        }
        assert!(check_request_origin(Some("192.168.1.20:3847"), Some("http://192.168.1.20:3847"), "0.0.0.0").is_ok());
        assert!(check_request_origin(Some("192.168.1.20:3847"), Some("http://evil.example"), "0.0.0.0").is_err());
        for h in ["8.8.8.8:3847", "172.32.0.1", "evil.example", "192.169.1.1", ".local"] {
            assert!(check_request_origin(Some(h), None, "0.0.0.0").is_err(), "{h}");
        }
    }

    #[test]
    fn csv_builder_quotes_and_bom() {
        let csv = build_anki_csv(
            &[("a, b".into(), "say \"hi\"".into()), ("Привет".into(), "line1\nline2".into())],
            &[("1.2".into(), "Pin".into(), "gap".into())],
        );
        assert!(csv.starts_with("\u{feff}Front,Back,Tags\r\n"));
        assert!(csv.contains("\"a, b\",\"say \"\"hi\"\"\",aristotle term\r\n"));
        assert!(csv.contains("Привет,\"line1\nline2\",aristotle term\r\n"));
        assert!(csv.contains("Unit 1.2: Pin,gap,aristotle gap\r\n"));
    }

    #[test]
    fn onboarding_mappings() {
        assert_eq!(recommend(10, "gentle"), ("sprint", "parchment"));
        assert_eq!(recommend(29, "balanced"), ("sprint", "violet"));
        assert_eq!(recommend(30, "strict"), ("focus", "midnight"));
        assert_eq!(recommend(89, "x"), ("focus", "violet"));
        assert_eq!(recommend(90, "strict"), ("deep", "midnight"));
        assert_eq!(level_target("beginner"), 80);
        assert_eq!(level_target("intermediate"), 85);
        assert_eq!(level_target("advanced"), 90);
    }
}
