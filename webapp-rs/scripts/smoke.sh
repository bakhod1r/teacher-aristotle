#!/usr/bin/env bash
# End-to-end smoke test: starts the built binary on a throwaway port and database (never the
# real data), drives the HTTP API without any AI provider, and checks the results.
# Usage: scripts/smoke.sh [path-to-binary]   (default: target/release/teacher-aristotle-web)
set -euo pipefail

cd "$(dirname "$0")/.."
BIN="${1:-target/release/teacher-aristotle-web}"
[ -x "$BIN" ] || { echo "binary not found: $BIN (run cargo build --release)"; exit 2; }

WORK="$(mktemp -d "${TMPDIR:-/tmp}/ta-smoke.XXXXXX")"
PORT="${SMOKE_PORT:-38471}"
U="http://127.0.0.1:$PORT"
# An empty home keeps the legacy-JSON import and .env lookup away from real user files.
export HOME="$WORK/home" TEACHER_ARISTOTLE_DIR="$WORK/home/.teacher-aristotle"
mkdir -p "$HOME"
unset GEMINI_API_KEY ANTHROPIC_API_KEY GOOGLE_API_KEY || true

# Never talk to something that is already listening there (it could be a real instance).
if curl -s -o /dev/null -m 2 "$U/api/health"; then
  echo "port $PORT is already in use; set SMOKE_PORT to a free port"; exit 2
fi

"$BIN" --host 127.0.0.1 --port "$PORT" --db "$WORK/data/aristotle.db" --no-backup >"$WORK/server.log" 2>&1 &
PID=$!
trap 'kill "$PID" 2>/dev/null || true' EXIT

for _ in $(seq 1 50); do curl -fs "$U/api/health" >/dev/null 2>&1 && break; sleep 0.1; done
kill -0 "$PID" 2>/dev/null || { echo "server exited early"; cat "$WORK/server.log"; exit 1; }
curl -fs "$U/api/health" >/dev/null || { echo "server did not start"; cat "$WORK/server.log"; exit 1; }
echo "work dir: $WORK (kept for inspection)"

git init -q --bare -b main "$WORK/remote.git"

SMOKE_URL="$U" SMOKE_WORK="$WORK" python3 - <<'PY'
import json, os, subprocess, sys, urllib.request, urllib.error

U, WORK = os.environ["SMOKE_URL"], os.environ["SMOKE_WORK"]
passed = 0

def call(method, path, body=None, headers=None, raw=False):
    data = None if body is None else json.dumps(body).encode()
    h = {"Content-Type": "application/json"}
    h.update(headers or {})
    req = urllib.request.Request(U + path, data=data, method=method, headers=h)
    try:
        with urllib.request.urlopen(req, timeout=60) as r:
            payload = r.read()
            return r.status, (payload if raw else json.loads(payload or b"{}"))
    except urllib.error.HTTPError as e:
        payload = e.read()
        try:
            return e.code, json.loads(payload or b"{}")
        except ValueError:
            return e.code, {}

def check(name, cond, detail=""):
    global passed
    if not cond:
        print(f"FAIL {name} {detail}")
        sys.exit(1)
    passed += 1
    print(f"ok   {name}")

# --- guard ---
code, _ = call("GET", "/api/courses", headers={"Origin": "http://evil.example"})
check("foreign Origin is refused", code == 403, code)
code, _ = call("GET", "/api/courses", headers={"Host": "evil.example"})
check("foreign Host is refused", code == 403, code)
code, _ = call("GET", "/api/courses", headers={"Host": "teacher-aristotle.localhost:3847"})
check("friendly host name is accepted", code == 200, code)

# --- provider without a key: everything below must work with template fallbacks ---
code, s = call("POST", "/api/settings", {"active_provider": "gemini", "gemini_api_key": "SMOKE-SECRET-KEY"})
check("settings saved", code == 200 and s["active_provider"] == "gemini")
call("POST", "/api/settings", {"clear_gemini_api_key": True})
call("POST", "/api/settings", {"anthropic_api_key": "SMOKE-SECRET-KEY"})

# --- course lifecycle ---
code, r = call("POST", "/api/courses", {"topic": "Smoke Empty", "auto_generate": False})
check("empty course created", code == 201 and r["course"]["needs_outline"] is True)
code, r = call("POST", "/api/courses", {"topic": "Smoke Course"})
c = r["course"]
slug = c["slug"]
check("course with template outline", code == 201 and len(c["modules"]) >= 2 and c["focus_unit"] == "1.1")
check("new units start at 0", all(u["score"] == 0 for m in c["modules"] for u in m["units"]))
code, r = call("POST", "/api/courses", {"topic": "Smoke Child", "parent": slug})
check("sub-course created", code == 201 and r["course"]["parent_slug"] == slug)

# --- level check draft ---
code, r = call("POST", f"/api/courses/smoke-empty/diagnostic/start", {})
n = len(r.get("questions", []))
check("level check questions (template)", code == 200 and r["mode"] == "topic" and n >= 3 and r["draft_saved"])
answers = [{"answer": "x" if i == 0 else "", "skipped": i != 0} for i in range(n)]
code, r = call("PUT", f"/api/courses/smoke-empty/diagnostic/draft", {"answers": answers, "idx": 1})
check("draft saved", code == 200 and r["answered"] == 1 and r["total"] == n)
code, r = call("GET", f"/api/courses/smoke-empty")
check("draft progress on course", r["diag_progress"] == {"answered": 1, "total": n, "mode": "topic"})
code, r = call("POST", f"/api/courses/smoke-empty/outline", {"level": "beginner"})
check("outline built without a check", code == 200 and len(r["course"]["modules"]) >= 2 and r["course"]["diag_progress"] is None)

# --- scoring, gaps, auto-advance, undo ---
def score(unit, result, kind="check", **kw):
    code, r = call("POST", f"/api/courses/{slug}/score", {"unit_code": unit, "result": result, "kind": kind, **kw})
    assert code == 200, (code, r)
    return r

r = score("1.1", "wrong", gap_text="smoke gap")
check("wrong answer opens a gap", len(r["course"]["gaps"]) == 1 and r["after"] == 0)
r = score("1.1", "correct")
before_undo = r["after"]
code, u = call("POST", f"/api/courses/{slug}/undo-grade", {})
check("undo restores the previous score", code == 200 and u["undone"]["score_after_undo"] == 0 and u["undone"]["score_before_undo"] == before_undo)
code, _ = call("PATCH", f"/api/courses/{slug}/messages/999999", {"content": "x"})
check("editing an unknown message is 404", code == 404, code)
code, _ = call("PATCH", f"/api/courses/{slug}/messages/999999", {"content": "  "})
check("editing to an empty text is 400", code == 400, code)
code, _ = call("POST", f"/api/courses/{slug}/messages/999999/rewind")
check("sending an unknown message again is 404", code == 404, code)
code, r = call("POST", "/api/catalog", {"name": "Smoke A"})
check("catalog can be created", code == 201 and r["catalog"]["id"] > 0, (code, r))
cat_a = r["catalog"]["id"] if code == 201 else 0
code, r = call("POST", "/api/catalog", {"name": "Smoke B"})
cat_b = r["catalog"]["id"] if code == 201 else 0
code, r = call("POST", "/api/catalog", {"name": "Inner", "parent_id": cat_a})
cat_in = r["catalog"]["id"] if code == 201 else 0
check("catalogs nest", code == 201 and r["catalog"]["parent_id"] == cat_a, (code, r))
code, _ = call("POST", "/api/catalog", {"name": "  "})
check("catalog without a name is 400", code == 400, code)
code, r = call("POST", f"/api/catalog/{cat_a}/courses", {"topic": "Smoke outline", "modules": [{"name": "M1", "units": ["U1", "U2"]}]})
check("outline can be added to a catalog", code == 201, (code, r))
code, r = call("POST", f"/api/catalog/{cat_a}/courses", {"topic": "No units", "modules": []})
check("outline without units is 400", code == 400, code)
code, r = call("GET", "/api/catalog")
order = [c["id"] for c in r["catalogs"] if c["parent_id"] is None and c["id"] in (cat_a, cat_b)]
check("catalogs list in creation order", order == [cat_a, cat_b], order)
code, _ = call("POST", "/api/catalog/reorder", {"ids": [cat_b, cat_a]})
check("catalogs can be reordered", code == 200, code)
code, r = call("GET", "/api/catalog")
order = [c["id"] for c in r["catalogs"] if c["parent_id"] is None and c["id"] in (cat_a, cat_b)]
check("reordered catalogs keep the new order", order == [cat_b, cat_a], order)
code, _ = call("POST", "/api/catalog/reorder", {"ids": [cat_a, cat_in]})
check("reordering catalogs with different parents is 400", code == 400, code)
code, _ = call("POST", "/api/catalog/reorder", {"ids": [cat_a, cat_a]})
check("reordering with a duplicate id is 400", code == 400, code)
code, _ = call("DELETE", f"/api/catalog/{cat_a}")
check("deleting a catalog works", code == 200, code)
code, r = call("GET", "/api/catalog")
check("deleting a catalog removes what is inside it", not any(c["id"] in (cat_a, cat_in) for c in r["catalogs"]) and not r["courses"], r)
code, _ = call("DELETE", f"/api/catalog/{cat_b}")
code, _ = call("DELETE", "/api/catalog/999999")
check("deleting an unknown catalog is 404", code == 404, code)
adv = None
for kind in ["check", "check", "apply", "review", "review", "edge", "teachback", "review", "review", "review"]:
    r = score("1.1", "fast", kind=kind)
    adv = r.get("advance") or adv
    if adv:
        break
check("mastered unit moves the focus", adv is not None and adv["from"] == "1.1" and adv["to"] == "1.2" and r["course"]["focus_unit"] == "1.2", r.get("after"))
check("gap closed on the way", all(g["status"] == "closed" for g in r["course"]["gaps"]))

# --- split with focus, edit ---
code, r = call("POST", f"/api/courses/{slug}/split", {"module_no": 2, "focus": True})
check("module split sets focus", code == 200 and r["focus_unit"] == "2.1" and len(r["modules"][1]["units"]) >= 3)
code, _ = call("POST", f"/api/courses/{slug}/split", {"module_no": 2})
check("second split is a conflict", code == 409)
course = call("GET", f"/api/courses/{slug}")[1]
mods = [{"id": m["id"], "name": m["name"], "units": [{"id": u["id"], "name": u["name"]} for u in m["units"]]} for m in course["modules"]]
mods[0]["units"].reverse()
mods[0]["units"].append({"id": None, "name": "Added by smoke"})
kept_scores = {u["id"]: u["score"] for u in course["modules"][0]["units"]}
code, r = call("PUT", f"/api/courses/{slug}/edit", {"topic": "Smoke Renamed", "goal": "g", "modules": mods})
ok = code == 200 and r["topic"] == "Smoke Renamed" and r["slug"] == slug
ok = ok and all(u["score"] == kept_scores[u["id"]] for u in r["modules"][0]["units"] if u["id"] in kept_scores)
check("edit renames, reorders and keeps scores", ok and r["modules"][0]["units"][-1]["name"] == "Added by smoke")
code, r = call("PUT", f"/api/courses/{slug}/edit", {"modules": [{"id": 999999, "name": "x", "units": []}]})
check("edit rejects a foreign id", code == 400)

# --- chat needs a provider: must fail cleanly and store nothing ---
code, r = call("POST", f"/api/courses/{slug}/chat", {"message": "hello"})
after = call("GET", f"/api/courses/{slug}")[1]
check("chat without a provider fails cleanly", code == 502 and "error" in r and len(after["messages"]) == 0)

# --- prefs ---
code, r = call("POST", "/api/prefs", {"prefs": {"theme": "midnight"}})
check("prefs saved", code == 200 and call("GET", "/api/prefs")[1]["prefs"].get("theme") == "midnight")

# --- backups ---
code, r = call("POST", "/api/backups", {})
name = r["backup"]["name"]
check("manual backup created", code == 200 and r["backup"]["kind"] == "manual" and r["backup"]["size_bytes"] > 0)
call("DELETE", "/api/courses/smoke-child")
code, r = call("POST", "/api/backups/restore", {"name": name})
check("backup restore brings the course back", code == 200 and call("GET", "/api/courses/smoke-child")[0] == 200)
code, _ = call("DELETE", "/api/backups/..%2F..%2Fetc%2Fpasswd")
check("path traversal refused", code in (400, 404))
code, raw = call("GET", "/api/export.json", raw=True)
check("export has data and no secrets", code == 200 and b"Smoke Renamed" in raw and b"SMOKE-SECRET-KEY" not in raw)

# --- git sync against a local bare repository ---
remote = os.path.join(WORK, "remote.git")
code, r = call("POST", "/api/sync/config", {"remote_url": "https://user:token@github.com/a/b.git", "enabled": True})
check("credential in URL refused", code == 400)
code, r = call("POST", "/api/sync/config", {"remote_url": remote, "enabled": True})
check("sync configured", code == 200 and r["enabled"] and r["git_available"])
code, r = call("POST", "/api/sync/run", {})
check("first sync pushes", code == 200 and r["last_status"] == "ok", r.get("last_error"))
code, r = call("POST", "/api/sync/run", {})
check("second sync is up to date", r["last_status"] == "up_to_date")
log = subprocess.run(["git", "--git-dir", remote, "log", "-p", "main"], capture_output=True, text=True).stdout
check("repository history has no secrets", "Smoke Renamed" in log and "SMOKE-SECRET-KEY" not in log and "api_key" not in log)
call("DELETE", f"/api/courses/{slug}")
code, r = call("POST", "/api/sync/restore", {})
back = call("GET", f"/api/courses/{slug}")
check("restore from git brings the course back", code == 200 and back[0] == 200 and back[1]["topic"] == "Smoke Renamed")
check("restore keeps provider settings", call("GET", "/api/providers")[1]["active_provider"] == "gemini")

print(f"\n{passed} checks passed")
PY
