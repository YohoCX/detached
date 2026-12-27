//! Random steps of a person over a mission whose tasks run by themselves. Whatever happened on the
//! way, in the end each task is done, its work is in the mission, and nothing of its worker is left.

use std::process::Command;

use serde_json::json;

use crate::common;
use crate::hand::{Person, Place, everywhere};
use crate::walks::{Dice, seeds};
use crate::work::begins_over;

const STEPS: usize = 25;
/// What brings the lead or its list on again.
const OFFERS: [&str; 5] = [
    "Go on",
    "Try again",
    "Restart",
    "Put back in the box",
    "Send now",
];

struct Walk {
    me: Person,
    place: Place,
    dice: Dice,
    seed: u64,
    went: Vec<String>,
    tasks: usize,
    opened: usize,
    cut: bool,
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
        let words = "Mend all of it\nfake: say Hello";
        let mut me = begins_over(place, words, "{}", common::mark_trusted);
        me.comes_to("the lead says nothing", |look| look.answers("Hello"));
        me.sizes(1300., 3000.);
        Self {
            me,
            place,
            dice: Dice::of(seed),
            seed,
            went: vec![],
            tasks: 0,
            opened: 0,
            cut: false,
        }
    }

    fn does(&mut self, what: String) {
        self.went.push(what);
    }

    /// The lead puts one more task on the list.
    fn tracks(&mut self) {
        let look = self.me.stands_still();
        if self.cut || OFFERS.iter().any(|o| look.buttons(o) > 0) {
            return;
        }
        self.tasks += 1;
        let n = self.tasks;
        let work = format!("write f{n}.txt {n}; commit {n}; report-step Did {n}");
        let steps = match self.dice.below(4) {
            0 => work.clone(),
            1 => format!("first dies{n} die; {work}"),
            2 => format!("write f{n}.txt; commit begun; wait gate{n}; {work}"),
            _ => format!("wait gate{n}; {work}"),
        };
        self.does(format!("tracks task {n}: {steps}"));
        let item = json!({
            "title": format!("Task {n}"),
            "paths": [format!("f{n}.txt")],
            "brief": format!("fake: {steps}\nfake-resume: {work}"),
        });
        let act = json!({"action": "track", "args": {"items": [item]}});
        // The fake parts its steps at each `;`.
        let act = act.to_string().replace(';', "\\u003b");
        // A Stop may have put something back in the box.
        self.me.key("secondary-a");
        self.me
            .types(&format!("Track {n}.\nfake: act {act}; say Tracked {n}"));
        self.me.key("enter");
        let done = format!("Tracked {n}");
        (self.me).comes_to("the task is on no list", |look| look.answers(&done));
    }

    fn opens_the_gates(&mut self) {
        for n in self.opened + 1..=self.tasks {
            std::fs::write(self.me.sb.path(&format!("claude/gate{n}")), "").unwrap();
        }
        self.opened = self.tasks;
    }

    fn presses(&mut self, names: &[&'static str]) -> bool {
        let look = self.me.stands_still();
        let there = names.iter().copied().filter(|name| look.buttons(name) > 0);
        let there: Vec<_> = there.collect();
        if there.is_empty() {
            return false;
        }
        let name = self.dice.one(&there);
        self.does(format!("presses {name}"));
        self.me.tries(name);
        // A lead at work with its workers asks first.
        self.me.tries("Stop all");
        true
    }

    fn steps(&mut self) {
        match self.dice.below(10) {
            0..4 => self.tracks(),
            4 => {
                self.does("the gates open".into());
                self.opens_the_gates();
            }
            5 if self.place == Place::OtherMachine && !self.cut => {
                self.does("the line goes".into());
                self.me.loses_the_line();
                self.cut = true;
            }
            5 if self.cut => self.has_the_line(),
            6 if !self.cut => {
                self.does("the app starts again".into());
                self.me.restarts();
                self.me.sizes(1300., 3000.);
                self.me.goes_to("Mend all of it");
            }
            7 => {
                self.does("a minute goes by".into());
                self.me.waits(60);
            }
            _ => {
                let all = [&OFFERS[..], &["Stop", "Pause"]].concat();
                self.presses(&all);
            }
        }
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
        self.opens_the_gates();
        let n = self.tasks;
        let all = format!("{n} of {n}");
        // A Stop may take its time to pause the list.
        for _ in 0..40 {
            let goes_on = self.presses(&OFFERS);
            let look = self.me.stands_still_for(700);
            if !goes_on && (n == 0 || look.times(&all) > 0) {
                break;
            }
        }
        if n == 0 {
            return;
        }
        self.me.sees(&all);
        self.me.comes_to_rest();
        let look = self.me.stands_still();
        let files = if n == 1 {
            "1 file"
        } else {
            &format!("{n} files")
        };
        assert!(look.times(files) > 0, "no {files}\n{}", look.describe());
        let mut git = Command::new("git");
        git.current_dir(self.me.sb.path("repos/api"));
        let left = git.args(["branch", "--list", "detached-task/*"]).output();
        assert_eq!(String::from_utf8_lossy(&left.unwrap().stdout), "");
    }
}

everywhere!(each_task_is_done_and_leaves_nothing_behind, |place| {
    for seed in seeds() {
        let mut walk = Walk::begins(place, seed);
        for _ in 0..STEPS {
            walk.steps();
        }
        walk.ends();
    }
});
