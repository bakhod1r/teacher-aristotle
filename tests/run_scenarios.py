#!/usr/bin/env python3
"""Drive the installed Teacher Aristotle skill through real `claude -p` sessions.

    python3 tests/run_scenarios.py [--model sonnet]

Uses a temporary state directory, so real courses are not touched. Each check
prints PASS or FAIL; the exit code is the number of failures.
"""
import argparse
import glob
import json
import os
import re
import subprocess
import sys
import tempfile

ap = argparse.ArgumentParser()
ap.add_argument("--model", default="sonnet")
args = ap.parse_args()

state_dir = tempfile.mkdtemp(prefix="ta-state-")
work_dir = tempfile.mkdtemp(prefix="ta-work-")
env = dict(os.environ, TEACHER_ARISTOTLE_DIR=state_dir)
fails = 0


def say(prompt, session=None):
    cmd = ["claude", "-p", prompt, "--output-format", "json", "--model", args.model,
           "--permission-mode", "acceptEdits", "--add-dir", state_dir]
    if session:
        cmd += ["--resume", session]
    r = subprocess.run(cmd, cwd=work_dir, env=env, capture_output=True, text=True,
                       stdin=subprocess.DEVNULL, timeout=600)
    d = json.loads(r.stdout)
    return d["session_id"], d.get("result") or ""


def courses():
    out = []
    for f in glob.glob(os.path.join(state_dir, "*.json")):
        if not f.endswith("profile.json"):
            with open(f) as fh:
                out.append(json.load(fh))
    return out


def check(name, ok, detail=""):
    global fails
    fails += 0 if ok else 1
    print("%s  %s%s" % ("PASS" if ok else "FAIL", name, "" if ok else "  <- " + detail[:300].replace("\n", " ")))


def last_heading_is_question(out):
    heads = re.findall(r"^#+ +(.*)$", out, re.M)
    return bool(heads) and bool(re.search("question", heads[-1], re.I))


def units(c):
    return {u["id"]: u["score"] for m in c["modules"] for u in m["units"]}


# 1. Guard
_, out = say("What is a SQL join?")
check("guard: one-off question starts no course", not courses(), out)

# 2. Start
sid, out = say("Teach me HTTP basics. Goal: backend work. 10 minutes today. Target 80.")
cs = courses()
check("start: course file created", len(cs) == 1, out)
if cs:
    check("start: 3-7 modules", 3 <= len(cs[0]["modules"]) <= 7, str(len(cs[0]["modules"])))
check("start: no teaching during the diagnostic", not re.search(r"^#+ .*Concept", out, re.M | re.I), out[-200:])

# 3. Diagnostic cut short, first unit
sid, out = say("I don't know. Skip the rest of the diagnostic and start module 1.", sid)
c = courses()[0]
check("diagnostic: wrong answer scores 10", c["modules"][0]["diag"] == 10, str(c["modules"][0]["diag"]))
check("diagnostic: untested modules stay unknown", all(m["diag"] is None for m in c["modules"][1:]))
check("unit: module 1 split into 3-6 units", 3 <= len(c["modules"][0]["units"]) <= 6)
check("layout: Concept and Question headings", bool(re.search(r"^#+ .*Concept", out, re.M | re.I))
      and bool(re.search(r"^#+ .*Question", out, re.M | re.I)), out)
check("layout: Question is the last part", last_heading_is_question(out), out[-200:])
check("terms: at least one term saved", len(c["terms"]) >= 1)

# 4. Wrong answer
before = units(c)
sid, out = say("I don't know.", sid)
c = courses()[0]
after = units(c)
focus = c["focus"]
check("wrong answer: score drops by 10 (floor 0)", after[focus] == max(0, before[focus] - 10),
      "%s -> %s" % (before[focus], after[focus]))
check("wrong answer: gap opened", any(g["status"] == "open" for g in c["gaps"]))
check("wrong answer: Answer heading with the full answer", bool(re.search(r"^#+ .*Answer", out, re.M | re.I)), out)
check("wrong answer: a new question follows", last_heading_is_question(out), out[-200:])
check("question log: label saved", len(c.get("asked", [])) >= 1)

# 5. Summary changes nothing
sid, out = say("summary", sid)
check("summary: no score change", units(courses()[0]) == after)

# 6. Uzbek
_, out = say("Menga Python list'larni o'rgat. Maqsad: ish. Bugun 10 daqiqa. Target 80.")
cs = courses()
check("uzbek: second course created", len(cs) == 2, out)
check("uzbek: reply is in Uzbek", bool(re.search(r"savol|modul|o'r|bo'l", out, re.I)), out[:200])

print("\n%d failure(s). State kept in %s" % (fails, state_dir))
sys.exit(fails)
