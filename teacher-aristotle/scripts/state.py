#!/usr/bin/env python3
"""Course state for the Teacher Aristotle skill.

Keeps one JSON file per course in ~/.teacher-aristotle (or $TEACHER_ARISTOTLE_DIR)
and does all the arithmetic: score changes, limits, gaps, review dates, the map.

    state.py init <slug> --topic T --language L --goal G [--target 80] [--minutes 60]
    state.py modules <slug> "Module one" "Module two" ...
    state.py diag <slug> <module-no> <50|30|10>
    state.py split <slug> <module-no> "Unit one" "Unit two" ...
    state.py focus <slug> <unit-id>
    state.py answer <slug> <unit-id> <result> [--kind K] [--gap TEXT] [--gap-id N] [--q LABEL] --note TEXT
        result: correct | hint | partial:K/N | wrong | tell | fast
        kind:   check (default) | apply | lab | surprise | review | edge | teachback
    state.py testout <slug> <module-no> <correct|partial|wrong> --note TEXT
    state.py asked <slug> [unit-id]            questions already used
    state.py cards <slug>                      flashcards as CSV (terms and gaps)
    state.py due [--notify]                    all courses: what is due today
    state.py profile [--add TEXT] [--drop N]   learner habits, shared by all courses
    state.py term <slug> "term" "meaning"
    state.py example <slug> "text"
    state.py source <slug> "text"
    state.py set <slug> <tone|target|goal|language|minutes> <value>
    state.py session <slug> [--minutes N]      start the clock for today
    state.py map <slug>
    state.py plan <slug>                       what to do next, and time left
    state.py show <slug>                       full state as text
    state.py list
"""
import argparse
import datetime as dt
import json
import os
import sys

LADDER = [1, 3, 7, 14, 30]
HOME = os.environ.get("TEACHER_ARISTOTLE_DIR") or os.path.expanduser("~/.teacher-aristotle")


def today():
    forced = os.environ.get("TEACHER_ARISTOTLE_TODAY")
    return dt.date.fromisoformat(forced) if forced else dt.date.today()


def path(slug):
    return os.path.join(HOME, slug + ".json")


def load(slug):
    try:
        with open(path(slug)) as f:
            return json.load(f)
    except FileNotFoundError:
        sys.exit("no course '%s' in %s (use: list, init)" % (slug, HOME))


def save(slug, s):
    os.makedirs(HOME, exist_ok=True)
    s["updated"] = today().isoformat()
    tmp = path(slug) + ".tmp"
    with open(tmp, "w") as f:
        json.dump(s, f, ensure_ascii=False, indent=1)
    os.replace(tmp, path(slug))


def module(s, no):
    for m in s["modules"]:
        if m["no"] == no:
            return m
    sys.exit("no module %s" % no)


def unit(s, uid):
    for m in s["modules"]:
        for u in m["units"]:
            if u["id"] == uid:
                return m, u
    sys.exit("no unit %s (split the module first)" % uid)


def open_gaps(s, uid):
    return [g for g in s["gaps"] if g["unit"] == uid and g["status"] == "open"]


def module_score(m):
    if m["units"]:
        return sum(u["score"] for u in m["units"]) / len(m["units"])
    return m["diag"]


def overall(s):
    if not s["modules"]:
        return 0
    return sum((module_score(m) or 0) for m in s["modules"]) / len(s["modules"])


def half_up(x):
    return int(x + 0.5)


def bar(score):
    if score is None:
        return "?" * 10
    n = max(0, min(10, half_up(score / 10)))
    return "█" * n + "░" * (10 - n)


def cap(s, u):
    """Highest score the unit may hold right now."""
    if not u["apply_ok"]:
        return 59
    if open_gaps(s, u["id"]) or not u["offfocus_ok"]:
        return 79
    if not (u["edge_ok"] and u.get("teach_ok")):
        return 94
    return 100


HELD = {59: "held: apply", 79: "held: review", 94: "held: edge + teach-back"}


def profile_path():
    return os.path.join(HOME, "profile.json")


def load_profile():
    try:
        with open(profile_path()) as f:
            return json.load(f)
    except FileNotFoundError:
        return {"habits": []}


def log(s, text):
    s["evidence"].append("%s %s" % (today().isoformat(), text))


def cmd_init(a):
    if os.path.exists(path(a.slug)):
        sys.exit("course '%s' already exists" % a.slug)
    s = {"topic": a.topic, "language": a.language, "goal": a.goal, "target": a.target,
         "tone": "balanced", "minutes": a.minutes, "session_start": None, "focus": None,
         "modules": [], "terms": [], "examples": [], "evidence": [], "gaps": [], "sources": []}
    log(s, "course created")
    save(a.slug, s)
    print("created", path(a.slug))


def cmd_modules(a):
    s = load(a.slug)
    if s["modules"]:
        sys.exit("modules already set")
    s["modules"] = [{"no": i + 1, "name": n, "diag": None, "units": []} for i, n in enumerate(a.names)]
    save(a.slug, s)
    print_map(s)


def cmd_diag(a):
    s = load(a.slug)
    m = module(s, a.module)
    if m["units"]:
        sys.exit("module already split")
    m["diag"] = a.score
    log(s, "module %d diagnostic: %d. %s" % (m["no"], a.score, a.note or ""))
    save(a.slug, s)
    print("module %d: %d" % (m["no"], a.score))


def cmd_split(a):
    s = load(a.slug)
    m = module(s, a.module)
    if m["diag"] is None:
        sys.exit("run the diagnostic for this module first")
    start = len(m["units"])
    base = m["units"][0]["score"] if a.resplit and m["units"] else m["diag"]
    for i, n in enumerate(a.names):
        m["units"].append({"id": "%d.%d" % (m["no"], start + i + 1), "name": n, "score": base,
                           "interval": None, "due": None, "wrong": 0,
                           "apply_ok": False, "offfocus_ok": False, "edge_ok": False, "teach_ok": False})
    if s["focus"] is None or not a.resplit:
        s["focus"] = m["units"][start]["id"]
    log(s, "module %d split: %s" % (m["no"], ", ".join(a.names)))
    save(a.slug, s)
    print_map(s)


def cmd_focus(a):
    s = load(a.slug)
    unit(s, a.unit)
    s["focus"] = a.unit
    save(a.slug, s)
    print("focus", a.unit)


def cmd_answer(a):
    s = load(a.slug)
    m, u = unit(s, a.unit)
    res, kind = a.result, a.kind
    before = u["score"]
    good = res in ("correct", "fast")
    if res == "correct":
        delta = 10
    elif res == "fast":
        delta = 20
        kind = "apply" if kind == "check" else kind
    elif res == "hint":
        delta = 5
    elif res.startswith("partial:"):
        k, n = (int(x) for x in res.split(":")[1].split("/"))
        if not 0 < k < n:
            sys.exit("partial:K/N needs 0 < K < N (all right = correct, none = wrong)")
        delta = half_up(10 * k / n)
    elif res == "wrong":
        delta = -20 if kind == "review" else -10
    elif res == "tell":
        delta = -5
    else:
        sys.exit("unknown result " + res)

    if good and kind in ("apply", "lab", "surprise", "review", "edge"):
        u["apply_ok"] = True
    if good and kind in ("surprise", "review"):
        u["offfocus_ok"] = True
    if good and kind == "edge":
        u["edge_ok"] = True
    if good and kind == "teachback":
        u["teach_ok"] = True
    if a.q:
        s.setdefault("asked", []).append({"unit": u["id"], "kind": kind, "q": a.q, "date": today().isoformat()})

    notes = []
    needs_gap = res == "wrong" or res.startswith("partial:")
    if needs_gap and a.gap_id is None:
        if not a.gap:
            sys.exit("a wrong or partial answer needs --gap TEXT (what was said, what is true) or --gap-id N")
        gid = len(s["gaps"]) + 1
        s["gaps"].append({"id": gid, "unit": u["id"], "text": a.gap, "opened": today().isoformat(),
                          "hits": 0, "status": "open", "closed": None})
        notes.append("gap %d opened" % gid)
    if a.gap_id is not None:
        g = next((g for g in s["gaps"] if g["id"] == a.gap_id and g["unit"] == u["id"]), None)
        if g is None or g["status"] != "open":
            sys.exit("no open gap %s on unit %s" % (a.gap_id, u["id"]))
        if good:
            g["hits"] += 1
            if g["hits"] >= 2:
                g["status"], g["closed"] = "closed", today().isoformat()
                notes.append("gap %d closed" % g["id"])
            else:
                notes.append("gap %d: 1 of 2" % g["id"])
        else:
            g["hits"] = 0
            notes.append("gap %d: back to 0 of 2" % g["id"])

    if res == "wrong":
        u["wrong"] += 1
        if u["wrong"] >= 3:
            notes.append("3 wrong answers on this unit: split it into smaller units (split --resplit)")

    limit = cap(s, u)
    after = max(0, min(before + delta, max(limit, before) if delta > 0 else 100))
    if delta > 0 and before + delta > after:
        why = {59: "needs a correct apply question", 79: "needs no open gap and a correct surprise or review answer",
               94: "needs an edge case and a teach-back"}.get(limit, "")
        why = "needs no open gap" if limit == 79 and open_gaps(s, u["id"]) else why
        notes.append("held at %d: %s" % (after, why))
    u["score"] = after

    if kind == "review":
        if good:
            i = LADDER.index(u["interval"]) if u["interval"] in LADDER else -1
            u["interval"] = LADDER[min(i + 1, len(LADDER) - 1)]
            u["due"] = (today() + dt.timedelta(days=u["interval"])).isoformat()
            notes.append("review passed, next %s" % u["due"])
        else:
            u["interval"] = 1
            u["due"] = (today() + dt.timedelta(days=1)).isoformat()
            notes.append("review failed, next %s" % u["due"])
    elif u["interval"] is None and after >= 60:
        u["interval"] = 1
        u["due"] = (today() + dt.timedelta(days=1)).isoformat()
        notes.append("first review %s" % u["due"])

    log(s, "%s %d->%d (%s, %s): %s" % (u["id"], before, after, kind, res, a.note))
    save(a.slug, s)
    print("%s: %d -> %d" % (u["id"], before, after) + ("  [" + "; ".join(notes) + "]" if notes else ""))
    if all(x["score"] >= s["target"] for x in m["units"]) and not any(open_gaps(s, x["id"]) for x in m["units"]):
        print("module %d is at target: ask the module question" % m["no"])


def cmd_term(a):
    s = load(a.slug)
    s["terms"] = [t for t in s["terms"] if t["term"] != a.term] + [{"term": a.term, "meaning": a.meaning}]
    save(a.slug, s)
    print("term saved:", a.term)


def cmd_append(key):
    def run(a):
        s = load(a.slug)
        s[key].append(a.text)
        save(a.slug, s)
        print("saved")
    return run


def cmd_set(a):
    s = load(a.slug)
    s[a.key] = int(a.value) if a.key in ("target", "minutes") else a.value
    save(a.slug, s)
    print(a.key, "=", s[a.key])


def cmd_session(a):
    s = load(a.slug)
    if a.minutes:
        s["minutes"] = a.minutes
    s["session_start"] = dt.datetime.now().isoformat(timespec="seconds")
    log(s, "session started, %s minutes" % s["minutes"])
    save(a.slug, s)
    print_plan(s)


def time_left(s):
    if not s.get("session_start") or not s.get("minutes"):
        return None
    used = (dt.datetime.now() - dt.datetime.fromisoformat(s["session_start"])).total_seconds() / 60
    return used, s["minutes"] - used


def print_map(s):
    ov = overall(s)
    print("Topic: %-30s overall: %s %d%%" % (s["topic"][:30], bar(ov), half_up(ov)))
    print("-" * 68)
    fm = s["focus"].split(".")[0] if s["focus"] else None
    for m in s["modules"]:
        sc = module_score(m)
        tail = "not tested" if sc is None else ""
        print("%-30s [%s] %4s  %s" % (("%d %s" % (m["no"], m["name"]))[:30], bar(sc),
                                       "?" if sc is None else "%d%%" % half_up(sc), tail))
        if str(m["no"]) == fm:
            for u in m["units"]:
                bits = []
                g = len(open_gaps(s, u["id"]))
                if g:
                    bits.append("%d gap" % g)
                if u["due"]:
                    bits.append("due " + u["due"][5:])
                lim = cap(s, u)
                if u["score"] >= lim and lim < 100:
                    bits.append(HELD[lim])
                if u["id"] == s["focus"]:
                    bits.append("<- current")
                print("  %-28s [%s] %3d%%  %s" % (("%s %s" % (u["id"], u["name"]))[:28], bar(u["score"]),
                                                  u["score"], "  ".join(bits)))
    print("-" * 68)


def print_plan(s):
    t = today().isoformat()
    due = [u for m in s["modules"] for u in m["units"] if u["due"] and u["due"] <= t]
    gaps = [g for g in s["gaps"] if g["status"] == "open"]
    print("1. reviews due: " + (", ".join("%s %s" % (u["id"], u["name"]) for u in due) or "none"))
    print("2. open gaps:   " + ("; ".join("#%d unit %s (%d of 2)" % (g["id"], g["unit"], g["hits"]) for g in gaps) or "none"))
    print("3. current unit: " + (s["focus"] or "none; split the first module below target"))
    if s["terms"]:
        print("warm-up terms: " + ", ".join(x["term"] for x in s["terms"][-3:]))
    habits = load_profile()["habits"]
    if habits:
        print("learner habits (shape questions to these): " + " | ".join(habits))
    tl = time_left(s)
    if tl:
        used, left = tl
        flag = "  TIME IS UP: end the session" if left <= 0 else "  5 MINUTES LEFT: finish this question, then end" if left <= 5 \
            else "  HALF TIME: say so, and trim the plan" if used >= s["minutes"] / 2 else ""
        print("time: %d min used, %d left%s" % (used, max(0, left), flag))
    nxt = sorted(u["due"] for m in s["modules"] for u in m["units"] if u["due"])
    tomorrow = (today() + dt.timedelta(days=1)).isoformat()
    print("come back: " + (tomorrow if gaps else nxt[0] if nxt else tomorrow))


def cmd_testout(a):
    s = load(a.slug)
    m = module(s, a.module)
    if m["units"]:
        sys.exit("module already split; test-out is only for a module not started")
    if m["diag"] is None or m["diag"] < 50:
        sys.exit("test-out needs a diagnostic score of 50")
    if a.result == "correct":
        m["units"].append({"id": "%d.1" % m["no"], "name": m["name"] + " (test-out)", "score": 70,
                           "interval": 1, "due": (today() + dt.timedelta(days=1)).isoformat(), "wrong": 0,
                           "apply_ok": True, "offfocus_ok": False, "edge_ok": False, "teach_ok": False})
        log(s, "module %d test-out passed: 70. %s" % (m["no"], a.note))
        print("module %d: tested out at 70, review tomorrow; go to the next module" % m["no"])
    else:
        log(s, "module %d test-out %s: %s" % (m["no"], a.result, a.note))
        print("module %d: test-out not passed; split it into units and teach the part that failed first" % m["no"])
    save(a.slug, s)


def cmd_asked(a):
    s = load(a.slug)
    for q in s.get("asked", []):
        if a.unit in (None, q["unit"]):
            print("%s %s %-8s %s" % (q["date"], q["unit"], q["kind"], q["q"]))


def cmd_cards(a):
    import csv
    s = load(a.slug)
    out = os.path.join(HOME, a.slug + "-cards.csv")
    names = {u["id"]: u["name"] for m in s["modules"] for u in m["units"]}
    with open(out, "w", newline="") as f:
        w = csv.writer(f)
        for t in s["terms"]:
            w.writerow([t["term"], t["meaning"], s["topic"]])
        for g in s["gaps"]:
            w.writerow(["%s: where do people go wrong?" % names.get(g["unit"], g["unit"]), g["text"], s["topic"]])
    print("%d cards -> %s (front, back, tag)" % (len(s["terms"]) + len(s["gaps"]), out))


def cmd_due(a):
    t = today().isoformat()
    lines = []
    if os.path.isdir(HOME):
        for f in sorted(os.listdir(HOME)):
            if not f.endswith(".json") or f == "profile.json":
                continue
            s = load(f[:-5])
            due = sum(1 for m in s["modules"] for u in m["units"] if u["due"] and u["due"] <= t)
            gaps = sum(1 for g in s["gaps"] if g["status"] == "open")
            if due or gaps:
                lines.append("%s: %d review(s) due, %d open gap(s)" % (s["topic"], due, gaps))
    print("\n".join(lines) or "nothing due today")
    if a.notify and lines and sys.platform == "darwin":
        import subprocess
        subprocess.run(["osascript", "-e", "on run argv", "-e",
                        'display notification (item 1 of argv) with title "Teacher Aristotle"',
                        "-e", "end run", "; ".join(lines)], check=False)


def cmd_profile(a):
    p = load_profile()
    if a.add:
        p["habits"].append(a.add)
    if a.drop:
        if not 1 <= a.drop <= len(p["habits"]):
            sys.exit("no habit %d" % a.drop)
        p["habits"].pop(a.drop - 1)
    if a.add or a.drop:
        os.makedirs(HOME, exist_ok=True)
        with open(profile_path(), "w") as f:
            json.dump(p, f, ensure_ascii=False, indent=1)
    for i, h in enumerate(p["habits"], 1):
        print("%d. %s" % (i, h))
    if not p["habits"]:
        print("no habits recorded")


def cmd_show(a):
    s = load(a.slug)
    print("# Teacher Aristotle state")
    for k in ("topic", "language", "goal", "target", "tone", "minutes", "updated"):
        print("%s: %s" % (k, s.get(k)))
    print()
    print_map(s)
    for title, rows in (("Terms", ["%s: %s" % (t["term"], t["meaning"]) for t in s["terms"]]),
                        ("Working examples", s["examples"]), ("Evidence", s["evidence"]),
                        ("Gaps", ["#%d unit %s: %s Opened %s. Status: %s" % (
                            g["id"], g["unit"], g["text"], g["opened"],
                            "open (%d of 2)" % g["hits"] if g["status"] == "open" else "closed " + g["closed"])
                            for g in s["gaps"]]),
                        ("Sources", s["sources"])):
        print("\n## " + title)
        for r in rows:
            print("- " + r)


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = p.add_subparsers(dest="cmd", required=True)

    def add(name, fn, *args):
        sp = sub.add_parser(name)
        sp.set_defaults(fn=fn)
        if name not in ("list", "due", "profile"):
            sp.add_argument("slug")
        for flags, kw in args:
            sp.add_argument(*flags, **kw)

    add("init", cmd_init, (["--topic"], dict(required=True)), (["--language"], dict(required=True)),
        (["--goal"], dict(default="")), (["--target"], dict(type=int, default=80)),
        (["--minutes"], dict(type=int, default=None)))
    add("modules", cmd_modules, (["names"], dict(nargs="+")))
    add("diag", cmd_diag, (["module"], dict(type=int)), (["score"], dict(type=int, choices=[10, 30, 50])),
        (["--note"], dict(default="")))
    add("split", cmd_split, (["module"], dict(type=int)), (["names"], dict(nargs="+")),
        (["--resplit"], dict(action="store_true")))
    add("focus", cmd_focus, (["unit"], {}))
    add("answer", cmd_answer, (["unit"], {}), (["result"], {}),
        (["--kind"], dict(default="check", choices=["check", "apply", "lab", "surprise", "review", "edge", "teachback"])),
        (["--gap"], dict(default=None)), (["--gap-id"], dict(type=int, default=None)),
        (["--q"], dict(default=None)),
        (["--note"], dict(required=True)))
    add("testout", cmd_testout, (["module"], dict(type=int)),
        (["result"], dict(choices=["correct", "partial", "wrong"])), (["--note"], dict(required=True)))
    add("asked", cmd_asked, (["unit"], dict(nargs="?", default=None)))
    add("cards", cmd_cards)
    add("due", cmd_due, (["--notify"], dict(action="store_true")))
    add("profile", cmd_profile, (["--add"], dict(default=None)), (["--drop"], dict(type=int, default=None)))
    add("term", cmd_term, (["term"], {}), (["meaning"], {}))
    add("example", cmd_append("examples"), (["text"], {}))
    add("source", cmd_append("sources"), (["text"], {}))
    add("set", cmd_set, (["key"], dict(choices=["tone", "target", "goal", "language", "minutes"])), (["value"], {}))
    add("session", cmd_session, (["--minutes"], dict(type=int, default=None)))
    add("map", lambda a: print_map(load(a.slug)))
    add("plan", lambda a: print_plan(load(a.slug)))
    add("show", cmd_show)
    add("list", lambda a: print("\n".join(sorted(f[:-5] for f in os.listdir(HOME) if f.endswith(".json") and f != "profile.json"))
                               if os.path.isdir(HOME) else ""))
    a = p.parse_args()
    a.fn(a)


if __name__ == "__main__":
    main()
