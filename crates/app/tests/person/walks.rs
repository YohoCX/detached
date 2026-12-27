//! Random steps of a person over two missions. Whatever happened on the way, in the end what was
//! said stands once in its own chat and is answered.

use gpui_kit::base::test_support::TextSnapshot;
use gpui_kit::test::ElementSnapshot;
use gpui_kit::{Role, px};

use crate::common;
use crate::hand::{Look, Person, Place, everywhere, pressable};
use crate::work::begins_over;

const STEPS: usize = 40;
/// The chat begins to the right of it.
const MENU: f32 = 200.;
const ERRANDS: [&str; 2] = ["Mend the first thing", "Try another one"];
const HELLO: &str = "fake: say Hello";
/// What `Go on` says for one.
const GOES_ON: &str = "Go on from where you stopped.";
/// What the chat may offer when something has gone wrong or waits.
const OFFERS: [&str; 12] = [
    "Allow once",
    "Not now",
    "Send answer",
    "Left",
    "Skip",
    "Try now",
    "Send now",
    "Restart",
    "Go on",
    "Try again",
    "Put back in the box",
    "Reconnect",
];

/// The same numbers for the same seed.
pub(crate) struct Dice(u64);

impl Dice {
    pub(crate) fn of(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1)
    }

    pub(crate) fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }

    pub(crate) fn one<T: Copy>(&mut self, of: &[T]) -> T {
        of[self.below(of.len())]
    }
}

struct Point {
    errand: usize,
    /// Until its gate is open its answer waits.
    gate: bool,
    /// The agent was stopped or died with it.
    lost: bool,
    /// So often it may have been sent again after a failure.
    again: usize,
    /// It was taken out of the queue, if the agent had not got it before.
    removed: bool,
    /// It got a line more while it waited.
    changed: bool,
}

struct Walk {
    me: Person,
    place: Place,
    dice: Dice,
    seed: u64,
    went: Vec<String>,
    points: Vec<Point>,
    /// Every line one wrote.
    wrote: Vec<String>,
    at: usize,
    cut: bool,
}

impl Drop for Walk {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!(
                "walk {} {:?}:\n{}",
                self.seed,
                self.place,
                self.went.join("\n")
            );
        }
    }
}

/// How often the agent says `words` in the chat; the menu has the last words of each mission.
fn answers(look: &Look, words: &str) -> usize {
    let there = |t: &&TextSnapshot| t.visible() && t.bounds().left() > px(MENU);
    let texts = look.texts.iter().filter(there);
    let lines = texts.flat_map(|t| t.text().lines());
    lines.filter(|l| *l == words).count()
}

/// The chat from the top, for the message of a failure.
fn talk(look: &Look) -> String {
    let said = look.things.iter().filter_map(|e| {
        let label = e.label().filter(|l| l.starts_with("You: "))?;
        Some((e.bounds().top(), label.to_string()))
    });
    let texts = look.texts.iter().filter(|t| t.bounds().left() > px(MENU));
    let texts = texts.map(|t| (t.bounds().top(), t.text().to_string()));
    let mut all: Vec<_> = said.chain(texts).collect();
    all.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let lines = all
        .iter()
        .map(|(_, text)| format!("| {}", text.replace('\n', "\n|   ")));
    format!("\n{}", lines.collect::<Vec<_>>().join("\n"))
}

fn offers(look: &Look) -> Vec<&'static str> {
    let there = |name: &&str| {
        let one = |e: &&_| pressable(e) && e.visible() && e.label() == Some(name);
        let mut found = look.things.iter().filter(one);
        found.next().is_some_and(|e| e.disabled() != Some(true)) && found.next().is_none()
    };
    OFFERS.into_iter().filter(there).collect()
}

impl Walk {
    fn begins(place: Place, seed: u64) -> Self {
        let mut me = begins_over(place, &format!("{}\n{HELLO}", ERRANDS[0]), "{}", |sb, _| {
            common::codex(sb)
        });
        me.sees("Hello");
        me.sizes(1300., 9000.);
        let mut walk = Self {
            me,
            place,
            dice: Dice::of(seed),
            seed,
            went: vec![],
            points: vec![],
            wrote: [ERRANDS[0], HELLO, GOES_ON].map(String::from).into(),
            at: 0,
            cut: false,
        };
        walk.me.key("secondary-n");
        walk.writes(&format!("{}\n{HELLO}", ERRANDS[1]));
        walk.me.key("enter");
        walk.me.sees("Hello");
        // Both have their names in the menu.
        walk.me.goes_to(ERRANDS[0]);
        walk.me.goes_to(ERRANDS[1]);
        walk.at = 1;
        walk
    }

    fn writes(&mut self, words: &str) {
        self.wrote.extend(words.lines().map(String::from));
        self.me.types(words);
    }

    /// Whether something is in the box; None without a box, as while a machine is out of reach.
    fn is_written(&mut self) -> Option<bool> {
        let look = self.me.stands_still();
        let is_box = |e: &&ElementSnapshot| e.role() == Some(Role::MultilineTextInput);
        let found = look.things.iter().find(is_box)?;
        Some(found.value().is_some_and(|v| !v.is_empty()))
    }

    /// Sends what is in the box, as after `Stop`; it stays there while the line is cut. Whether
    /// one can write now.
    fn empties_the_box(&mut self) -> bool {
        if self.is_written() == Some(true) {
            self.went.push("sends what is in the box".into());
            self.me.key("enter");
        }
        self.is_written() == Some(false)
    }

    fn says(&mut self) {
        if !self.empties_the_box() {
            return;
        }
        let n = self.points.len();
        let (gate, steps) = match self.dice.below(10) {
            0..3 => (false, format!("say Answer {n}.")),
            3..5 => (true, format!("wait gate{n}; say Answer {n}.")),
            5 => (false, format!("question; say Answer {n}.")),
            6 => (false, format!("ask; say Answer {n}.")),
            // What waits would go to it in one message with this and be lost too.
            _ if self.is_busy() => return,
            7 => (false, "api-error 529 Overloaded".into()),
            8 => {
                let resets = detached_core::os::now_ms() / 1000 + 5000;
                (false, format!("limited-until {resets}"))
            }
            _ => (false, "die".into()),
        };
        self.went.push(format!("says point {n}: {steps}"));
        self.points.push(Point {
            errand: self.at,
            gate,
            lost: !steps.contains("say"),
            again: 0,
            removed: false,
            changed: false,
        });
        // Codex knows no gates and no limits.
        let codex = match steps.as_str() {
            "die" => "die".into(),
            _ if steps.contains("say") => format!("say Answer {n}."),
            _ => "fail Overloaded".into(),
        };
        // What `Stop` brings back may come into the box just before.
        self.writes(&format!("\nPoint {n}.\nfake: {steps}\nacp: {codex}"));
        self.me.key("enter");
    }

    fn opens_the_gates(&mut self) {
        for (n, point) in self.points.iter_mut().enumerate() {
            if std::mem::take(&mut point.gate) {
                std::fs::write(self.me.sb.path(&format!("claude/gate{n}")), "").unwrap();
            }
        }
    }

    fn is_busy(&mut self) -> bool {
        let look = self.me.stands_still();
        look.buttons("Stop") > 0 || !offers(&look).is_empty()
    }

    /// What runs may never be answered.
    fn loses(&mut self, all: bool) {
        for point in &mut self.points {
            point.lost |= all || point.errand == self.at;
        }
    }

    fn presses(&mut self, name: &str) {
        for point in &mut self.points {
            point.again += usize::from(name == "Try again" && point.errand == self.at);
        }
        self.went.push(format!("presses {name}"));
        let waits = self.waits();
        self.me.tries(name);
        match name {
            "Remove" => waits.iter().for_each(|n| self.points[*n].removed = true),
            "Undo" => {
                let back = self.waits();
                back.iter().for_each(|n| self.points[*n].removed = false);
            }
            _ => {}
        }
    }

    /// The points in the queue.
    fn waits(&mut self) -> Vec<usize> {
        let look = self.me.stands_still();
        let there = |n: &usize| look.texts.iter().any(|t| t.text() == format!("Point {n}."));
        (0..self.points.len()).filter(there).collect()
    }

    /// Writes a line more in a message that waits, or puts it in the place of another.
    fn changes(&mut self) {
        let waits = self.waits();
        if waits.is_empty() {
            return;
        }
        let (n, other) = (self.dice.one(&waits), self.dice.one(&waits));
        let name = format!("Point {n}.");
        if n != other {
            self.went
                .push(format!("puts point {n} in the place of {other}"));
            return self.me.drags_to(&name, &format!("Point {other}."));
        }
        self.me.tries(&name);
        let look = self.me.stands_still();
        if look.buttons("Save") == 0 {
            return;
        }
        self.went.push(format!("changes point {n}"));
        self.writes(&format!("\nChanged {n}."));
        self.me.press("Save");
        let look = self.me.stands_still();
        self.points[n].changed |= look.buttons("Save") == 0;
        self.me.tries("Cancel");
    }

    /// Another agent, or the same again, from the next message on.
    fn picks_an_agent(&mut self) {
        let name = self.dice.one(&["Codex", "Claude Agent"]);
        self.went.push(format!("picks {name}"));
        let look = self.me.stands_still();
        let models = ["Default model", "GPT-5.5"];
        let Some(model) = models.into_iter().find(|m| look.buttons(m) == 1) else {
            return self.went.push("there is no menu".into());
        };
        self.me.tries(model);
        self.me.tries("Agent");
        self.me.tries(name);
        // An agent at work is not changed.
        if !self.me.stands_still().called("Agent").is_empty() {
            self.me.key("escape");
        }
    }

    fn steps(&mut self) {
        match self.dice.below(15) {
            13.. => self.picks_an_agent(),
            0..5 => self.says(),
            5 => {
                self.went.push("the gates open".into());
                self.opens_the_gates();
            }
            6 => {
                self.at = 1 - self.at;
                self.went.push(format!("goes to {}", ERRANDS[self.at]));
                self.me.goes_to(ERRANDS[self.at]);
            }
            7 if self.place == Place::OtherMachine && !self.cut => {
                self.went.push("the line goes".into());
                self.me.loses_the_line();
                self.cut = true;
            }
            7 if self.cut => self.has_the_line(),
            8 if !self.cut => {
                self.went.push("the app starts again".into());
                if self.place != Place::OtherMachine {
                    self.loses(true);
                }
                self.me.restarts();
                self.me.sizes(1300., 9000.);
                self.me.goes_to(ERRANDS[self.at]);
                let look = self.me.stands_still();
                let said = |n: &usize| look.said(&format!("Point {n}.")) > 0;
                let said: Vec<_> = (0..self.points.len()).filter(said).collect();
                let waits = self.waits();
                self.went.push(format!("  {said:?} said, {waits:?} wait"));
            }
            12 if !self.cut => self.changes(),
            9 => {
                self.went.push("a minute goes by".into());
                self.me.waits(60);
            }
            _ => {
                let look = self.me.stands_still();
                let mut all = offers(&look);
                let more = ["Stop", "Remove", "Undo"].into_iter();
                all.extend(more.filter(|name| look.buttons(name) == 1));
                if !all.is_empty() {
                    let name = self.dice.one(&all);
                    if name == "Stop" {
                        self.loses(false);
                    }
                    self.presses(name);
                }
            }
        }
    }

    fn has_the_line(&mut self) {
        self.went.push("the line is back".into());
        self.me.has_the_line_again();
        self.cut = false;
    }

    fn ends(&mut self) {
        if self.cut {
            self.has_the_line();
        }
        self.went.push("-- the end".into());
        self.opens_the_gates();
        for at in [self.at, 1 - self.at] {
            self.at = at;
            self.went.push(format!("goes to {}", ERRANDS[at]));
            self.me.goes_to(ERRANDS[at]);
            for _ in 0..30 {
                let rests = |look: &Look| look.buttons("Stop") == 0 || !offers(look).is_empty();
                self.me.comes_to("it works on without an end", rests);
                self.me.stands_still_for(700);
                self.empties_the_box();
                let look = self.me.stands_still_for(700);
                match offers(&look).first().copied() {
                    Some(name) => self.presses(name),
                    None if look.buttons("Stop") == 0 => break,
                    None => {}
                }
            }
            self.checks();
        }
    }

    fn checks(&mut self) {
        let look = self.me.stands_still();
        for (n, point) in self.points.iter().enumerate() {
            let mine = usize::from(point.errand == self.at);
            let said = look.said(&format!("Point {n}."));
            let least = if point.removed { 0 } else { mine };
            let fits = (least..=mine + point.again).contains(&said);
            assert!(fits, "point {n}: {said}{}", talk(&look));
            if point.changed && said > 0 {
                let changed = look.said(&format!("Changed {n}."));
                assert_eq!(changed, said, "point {n} lost its change{}", talk(&look));
            }
            let answers = answers(&look, &format!("Answer {n}."));
            let fits = answers == mine || (point.lost || point.removed) && answers < mine;
            assert!(fits, "answer {n}: {answers}{}", talk(&look));
        }
        assert_eq!(look.buttons("Stop"), 0, "it still works{}", look.describe());
        let mine = look
            .things
            .iter()
            .filter_map(|e| e.label()?.strip_prefix("You: "));
        for line in mine.flat_map(str::lines).filter(|l| !l.is_empty()) {
            let is_own = self.wrote.iter().any(|w| w == line);
            assert!(is_own, "nobody wrote {line:?}{}", talk(&look));
        }
    }
}

/// `WALKS=<n>` takes so many, `WALK=<seed>` that one alone.
pub(crate) fn seeds() -> std::ops::RangeInclusive<u64> {
    let set = |name| std::env::var(name).ok().and_then(|s| s.parse::<u64>().ok());
    let one = set("WALK").map(|seed| seed..=seed);
    one.unwrap_or(1..=set("WALKS").unwrap_or(2))
}

fn walks(place: Place) {
    for seed in seeds() {
        let mut walk = Walk::begins(place, seed);
        for _ in 0..STEPS {
            walk.steps();
            if std::env::var("SEEN").is_ok() {
                let look = walk.me.stands_still();
                eprintln!("{}{}", walk.went.last().map_or("", |s| s), talk(&look));
            }
        }
        walk.ends();
    }
}

everywhere!(what_is_said_is_said_once_and_answered, walks);
