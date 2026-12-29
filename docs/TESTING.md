# How Detached is tested

What a test is for: it goes red when a person would be let down, and at no other time. The number of tests is not a goal;
[the measure](#the-measure) is how many faults put in on purpose they notice.

## Rules

1. **Look from where the person stands.** A test asks for what a person sees or gets, finds a control by its words or role,
   and presses it. It would still hold if all the code behind the screen were written anew. An inner id is for what has no
   words.
2. **One behavior, one test, named by it.** The name says what happens and when. Cases of one rule are rows of one table
   under one `check` function, not tests of their own.
3. **Go where things go wrong.** A limit, a refusal, a lost link, a restart, a stop, sleep: each state of a chat, a task
   and a Council meets each of them. Three events in a row find most of what there is to find.
4. **Every place.** What works here is tried in another workspace, on another machine and after a restart by the same test
   with another start, not by a copy of it.
5. **Lifelike data.** Thirty repositories of which several share a name, long names, full lists (`tests/real.rs`). Three
   empty repositories show nothing.
6. **Words follow the state.** What a screen says is compared with what is, over every value of the type; a new value
   without words does not build.
7. **Written from the wish, not from the code.** Who writes the test of a change reads its row in the plan and
   [the abilities](ABILITIES.md), not the change: a test read off the code calls its faults right.
8. **Seen red.** A test of a fault fails without the mend. A rule over many screens first finds a fault put there for it,
   and says how much it looked at: nothing found and nothing seen look the same.
9. **An old test changes only when the wish did.** A refactoring, a new ability and a mended fault leave old asserts alone.
   A commit that changes or drops one says which, and why, on a line of its own.
10. **No luck.** No sleeps, no wall clock, no order of a hash map. A test that failed once without a fault is mended or
    taken out the same day; the cause is found, not run again.
11. **As low as the question allows.** Whether to ask, what comes next, which words: a function without a window or git,
    thousands of cases in a second. A window only for what a window can show.
12. **A fake is held to the real thing.** The same questions go to `fake_claude` and to `claude`, to the fake forge and to
    recorded answers of a real one.
13. **Nothing leaves the test.** No window, browser or program of the system opens on the screen of who runs it: a
    stand-in takes its place, and the test checks what it was asked to open.
14. **Nothing comes in from the computer.** The test holds where none of the owner's agents and tools are, writes a path
    with the system's own separator (`own`), and gives a shell its keys by `pastes_in_a_shell`: off the Mac Ctrl is its.
    Running the full suite needs `git`, `python3`, and on Unix `perl` (with `POSIX`).

## Kinds

| Kind | Answers | Where | Costs |
| --- | --- | --- | --- |
| Tables | what is decided and said in each state | next to the code | under 10 ms |
| Walks | what no one thought of: random steps of a person, an agent and bad luck, from a seed | `crates/app/tests/person/walks.rs` over chats, `workers.rs` over tasks, `rounds.rs` over Councils, at three places | half a second a step |
| Rules over screens | whether each screen can be read and used | `crates/app/tests/person/rules.rs`: every page over lifelike data, small, wide and with large text, its lines dragged to their ends, and whatever opens from it three deep | one start of the app, a second for each screen |
| Journeys | whether a person gets from words to merged work | about 25 in `crates/app/tests/person`, each at three places | seconds each |
| Budgets | whether the app does more than it has to | `crates/app/tests/person/budgets.rs`: git calls of an idle minute, a turn, an opened page | seconds each |
| The real thing | whether the fakes tell the truth; whether the package starts | by night and before a release | minutes |

**A walk** takes its steps from a seed: say something, stop, go to another mission, close the app, lose the line to the
machine, let time pass, press what the chat offers. The agent answers at once, asks, waits for a gate, meets a limit or
dies. In the end nothing said is lost or said twice, all is answered, and nothing works any more. A walk over tasks ends
with each task done once and no worktree left. A failure prints its steps and the talk.
`WALK=7` takes the seventh walk again, `SEEN=1` with `--nocapture` prints the talk after each step, `WALKS=100` takes a
hundred. Many at once find most: a loaded machine puts events into orders that an idle one never does.

**The wire** is held by `crates/kernel/src/remote/tests/older.rs`: messages that the phone app and Detached 0.11.3 send or
read, as data. A sample changes or goes only when no such phone and no 0.11.3 is left; a new call needs none.

**Where.** `make check` runs all but the screens, here and in GitHub's Check. `make check-screens` runs the screens
(`--test person`) on our own Mac, Linux and Windows computers; both are green before a release.

## The measure

At least thirty faults like those people met are put into the app, one at a time, by someone who does not write the tests.
The share that turns a test red is the number that counts. It is taken before and after work on the tests, and for a part
that changed much. A fault that stays green gets a test, or a reason here.

An old test goes as soon as a new one does the same thing through the screen; every line of
[the abilities](ABILITIES.md) keeps a test.

## What it rests on

- [How to Test](https://matklad.github.io/2021/05/31/how-to-test.html): features at the boundary, one `check`, no sleeps.
- [Software Engineering at Google, 11 to 14](https://abseil.io/resources/swe-book/html/ch12.html): only a change of
  behavior edits old tests; near 1% of random failures a suite loses its worth.
- [Simple Testing Can Prevent Most Critical Failures](https://www.usenix.org/system/files/conference/osdi14/osdi14-paper-yuan.pdf):
  of 198 failures 90% need at most three events and 77% can be shown by a unit test; 92% of the worst come from errors
  that were signaled and handled wrongly.
- [Does mutation testing improve testing practices?](https://arxiv.org/pdf/2103.07189): for 70% of 1,502 serious bugs, in
  code that tests did cover, a fault put in on purpose would have shown the gap.
- [Tests written by language models](https://arxiv.org/pdf/2607.22880): the number of tests says little about the bugs
  they find, and tests read off faulty code confirm it.
- [Dropbox](https://dropbox.tech/infrastructure/-testing-our-new-sync-engine) and
  [Zed](https://github.com/zed-industries/zed/blob/main/crates/collab/tests/integration/randomized_test_helpers.rs):
  random walks from a seed.
