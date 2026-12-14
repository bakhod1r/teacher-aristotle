use crate::db::{AristotleDB, ModuleSeed, UnitSeed, default_home};
use reqwest::Client;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

pub const DEFAULT_GEMINI_MODEL: &str = "gemini-3.8-flash";
pub const DEFAULT_CLAUDE_CLI_MODEL: &str = "sonnet";
pub const DEFAULT_CLAUDE_MODEL: &str = "claude-sonnet-5-5";

/// Truncate to at most `max` characters (never splits a UTF-8 code point).
pub fn truncate_chars(s: &str, max: usize) -> &str {
    match s.char_indices().nth(max) {
        Some((idx, _)) => &s[..idx],
        None => s,
    }
}

#[derive(Debug, Clone)]
pub struct ChatTurn {
    pub role: String,
    pub content: String,
}

fn parse_env_file(path: &Path) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Ok(raw) = fs::read_to_string(path) else {
        return map;
    };
    for line in raw.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let Some((k_raw, v_raw)) = t.split_once('=') else {
            continue;
        };
        let k = k_raw.trim().strip_prefix("export ").unwrap_or(k_raw.trim()).trim();
        let v = v_raw.trim().trim_matches('"').trim_matches('\'');
        if !k.is_empty() && !v.is_empty() {
            map.insert(k.to_string(), v.to_string());
        }
    }
    map
}

fn env_search_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Ok(cwd) = std::env::current_dir() {
        paths.push(cwd.join(".env"));
        if let Some(parent) = cwd.parent() {
            paths.push(parent.join(".env"));
        }
    }
    paths.push(default_home().join(".env"));
    if let Ok(home) = std::env::var("HOME") {
        paths.push(PathBuf::from(home).join(".env"));
    }
    paths
}

pub fn resolve_gemini_token(db: &AristotleDB) -> (String, String) {
    for key in ["GEMINI_API_KEY", "GOOGLE_API_KEY"] {
        if let Ok(v) = std::env::var(key)
            && !v.trim().is_empty() {
                return (v.trim().to_string(), format!("env:{key}"));
            }
    }
    for p in env_search_paths() {
        let parsed = parse_env_file(&p);
        for key in ["GEMINI_API_KEY", "GOOGLE_API_KEY"] {
            if let Some(v) = parsed.get(key) {
                return (v.clone(), format!("file:{}", p.file_name().unwrap_or_default().to_string_lossy()));
            }
        }
    }
    let saved = db.get_setting("gemini_api_key", "");
    if !saved.trim().is_empty() {
        return (saved.trim().to_string(), "settings".to_string());
    }
    (String::new(), "missing".to_string())
}

pub fn resolve_anthropic_token(db: &AristotleDB) -> (String, String) {
    if let Ok(v) = std::env::var("ANTHROPIC_API_KEY")
        && !v.trim().is_empty() {
            return (v.trim().to_string(), "env:ANTHROPIC_API_KEY".to_string());
        }
    for p in env_search_paths() {
        let parsed = parse_env_file(&p);
        if let Some(v) = parsed.get("ANTHROPIC_API_KEY") {
            return (v.clone(), format!("file:{}", p.file_name().unwrap_or_default().to_string_lossy()));
        }
    }
    let saved = db.get_setting("anthropic_api_key", "");
    if !saved.trim().is_empty() {
        return (saved.trim().to_string(), "settings".to_string());
    }
    (String::new(), "missing".to_string())
}

pub fn find_claude_cli() -> Option<String> {
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let cand = dir.join("claude");
            if cand.is_file() {
                return Some(cand.to_string_lossy().to_string());
            }
        }
    }
    let brew = PathBuf::from("/opt/homebrew/bin/claude");
    if brew.is_file() {
        return Some(brew.to_string_lossy().to_string());
    }
    None
}

// ---------- Live Gemini model list ----------

const GEMINI_CACHE_TTL: Duration = Duration::from_secs(3600);

fn gemini_fallback_models() -> Vec<Value> {
    vec![
        json!({"id": "gemini-3.8-flash", "label": "Gemini 3.8 Flash"}),
        json!({"id": "gemini-3.5-flash-lite", "label": "Gemini 3.5 Flash-Lite"}),
        json!({"id": "gemini-2.5-flash", "label": "Gemini 2.5 Flash (legacy)"}),
    ]
}

type ModelCache = Mutex<Option<(Instant, Vec<Value>)>>;

fn gemini_cache() -> &'static ModelCache {
    static CACHE: OnceLock<ModelCache> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(None))
}

/// Cached live model list, or the static fallback when nothing has been fetched.
fn gemini_models_cached() -> Vec<Value> {
    if let Ok(g) = gemini_cache().lock()
        && let Some((_, list)) = g.as_ref() {
            return list.clone();
        }
    gemini_fallback_models()
}

/// Parses a `models.list` response: keeps `gemini*` models that support `generateContent`, newest id first.
pub fn parse_gemini_models(body: &Value) -> Vec<Value> {
    let mut found: Vec<(String, String)> = body["models"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter(|m| {
                    m["supportedGenerationMethods"]
                        .as_array()
                        .is_some_and(|a| a.iter().any(|x| x.as_str() == Some("generateContent")))
                })
                .filter_map(|m| {
                    let id = m["name"].as_str()?.strip_prefix("models/")?;
                    if !id.starts_with("gemini") {
                        return None;
                    }
                    let label = m["displayName"].as_str().filter(|s| !s.is_empty()).unwrap_or(id);
                    Some((id.to_string(), label.to_string()))
                })
                .collect()
        })
        .unwrap_or_default();
    found.sort_by(|a, b| b.0.cmp(&a.0));
    found.into_iter().map(|(id, label)| json!({"id": id, "label": label})).collect()
}

/// Refreshes the Gemini model cache (at most hourly) when a key is configured. Never fails.
pub async fn refresh_gemini_models(http: &Client, db: &AristotleDB) {
    let (tok, _) = resolve_gemini_token(db);
    if tok.is_empty() {
        return;
    }
    if let Ok(g) = gemini_cache().lock()
        && g.as_ref().is_some_and(|(t, _)| t.elapsed() < GEMINI_CACHE_TTL) {
            return;
        }
    // Only a successful fetch is cached; on failure the fallback list is served and the
    // next request retries (e.g. right after the user fixes a bad key).
    if let Some(list) = fetch_gemini_models(http, &tok).await.filter(|l| !l.is_empty())
        && let Ok(mut g) = gemini_cache().lock()
    {
        *g = Some((Instant::now(), list));
    }
}

async fn fetch_gemini_models(http: &Client, token: &str) -> Option<Vec<Value>> {
    let resp = http
        .get("https://generativelanguage.googleapis.com/v1beta/models?pageSize=1000")
        .header("x-goog-api-key", token)
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let body: Value = resp.json().await.ok()?;
    Some(parse_gemini_models(&body))
}

pub fn get_providers_status(db: &AristotleDB) -> Value {
    let (gem_tok, gem_src) = resolve_gemini_token(db);
    let (anth_tok, anth_src) = resolve_anthropic_token(db);
    let claude_bin = find_claude_cli();

    let mut active = db.get_setting("active_provider", "");
    if active.is_empty() {
        active = if !gem_tok.is_empty() {
            "gemini".to_string()
        } else if claude_bin.is_some() {
            "claude-cli".to_string()
        } else if !anth_tok.is_empty() {
            "claude-api".to_string()
        } else {
            "gemini".to_string()
        };
    }

    let gem_model = {
        let m = db.get_setting("gemini_model", DEFAULT_GEMINI_MODEL);
        if m.is_empty() { DEFAULT_GEMINI_MODEL.to_string() } else { m }
    };
    let cli_model = {
        let m = db.get_setting("claude_cli_model", DEFAULT_CLAUDE_CLI_MODEL);
        if m.is_empty() { DEFAULT_CLAUDE_CLI_MODEL.to_string() } else { m }
    };
    let anth_model = {
        let m = db.get_setting("claude_model", DEFAULT_CLAUDE_MODEL);
        if m.is_empty() { DEFAULT_CLAUDE_MODEL.to_string() } else { m }
    };

    let mut status = json!({
        "active_provider": active,
        "models": {
            "gemini": gemini_models_cached(),

            "claude-cli": [
                {"id": "sonnet", "label": "Claude Sonnet (Local CLI)"},
                {"id": "opus", "label": "Claude Opus (Local CLI)"},
                {"id": "haiku", "label": "Claude Haiku (Local CLI)"},
            ],
            "claude-api": [
                {"id": "claude-sonnet-5-5", "label": "Claude Sonnet 5.5"},
                {"id": "claude-opus-5-5", "label": "Claude Opus 5.5"},
                {"id": "claude-haiku-5-5", "label": "Claude Haiku 5.5"},
            ],
        },
        "gemini": {
            "configured": !gem_tok.is_empty(),
            "source": gem_src,
            "model": gem_model,
        },
        "claude_cli": {
            "configured": claude_bin.is_some(),
            "source": claude_bin.unwrap_or_else(|| "not installed".into()),
            "model": cli_model,
        },
        "claude_api": {
            "configured": !anth_tok.is_empty(),
            "source": anth_src,
            "model": anth_model,
        },
    });

    // Per-task model routing: "learn" = tutor chat, "plan" = course / goal generation,
    // "default" = everything else (and the fallback when a task has no override).
    let mut roles = json!({});
    for role in ["default", "learn", "plan"] {
        let (provider, model, inherit) = resolve_role(db, &status, role);
        roles[role] = json!({ "provider": provider, "model": model, "inherit": inherit });
    }
    status["roles"] = roles;
    status
}

pub fn is_valid_provider(p: &str) -> bool {
    matches!(p, "gemini" | "claude-cli" | "claude-api")
}

fn status_key(provider: &str) -> &'static str {
    match provider {
        "claude-cli" => "claude_cli",
        "claude-api" => "claude_api",
        _ => "gemini",
    }
}

/// Returns (provider, model, inherits_default) for a task role.
fn resolve_role(db: &AristotleDB, status: &Value, role: &str) -> (String, String, bool) {
    let provider_model = |p: &str| status[status_key(p)]["model"].as_str().unwrap_or("").to_string();
    if matches!(role, "learn" | "plan") {
        let p = db.get_setting(&format!("{role}_provider"), "");
        if is_valid_provider(&p) {
            let m = db.get_setting(&format!("{role}_model"), "");
            let m = if m.trim().is_empty() { provider_model(&p) } else { m.trim().to_string() };
            return (p, m, false);
        }
    }
    let active = status["active_provider"].as_str().unwrap_or("gemini").to_string();
    let model = provider_model(&active);
    (active, model, true)
}

async fn call_gemini(
    http: &Client,
    system_prompt: &str,
    messages: &[ChatTurn],
    token: &str,
    model: &str,
    json_mode: bool,
) -> Result<String, String> {
    let url = format!("https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent");
    let mut contents: Vec<Value> = messages
        .iter()
        .map(|m| {
            let role = if m.role == "assistant" { "model" } else { "user" };
            json!({ "role": role, "parts": [{ "text": m.content }] })
        })
        .collect();
    if contents.is_empty() {
        contents.push(json!({ "role": "user", "parts": [{ "text": "Start the lesson." }] }));
    }

    let mut gen_cfg = json!({ "temperature": 0.45, "maxOutputTokens": 2048 });
    if json_mode {
        gen_cfg["responseMimeType"] = json!("application/json");
    }

    let payload = json!({
        "system_instruction": { "parts": [{ "text": system_prompt }] },
        "contents": contents,
        "generationConfig": gen_cfg,
    });

    let resp = http
        .post(&url)
        .header("x-goog-api-key", token)
        .json(&payload)
        .send()
        .await
        .map_err(|e| format!("Gemini request failed: {}", e.without_url()))?;
    let status = resp.status();
    let body_text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!("Gemini API HTTP {}: {}", status.as_u16(), truncate_chars(&body_text, 350)));
    }
    let body: Value = serde_json::from_str(&body_text).map_err(|e| format!("Gemini JSON parse error: {e}"))?;
    let parts = body["candidates"][0]["content"]["parts"]
        .as_array()
        .ok_or_else(|| "Gemini returned no candidates".to_string())?;
    let text: String = parts
        .iter()
        .filter_map(|p| p.get("text").and_then(|t| t.as_str()))
        .collect();
    let trimmed = text.trim().to_string();
    if trimmed.is_empty() {
        return Err("Gemini returned empty text".into());
    }
    Ok(trimmed)
}

async fn call_claude_api(
    http: &Client,
    system_prompt: &str,
    messages: &[ChatTurn],
    token: &str,
    model: &str,
) -> Result<String, String> {
    let mut formatted: Vec<Value> = messages
        .iter()
        .filter(|m| m.role == "user" || m.role == "assistant")
        .map(|m| json!({ "role": m.role, "content": m.content }))
        .collect();
    if formatted.is_empty() {
        formatted.push(json!({ "role": "user", "content": "Start the lesson." }));
    }
    let payload = json!({
        "model": model,
        "max_tokens": 2048,
        "system": system_prompt,
        "messages": formatted,
    });
    let resp = http
        .post("https://api.anthropic.com/v1/messages")
        .header("x-api-key", token)
        .header("anthropic-version", "2023-06-01")
        .json(&payload)
        .send()
        .await
        .map_err(|e| format!("Claude API request failed: {}", e.without_url()))?;
    let status = resp.status();
    let body_text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!("Claude API HTTP {}: {}", status.as_u16(), truncate_chars(&body_text, 350)));
    }
    let body: Value = serde_json::from_str(&body_text).map_err(|e| format!("Claude JSON parse error: {e}"))?;
    let blocks = body["content"]
        .as_array()
        .ok_or_else(|| "Claude API returned empty content".to_string())?;
    let text: String = blocks
        .iter()
        .filter(|b| b.get("type").and_then(|t| t.as_str()) == Some("text"))
        .filter_map(|b| b.get("text").and_then(|t| t.as_str()))
        .collect();
    let trimmed = text.trim().to_string();
    if trimmed.is_empty() {
        return Err("Claude API returned empty text".into());
    }
    Ok(trimmed)
}

async fn call_claude_cli(
    system_prompt: &str,
    messages: &[ChatTurn],
    claude_bin: &str,
    model: &str,
) -> Result<String, String> {
    let start = messages.len().saturating_sub(12);
    let mut history_lines = Vec::new();
    for m in &messages[start..] {
        let label = if m.role == "user" { "Student" } else { "Teacher Aristotle" };
        history_lines.push(format!("{label}:\n{}", m.content));
    }
    let hist = if history_lines.is_empty() {
        "Student: Start the lesson.".to_string()
    } else {
        history_lines.join("\n\n")
    };
    let user_prompt = format!("=== CONVERSATION SO FAR ===\n{hist}\n\nRespond as Teacher Aristotle now.");

    // --system-prompt replaces the default Claude Code prompt; --safe-mode skips the user's
    // CLAUDE.md, hooks, skills and MCP servers; --tools "" disables all tools. All are documented
    // in `claude --help`. The prompt itself goes through stdin, not argv.
    let mut cmd = Command::new(claude_bin);
    cmd.arg("-p")
        .arg("--output-format")
        .arg("text")
        .arg("--system-prompt")
        .arg(system_prompt)
        .arg("--safe-mode")
        .arg("--tools")
        .arg("")
        .arg("--no-session-persistence");
    if !model.is_empty() && model != "claude-code-local" {
        cmd.arg("--model").arg(model);
    }
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = cmd.spawn().map_err(|e| format!("Claude CLI failed: {e}"))?;
    let mut stdin = child.stdin.take().ok_or_else(|| "Claude CLI stdin unavailable".to_string())?;
    let writer = tokio::spawn(async move {
        let _ = stdin.write_all(user_prompt.as_bytes()).await;
        // stdin dropped here, closing the pipe
    });
    let waited = tokio::time::timeout(Duration::from_secs(120), child.wait_with_output()).await;
    writer.abort();
    let out = match waited {
        Ok(r) => r.map_err(|e| format!("Claude CLI failed: {e}"))?,
        Err(_) => return Err("Claude CLI timed out after 120s".to_string()),
    };
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let detail = if err.trim().is_empty() {
            String::from_utf8_lossy(&out.stdout).into_owned()
        } else {
            err.into_owned()
        };
        return Err(format!("Claude CLI error: {}", truncate_chars(detail.trim(), 350)));
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if text.is_empty() {
        return Err("Claude CLI returned empty output".into());
    }
    Ok(text)
}

#[allow(clippy::too_many_arguments)] // mirrors the explicit per-request overrides; a struct would only add noise
pub async fn call_llm(
    http: &Client,
    db: &AristotleDB,
    system_prompt: &str,
    messages: &[ChatTurn],
    provider: Option<&str>,
    model: Option<&str>,
    json_mode: bool,
    role: &str,
) -> Result<(String, String, String), String> {
    let status = get_providers_status(db);
    let role_provider = status["roles"][role]["provider"].as_str().unwrap_or("gemini");
    let chosen = provider.map(str::trim).filter(|s| !s.is_empty()).unwrap_or(role_provider);
    // An explicit model wins; otherwise the role's model (if the provider matches), else that provider's default.
    let fallback_model = if chosen == role_provider {
        status["roles"][role]["model"].as_str().unwrap_or("")
    } else {
        status[status_key(chosen)]["model"].as_str().unwrap_or("")
    };
    let m = model.map(str::trim).filter(|s| !s.is_empty()).unwrap_or(fallback_model);

    match chosen {
        "gemini" => {
            let (tok, _) = resolve_gemini_token(db);
            if tok.is_empty() {
                return Err("GEMINI_API_KEY not found. Add it in Settings or set GEMINI_API_KEY in .env.".into());
            }
            let text = call_gemini(http, system_prompt, messages, &tok, m, json_mode).await?;
            Ok((text, "gemini".into(), m.to_string()))
        }
        "claude-cli" => {
            let cbin = find_claude_cli().ok_or_else(|| "Claude CLI is not installed on this machine.".to_string())?;
            let text = call_claude_cli(system_prompt, messages, &cbin, m).await?;
            Ok((text, "claude-cli".into(), m.to_string()))
        }
        "claude-api" => {
            let (tok, _) = resolve_anthropic_token(db);
            if tok.is_empty() {
                return Err("ANTHROPIC_API_KEY not found. Add it in Settings or set ANTHROPIC_API_KEY in .env.".into());
            }
            let text = call_claude_api(http, system_prompt, messages, &tok, m).await?;
            Ok((text, "claude-api".into(), m.to_string()))
        }
        other => Err(format!("Unknown provider: {other}")),
    }
}

pub fn build_tutor_system_prompt(course: &Value) -> String {
    let mut mod_lines = Vec::new();
    if let Some(mods) = course["modules"].as_array() {
        for m in mods {
            let ms = m["score"].as_i64().map(|s| format!("{s}%")).unwrap_or_else(|| "?".into());
            mod_lines.push(format!(
                "- Module {}: {} [{}]",
                m["no"].as_i64().unwrap_or(1),
                m["name"].as_str().unwrap_or(""),
                ms
            ));
            if let Some(units) = m["units"].as_array() {
                for u in units {
                    let mut flags = Vec::new();
                    if u["unit_code"].as_str() == course["focus_unit"].as_str() {
                        flags.push("CURRENT".to_string());
                    }
                    let og = u["open_gaps"].as_i64().unwrap_or(0);
                    if og > 0 {
                        flags.push(format!("{og} gap(s)"));
                    }
                    if let Some(h) = u["held"].as_str() {
                        flags.push(h.to_string());
                    }
                    let fstr = if flags.is_empty() {
                        String::new()
                    } else {
                        format!(" ({})", flags.join(", "))
                    };
                    mod_lines.push(format!(
                        "    * {} {}: {}%{}",
                        u["unit_code"].as_str().unwrap_or(""),
                        u["name"].as_str().unwrap_or(""),
                        u["score"].as_i64().unwrap_or(0),
                        fstr
                    ));
                }
            }
        }
    }

    let mut gap_lines = Vec::new();
    if let Some(gaps) = course["gaps"].as_array() {
        for g in gaps {
            if g["status"].as_str() == Some("open") {
                gap_lines.push(format!(
                    "- Gap #{} (unit {}, {}/2): {}",
                    g["id"].as_i64().unwrap_or(0),
                    g["unit_code"].as_str().unwrap_or(""),
                    g["hits"].as_i64().unwrap_or(0),
                    g["text"].as_str().unwrap_or("")
                ));
            }
        }
    }

    let mut term_lines = Vec::new();
    if let Some(terms) = course["terms"].as_array() {
        let start = terms.len().saturating_sub(12);
        for t in &terms[start..] {
            term_lines.push(format!(
                "- {}: {}",
                t["term"].as_str().unwrap_or(""),
                t["meaning"].as_str().unwrap_or("")
            ));
        }
    }

    let part_of = match course["path"].as_array() {
        Some(p) if !p.is_empty() => format!(
            "\n- Part of: {}",
            p.iter().filter_map(|n| n["topic"].as_str()).collect::<Vec<_>>().join(" > ")
        ),
        _ => String::new(),
    };

    format!(
        r#"You are Teacher Aristotle, a world-class top-0.1% personal tutor using divide-and-conquer mastery pedagogy.

COURSE STATE:
- Topic: {}
- Language: detect it yourself. Always reply in the language of the student's latest message (if they switch language, switch with them); before the student has written anything, use the language of the course topic. Keep technical terms in English.
- Goal: {}{}
- Target Mastery: {}% | Current Overall: {}%
- Tone: {} (strict = challenging, balanced = concise + fair, gentle = encouraging + hints on error)
- Current Focus Unit: {}

CURRICULUM MAP:
{}

OPEN GAPS:
{}

SAVED TERMS:
{}

TEACHING RULES:
1. Structure every teaching reply clearly with up to three Markdown headings (translated to the student's language):
   ## Answer
   (Verdict on the student's previous answer, what was right, what was missing/wrong, full explanation.)
   ## Concept
   (3-6 clear sentences explaining ONE unit using a relatable everyday analogy first, then exact technical terms. Include a small ASCII diagram if the concept has a shape.)
   ## Question
   (ONE focused question — check, apply, or teach-back. Number parts if multi-part. Never give away the method in the question.)
2. Never lecture endlessly. Always end with a concrete question unless the student asked for a summary.
3. AUTOMATIC STATE SYNC: Whenever the student answered a question (or you introduced a new key term), append a compact hidden JSON block at the very end wrapped in <aristotle_update>...</aristotle_update>:
   <aristotle_update>{{"unit": "1.3", "result": "correct", "kind": "check", "note": "short summary", "gap": null, "gap_id": null, "terms": [{{"term": "example", "meaning": "plain meaning"}}]}}</aristotle_update>
   Valid results: "correct", "fast", "hint", "partial:1/2", "wrong", "tell".
   Valid kinds: "check", "apply", "lab", "surprise", "review", "edge", "teachback".
   Include "result" ONLY when the student's last message was an answer to a question you asked. If the student asked a question, requested an explanation, or just said "continue", do NOT include "result" (terms alone are fine); omit the tag entirely when nothing was graded and no new term was introduced.
   Optional "gap_id": an integer. When the student's answer addresses one of the open gaps listed above (Gap #<id>), set "gap_id" to that id: a correct answer counts toward closing it (2 in a row), a wrong or partial answer resets it. For a wrong/partial answer that reveals a NEW misunderstanding, put a short description in "gap" instead (and leave "gap_id" null).
"#,
        course["topic"].as_str().unwrap_or(""),
        course["goal"].as_str().filter(|s| !s.is_empty()).unwrap_or("Mastery"),
        part_of,
        course["target"].as_i64().unwrap_or(80),
        course["overall"].as_i64().unwrap_or(0),
        course["tone"].as_str().unwrap_or("balanced"),
        course["focus_unit"].as_str().unwrap_or("None yet"),
        if mod_lines.is_empty() { "(No modules yet)".into() } else { mod_lines.join("\n") },
        if gap_lines.is_empty() { "(None)".into() } else { gap_lines.join("\n") },
        if term_lines.is_empty() { "(None)".into() } else { term_lines.join("\n") },
    )
}

pub fn parse_aristotle_update(reply: &str) -> (String, Option<Value>) {
    let start_tag = "<aristotle_update>";
    let end_tag = "</aristotle_update>";
    let Some(s_idx) = reply.find(start_tag) else {
        return (reply.trim().to_string(), None);
    };
    let rest = &reply[s_idx + start_tag.len()..];
    let Some(e_rel) = rest.find(end_tag) else {
        return (reply.trim().to_string(), None);
    };
    let json_str = rest[..e_rel].trim();
    let cleaned = format!(
        "{}{}",
        &reply[..s_idx],
        &rest[e_rel + end_tag.len()..]
    )
    .trim()
    .to_string();
    let parsed = serde_json::from_str::<Value>(json_str).ok().filter(|v| v.is_object());
    (cleaned, parsed)
}

fn extract_json_block(raw: &str) -> Option<Value> {
    let t = raw.trim();
    if let Ok(v) = serde_json::from_str::<Value>(t) {
        return Some(v);
    }
    if let (Some(s), Some(e)) = (t.find('{'), t.rfind('}'))
        && e > s
            && let Ok(v) = serde_json::from_str::<Value>(&t[s..=e]) {
                return Some(v);
            }
    None
}

pub fn fallback_course_modules(topic: &str) -> Vec<ModuleSeed> {
    vec![
        ModuleSeed {
            name: format!("Foundations of {topic}"),
            diag: Some(10),
            units: vec![
                UnitSeed { name: "Core mental model & terminology".into(), score: Some(10) },
                UnitSeed { name: "How it works step by step".into(), score: Some(10) },
                UnitSeed { name: "Common misconceptions & edge cases".into(), score: Some(10) },
            ],
        },
        ModuleSeed { name: "Core Mechanics & Patterns".into(), diag: None, units: vec![] },
        ModuleSeed { name: "Trade-offs & Architecture".into(), diag: None, units: vec![] },
        ModuleSeed { name: "Hands-on Problem Solving".into(), diag: None, units: vec![] },
        ModuleSeed { name: "Real-World Systems & Mastery".into(), diag: None, units: vec![] },
    ]
}

pub async fn generate_course_outline(
    http: &Client,
    db: &AristotleDB,
    topic: &str,
    goal: &str,
    provider: Option<&str>,
    model: Option<&str>,
) -> (Vec<ModuleSeed>, String) {
    let prompt = format!(
        r#"Create a structured Teacher Aristotle curriculum for:
Topic: {topic}
Student Goal: {}
Write every module and unit title in the same language as the Topic text above (do not translate it to English unless the topic is in English).

Return ONLY valid JSON:
{{
  "modules": [
    {{ "name": "Module 1 title", "units": ["Unit 1.1", "Unit 1.2", "Unit 1.3", "Unit 1.4"] }},
    {{ "name": "Module 2 title", "units": [] }},
    {{ "name": "Module 3 title", "units": [] }},
    {{ "name": "Module 4 title", "units": [] }},
    {{ "name": "Module 5 title", "units": [] }}
  ]
}}"#,
        if goal.is_empty() { "Deep practical mastery" } else { goal }
    );

    let turns = vec![ChatTurn { role: "user".into(), content: prompt }];
    if let Ok((raw, prov, used_m)) = call_llm(http, db, "You are a curriculum architect. Output strict JSON only.", &turns, provider, model, true, "plan").await
        && let Some(parsed) = extract_json_block(&raw)
            && let Some(mods) = parsed["modules"].as_array()
                && mods.len() >= 2 {
                    let mut out = Vec::new();
                    for (idx, m) in mods.iter().take(7).enumerate() {
                        let name = m["name"].as_str().unwrap_or("Module").to_string();
                        let units: Vec<UnitSeed> = if idx == 0 {
                            m["units"]
                                .as_array()
                                .map(|arr| {
                                    arr.iter()
                                        .take(6)
                                        .filter_map(|u| u.as_str())
                                        .map(|s| UnitSeed { name: s.to_string(), score: Some(10) })
                                        .collect()
                                })
                                .unwrap_or_default()
                        } else {
                            vec![]
                        };
                        out.push(ModuleSeed {
                            name,
                            diag: if idx == 0 { Some(10) } else { None },
                            units,
                        });
                    }
                    return (out, format!("ai:{prov}/{used_m}"));
                }
    (fallback_course_modules(topic), "template".into())
}

pub struct CourseSpec {
    pub topic: String,
    pub category: String,
    pub goal: String,
    pub modules: Vec<ModuleSeed>,
}

pub async fn generate_goal_roadmap(
    http: &Client,
    db: &AristotleDB,
    goal_title: &str,
    goal_desc: &str,
    provider: Option<&str>,
    model: Option<&str>,
) -> (Vec<CourseSpec>, String) {
    let prompt = format!(
        r#"A student has set a broad learning goal:
Goal: {goal_title}
Details: {}
Write every course, module and unit title in the same language as the Goal text above (do not translate it to English unless the goal is in English).

Design 3 to 5 complementary courses that together achieve this goal.
Return ONLY valid JSON:
{{
  "courses": [
    {{
      "topic": "Course Title",
      "category": "Category",
      "goal": "Role in the overall goal",
      "modules": [
        {{ "name": "Module 1", "units": ["Unit 1.1", "Unit 1.2", "Unit 1.3"] }},
        {{ "name": "Module 2", "units": [] }},
        {{ "name": "Module 3", "units": [] }},
        {{ "name": "Module 4", "units": [] }}
      ]
    }}
  ]
}}"#,
        if goal_desc.is_empty() { "Complete mastery roadmap" } else { goal_desc }
    );

    let turns = vec![ChatTurn { role: "user".into(), content: prompt }];
    if let Ok((raw, prov, used_m)) = call_llm(http, db, "You are an expert curriculum designer. Output strict JSON only.", &turns, provider, model, true, "plan").await
        && let Some(parsed) = extract_json_block(&raw)
            && let Some(courses) = parsed["courses"].as_array()
                && !courses.is_empty() {
                    let mut specs = Vec::new();
                    for c in courses.iter().take(5) {
                        let topic = c["topic"].as_str().unwrap_or(goal_title).to_string();
                        let category = c["category"].as_str().unwrap_or("Roadmap").to_string();
                        let goal = c["goal"].as_str().unwrap_or(goal_title).to_string();
                        let mut mods = Vec::new();
                        if let Some(marr) = c["modules"].as_array() {
                            for (idx, m) in marr.iter().take(6).enumerate() {
                                let mname = m["name"].as_str().unwrap_or("Module").to_string();
                                let units: Vec<UnitSeed> = if idx == 0 {
                                    m["units"]
                                        .as_array()
                                        .map(|uarr| {
                                            uarr.iter()
                                                .take(5)
                                                .filter_map(|u| u.as_str())
                                                .map(|s| UnitSeed { name: s.to_string(), score: Some(10) })
                                                .collect()
                                        })
                                        .unwrap_or_default()
                                } else {
                                    vec![]
                                };
                                mods.push(ModuleSeed {
                                    name: mname,
                                    diag: if idx == 0 { Some(10) } else { None },
                                    units,
                                });
                            }
                        }
                        if mods.is_empty() {
                            mods = fallback_course_modules(&topic);
                        }
                        specs.push(CourseSpec { topic, category, goal, modules: mods });
                    }
                    return (specs, format!("ai:{prov}/{used_m}"));
                }

    let fallback = vec![
        CourseSpec {
            topic: format!("{goal_title}: Core Foundations"),
            category: "Foundations".into(),
            goal: format!("Build rock-solid fundamentals for {goal_title}"),
            modules: fallback_course_modules(&format!("{goal_title} Foundations")),
        },
        CourseSpec {
            topic: format!("{goal_title}: Applied Practice & Systems"),
            category: "Practice".into(),
            goal: format!("Apply core concepts to real-world problems in {goal_title}"),
            modules: fallback_course_modules(&format!("{goal_title} Practice")),
        },
        CourseSpec {
            topic: format!("{goal_title}: Advanced Mastery & Interviews"),
            category: "Mastery".into(),
            goal: format!("Handle edge cases, trade-offs, and assessments for {goal_title}"),
            modules: fallback_course_modules(&format!("{goal_title} Mastery")),
        },
    ];
    (fallback, "template".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_aristotle_update() {
        let raw = "## Answer\nNice!\n<aristotle_update>{\"unit\":\"1.1\",\"result\":\"correct\",\"kind\":\"apply\"}</aristotle_update>";
        let (clean, parsed) = parse_aristotle_update(raw);
        assert_eq!(clean, "## Answer\nNice!");
        assert_eq!(parsed.unwrap()["result"].as_str(), Some("correct"));
    }

    #[test]
    fn test_truncate_chars_non_ascii() {
        let s = "Привет, мир! ".repeat(60);
        let t = truncate_chars(&s, 350);
        assert_eq!(t.chars().count(), 350);
        assert_eq!(truncate_chars("héllo", 2), "hé");
        assert_eq!(truncate_chars("abc", 10), "abc");
    }

    #[test]
    fn test_parse_gemini_models() {
        let body = json!({"models": [
            {"name": "models/gemini-2.5-flash", "displayName": "Gemini 2.5 Flash", "supportedGenerationMethods": ["generateContent", "countTokens"]},
            {"name": "models/gemini-3.8-flash", "displayName": "Gemini 3.8 Flash", "supportedGenerationMethods": ["generateContent"]},
            {"name": "models/gemini-embedding-001", "displayName": "Emb", "supportedGenerationMethods": ["embedContent"]},
            {"name": "models/imagen-4", "displayName": "Imagen", "supportedGenerationMethods": ["generateContent"]},
        ]});
        let list = parse_gemini_models(&body);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0]["id"], "gemini-3.8-flash");
        assert_eq!(list[0]["label"], "Gemini 3.8 Flash");
        assert_eq!(list[1]["id"], "gemini-2.5-flash");
        assert!(parse_gemini_models(&json!({})).is_empty());
    }

    #[test]
    fn test_prompt_documents_gap_id() {
        let p = build_tutor_system_prompt(&json!({"topic": "x"}));
        assert!(p.contains("\"gap_id\""));
    }
}
