//! Loops: the body of `for x in a b` is read once for each of its words.

use super::{Next, Parser, assignment};

/// A script is read for so many words of its loops at most.
const MOST: usize = 64;

#[derive(Clone, Default)]
pub(super) struct Loop {
    var: Option<String>,
    /// The words after the first, for which the body is read again.
    rest: Vec<String>,
    /// Where its body begins.
    from: usize,
}

impl Parser {
    /// How many times the running command is read.
    pub(super) fn turns(&self) -> usize {
        let all = self.loops.iter().map(|l| l.rest.len() + 1);
        self.turns * all.product::<usize>()
    }

    /// The head of a `for`: its variable is the first word; one that is not plain is not known.
    pub(super) fn head(&mut self, words: &[String]) {
        let [first, var, items @ ..] = words else {
            return;
        };
        if !["for", "select"].contains(&first.as_str()) || !assignment(&format!("{var}=")) {
            return;
        }
        self.vars.remove(var);
        self.head.var = Some(var.clone());
        let [word, items @ ..] = items else { return };
        let plain = |w: &String| !w.contains(['$', '`', '*', '?', '[', '{']);
        if first == "for"
            && word == "in"
            && items.len() * self.turns() <= MOST
            && items.iter().all(plain)
            && let [one, rest @ ..] = items
        {
            self.vars.insert(var.clone(), one.clone());
            self.head.rest = rest.to_vec();
        }
    }

    /// `do` and `done`, in the command that began at `began`.
    pub(super) fn keyword(&mut self, word: &str, began: usize) {
        if word == "do" {
            let from = began;
            let head = std::mem::take(&mut self.head);
            self.loops.push(Loop { from, ..head });
        }
        let Some(done) = self.loops.last().filter(|_| word == "done").cloned() else {
            return;
        };
        let body = self.text[done.from..began].to_vec();
        if let Some(var) = done.var {
            for item in done.rest {
                self.vars.insert(var.clone(), item);
                let (via, vars) = (self.via.clone(), self.vars.clone());
                let read = self.read(body.clone(), Next::Other, via, vars);
                (self.place, self.vars) = (read.place, read.vars);
            }
            self.vars.remove(&var);
        }
        self.loops.pop();
    }
}
