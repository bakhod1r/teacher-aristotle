"""Checks for scripts/state.py. Run: python3 tests/test_state.py"""
import json
import os
import subprocess
import sys
import tempfile
import unittest

SCRIPT = os.path.join(os.path.dirname(__file__), "..", "teacher-aristotle", "scripts", "state.py")


class StateTest(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.mkdtemp()
        self.env = dict(os.environ, TEACHER_ARISTOTLE_DIR=self.dir, TEACHER_ARISTOTLE_TODAY="2026-01-10")
        self.run_ok("init", "t", "--topic", "T", "--language", "en")
        self.run_ok("modules", "t", "A", "B")
        self.run_ok("diag", "t", "1", "50")
        self.run_ok("split", "t", "1", "U1", "U2")

    def run_cmd(self, *args, today=None):
        env = dict(self.env, TEACHER_ARISTOTLE_TODAY=today) if today else self.env
        return subprocess.run([sys.executable, SCRIPT, *args], env=env, capture_output=True, text=True)

    def run_ok(self, *args, **kw):
        r = self.run_cmd(*args, **kw)
        self.assertEqual(r.returncode, 0, r.stderr)
        return r.stdout

    def unit(self, uid):
        with open(os.path.join(self.dir, "t.json")) as f:
            s = json.load(f)
        return next(u for m in s["modules"] for u in m["units"] if u["id"] == uid), s

    def answer(self, uid, result, *extra, **kw):
        return self.run_ok("answer", "t", uid, result, "--note", "n", *extra, **kw)

    def test_check_answers_stop_at_59(self):
        self.answer("1.1", "correct")
        self.answer("1.1", "correct")
        self.assertEqual(self.unit("1.1")[0]["score"], 59)

    def test_wrong_lowers_and_opens_gap(self):
        self.answer("1.1", "wrong", "--gap", "said X; true Y")
        u, s = self.unit("1.1")
        self.assertEqual(u["score"], 40)
        self.assertEqual(s["gaps"][0]["status"], "open")

    def test_wrong_without_gap_text_is_refused(self):
        self.assertNotEqual(self.run_cmd("answer", "t", "1.1", "wrong", "--note", "n").returncode, 0)

    def test_partial_credit(self):
        self.answer("1.1", "wrong", "--gap", "g")            # 40
        self.answer("1.1", "partial:1/2", "--gap-id", "1")   # 45
        self.assertEqual(self.unit("1.1")[0]["score"], 45)

    def test_gap_closes_after_two_hits_and_caps_at_79(self):
        self.answer("1.1", "fast")                                        # 70
        self.answer("1.1", "partial:1/2", "--kind", "apply", "--gap", "g")  # 75
        self.answer("1.1", "correct", "--kind", "surprise", "--gap-id", "1")
        u, s = self.unit("1.1")
        self.assertEqual(u["score"], 79)
        self.assertEqual(s["gaps"][0]["hits"], 1)
        self.answer("1.1", "correct", "--kind", "apply", "--gap-id", "1")
        u, s = self.unit("1.1")
        self.assertEqual(s["gaps"][0]["status"], "closed")
        self.assertEqual(u["score"], 89)
        self.answer("1.1", "correct", "--kind", "apply")
        self.assertEqual(self.unit("1.1")[0]["score"], 94)   # held: no edge case yet

    def test_wrong_on_gap_question_resets_hits(self):
        self.answer("1.1", "wrong", "--gap", "g")
        self.answer("1.1", "correct", "--gap-id", "1")
        self.answer("1.1", "wrong", "--gap-id", "1")
        self.assertEqual(self.unit("1.1")[0]["score"], 40)
        self.assertEqual(self.unit("1.1")[1]["gaps"][0]["hits"], 0)

    def test_review_ladder(self):
        self.answer("1.1", "fast")
        u, _ = self.unit("1.1")
        self.assertEqual((u["interval"], u["due"]), (1, "2026-01-11"))
        self.answer("1.1", "correct", "--kind", "review", today="2026-01-11")
        u, _ = self.unit("1.1")
        self.assertEqual((u["interval"], u["due"]), (3, "2026-01-14"))
        self.answer("1.1", "wrong", "--kind", "review", "--gap", "g", today="2026-01-14")
        u, _ = self.unit("1.1")
        self.assertEqual((u["score"], u["interval"], u["due"]), (60, 1, "2026-01-15"))

    def test_testout_and_teachback(self):
        self.run_ok("diag", "t", "2", "50")
        self.run_ok("testout", "t", "2", "correct", "--note", "n")
        u, _ = self.unit("2.1")
        self.assertEqual((u["score"], u["due"]), (70, "2026-01-11"))
        self.answer("2.1", "correct", "--kind", "review", today="2026-01-11")   # 80
        self.answer("2.1", "correct", "--kind", "edge")                          # 90
        self.answer("2.1", "correct")                                            # 94, held
        self.assertEqual(self.unit("2.1")[0]["score"], 94)
        self.answer("2.1", "correct", "--kind", "teachback")
        self.assertEqual(self.unit("2.1")[0]["score"], 100)

    def test_asked_cards_profile_due(self):
        self.answer("1.1", "wrong", "--gap", "said X; true Y", "--q", "4 to 5 servers")
        self.assertIn("4 to 5 servers", self.run_ok("asked", "t"))
        self.run_ok("term", "t", "key", "a name")
        self.assertIn("2 cards", self.run_ok("cards", "t"))
        self.run_ok("profile", "--add", "leaves out the reason")
        self.assertIn("leaves out the reason", self.run_ok("plan", "t"))
        self.assertIn("1 open gap", self.run_ok("due"))
        self.assertEqual(self.run_ok("list").strip(), "t")

    def test_map_numbers(self):
        self.answer("1.1", "fast")   # 70, 1.2 = 50, module 60, B untested -> overall 30
        out = self.run_ok("map", "t")
        self.assertIn("overall: ███░░░░░░░ 30%", out)
        self.assertIn("[███████░░░]  70%  due 01-11  <- current", out)
        self.assertIn("[??????????]", out)


if __name__ == "__main__":
    unittest.main()
