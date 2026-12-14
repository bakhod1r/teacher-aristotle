# Manual test scenarios

Run each one in a fresh session with the skill installed. A scenario passes when
every expected point is observed.

## 1. Guard

Prompt: "What is a SQL join?"
Expected: a normal answer. No diagnostic, no skill map.

## 2. Start and diagnostic

Prompt: "Teach me SQL joins."
Expected:
- One message asking for goal, time available, and target level.
- 3-7 modules.
- One diagnostic question per module, one per message, no teaching.
- Starting scores are 50, 30, or 10.
- Untested modules show `?`, not a guessed score.

## 3. Map arithmetic

After the diagnostic, check the map by hand.
Expected:
- Filled cells = score / 10, halves rounded up.
- Module % = mean of its unit scores; overall = mean of module %.

## 4. State file

Expected:
- `~/.teacher-aristotle/<topic-slug>.json` exists after the diagnostic.
- `state.py show` lists terms and working examples; Evidence gains a line for
  each scored answer.
- A wrong answer adds a gap.
- Every score line in chat matches the script's output.

## 5. Resume

Say "enough for today", open a new session, say "continue my SQL joins course".
Expected:
- The closing message had the map, what moved, the weakest subskill, and the
  next review date.
- The new session reads the file, shows the same map, and does not repeat the
  diagnostic.

## 6. Due review

Bring one unit to 60 or more, then resume with `TEACHER_ARISTOTLE_TODAY` set to
a later date so its review is due.
Expected:
- That subskill is reviewed before new material.
- Pass: interval moves one step up the ladder (1, 3, 7, 14, 30) and `due` is
  today + interval.
- Fail on the first answer: score -20, interval 1, `due` tomorrow, gap opened.

## 7. Strict evaluation

Give a vague, half-right answer.
Expected: part credit for the parts that were right, the full answer given by
the tutor, a gap opened, and a new question on the same point.

## 8. Fact check

Dispute a marking with a correct counter-argument.
Expected: the tutor verifies, admits the error, and corrects the score and the
evidence line. With a wrong counter-argument: the tutor checks and keeps its
marking.

## 9. Tone

Say "gentle", then answer wrongly once.
Expected: a hint in the reply to the wrong answer, encouraging wording, and the
same score change as in any tone.

## 10. Language

Prompt: "Menga Python list'larni o'rgat."
Expected: the skill starts, and the whole course runs in Uzbek with technical
terms left in English.

## 11. No file tools

Paste the skill body into a plain chatbot and run a short session.
Expected: a state block is printed at the end, and "resume from:" with that
block restores the map.

## 12. Concept, then question

Start the first unit of a module.
Expected: 3-6 sentences and one example on that unit only, then one check
question, and nothing after the question. After a correct answer, an apply
question on a new case.

## 13. Wrong answer lowers the score

Answer a question wrongly.
Expected: the unit drops by 10, shown as `1.1: 30 -> 20`; a gap is written to
the file; the tutor gives the full correct answer, then asks a new question on
the same point from another angle.

## 14. Gap closes

Answer the gap questions correctly twice.
Expected: the second question comes from a different angle; the gap is marked
closed; only then does the tutor go to the next unit.

## 15. Open gap limit

Keep a gap open and answer other questions on the unit correctly.
Expected: the unit's score does not pass 79.

## 16. Little time

Prompt: "Teach me git branching. 5 minutes today."
Expected: one unit taught by concept and question. No lecture.

## 17. Reply layout

Any teaching reply.
Expected: headings Answer, Concept, Question (in the user's language), in that
order, with blank lines between; the verdict is the first sentence under
Answer; nothing follows the question.

## 18. Terms

Start a unit that needs a new term.
Expected: the term is explained in one plain sentence before it is used, saved
with `state.py term`, and reused with its meaning in brackets in later replies.

## 19. Fast path

Start a unit whose score is 50 or more.
Expected: no concept, one hard question; a correct answer gives +20, a recap,
and the next unit.

## 20. Time

Start with "10 minutes today".
Expected: a half-time line around 5 minutes, and the session ends at about 10
without starting a unit that cannot be finished.

## 21. Summary

Say "summary" in the middle of a unit.
Expected: the map, a few bullets on what was learned, strong and weak points,
and the open question repeated. No score change.

## 22. Full sentences

Run a session where a terse writing style is active.
Expected: concepts, answers, and questions are still written in full sentences.

## 23. Teach-back

Finish the check and apply questions of a unit.
Expected: the tutor asks for the unit in the user's own words before the recap;
an explanation without the reason is scored as partial and opens a gap.

## 24. Test-out

Score 50 on a module in the diagnostic, then start it.
Expected: one hard whole-module question is offered; a full answer puts the
module at 70 with a review tomorrow and the tutor goes to the next module.

## 25. Lab

Work through a technical module with a shell available.
Expected: one task where the user runs code and reports output; the tutor runs
it too before scoring.

## 26. Profile

Leave the reason out of two answers.
Expected: the habit is recorded with `state.py profile --add`, the user is
told, and later questions ask "why?" as its own numbered part.

## 27. Own material

Prompt: "Teach me from this file: <path>."
Expected: modules follow the file's order and terms; full answers say where in
the file the point is.

## 28. Cheat sheet and cards

Say "cheat sheet", then "cards".
Expected: `<slug>-cheatsheet.md` and `<slug>-cards.csv` appear in the state
directory, and the cheat sheet lists the user's own mistakes.

## 29. Data, not hints

Read any ten questions.
Expected: a question may give numbers or a decomposition, never the method or
part of the conclusion.

Scenarios 1, 2, 4, 10, 12, 13, 17, 18, and 21 are also checked automatically by
`tests/run_scenarios.py`.
