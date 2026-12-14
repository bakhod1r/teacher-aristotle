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
    max_output_tokens: Option<u32>,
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

    let mut gen_cfg = json!({ "temperature": 0.45, "maxOutputTokens": max_output_tokens.unwrap_or(2048) });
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
    max_output_tokens: Option<u32>,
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
        "max_tokens": max_output_tokens.unwrap_or(2048),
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
    // Run the CLI in an empty private directory so it has no project files to discover or read:
    // the tutor needs nothing from the file system.
    let workdir = default_home().join("cli-workdir");
    if fs::create_dir_all(&workdir).is_ok() {
        cmd.current_dir(&workdir);
    }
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
    max_output_tokens: Option<u32>,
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
            let text = call_gemini(http, system_prompt, messages, &tok, m, json_mode, max_output_tokens).await?;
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
            let text = call_claude_api(http, system_prompt, messages, &tok, m, max_output_tokens).await?;
            Ok((text, "claude-api".into(), m.to_string()))
        }
        other => Err(format!("Unknown provider: {other}")),
    }
}

/// Compact tutor prompt: full unit listing only for the focus module, focus-unit gaps only.
pub fn build_tutor_system_prompt(course: &Value) -> String {
    tutor_prompt(course, true)
}

/// The pre-compaction prompt (full skill map, all gaps, 12 terms, no brevity rule). Kept for size comparisons.
#[cfg(test)]
pub fn build_tutor_system_prompt_full(course: &Value) -> String {
    tutor_prompt(course, false)
}

/// Messages of the thread that belongs to `focus_unit_id` (NULL focus: messages without a live unit),
/// last 6, all but the newest 2 cut to 500 chars. `messages` are course-detail message objects.
pub fn build_thread_history(messages: &[Value], focus_unit_id: Option<i64>) -> Vec<ChatTurn> {
    let thread: Vec<&Value> = messages
        .iter()
        .filter(|m| match focus_unit_id {
            Some(id) => m["unit_id"].as_i64() == Some(id) && m["unit_code"].as_str().is_some(),
            None => m["unit_code"].is_null(),
        })
        .collect();
    let start = thread.len().saturating_sub(6);
    let tail = &thread[start..];
    let n = tail.len();
    tail.iter()
        .enumerate()
        .filter_map(|(i, m)| {
            let role = m["role"].as_str().filter(|r| *r == "user" || *r == "assistant")?;
            let c = m["content"].as_str()?;
            let content = if i + 2 < n && c.chars().count() > 500 {
                format!("{}…", truncate_chars(c, 500))
            } else {
                c.to_string()
            };
            Some(ChatTurn { role: role.into(), content })
        })
        .collect()
}

/// One-line chat measurement (system prompt size, history size, reply size).
pub fn chat_stats_line(
    slug: &str,
    unit: Option<&str>,
    system_prompt: &str,
    history: &[ChatTurn],
    reply: &str,
    provider: &str,
    model: &str,
) -> String {
    format!(
        "[chat] slug={slug} unit={} system_chars={} history_msgs={} history_chars={} reply_chars={} provider={provider} model={model}",
        unit.unwrap_or("-"),
        system_prompt.chars().count(),
        history.len(),
        history.iter().map(|t| t.content.chars().count()).sum::<usize>(),
        reply.chars().count(),
    )
}

fn tutor_prompt(course: &Value, compact: bool) -> String {
    let focus_code = course["focus_unit"].as_str();
    let target = course["target"].as_i64().unwrap_or(80);
    let focus_module_no = focus_code.and_then(|fc| {
        course["modules"].as_array()?.iter().find_map(|m| {
            m["units"]
                .as_array()?
                .iter()
                .any(|u| u["unit_code"].as_str() == Some(fc))
                .then(|| m["no"].as_i64())
                .flatten()
        })
    });
    let compact_map = compact && focus_module_no.is_some();
    let mut mod_lines = Vec::new();
    if let Some(mods) = course["modules"].as_array() {
        for m in mods {
            let ms = m["score"].as_i64().map(|s| format!("{s}%")).unwrap_or_else(|| "?".into());
            let no = m["no"].as_i64().unwrap_or(1);
            if compact_map && m["no"].as_i64() != focus_module_no {
                let units = m["units"].as_array().map_or(&[][..], Vec::as_slice);
                let mastered = units.iter().filter(|u| u["score"].as_i64().unwrap_or(0) >= target).count();
                mod_lines.push(format!(
                    "{no}. {} — {ms}, {} units, {mastered} mastered",
                    m["name"].as_str().unwrap_or(""),
                    units.len()
                ));
                continue;
            }
            mod_lines.push(format!("- Module {no}: {} [{ms}]", m["name"].as_str().unwrap_or("")));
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
    let mut other_units: Vec<&str> = Vec::new();
    let mut other_count = 0usize;
    if let Some(gaps) = course["gaps"].as_array() {
        for g in gaps {
            if g["status"].as_str() != Some("open") {
                continue;
            }
            let gcode = g["unit_code"].as_str().unwrap_or("");
            if compact && focus_code.is_some() && Some(gcode) != focus_code {
                other_count += 1;
                if !other_units.contains(&gcode) {
                    other_units.push(gcode);
                }
                continue;
            }
            gap_lines.push(format!(
                "- Gap #{} (unit {}, {}/2): {}",
                g["id"].as_i64().unwrap_or(0),
                gcode,
                g["hits"].as_i64().unwrap_or(0),
                g["text"].as_str().unwrap_or("")
            ));
        }
    }
    if other_count > 0 {
        other_units.sort_by_key(|c| {
            let (a, b) = c.split_once('.').unwrap_or((c, "0"));
            (a.parse::<i64>().unwrap_or(0), b.parse::<i64>().unwrap_or(0))
        });
        other_units.truncate(8);
        gap_lines.push(format!("Other open gaps: {other_count} in units {}", other_units.join(", ")));
    }

    let mut term_lines = Vec::new();
    if let Some(terms) = course["terms"].as_array() {
        let start = terms.len().saturating_sub(if compact { 8 } else { 12 });
        for t in &terms[start..] {
            term_lines.push(format!(
                "- {}: {}",
                t["term"].as_str().unwrap_or(""),
                t["meaning"].as_str().unwrap_or("")
            ));
        }
    }
    let brevity = if compact {
        "\n5. BREVITY: keep explanations under about 120 words unless the student asks for more depth; ask one question per turn."
    } else {
        ""
    };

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
4. FOCUS MOVES AUTOMATICALLY: the app moves the Current Focus Unit to the next unit once a unit is mastered. When the Current Focus Unit differs from the unit discussed in the previous turns, open the new unit with a two-to-three sentence concept and one question, and never announce scores yourself. Until the app moves it, STAY on the Current Focus Unit: every concept, question and aristotle_update is about that unit only; never start the next unit yourself, even after a correct answer - ask a harder or more applied question on the same unit instead.{}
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
        brevity,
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

/// Options for `generate_course_outline`.
#[derive(Debug, Clone, Copy, Default)]
pub struct OutlineOpts<'a> {
    /// "beginner" | "intermediate" | "advanced": passed to the model as a hint.
    pub level: Option<&'a str>,
    /// Give every module 3-4 units (instead of only the first module).
    pub units_everywhere: bool,
}

/// Parses the outline reply into seeds. `None` when fewer than 2 modules are present.
pub fn parse_outline_modules(parsed: &Value, units_everywhere: bool) -> Option<Vec<ModuleSeed>> {
    let mods = parsed["modules"].as_array().filter(|m| m.len() >= 2)?;
    let mut out = Vec::new();
    for (idx, m) in mods.iter().take(7).enumerate() {
        let name = m["name"].as_str().unwrap_or("Module").to_string();
        let (with_units, cap) = if units_everywhere { (true, 4) } else { (idx == 0, 6) };
        let units: Vec<UnitSeed> = if with_units {
            m["units"]
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .filter_map(|u| u.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .take(cap)
                        .map(|s| UnitSeed { name: s.to_string(), score: Some(10) })
                        .collect()
                })
                .unwrap_or_default()
        } else {
            vec![]
        };
        out.push(ModuleSeed { name, diag: if idx == 0 { Some(10) } else { None }, units });
    }
    Some(out)
}

pub async fn generate_course_outline(
    http: &Client,
    db: &AristotleDB,
    topic: &str,
    goal: &str,
    provider: Option<&str>,
    model: Option<&str>,
    opts: OutlineOpts<'_>,
) -> (Vec<ModuleSeed>, String) {
    let level_line = match opts.level.map(str::trim).filter(|l| !l.is_empty()) {
        Some(l) => format!(
            "Student level: {l}. Start the course where a {l} student should begin and compress what they already know.\n"
        ),
        None => String::new(),
    };
    let units_rule = if opts.units_everywhere {
        "Design 4-6 modules; EVERY module has 3-4 bite-sized units (one idea each)."
    } else {
        "Only the first module needs units."
    };
    let tail = if opts.units_everywhere {
        r#""units": ["Unit 2.1", "Unit 2.2", "Unit 2.3"]"#
    } else {
        r#""units": []"#
    };
    let prompt = format!(
        r#"Create a structured Teacher Aristotle curriculum for:
Topic: {topic}
Student Goal: {}
{level_line}{units_rule}
Write every module and unit title in the same language as the Topic text above (do not translate it to English unless the topic is in English).

Return ONLY valid JSON:
{{
  "modules": [
    {{ "name": "Module 1 title", "units": ["Unit 1.1", "Unit 1.2", "Unit 1.3", "Unit 1.4"] }},
    {{ "name": "Module 2 title", {tail} }},
    {{ "name": "Module 3 title", {tail} }},
    {{ "name": "Module 4 title", {tail} }},
    {{ "name": "Module 5 title", {tail} }}
  ]
}}"#,
        if goal.is_empty() { "Deep practical mastery" } else { goal }
    );

    let turns = vec![ChatTurn { role: "user".into(), content: prompt }];
    if let Ok((raw, prov, used_m)) = call_llm(http, db, "You are a curriculum architect. Output strict JSON only.", &turns, provider, model, true, "plan", None).await
        && let Some(parsed) = extract_json_block(&raw)
        && let Some(out) = parse_outline_modules(&parsed, opts.units_everywhere)
    {
        return (out, format!("ai:{prov}/{used_m}"));
    }
    (fallback_course_modules(topic), "template".into())
}

/// Template unit names used when the LLM cannot split a module.
pub fn fallback_unit_names(module_name: &str) -> Vec<String> {
    vec![
        format!("{module_name}: Core Concept"),
        format!("{module_name}: Practical Application"),
        format!("{module_name}: Edge Cases & Trade-offs"),
    ]
}

/// Parses `{"units": [..]}` into 3-5 cleaned unit names (None when fewer than 3 usable names).
pub fn parse_unit_names(parsed: &Value) -> Option<Vec<String>> {
    let arr = parsed["units"].as_array().or_else(|| parsed.as_array())?;
    let names: Vec<String> = arr
        .iter()
        .filter_map(|u| u.as_str().or_else(|| u["name"].as_str()))
        .map(|s| truncate_chars(s.trim(), 120).trim().to_string())
        .filter(|s| !s.is_empty())
        .take(5)
        .collect();
    (names.len() >= 3).then_some(names)
}

/// Generates 3-5 unit names for an empty module; falls back to template names.
pub async fn generate_unit_names(
    http: &Client,
    db: &AristotleDB,
    topic: &str,
    path: &[String],
    module_name: &str,
    other_modules: &[String],
) -> Vec<String> {
    let prompt = format!(
        r#"Split one module of a course into bite-sized units.
Course topic: {topic}
Course path: {}
Module to split: {module_name}
Other modules (context only, do not overlap them): {}
Design 3-5 units, one idea each, in learning order. Write every unit title in the same language as the course topic.

Return ONLY valid JSON: {{"units": ["Unit 1", "Unit 2", "Unit 3"]}}"#,
        if path.is_empty() { "(top level)".to_string() } else { path.join(" > ") },
        if other_modules.is_empty() { "(none)".to_string() } else { other_modules.join("; ") },
    );
    let turns = vec![ChatTurn { role: "user".into(), content: prompt }];
    if let Ok((raw, _, _)) = call_llm(http, db, "You are a curriculum architect. Output strict JSON only.", &turns, None, None, true, "plan", None).await
        && let Some(parsed) = extract_json_block(&raw)
        && let Some(names) = parse_unit_names(&parsed)
    {
        return names;
    }
    fallback_unit_names(module_name)
}

pub struct CourseSpec {
    pub topic: String,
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
    if let Ok((raw, prov, used_m)) = call_llm(http, db, "You are an expert curriculum designer. Output strict JSON only.", &turns, provider, model, true, "plan", None).await
        && let Some(parsed) = extract_json_block(&raw)
            && let Some(courses) = parsed["courses"].as_array()
                && !courses.is_empty() {
                    let mut specs = Vec::new();
                    for c in courses.iter().take(5) {
                        let topic = c["topic"].as_str().unwrap_or(goal_title).to_string();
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
                        specs.push(CourseSpec { topic, goal, modules: mods });
                    }
                    return (specs, format!("ai:{prov}/{used_m}"));
                }

    let fallback = vec![
        CourseSpec {
            topic: format!("{goal_title}: Core Foundations"),
            goal: format!("Build rock-solid fundamentals for {goal_title}"),
            modules: fallback_course_modules(&format!("{goal_title} Foundations")),
        },
        CourseSpec {
            topic: format!("{goal_title}: Applied Practice & Systems"),
            goal: format!("Apply core concepts to real-world problems in {goal_title}"),
            modules: fallback_course_modules(&format!("{goal_title} Practice")),
        },
        CourseSpec {
            topic: format!("{goal_title}: Advanced Mastery & Interviews"),
            goal: format!("Handle edge cases, trade-offs, and assessments for {goal_title}"),
            modules: fallback_course_modules(&format!("{goal_title} Mastery")),
        },
    ];
    (fallback, "template".into())
}

// ---------- Placement diagnostic ----------

pub const DIAG_MAX_QUESTIONS: usize = 8;
pub const DIAG_MAX_WEAK: usize = 4;
pub const DIAG_WEAK_BELOW: i64 = 50;

#[derive(Debug, Clone, serde::Serialize, PartialEq)]
pub struct DiagQuestion {
    pub id: i64,
    pub module_no: i64,
    pub module: String,
    pub question: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stage: Option<String>,
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct DiagAnswer {
    #[serde(default)]
    pub id: i64,
    pub module_no: i64,
    #[serde(default)]
    pub question: String,
    #[serde(default)]
    pub answer: String,
    #[serde(default)]
    pub skipped: bool,
    /// Topic mode only: "basics" | "core" | "advanced" (defaults to "core").
    #[serde(default)]
    pub stage: String,
}

impl DiagAnswer {
    pub fn is_skipped(&self) -> bool {
        self.skipped || self.answer.trim().is_empty()
    }
}

#[derive(Debug, Clone)]
pub struct GradedModule {
    pub module_no: i64,
    pub module: String,
    pub score: i64,
    pub verdict: String,
    pub focus_title: String,
    pub outline: Vec<ModuleSeed>,
}

/// Which modules get a question (by 0-based index): 2 each if fewer than 3 modules, else 1 each, max 8 total.
pub fn question_slots(module_count: usize) -> Vec<usize> {
    if module_count == 0 {
        return vec![];
    }
    if module_count < 3 {
        return (0..module_count).flat_map(|i| [i, i]).collect();
    }
    if module_count <= DIAG_MAX_QUESTIONS {
        return (0..module_count).collect();
    }
    // Too many modules: spread the questions evenly across the course.
    (0..DIAG_MAX_QUESTIONS)
        .map(|k| k * module_count / DIAG_MAX_QUESTIONS)
        .collect()
}

pub fn template_question(module_name: &str, repeat: bool) -> String {
    if repeat {
        format!("Give a concrete example of {module_name} in practice and say what could go wrong.")
    } else {
        format!("Explain in your own words: {module_name}. What do you already know about it?")
    }
}

/// Template questions for every slot. `modules` is `(no, name)`.
pub fn fallback_questions(modules: &[(i64, String)]) -> Vec<DiagQuestion> {
    let slots = question_slots(modules.len());
    let mut seen = std::collections::HashSet::new();
    slots
        .iter()
        .enumerate()
        .map(|(i, &mi)| {
            let (no, name) = &modules[mi];
            let repeat = !seen.insert(mi);
            DiagQuestion {
                id: i as i64 + 1,
                module_no: *no,
                module: name.clone(),
                question: template_question(name, repeat),
                stage: None,
            }
        })
        .collect()
}

/// Parses the LLM question reply; needs one non-empty question per slot, in order.
pub fn parse_questions(raw: &str, modules: &[(i64, String)]) -> Option<Vec<DiagQuestion>> {
    let v = extract_json_block(raw)?;
    let arr = v["questions"].as_array()?;
    let slots = question_slots(modules.len());
    if slots.is_empty() || arr.len() < slots.len() {
        return None;
    }
    let mut out = Vec::new();
    for (i, &mi) in slots.iter().enumerate() {
        let q = arr[i]["question"].as_str().or_else(|| arr[i].as_str())?.trim();
        if q.is_empty() {
            return None;
        }
        out.push(DiagQuestion { id: i as i64 + 1, module_no: modules[mi].0, module: modules[mi].1.clone(), question: q.to_string(), stage: None });
    }
    Some(out)
}

pub async fn generate_diagnostic_questions(
    http: &Client,
    db: &AristotleDB,
    topic: &str,
    modules: &[(i64, String)],
) -> (Vec<DiagQuestion>, String) {
    let slots = question_slots(modules.len());
    let list: Vec<String> = slots
        .iter()
        .enumerate()
        .map(|(i, &mi)| format!("{}. module {}: {}", i + 1, modules[mi].0, modules[mi].1))
        .collect();
    let prompt = format!(
        r#"Course topic: {topic}

Write a placement diagnostic with exactly {} questions, one per line below, in this order:
{}

Rules:
- Short open questions that reveal real understanding of that module: not yes/no, not trivia, answerable in 1-3 sentences.
- Difficulty increases with module order.
- Write in the same language as the course topic and module names.

Return ONLY valid JSON: {{"questions":[{{"module_no":1,"question":"..."}}]}} with one entry per line, same order."#,
        slots.len(),
        list.join("\n")
    );
    let turns = vec![ChatTurn { role: "user".into(), content: prompt }];
    if let Ok((raw, prov, m)) =
        call_llm(http, db, "You are a placement examiner. Output strict JSON only.", &turns, None, None, true, "plan", None).await
        && let Some(qs) = parse_questions(&raw, modules)
    {
        return (qs, format!("ai:{prov}/{m}"));
    }
    (fallback_questions(modules), "template".into())
}

fn clamp_score(v: &Value) -> Option<i64> {
    let f = v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok()))?;
    if !f.is_finite() {
        return None;
    }
    Some((f.round() as i64).clamp(0, 100))
}

/// Outline from the grader -> seeds: first module diag 10 with units at 10, rest diag None without units.
pub fn outline_to_seeds(outline: &Value, fallback_topic: &str) -> Vec<ModuleSeed> {
    let mut out: Vec<ModuleSeed> = Vec::new();
    if let Some(arr) = outline.as_array() {
        for m in arr {
            let name = m["name"].as_str().or_else(|| m.as_str()).unwrap_or("").trim();
            if name.is_empty() {
                continue;
            }
            if out.len() >= 4 {
                break;
            }
            let first = out.is_empty();
            let units = if first {
                m["units"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|u| u.as_str())
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .take(4)
                            .map(|s| UnitSeed { name: s.to_string(), score: Some(10) })
                            .collect()
                    })
                    .unwrap_or_default()
            } else {
                vec![]
            };
            out.push(ModuleSeed { name: name.to_string(), diag: if first { Some(10) } else { None }, units });
        }
    }
    if out.is_empty() { fallback_course_modules(fallback_topic) } else { out }
}

/// Template grade: skipped 10, answered 40, averaged per module. `assessed` is `(no, name)`.
pub fn fallback_grades(assessed: &[(i64, String)], answers: &[DiagAnswer]) -> Vec<GradedModule> {
    assessed
        .iter()
        .map(|(no, name)| {
            let mine: Vec<&DiagAnswer> = answers.iter().filter(|a| a.module_no == *no).collect();
            let total: i64 = mine.iter().map(|a| if a.is_skipped() { 10 } else { 40 }).sum();
            let score = if mine.is_empty() { 10 } else { (total as f64 / mine.len() as f64).round() as i64 };
            let any_answered = mine.iter().any(|a| !a.is_skipped());
            GradedModule {
                module_no: *no,
                module: name.clone(),
                score: score.clamp(0, 100),
                verdict: if any_answered { "Needs review".into() } else { "Not known yet".into() },
                focus_title: name.clone(),
                outline: outline_to_seeds(&Value::Null, name),
            }
        })
        .collect()
}

/// Parses the grader reply. Modules missing from the reply fall back to the template grade.
/// Returns `None` when the reply is not usable JSON at all.
pub fn parse_grades(raw: &str, assessed: &[(i64, String)], answers: &[DiagAnswer]) -> Option<Vec<GradedModule>> {
    let v = extract_json_block(raw)?;
    let arr = v["modules"].as_array()?;
    let fb = fallback_grades(assessed, answers);
    let mut out = Vec::new();
    let mut any = false;
    for (i, (no, name)) in assessed.iter().enumerate() {
        let hit = arr.iter().find(|m| m["module_no"].as_i64() == Some(*no) || m["module_no"].as_str().and_then(|s| s.trim().parse().ok()) == Some(*no));
        let Some(m) = hit else {
            out.push(fb[i].clone());
            continue;
        };
        let Some(score) = clamp_score(&m["score"]) else {
            out.push(fb[i].clone());
            continue;
        };
        any = true;
        let verdict = m["verdict"].as_str().map(str::trim).filter(|s| !s.is_empty()).unwrap_or(&fb[i].verdict).to_string();
        let focus = m["focus_title"].as_str().map(str::trim).filter(|s| !s.is_empty()).unwrap_or(name).to_string();
        out.push(GradedModule {
            module_no: *no,
            module: name.clone(),
            score,
            verdict,
            outline: outline_to_seeds(&m["outline"], &focus),
            focus_title: focus,
        });
    }
    if any { Some(out) } else { None }
}

pub async fn grade_diagnostic(
    http: &Client,
    db: &AristotleDB,
    topic: &str,
    modules: &[(i64, String)],
    assessed: &[(i64, String)],
    answers: &[DiagAnswer],
) -> (Vec<GradedModule>, String) {
    let mod_lines: Vec<String> = modules.iter().map(|(n, name)| format!("{n}. {name}")).collect();
    let qa: Vec<String> = answers
        .iter()
        .map(|a| {
            format!(
                "Module {} | Q{}: {}\nAnswer: {}",
                a.module_no,
                a.id,
                a.question.trim(),
                if a.is_skipped() { "(student does not know)" } else { a.answer.trim() }
            )
        })
        .collect();
    let nos: Vec<String> = assessed.iter().map(|(n, _)| n.to_string()).collect();
    let prompt = format!(
        r#"Course topic: {topic}
Modules:
{}

Placement answers:
{}

Grade honestly and strictly, per module (assessed modules: {}). Skipped = 0-10, vague or partly wrong = 20-45, correct basics = 50-70, precise with reasoning = 75-90.
Write "verdict", "focus_title" and outline titles in the language the student answered in (use the language of the course topic if everything was skipped).
"outline" (3-4 modules, only the first has 3-4 units, the others have "units": []) only needs to be filled for modules scoring below 50; use [] otherwise. It is a remedial mini-course for that module's gap.

Return ONLY valid JSON, one entry per assessed module:
{{"modules":[{{"module_no":1,"score":0,"verdict":"one short sentence about what they know / miss","focus_title":"short title for a remedial sub-course","outline":[{{"name":"module title","units":["unit","unit","unit"]}},{{"name":"module title","units":[]}}]}}]}}"#,
        mod_lines.join("\n"),
        qa.join("\n\n"),
        nos.join(", ")
    );
    let turns = vec![ChatTurn { role: "user".into(), content: prompt }];
    if let Ok((raw, prov, m)) =
        call_llm(http, db, "You are a strict placement grader. Output strict JSON only.", &turns, None, None, true, "plan", None).await
        && let Some(g) = parse_grades(&raw, assessed, answers)
    {
        return (g, format!("ai:{prov}/{m}"));
    }
    (fallback_grades(assessed, answers), "template".into())
}

/// Weakest first (ties by module order), score < 50, at most `DIAG_MAX_WEAK`.
pub fn select_weak(grades: &[GradedModule]) -> Vec<&GradedModule> {
    let mut weak: Vec<&GradedModule> = grades.iter().filter(|g| g.score < DIAG_WEAK_BELOW).collect();
    weak.sort_by_key(|g| (g.score, g.module_no));
    weak.truncate(DIAG_MAX_WEAK);
    weak
}

pub fn topic_exists(existing: &[String], topic: &str) -> bool {
    let t = topic.trim().to_lowercase();
    existing.iter().any(|e| e.trim().to_lowercase() == t)
}

// ---------- Level check for an empty course (topic mode) ----------

/// Normalizes a stage string; unknown or empty -> "core".
pub fn norm_stage(s: &str) -> &'static str {
    match s.trim().to_ascii_lowercase().as_str() {
        "basics" | "basic" => "basics",
        "advanced" => "advanced",
        _ => "core",
    }
}

pub fn stage_label(stage: &str) -> &'static str {
    match norm_stage(stage) {
        "basics" => "Basics",
        "advanced" => "Advanced",
        _ => "Core",
    }
}

fn topic_question(id: i64, stage: &'static str, question: String) -> DiagQuestion {
    DiagQuestion { id, module_no: 0, module: stage_label(stage).into(), question, stage: Some(stage.into()) }
}

/// Five template questions about the topic: basics, basics, core, core, advanced.
pub fn topic_fallback_questions(topic: &str) -> Vec<DiagQuestion> {
    [
        ("basics", format!("What is {topic} and what problem does it solve?")),
        ("basics", format!("Explain one core concept of {topic} in your own words.")),
        ("core", format!("Describe how you would use {topic} in a real task.")),
        ("core", format!("What common mistakes or trade-offs do you know in {topic}?")),
        ("advanced", format!("Explain an advanced aspect of {topic} you have worked with.")),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (stage, q))| topic_question(i as i64 + 1, stage, q))
    .collect()
}

/// Parses the topic-question reply: needs 5 non-empty questions; stages are forced to 2/2/1.
pub fn parse_topic_questions(raw: &str) -> Option<Vec<DiagQuestion>> {
    let v = extract_json_block(raw)?;
    let arr = v["questions"].as_array().filter(|a| a.len() >= 5)?;
    let stages = ["basics", "basics", "core", "core", "advanced"];
    let mut out = Vec::new();
    for (i, stage) in stages.iter().enumerate() {
        let q = arr[i]["question"].as_str().or_else(|| arr[i].as_str())?.trim();
        if q.is_empty() {
            return None;
        }
        out.push(topic_question(i as i64 + 1, stage, q.to_string()));
    }
    Some(out)
}

pub async fn generate_topic_questions(
    http: &Client,
    db: &AristotleDB,
    topic: &str,
    goal: &str,
    path: &str,
) -> (Vec<DiagQuestion>, String) {
    let prompt = format!(
        r#"Course topic: {topic}
Student goal: {}
Part of: {}

Write a level check with exactly 5 short open questions about this topic that climb in difficulty: 2 fundamentals ("basics"), 2 core/intermediate ("core"), 1 advanced ("advanced"), in that order.

Rules:
- Open questions that reveal real understanding: not yes/no, not trivia, answerable in 1-3 sentences.
- Write in the same language as the topic text.

Return ONLY valid JSON: {{"questions":[{{"stage":"basics","question":"..."}}]}} with 5 entries."#,
        if goal.trim().is_empty() { "(none)" } else { goal.trim() },
        if path.trim().is_empty() { "(top level)" } else { path.trim() },
    );
    let turns = vec![ChatTurn { role: "user".into(), content: prompt }];
    if let Ok((raw, prov, m)) =
        call_llm(http, db, "You are a placement examiner. Output strict JSON only.", &turns, None, None, true, "plan", None).await
        && let Some(qs) = parse_topic_questions(&raw)
    {
        return (qs, format!("ai:{prov}/{m}"));
    }
    (topic_fallback_questions(topic), "template".into())
}

/// One designed module with how much of it the student already showed.
#[derive(Debug, Clone, PartialEq)]
pub struct PlannedModule {
    pub name: String,
    pub known: i64,
    pub units: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TopicGrade {
    pub id: i64,
    pub score: i64,
    pub verdict: String,
}

#[derive(Debug, Clone)]
pub struct TopicPlan {
    pub level: String,
    pub summary: String,
    pub grades: Vec<TopicGrade>,
    pub modules: Vec<PlannedModule>,
}

/// Level from per-answer scores: no scores or average < 30 -> beginner, >= 65 -> advanced, else intermediate.
pub fn level_from_scores(scores: &[i64]) -> &'static str {
    if scores.is_empty() {
        return "beginner";
    }
    let avg = scores.iter().sum::<i64>() as f64 / scores.len() as f64;
    if avg < 30.0 {
        "beginner"
    } else if avg >= 65.0 {
        "advanced"
    } else {
        "intermediate"
    }
}

fn answer_text(a: &DiagAnswer) -> &str {
    if a.is_skipped() { "(student does not know)" } else { a.answer.trim() }
}

/// Template plan: skipped 10 / answered 40, level from the average, template modules.
pub fn fallback_topic_plan(topic: &str, answers: &[DiagAnswer]) -> TopicPlan {
    let grades: Vec<TopicGrade> = answers
        .iter()
        .map(|a| {
            let skipped = a.is_skipped();
            TopicGrade {
                id: a.id,
                score: if skipped { 10 } else { 40 },
                verdict: if skipped { "Not known yet".into() } else { "Needs review".into() },
            }
        })
        .collect();
    let scores: Vec<i64> = grades.iter().map(|g| g.score).collect();
    let level = level_from_scores(&scores);
    TopicPlan {
        level: level.into(),
        summary: format!("Level check finished ({level}). The course starts from the foundations of {topic}."),
        grades,
        modules: fallback_course_modules(topic)
            .into_iter()
            .map(|m| PlannedModule { name: m.name, known: 0, units: m.units.into_iter().map(|u| u.name).collect() })
            .collect(),
    }
}

/// Parses the combined grade + outline reply. `None` when no usable module list (>= 2 modules).
/// Missing per-answer grades fall back to the template score.
pub fn parse_topic_plan(raw: &str, answers: &[DiagAnswer]) -> Option<TopicPlan> {
    let v = extract_json_block(raw)?;
    let mods = v["modules"].as_array()?;
    let mut modules = Vec::new();
    for m in mods.iter().take(6) {
        let name = m["name"].as_str().or_else(|| m.as_str()).unwrap_or("").trim();
        if name.is_empty() {
            continue;
        }
        let units: Vec<String> = m["units"]
            .as_array()
            .map(|a| a.iter().filter_map(|u| u.as_str()).map(str::trim).filter(|s| !s.is_empty()).take(4).map(String::from).collect())
            .unwrap_or_default();
        modules.push(PlannedModule { name: name.to_string(), known: clamp_score(&m["known"]).unwrap_or(0), units });
    }
    if modules.len() < 2 {
        return None;
    }
    let fb = fallback_topic_plan("", answers);
    let empty = vec![];
    let graded = v["answers"].as_array().unwrap_or(&empty);
    let grades: Vec<TopicGrade> = fb
        .grades
        .iter()
        .map(|f| {
            let hit = graded.iter().find(|g| g["id"].as_i64() == Some(f.id) || g["id"].as_str().and_then(|s| s.trim().parse().ok()) == Some(f.id));
            match hit.and_then(|g| Some((clamp_score(&g["score"])?, g))) {
                Some((score, g)) => TopicGrade {
                    id: f.id,
                    score,
                    verdict: g["verdict"].as_str().map(str::trim).filter(|s| !s.is_empty()).unwrap_or(&f.verdict).to_string(),
                },
                None => f.clone(),
            }
        })
        .collect();
    let level = match v["level"].as_str().map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("beginner") => "beginner",
        Some("intermediate") => "intermediate",
        Some("advanced") => "advanced",
        _ => level_from_scores(&grades.iter().map(|g| g.score).collect::<Vec<_>>()),
    };
    let summary = v["summary"].as_str().map(str::trim).filter(|s| !s.is_empty()).map_or_else(
        || format!("Level check finished ({level})."),
        String::from,
    );
    Some(TopicPlan { level: level.into(), summary, grades, modules })
}

/// Planned modules -> seeds: `diag` = known clamped to 0-100 but at least 10; every unit
/// scores `min(known, 59)` clamped to 10-59.
pub fn plan_to_seeds(modules: &[PlannedModule]) -> Vec<ModuleSeed> {
    modules
        .iter()
        .map(|m| {
            let known = m.known.clamp(0, 100);
            let unit_score = known.min(59).clamp(10, 59);
            ModuleSeed {
                name: m.name.clone(),
                diag: Some(known.max(10)),
                units: m.units.iter().map(|u| UnitSeed { name: u.clone(), score: Some(unit_score) }).collect(),
            }
        })
        .collect()
}

/// Grades the level check and designs the course in one call; template plan on any failure.
pub async fn grade_and_design(
    http: &Client,
    db: &AristotleDB,
    topic: &str,
    goal: &str,
    path: &str,
    answers: &[DiagAnswer],
) -> (TopicPlan, String) {
    let qa: Vec<String> = answers
        .iter()
        .map(|a| {
            format!("Q{} [{}]: {}\nAnswer: {}", a.id, norm_stage(&a.stage), a.question.trim(), answer_text(a))
        })
        .collect();
    let prompt = format!(
        r#"Course topic: {topic}
Student goal: {}
Part of: {}

Level check answers:
{}

Do two things at once.
1. Grade each answer strictly: skipped 0-10, vague or partly wrong 20-45, correct basics 50-70, precise with reasoning 75-90.
2. Design the course: 4-6 modules ordered from where THIS student should start to mastery. Skip or compress what they demonstrably know, expand what they do not. "known" = how much of that module the student already showed (0 for unseen material). Every module gets 3-4 bite-sized units, one idea each.
Write titles, verdicts and the summary in the language the student answered in (the language of the topic if everything was skipped).

Return ONLY valid JSON:
{{"level":"beginner|intermediate|advanced","summary":"one or two sentences: what they already know and what the course will focus on","answers":[{{"id":1,"score":0,"verdict":"short"}}],"modules":[{{"name":"module title","known":0,"units":["unit","unit","unit"]}}]}}"#,
        if goal.trim().is_empty() { "(none)" } else { goal.trim() },
        if path.trim().is_empty() { "(top level)" } else { path.trim() },
        qa.join("\n\n"),
    );
    let turns = vec![ChatTurn { role: "user".into(), content: prompt }];
    if let Ok((raw, prov, m)) =
        call_llm(http, db, "You are a strict placement grader and curriculum architect. Output strict JSON only.", &turns, None, None, true, "plan", None).await
        && let Some(plan) = parse_topic_plan(&raw, answers)
    {
        return (plan, format!("ai:{prov}/{m}"));
    }
    (fallback_topic_plan(topic, answers), "template".into())
}

/// Evidence lines for an applied plan: one for the level, one per module.
pub fn plan_evidence(date: &str, plan: &TopicPlan) -> Vec<String> {
    let mut ev = vec![format!("{date} level check: {}", plan.level)];
    ev.extend(plan.modules.iter().map(|m| format!("{date} outline module \"{}\": known {}", m.name, m.known.clamp(0, 100))));
    ev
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

    fn mods3() -> Vec<(i64, String)> {
        vec![(1, "A".into()), (2, "B".into()), (3, "C".into())]
    }

    fn ans(no: i64, text: &str, skipped: bool) -> DiagAnswer {
        DiagAnswer { id: no, module_no: no, question: "q".into(), answer: text.into(), skipped, stage: String::new() }
    }

    #[test]
    fn diag_question_counts() {
        assert_eq!(question_slots(0).len(), 0);
        assert_eq!(question_slots(1), vec![0, 0]);
        assert_eq!(question_slots(2), vec![0, 0, 1, 1]);
        assert_eq!(question_slots(3).len(), 3);
        assert_eq!(question_slots(8).len(), 8);
        let s = question_slots(20);
        assert_eq!(s.len(), 8);
        assert!(s.windows(2).all(|w| w[0] < w[1]) && s[7] < 20);
    }

    #[test]
    fn diag_fallback_questions_template() {
        let qs = fallback_questions(&mods3());
        assert_eq!(qs.len(), 3);
        assert_eq!(qs[1].id, 2);
        assert_eq!(qs[1].module_no, 2);
        assert_eq!(qs[1].question, "Explain in your own words: B. What do you already know about it?");
        let two = fallback_questions(&mods3()[..2]);
        assert_eq!(two.len(), 4);
        assert_ne!(two[0].question, two[1].question);
    }

    #[test]
    fn diag_parse_questions() {
        let raw = "```json\n{\"questions\":[{\"module_no\":1,\"question\":\"Q1?\"},{\"module_no\":2,\"question\":\"Q2?\"},{\"module_no\":3,\"question\":\"Q3?\"}]}\n```";
        let qs = parse_questions(raw, &mods3()).unwrap();
        assert_eq!(qs.len(), 3);
        assert_eq!(qs[2].question, "Q3?");
        assert_eq!(qs[2].module, "C");
        assert!(parse_questions("{\"questions\":[{\"question\":\"x\"}]}", &mods3()).is_none());
        assert!(parse_questions("nope", &mods3()).is_none());
    }

    #[test]
    fn diag_grades_parse_and_clamp() {
        let raw = r#"{"modules":[
          {"module_no":1,"score":150,"verdict":"Great","focus_title":"","outline":[]},
          {"module_no":2,"score":-5,"verdict":"Weak","focus_title":"Fix B","outline":[{"name":"B1","units":["u1","u2","u3","u4","u5"]},{"name":"B2","units":["x"]}]}
        ]}"#;
        let a = vec![ans(1, "good", false), ans(2, "", false), ans(3, "x", true)];
        let assessed = mods3();
        let g = parse_grades(raw, &assessed, &a).unwrap();
        assert_eq!(g[0].score, 100);
        assert_eq!(g[1].score, 0);
        assert_eq!(g[1].focus_title, "Fix B");
        assert_eq!(g[0].focus_title, "A");
        assert_eq!(g[1].outline.len(), 2);
        assert_eq!(g[1].outline[0].units.len(), 4);
        assert_eq!(g[1].outline[0].diag, Some(10));
        assert!(g[1].outline[1].units.is_empty() && g[1].outline[1].diag.is_none());
        // module 3 missing from reply -> template grade (skipped => 10)
        assert_eq!(g[2].score, 10);
        assert!(parse_grades("garbage", &assessed, &a).is_none());
    }

    #[test]
    fn diag_grades_fallback_average() {
        let a = vec![ans(1, "text", false), ans(2, "  ", false), ans(1, "", true), ans(3, "y", true)];
        let g = fallback_grades(&mods3(), &a);
        assert_eq!(g[0].score, 25);
        assert_eq!(g[0].verdict, "Needs review");
        assert_eq!(g[1].score, 10);
        assert_eq!(g[1].verdict, "Not known yet");
        assert_eq!(g[2].score, 10);
        assert_eq!(g[2].outline[0].name, "Foundations of C");
    }

    fn gm(no: i64, score: i64) -> GradedModule {
        GradedModule { module_no: no, module: format!("M{no}"), score, verdict: String::new(), focus_title: String::new(), outline: vec![] }
    }

    #[test]
    fn diag_weak_selection() {
        let g: Vec<GradedModule> = [(1, 30), (2, 50), (3, 5), (4, 30), (5, 10), (6, 49), (7, 0)].iter().map(|&(n, s)| gm(n, s)).collect();
        let w: Vec<i64> = select_weak(&g).iter().map(|x| x.module_no).collect();
        assert_eq!(w, vec![7, 3, 5, 1]);
        assert!(select_weak(&[gm(1, 50), gm(2, 90)]).is_empty());
    }

    #[test]
    fn diag_duplicate_topic() {
        let ex = vec!["  Fix B ".to_string()];
        assert!(topic_exists(&ex, "fix b"));
        assert!(!topic_exists(&ex, "Fix C"));
    }

    fn tans(id: i64, text: &str, skipped: bool) -> DiagAnswer {
        DiagAnswer { id, module_no: 0, question: format!("q{id}"), answer: text.into(), skipped, stage: "basics".into() }
    }

    #[test]
    fn topic_template_questions() {
        let qs = topic_fallback_questions("Docker");
        assert_eq!(qs.len(), 5);
        let st: Vec<_> = qs.iter().map(|q| q.stage.clone().unwrap()).collect();
        assert_eq!(st, ["basics", "basics", "core", "core", "advanced"]);
        assert_eq!(qs[0].question, "What is Docker and what problem does it solve?");
        assert_eq!(qs[4].module, "Advanced");
        assert!(qs.iter().all(|q| q.module_no == 0));
        assert_eq!(qs[3].id, 4);
        let v = serde_json::to_value(&qs[0]).unwrap();
        assert_eq!(v["stage"], "basics");
        assert!(serde_json::to_value(&fallback_questions(&mods3())[0]).unwrap().get("stage").is_none());
    }

    #[test]
    fn topic_parse_questions() {
        let raw = r#"{"questions":[{"stage":"x","question":"a?"},{"question":"b?"},"c?",{"question":"d?"},{"question":"e?"}]}"#;
        let qs = parse_topic_questions(raw).unwrap();
        assert_eq!(qs.len(), 5);
        assert_eq!(qs[2].question, "c?");
        assert_eq!(qs[2].stage.as_deref(), Some("core"));
        assert!(parse_topic_questions(r#"{"questions":[{"question":"a"}]}"#).is_none());
        assert!(parse_topic_questions(r#"{"questions":[{"question":""},{"question":"b"},{"question":"c"},{"question":"d"},{"question":"e"}]}"#).is_none());
    }

    #[test]
    fn topic_level_fallback() {
        assert_eq!(level_from_scores(&[]), "beginner");
        assert_eq!(level_from_scores(&[10, 10, 10, 10, 10]), "beginner");
        assert_eq!(level_from_scores(&[40, 40, 10, 10, 10]), "beginner");
        assert_eq!(level_from_scores(&[40, 40, 40, 40, 10]), "intermediate");
        assert_eq!(level_from_scores(&[65, 65]), "advanced");
        assert_eq!(level_from_scores(&[64, 65]), "intermediate");
        let a = vec![tans(1, "x", false), tans(2, "", false), tans(3, "y", true)];
        let p = fallback_topic_plan("Docker", &a);
        assert_eq!(p.grades.iter().map(|g| g.score).collect::<Vec<_>>(), vec![40, 10, 10]);
        assert_eq!(p.level, "beginner");
        assert_eq!(p.modules.len(), 5);
        assert_eq!(p.modules[0].units.len(), 3);
        assert_eq!(p.modules[0].name, "Foundations of Docker");
    }

    #[test]
    fn topic_plan_parse_and_clamp() {
        let raw = r#"```json
{"level":"Intermediate","summary":" Knows basics. ","answers":[{"id":1,"score":140,"verdict":"Great"},{"id":"2","score":"30"}],
 "modules":[{"name":"M1","known":"85","units":["a","b","c","d","e"]},{"name":" ","known":5},{"name":"M2","known":-4,"units":["x"]},{"name":"M3"}]}
```"#;
        let a = vec![tans(1, "good", false), tans(2, "meh", false), tans(3, "", true)];
        let p = parse_topic_plan(raw, &a).unwrap();
        assert_eq!(p.level, "intermediate");
        assert_eq!(p.summary, "Knows basics.");
        assert_eq!(p.grades[0], TopicGrade { id: 1, score: 100, verdict: "Great".into() });
        assert_eq!(p.grades[1].score, 30);
        assert_eq!(p.grades[1].verdict, "Needs review");
        assert_eq!(p.grades[2].score, 10);
        assert_eq!(p.modules.len(), 3);
        assert_eq!(p.modules[0].known, 85);
        assert_eq!(p.modules[0].units.len(), 4);
        assert_eq!(p.modules[1].known, 0);
        assert!(p.modules[2].units.is_empty());
        assert!(parse_topic_plan(r#"{"modules":[{"name":"only"}]}"#, &a).is_none());
        assert!(parse_topic_plan("junk", &a).is_none());
        // bad level -> derived from scores
        let p = parse_topic_plan(r#"{"level":"god","modules":[{"name":"a"},{"name":"b"}]}"#, &a).unwrap();
        assert_eq!(p.level, "intermediate");
    }

    #[test]
    fn topic_plan_seed_rules_and_evidence() {
        let mods = vec![
            PlannedModule { name: "A".into(), known: 90, units: vec!["a1".into()] },
            PlannedModule { name: "B".into(), known: 0, units: vec!["b1".into()] },
            PlannedModule { name: "C".into(), known: 30, units: vec![] },
        ];
        let seeds = plan_to_seeds(&mods);
        assert_eq!(seeds[0].diag, Some(90));
        assert_eq!(seeds[0].units[0].score, Some(59));
        assert_eq!(seeds[1].diag, Some(10));
        assert_eq!(seeds[1].units[0].score, Some(10));
        assert_eq!(seeds[2].diag, Some(30));
        assert_eq!(crate::db::pick_focus_unit(&seeds), Some("2.1".into()));
        let plan = TopicPlan { level: "beginner".into(), summary: String::new(), grades: vec![], modules: mods };
        let ev = plan_evidence("2026-01-01", &plan);
        assert_eq!(ev[0], "2026-01-01 level check: beginner");
        assert_eq!(ev.len(), 4);
    }

    #[test]
    fn outline_parse_units_everywhere() {
        let v = json!({"modules":[{"name":"A","units":["1","2","3","4","5"]},{"name":"B","units":["x","y","z"]}]});
        let all = parse_outline_modules(&v, true).unwrap();
        assert_eq!(all[0].units.len(), 4);
        assert_eq!(all[1].units.len(), 3);
        assert_eq!(all[0].diag, Some(10));
        let first_only = parse_outline_modules(&v, false).unwrap();
        assert_eq!(first_only[0].units.len(), 5);
        assert!(first_only[1].units.is_empty());
        assert!(parse_outline_modules(&json!({"modules":[{"name":"A"}]}), true).is_none());
    }

    fn msg(role: &str, text: &str, unit: Option<i64>) -> Value {
        json!({"role": role, "content": text, "unit_id": unit, "unit_code": unit.map(|u| format!("1.{u}"))})
    }

    #[test]
    fn thread_history_filters_limits_and_truncates() {
        let long = "x".repeat(900);
        let mut ms = vec![msg("user", "other unit", Some(2)), msg("user", "no unit", None)];
        for i in 0..8 {
            ms.push(msg(if i % 2 == 0 { "user" } else { "assistant" }, &format!("{i}{long}"), Some(1)));
        }
        ms.push(msg("assistant", "tail", Some(2)));
        let h = build_thread_history(&ms, Some(1));
        assert_eq!(h.len(), 6);
        assert!(h[0].content.starts_with('2') && h[5].content.starts_with('7'));
        for t in &h[..4] {
            assert_eq!(t.content.chars().count(), 501);
            assert!(t.content.ends_with('…'));
        }
        assert_eq!(h[4].content.chars().count(), 901);
        assert_eq!(h[5].content.chars().count(), 901);
        // NULL focus: only messages without a live unit
        let n = build_thread_history(&ms, None);
        assert_eq!(n.len(), 1);
        assert_eq!(n[0].content, "no unit");
        // dangling id (unit_code null) is not part of a unit thread
        let dang = vec![json!({"role": "user", "content": "d", "unit_id": 9, "unit_code": null})];
        assert!(build_thread_history(&dang, Some(9)).is_empty());
        assert_eq!(build_thread_history(&dang, None).len(), 1);
    }

    fn five_module_course(per_module: i64) -> Value {
        let mut mods = Vec::new();
        let mut gaps = Vec::new();
        for m in 1..=5 {
            let units: Vec<Value> = (1..=per_module)
                .map(|u| json!({"unit_code": format!("{m}.{u}"), "name": format!("Unit name number {m}.{u} about things"), "score": 10 * u, "open_gaps": i64::from(u == 2)}))
                .collect();
            mods.push(json!({"no": m, "name": format!("Module {m} title"), "score": 25, "units": units}));
            gaps.push(json!({"id": 100 + m, "unit_code": format!("{m}.2"), "hits": 0, "status": "open", "text": "confuses the general definition with the special case and applies the rule in the wrong direction"}));
        }
        let terms: Vec<Value> = (1..=12).map(|i| json!({"term": format!("term{i}"), "meaning": "a plain-language meaning of the term in one sentence"})).collect();
        json!({"topic": "T", "target": 80, "overall": 25, "tone": "balanced", "focus_unit": "2.2",
               "modules": mods, "gaps": gaps, "terms": terms, "path": []})
    }

    #[test]
    fn compact_prompt_is_shorter_and_keeps_contract() {
        for n in [4, 6] {
            let c = five_module_course(n);
            println!("units/module={n} full={} compact={}", build_tutor_system_prompt_full(&c).chars().count(), build_tutor_system_prompt(&c).chars().count());
        }
        let c = five_module_course(8);
        let full = build_tutor_system_prompt_full(&c);
        let compact = build_tutor_system_prompt(&c);
        println!("prompt chars full={} compact={}", full.chars().count(), compact.chars().count());
        assert!(compact.chars().count() * 100 <= full.chars().count() * 70, "not 30% shorter");
        assert!(compact.contains("Gap #102")); // gap id of 2.2 (module 2)
        assert!(compact.contains("Other open gaps: 4 in units 1.2, 3.2, 4.2, 5.2"));
        assert!(!compact.contains("Gap #101"));
        assert!(compact.contains("1. Module 1 title — 25%, 8 units, 1 mastered"));
        assert!(compact.contains("2.2 Unit name") && !compact.contains("1.3 Unit name"));
        assert!(compact.contains("<aristotle_update>") && compact.contains("\"gap_id\"") && compact.contains("Valid results"));
        assert!(compact.contains("120 words"));
        // no focus: full listing kept
        let mut nf = c.clone();
        nf["focus_unit"] = Value::Null;
        assert!(build_tutor_system_prompt(&nf).contains("1.3 Unit name"));
    }

    #[test]
    fn chat_stats_line_format() {
        let h = vec![ChatTurn { role: "user".into(), content: "abc".into() }];
        let l = chat_stats_line("s", None, "sys", &h, "rr", "gemini", "m");
        assert_eq!(l, "[chat] slug=s unit=- system_chars=3 history_msgs=1 history_chars=3 reply_chars=2 provider=gemini model=m");
    }
}
