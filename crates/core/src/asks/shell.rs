//! The simple commands of a shell script, read without running it: enough to tell what a script
//! an agent wrote is about to do.

mod loops;
mod place;
mod runner;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use loops::Loop;
use place::Place;
use runner::{git_folders, unwrap};

/// One command, its quotes, assignments and wrappers (`env`, `sudo`, `timeout`) taken off.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Cmd {
    /// The program's name without its folder, then its arguments; a substitution stays as written.
    pub words: Vec<String>,
    /// The way to where it runs: `docker exec pg`, or docker's own `docker --context x`.
    pub via: Vec<String>,
    pub dir: PathBuf,
    /// Where it may run instead, when the script does not tell.
    pub or: Option<PathBuf>,
    /// A here-document or here-string.
    pub stdin: String,
    /// The files its output goes to.
    pub writes: Vec<String>,
    /// The script fails when this command does.
    pub decides: bool,
}

impl Cmd {
    pub fn text(&self) -> String {
        self.words.join(" ")
    }

    /// What follows `flag`, or stands after its `=`.
    pub fn value(&self, flag: &str) -> Option<&str> {
        let at = self
            .words
            .iter()
            .position(|w| w.split('=').next() == Some(flag))?;
        match self.words[at].split_once('=') {
            Some((_, value)) => Some(value),
            None => self.words.get(at + 1).map(String::as_str),
        }
    }

    pub fn has(&self, flags: &[&str]) -> bool {
        self.words.iter().any(|w| flags.contains(&w.as_str()))
    }
}

/// The name of `program` without its folder; Windows knows no case in it.
pub(super) fn name(program: &str) -> String {
    let name = program.rsplit(['/', '\\']).next().unwrap_or(program);
    let name = match cfg!(windows) {
        true => name.to_lowercase(),
        false => name.into(),
    };
    name.trim_end_matches(".exe").into()
}

/// `word` as a path from `dir`.
pub(super) fn path(dir: &Path, word: &str) -> PathBuf {
    match (word.strip_prefix('~'), crate::os::home_dir()) {
        (Some(rest), Some(home)) => home.join(rest.trim_start_matches(std::path::is_separator)),
        _ => dir.join(word),
    }
}

pub(super) fn commands(script: &str, dir: &Path) -> Vec<Cmd> {
    let mut p = Parser {
        text: script.chars().collect(),
        place: Place::new(dir),
        turns: 1,
        ..Parser::default()
    };
    if let Some(home) = crate::os::home_dir() {
        p.vars.insert("HOME".into(), home.to_string_lossy().into());
    }
    p.run();
    let mut decides = !p.next.contains(&Next::Or);
    for (cmd, next) in p.out.iter_mut().zip(&p.next).rev() {
        decides &= matches!(next, Next::And | Next::End);
        cmd.decides = decides;
    }
    p.out
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Next {
    And,
    Or,
    End,
    #[default]
    Other,
}

#[derive(Default)]
struct Parser {
    text: Vec<char>,
    at: usize,
    /// Where the here-documents of the running line end.
    after: usize,
    place: Place,
    /// What joins the running command to the last one, and whether that was a `cd` that went.
    by: Next,
    went: Option<bool>,
    via: Vec<String>,
    vars: HashMap<String, String>,
    /// Places to go back to at each `)`.
    outer: Vec<Place>,
    /// Where the running pipeline and its last command began.
    pipe: usize,
    start: usize,
    /// The loops around the running command, and the one whose `do` is to come.
    loops: Vec<Loop>,
    head: Loop,
    /// How many times loops around this script run it.
    turns: usize,
    word: Option<String>,
    cmd: Cmd,
    out: Vec<Cmd>,
    next: Vec<Next>,
}

const KEYWORDS: &[&str] = &[
    "if", "then", "elif", "else", "while", "until", "do", "!", "{", "}", "time", "fi", "done",
    "esac",
];
const SHELLS: &[&str] = &["sh", "bash", "zsh", "dash", "ksh", "fish"];

impl Parser {
    fn peek(&self, ahead: usize) -> char {
        self.text.get(self.at + ahead).copied().unwrap_or('\0')
    }

    fn run(&mut self) {
        while let Some(&c) = self.text.get(self.at) {
            self.at += 1;
            match c {
                ' ' | '\t' | '\r' => self.end_word(),
                '#' if self.word.is_none() => {
                    while !matches!(self.peek(0), '\n' | '\0') {
                        self.at += 1;
                    }
                }
                '\n' | ';' => {
                    if c == '\n' {
                        self.at = self.after.max(self.at).min(self.text.len());
                    }
                    let rest = self.text[self.at..].iter().all(|c| c.is_whitespace());
                    self.end(if rest { Next::End } else { Next::Other });
                }
                '&' if self.peek(0) == '>' => self.redirect('>'),
                '&' if self.peek(0) == '&' => {
                    self.at += 1;
                    self.end(Next::And);
                }
                '|' if self.peek(0) == '|' => {
                    self.at += 1;
                    self.end(Next::Or);
                }
                '|' => {
                    let from = self.pipe;
                    self.end(Next::Other);
                    self.at += (self.peek(0) == '&') as usize;
                    self.pipe = from;
                }
                '&' => self.end(Next::Other),
                '(' => {
                    self.end(Next::Other);
                    self.outer.push(self.place.clone());
                }
                ')' => {
                    self.end(Next::Other);
                    if let Some(place) = self.outer.pop() {
                        self.place = place;
                    }
                }
                '<' | '>' if self.peek(0) == '(' => {
                    self.at += 1;
                    self.substitute(')');
                }
                '<' | '>' => {
                    if self.word.as_ref().is_some_and(|w| w.parse::<u8>().is_ok()) {
                        self.word = None;
                    }
                    self.at -= 1;
                    self.redirect(c);
                }
                _ => self.part(c),
            }
        }
        self.end(Next::End);
    }

    fn put(&mut self, s: &str) {
        self.word.get_or_insert_default().push_str(s);
    }

    /// One piece of a word, `c` already read.
    fn part(&mut self, c: char) {
        match c {
            '\\' => {
                let next = self.peek(0);
                self.at += 1;
                // `C:\Users`, as no escape there would be written.
                if cfg!(windows) && (next.is_alphanumeric() || matches!(next, '.' | '_')) {
                    self.put("\\");
                }
                if next != '\n' {
                    self.put(&next.to_string());
                }
            }
            '\'' => {
                self.put("");
                while !matches!(self.peek(0), '\'' | '\0') {
                    let c = self.peek(0);
                    self.put(&c.to_string());
                    self.at += 1;
                }
                self.at += 1;
            }
            '"' => {
                self.put("");
                while !matches!(self.peek(0), '"' | '\0') {
                    let c = self.peek(0);
                    self.at += 1;
                    match c {
                        '\\' if !matches!(self.peek(0), '"' | '\\' | '$' | '`' | '\n') => {
                            self.put("\\");
                        }
                        '$' if self.peek(0) == '\'' => self.put("$"),
                        '\\' | '$' | '`' => self.part(c),
                        c => self.put(&c.to_string()),
                    }
                }
                self.at += 1;
            }
            '`' => self.substitute('`'),
            '$' if self.peek(0) == '(' => {
                self.at += 1;
                self.substitute(')');
            }
            '$' if self.peek(0) == '\'' => {
                self.at += 1;
                self.put("");
                while !matches!(self.peek(0), '\'' | '\0') {
                    self.at += (self.peek(0) == '\\') as usize;
                    self.put(&self.peek(0).to_string());
                    self.at += 1;
                }
                self.at += 1;
            }
            '$' => self.variable(),
            c => self.put(&c.to_string()),
        }
    }

    fn variable(&mut self) {
        let braced = self.peek(0) == '{';
        let start = self.at + braced as usize;
        let mut end = start;
        while (self.text.get(end)).is_some_and(|c| c.is_alphanumeric() || *c == '_') {
            end += 1;
        }
        let name: String = self.text[start..end].iter().collect();
        let known = self.vars.get(&name).cloned();
        match known.filter(|_| !braced || self.text.get(end) == Some(&'}')) {
            Some(value) => {
                self.put(&value);
                self.at = end + braced as usize;
            }
            None => self.put("$"),
        }
    }

    /// A substitution, its opening read: its commands come before this one, its text stays.
    fn substitute(&mut self, close: char) {
        let start = self.at;
        self.at = match close {
            '`' => (start..self.text.len())
                .find(|&i| self.text[i] == '`' && self.text[i - 1] != '\\')
                .unwrap_or(self.text.len()),
            _ => self.closing(start),
        };
        let inner: String = self.text[start..self.at].iter().collect();
        self.at = (self.at + 1).min(self.text.len());
        self.nest(&inner, Next::Other);
        self.put(&format!("$({inner})"));
    }

    /// Reads `script` as commands that stand here, `next` after the last of them.
    fn nest(&mut self, script: &str, next: Next) {
        let via = self.via.clone();
        self.nest_at(script, next, via);
    }

    /// As `nest`, where `via` leads; a container has variables of its own.
    fn nest_at(&mut self, script: &str, next: Next, via: Vec<String>) -> Parser {
        let vars = match via == self.via {
            true => self.vars.clone(),
            false => HashMap::new(),
        };
        self.read(script.chars().collect(), next, via, vars)
    }

    fn read(
        &mut self,
        script: Vec<char>,
        next: Next,
        via: Vec<String>,
        vars: HashMap<String, String>,
    ) -> Parser {
        let mut p = Parser {
            text: script,
            place: self.place.clone(),
            via,
            vars,
            turns: self.turns(),
            ..Parser::default()
        };
        p.run();
        let ends = p.next.drain(..);
        self.next
            .extend(ends.map(|n| if n == Next::End { next } else { n }));
        self.out.append(&mut p.out);
        p
    }

    /// Where the `)` that closes a substitution is, past quotes and here-documents.
    fn closing(&self, start: usize) -> usize {
        let (mut i, mut depth, mut docs) = (start, 0, vec![]);
        while let Some(&c) = self.text.get(i) {
            match c {
                '\\' => i += 1,
                '\'' | '"' => {
                    let escapes = c == '"' || i > start && self.text[i - 1] == '$';
                    i += 1;
                    while self.text.get(i).is_some_and(|x| *x != c) {
                        i += match self.text[i] {
                            '\\' if escapes => 2,
                            '$' if c == '"' && self.text.get(i + 1) == Some(&'(') => {
                                self.closing(i + 2) + 1 - i
                            }
                            _ => 1,
                        };
                    }
                }
                '<' if self.text[i..].starts_with(&['<', '<']) => {
                    if self.text.get(i + 2) == Some(&'<') {
                        i += 2;
                    } else {
                        let (doc, end) = self.delimiter(i + 2);
                        docs.push(doc);
                        i = end - 1;
                    }
                }
                '\n' => {
                    for doc in docs.drain(..) {
                        i = self.document(i + 1, &doc).1 - 1;
                    }
                }
                '(' => depth += 1,
                ')' if depth == 0 => return i,
                ')' => depth -= 1,
                _ => {}
            }
            i += 1;
        }
        self.text.len()
    }

    /// A here-document's delimiter from `at`, and where it ends.
    fn delimiter(&self, at: usize) -> (String, usize) {
        let mut i = at;
        while matches!(self.text.get(i), Some('-' | ' ')) {
            i += 1;
        }
        let start = i;
        while (self.text.get(i))
            .is_some_and(|c| !c.is_whitespace() && !matches!(c, ';' | '&' | '|' | ')' | '<' | '>'))
        {
            i += 1;
        }
        let word = self.text[start..i].iter();
        let word = word.filter(|c| !matches!(c, '\'' | '"' | '\\')).collect();
        (word, i.max(at + 1))
    }

    /// The here-document from the line at `start` to `delimiter`, and where the next line starts.
    fn document(&self, start: usize, delimiter: &str) -> (String, usize) {
        let (mut body, mut i) = (String::new(), start);
        while i < self.text.len() {
            let end = (i..self.text.len())
                .find(|&e| self.text[e] == '\n')
                .unwrap_or(self.text.len());
            let line: String = self.text[i..end].iter().collect();
            i = end + 1;
            if line.trim_start_matches('\t') == delimiter {
                return (body, i);
            }
            body.push_str(&line);
            body.push('\n');
        }
        (body, i)
    }

    /// `<`, `>` and their kin, `self.at` on the first of them.
    fn redirect(&mut self, c: char) {
        self.end_word();
        if c == '<' && self.peek(1) == '<' && self.peek(2) != '<' {
            let (delimiter, end) = self.delimiter(self.at + 2);
            let line = (end..self.text.len()).find(|&i| self.text[i] == '\n');
            if let Some(line) = line {
                let (body, after) = self.document(self.after.max(line + 1), &delimiter);
                self.cmd.stdin.push_str(&body);
                self.after = after;
            }
            self.at = end;
            return;
        }
        let here = c == '<' && self.peek(1) == '<';
        while matches!(self.peek(0), '<' | '>' | '|') {
            self.at += 1;
        }
        if self.peek(0) == '&' {
            self.at += 1;
            while self.peek(0).is_ascii_digit() || self.peek(0) == '-' {
                self.at += 1;
            }
            return;
        }
        while matches!(self.peek(0), ' ' | '\t') {
            self.at += 1;
        }
        while !matches!(
            self.peek(0),
            ' ' | '\t' | '\n' | ';' | '&' | '|' | '(' | ')' | '\0'
        ) {
            let c = self.peek(0);
            self.at += 1;
            self.part(c);
        }
        let word = self.word.take().unwrap_or_default();
        match (here, c) {
            (true, _) => self.cmd.stdin = word,
            (_, '>') => self.cmd.writes.push(word),
            _ => {}
        }
    }

    fn end_word(&mut self) {
        self.cmd.words.extend(self.word.take());
    }

    fn end(&mut self, next: Next) {
        self.end_word();
        let mut cmd = std::mem::take(&mut self.cmd);
        let from = &self.text[self.pipe..self.start.saturating_sub(1).max(self.pipe)];
        let from: String = from.iter().collect();
        let began = self.start;
        (self.pipe, self.start) = (self.at, self.at);
        let skip = (cmd.words.iter())
            .take_while(|w| KEYWORDS.contains(&w.as_str()))
            .count();
        for word in cmd.words.drain(..skip) {
            self.keyword(&word, began);
        }
        self.head(&cmd.words);
        if cmd.words.is_empty() && cmd.writes.is_empty() {
            return;
        }
        let by = std::mem::replace(&mut self.by, next);
        let passed_over = self.passed_over(by);
        if !passed_over {
            self.went = None;
        }
        if self.assign(&mut cmd.words) {
            return;
        }
        cmd.via.clone_from(&self.via);
        let mut run = unwrap(&mut cmd.words);
        while super::container::enter(&mut cmd.words, &mut cmd.via) {
            run.piped |= unwrap(&mut cmd.words).piped;
        }
        if run.piped {
            match echoed(&from) {
                Some(words) => cmd.words.extend(words),
                None => cmd.words.push(format!("$({from})")),
            }
        } else if cmd.stdin.is_empty() {
            cmd.stdin = from;
        }
        run.dirs.extend(git_folders(&mut cmd.words));
        let outside = (!run.dirs.is_empty()).then(|| self.place.clone());
        for dir in run.dirs {
            if let Some((at, _)) = self.lead(&dir) {
                self.place.at = at;
            }
        }
        self.command(cmd, next, passed_over);
        if let Some(place) = outside {
            self.place = place;
        }
    }

    fn command(&mut self, mut cmd: Cmd, next: Next, passed_over: bool) {
        (cmd.dir, cmd.or) = (self.place.at.dir.clone(), self.place.at.or.clone());
        let Some(program) = cmd.words.first_mut() else {
            if !cmd.writes.is_empty() || !cmd.via.is_empty() {
                self.push(cmd, next);
            }
            return;
        };
        *program = name(program);
        match program.as_str() {
            "cd" | "pushd" | "popd" => {
                if !passed_over {
                    self.went = self.go(&cmd.words);
                }
            }
            "export" => _ = self.assign(&mut cmd.words.split_off(1)),
            "read" | "unset" => {
                self.vars.retain(|name, _| !cmd.words.contains(name));
                self.push(cmd, next);
            }
            "eval" => {
                let here = cmd.via == self.via;
                let read = self.nest_at(&cmd.words[1..].join(" "), next, cmd.via);
                if here {
                    (self.place, self.vars) = (read.place, read.vars);
                }
            }
            shell if SHELLS.contains(&shell) => self.shell(cmd, next),
            "cmd" | "powershell" | "pwsh" => self.windows_shell(cmd, next),
            _ => self.push(cmd, next),
        }
    }

    fn push(&mut self, cmd: Cmd, next: Next) {
        self.out.push(cmd);
        self.next.push(next);
    }

    /// `sh -c script`, a script on its input, or a script's file.
    fn shell(&mut self, mut cmd: Cmd, next: Next) {
        let flags = cmd.words[1..].iter().take_while(|w| w.starts_with('-'));
        let script = 1 + flags.clone().count();
        let inline = flags
            .clone()
            .any(|w| !w.starts_with("--") && w.contains('c'));
        match cmd.words.get(script).cloned() {
            Some(text) if inline => _ = self.nest_at(&text, next, cmd.via),
            Some(file) => {
                cmd.words.drain(..script);
                cmd.words[0] = file.rsplit('/').next().unwrap_or(&file).to_string();
                self.push(cmd, next);
            }
            None => _ = self.nest_at(&cmd.stdin, next, cmd.via),
        }
    }

    /// `cmd /c script` and `powershell -Command script`.
    fn windows_shell(&mut self, cmd: Cmd, next: Next) {
        let takes = |word: &String| {
            let flag = word.trim_start_matches(['/', '-']);
            flag != word && ["c", "k", "command"].contains(&flag.to_lowercase().as_str())
        };
        match cmd.words.iter().position(takes) {
            Some(at) => _ = self.nest_at(&cmd.words[at + 1..].join(" "), next, cmd.via),
            None => self.push(cmd, next),
        }
    }

    /// Takes the leading `NAME=value` words off; alone they set the script's variables.
    fn assign(&mut self, words: &mut Vec<String>) -> bool {
        let count = words.iter().take_while(|w| assignment(w)).count();
        let set: Vec<String> = words.drain(..count).collect();
        let alone = words.is_empty() && count > 0;
        if alone {
            let pairs = set.iter().filter_map(|w| w.split_once('='));
            let pairs = pairs.map(|(k, v)| (k.to_string(), v.to_string()));
            self.vars.extend(pairs);
        }
        alone
    }
}

fn assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty()
            && !name.starts_with(|c: char| c.is_ascii_digit())
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

/// The words that a plain `echo` gives to the pipe after it.
fn echoed(from: &str) -> Option<Vec<String>> {
    let words = from.trim().strip_prefix("echo ")?;
    let plain = !words.contains([
        '|', ';', '&', '$', '`', '\'', '"', '\\', '<', '>', '(', '\n',
    ]);
    plain.then(|| words.split_whitespace().map(String::from).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(script: &str) -> Vec<String> {
        commands(script, Path::new("/r"))
            .iter()
            .map(Cmd::text)
            .collect()
    }

    #[test]
    fn a_script_is_read_down_to_its_commands() {
        for (script, commands) in [
            ("git push origin main", vec!["git push origin main"]),
            ("cd a && GIT_TRACE=1 /usr/bin/git push", vec!["git push"]),
            ("echo 'a && b' \"c; d\" # e; f", vec!["echo a && b c; d"]),
            (
                "sudo -u me env A=1 timeout -k 5 10 npm test",
                vec!["npm test"],
            ),
            (
                "bash -lc 'git add . && git commit -m \"x; y\"'",
                vec!["git add .", "git commit -m x; y"],
            ),
            (
                "B=main; git push origin HEAD:$B",
                vec!["git push origin HEAD:main"],
            ),
            (
                "B=main\ngit push origin \"${B}\"",
                vec!["git push origin main"],
            ),
            (
                "echo $(git push origin main)",
                vec!["git push origin main", "echo $(git push origin main)"],
            ),
            (
                "lsof -ti:3000 | xargs kill -9",
                vec!["lsof -ti:3000", "kill -9 $(lsof -ti:3000 )"],
            ),
            ("echo a b | xargs kill", vec!["echo a b", "kill a b"]),
            ("git -C a --no-pager -c x=y log -1", vec!["git log -1"]),
            ("if true; then git push; fi", vec!["true", "git push"]),
            ("make 2>&1 | tail -5", vec!["make", "tail -5"]),
            ("(cd x; make) || true", vec!["make", "true"]),
            (
                "cat <<'EOF'\ngit push origin main\nEOF\nls",
                vec!["cat", "ls"],
            ),
            ("bash <<EOF\nmake deploy\nEOF", vec!["make deploy"]),
            (
                "git commit -m \"$(cat <<'EOF'\nIt's (a) fix\nEOF\n)\" && ls",
                vec![
                    "cat",
                    "git commit -m $(cat <<'EOF'\nIt's (a) fix\nEOF\n)",
                    "ls",
                ],
            ),
            ("eval \"git push\"", vec!["git push"]),
            (
                "cmd /c \"git add . && git push\"",
                vec!["git add .", "git push"],
            ),
            ("cmd.exe //C git push", vec!["git push"]),
            (
                "powershell.exe -NoProfile -Command \"git push; ls\"",
                vec!["git push", "ls"],
            ),
            ("pwsh -c 'git push'", vec!["git push"]),
            ("pwsh build.ps1", vec!["pwsh build.ps1"]),
            ("./deploy.sh prod", vec!["deploy.sh prod"]),
            ("bash scripts/deploy.sh prod", vec!["deploy.sh prod"]),
            ("command -v dropdb", vec!["command -v dropdb"]),
            ("echo \"unclosed", vec!["echo unclosed"]),
            ("echo $'\\''; make", vec!["echo '", "make"]),
            ("echo \"a$'\"; make", vec!["echo a$'", "make"]),
            (
                "echo $(echo $'\\')'); make",
                vec!["echo ')", "echo $(echo $'\\')')", "make"],
            ),
            (
                "cat <<A | psql; make\none\nA\nls",
                vec!["cat", "psql", "make", "ls"],
            ),
            (
                "for x in a b; do echo $x; done; echo $x",
                vec!["for x in a b", "echo a", "echo b", "echo $x"],
            ),
            (
                "for x in 1 2\ndo\nfor y in a b; do echo $x$y; done\ndone | wc",
                vec![
                    "for x in 1 2",
                    "for y in a b",
                    "echo 1a",
                    "echo 1b",
                    "for y in a b",
                    "echo 2a",
                    "echo 2b",
                    "wc",
                ],
            ),
        ] {
            assert_eq!(read(script), commands, "{script}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_path_of_windows_is_read_whole() {
        for (script, commands) in [
            (
                r"C:\tools\Git.EXE push origin main",
                ["git push origin main"],
            ),
            (r"type C:\Users\me\.npmrc", [r"type C:\Users\me\.npmrc"]),
            (r"cat a\ b \$HOME", ["cat a b $HOME"]),
        ] {
            assert_eq!(read(script), commands, "{script}");
        }
        let home = crate::os::home_dir().unwrap();
        for word in [r"~\.ssh\id_rsa", "~/.ssh/id_rsa"] {
            assert_eq!(path(Path::new("/r"), word), home.join(".ssh/id_rsa"));
        }
    }

    #[test]
    fn a_command_knows_its_folder_input_and_files() {
        let all = commands(
            "cd sub && psql <<< 'DROP DATABASE x'; echo a > b.txt",
            Path::new("/r"),
        );
        assert_eq!(all[0].dir, Path::new("/r/sub"));
        assert_eq!(all[0].stdin, "DROP DATABASE x");
        assert_eq!(all[1].writes, ["b.txt"]);
        let all = commands("echo 'DROP DATABASE x' | psql", Path::new("/r"));
        assert!(all[1].stdin.contains("DROP DATABASE x"));
    }

    #[test]
    fn a_script_fails_with_the_commands_that_decide_it() {
        let decides = |script: &str| -> Vec<bool> {
            let all = commands(script, Path::new("/r"));
            all.iter().map(|c| c.decides).collect()
        };
        assert_eq!(decides("a && b"), [true, true]);
        assert_eq!(decides("a; b"), [false, true]);
        assert_eq!(decides("a | b"), [false, true]);
        assert_eq!(decides("a || b"), [false, false]);
        assert_eq!(decides("sh -c 'a && b'"), [true, true]);
    }
}
