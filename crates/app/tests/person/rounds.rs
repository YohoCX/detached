//! Random steps of a person over Councils. Whatever happened on the way, in the end each that was
//! not cancelled has found what there is to find, and nothing of any runs or is left.

use std::process::Command;

use crate::common;
use crate::common::mission::{Topic, topic};
use crate::hand::{Person, Place, everywhere};
use crate::walks::{Dice, seeds};

const STEPS: usize = 14;
const FINDS: &str = r#"act {"action": "report_finding", "args": {"severity": "major", "class": "correctness", "title": "It never ends", "body": "Six is too much", "file": "src/retry.rs", "line": 2, "quote": "100 << attempt.min(6)", "lenses": ["bugs"]}}; act {"action": "done", "args": {"nothing_found": false}}"#;
const CHECKS: &str = r#"act {"action": "report_verdict", "args": {"finding": "f1-1", "verdict": "confirmed", "quote": "100 << attempt.min(6)"}}; act {"action": "done", "args": {"nothing_found": false}}"#;

struct Walk {
    me: Person,
    place: Place,
    dice: Dice,
    seed: u64,
    went: Vec<String>,
    started: usize,
    /// The last one was cancelled, or its app went away.
    broken: bool,
    cut: bool,
    _topic: Topic,
}

impl Drop for Walk {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let (seed, place, went) = (self.seed, self.place, self.went.join("\n"));
            eprintln!("walk {seed} {place:?}:\n{went}");
        }
    }
}

impl Walk {
    fn begins(place: Place, seed: u64) -> Self {
        let mut of = None;
        let mut me = Person::at(place, |sb| {
            let topic = topic(sb, &["api"]);
            common::mark_trusted(sb, &topic.repos[0]);
            of = Some(topic);
        });
        me.sizes(1500., 2000.);
        me.press("Retry payments");
        Self {
            me,
            place,
            dice: Dice::of(seed),
            seed,
            went: vec![],
            started: 0,
            broken: false,
            cut: false,
            _topic: of.unwrap(),
        }
    }

    fn does(&mut self, what: String) {
        self.went.push(what);
    }

    /// Another Council, once the last one is over.
    fn starts(&mut self) {
        if self.cut || self.runs() {
            return;
        }
        self.started += 1;
        let n = self.started;
        let overloaded = |who| format!("first {who}{n} api-error 529 Overloaded; ");
        let [finds, checks] = ["f", "v"].map(|who| match self.dice.below(4) {
            0 => String::new(),
            1 => "die; ".into(),
            2 => format!("wait gate{n}; "),
            _ => overloaded(who),
        });
        self.does(format!(
            "starts Council {n}: {finds}and finds, {checks}and checks"
        ));
        let whole = |begins, does| format!("{begins}{does}\nfake-resume: {does}");
        common::live_mode(&self.me.sb, &whole(finds, FINDS), &whole(checks, CHECKS));
        self.me.press_tab("Mission");
        self.me.press("Start a Council");
        self.me.press("Start");
        self.me.sees("Participants");
        // One that is only prepared has no record yet, and is gone when the app closes.
        self.me.sees_no("Preparing…");
        self.me.stands_still_for(700);
        self.broken = false;
    }

    fn opens_the_gate(&mut self) {
        let gate = format!("claude/gate{}", self.started);
        std::fs::write(self.me.sb.path(&gate), "").unwrap();
    }

    fn presses(&mut self, name: &'static str) -> bool {
        if self.me.stands_still().buttons(name) == 0 {
            return false;
        }
        self.does(format!("presses {name}"));
        self.me.tries(name);
        true
    }

    fn steps(&mut self) {
        match self.dice.below(10) {
            0..3 => self.starts(),
            3 => {
                self.does("the gate opens".into());
                self.opens_the_gate();
            }
            4 if self.place == Place::OtherMachine && !self.cut => {
                self.does("the line goes".into());
                self.me.loses_the_line();
                self.cut = true;
            }
            4 if self.cut => self.has_the_line(),
            5 if !self.cut => {
                self.does("the app starts again".into());
                // On another machine it goes on without this app.
                self.broken |= self.place != Place::OtherMachine && self.runs();
                self.me.restarts();
                self.me.sizes(1500., 2000.);
                self.me.goes_to("Retry payments");
            }
            6 => {
                self.does("a minute goes by".into());
                self.me.waits(60);
            }
            7 if !self.cut => self.broken |= self.presses("Cancel"),
            _ => _ = self.presses("Go on") || self.presses("Retry"),
        }
    }

    fn runs(&mut self) -> bool {
        self.me.stands_still().buttons("Cancel") > 0
    }

    fn has_the_line(&mut self) {
        self.does("the line is back".into());
        self.me.has_the_line_again();
        self.cut = false;
    }

    fn ends(&mut self) {
        if self.cut {
            self.has_the_line();
        }
        self.does("-- the end".into());
        if self.started == 0 {
            return;
        }
        self.opens_the_gate();
        for _ in 0..10 {
            self.me.stands_still_for(700);
            let goes_on = self.presses("Go on") || self.presses("Retry") || self.presses("Close");
            if !goes_on && !self.runs() {
                break;
            }
        }
        if !self.broken {
            self.me.sees("It never ends");
            self.me.sees("confirmed");
        }
        self.me.comes_to_rest();
        assert!(!self.runs());
        let mut git = Command::new("git");
        git.current_dir(self.me.sb.path("repos/api"));
        let left = git.args(["for-each-ref", "--format=%(refname)"]).output();
        let left = String::from_utf8(left.unwrap().stdout).unwrap();
        let ours = |name: &&str| name.contains("detached");
        assert_eq!(left.lines().find(ours), None);
    }
}

everywhere!(a_council_ends_and_leaves_nothing_behind, |place| {
    for seed in seeds() {
        let mut walk = Walk::begins(place, seed);
        for _ in 0..STEPS {
            walk.steps();
        }
        walk.ends();
    }
});
