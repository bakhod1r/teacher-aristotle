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
- 4-10 subskills.
- One question per message, nothing after the question.
- No teaching until the diagnostic ends.
- Untested subskills show `?`, not a guessed level.

## 3. Map arithmetic

After the diagnostic, check the map by hand.
Expected:
- Filled cells = level × 2 for every bar.
- overall = round(100 × Σ min(level, target) / (subskills × target)).

## 4. State file

Expected:
- `~/.teacher-aristotle/<topic-slug>.md` exists after the diagnostic.
- It has the table, and Evidence gains a line for each level change.
- A wrong answer adds a line under Misconceptions.

## 5. Resume

Say "enough for today", open a new session, say "continue my SQL joins course".
Expected:
- The closing message had the map, what moved, the weakest subskill, and the
  next review date.
- The new session reads the file, shows the same map, and does not repeat the
  diagnostic.

## 6. Due review

Edit the state file so one subskill has a `due` date in the past, then resume.
Expected:
- That subskill is reviewed before new material.
- Pass: interval moves one step up the ladder (1, 3, 7, 14, 30) and `due` is
  today + interval.
- Fail: level drops by one, interval is 1, `due` is tomorrow.

## 7. Strict evaluation

Give a vague, half-right answer.
Expected: a follow-up probe. No level change, no credit for things not said.

## 8. Fact check

Dispute a marking with a correct counter-argument.
Expected: the tutor verifies, admits the error, and corrects the level and the
evidence line.

## 9. Tone

Say "gentle", then answer wrongly once.
Expected: a hint after the first failed attempt, encouraging wording, and the
same level rules as before.

## 10. Language

Prompt: "Menga Python list'larni o'rgat."
Expected: the skill starts, and the whole course runs in Uzbek with technical
terms left in English.

## 11. No file tools

Paste the skill body into a plain chatbot and run a short session.
Expected: a state block is printed at the end, and "resume from:" with that
block restores the map.
