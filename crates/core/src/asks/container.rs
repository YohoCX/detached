//! Docker's words: the way into a container, and what a plain docker command does.

use super::shell::{self, Cmd};

/// Flags whose value is the next word.
const DOCKER: &[&str] = &[
    "-H",
    "--host",
    "-c",
    "--context",
    "--config",
    "-l",
    "--log-level",
    "--connection",
    "--url",
    "--tlscacert",
    "--tlscert",
    "--tlskey",
];
const COMPOSE: &[&str] = &[
    "-f",
    "--file",
    "-p",
    "--project-name",
    "--project-directory",
    "--env-file",
    "--profile",
    "--ansi",
    "--progress",
    "--parallel",
];
const EXEC: &[&str] = &[
    "-u",
    "--user",
    "-w",
    "--workdir",
    "-e",
    "--env",
    "--env-file",
    "--detach-keys",
    "--index",
];
const STOP: &[&str] = &["-t", "--time", "--timeout", "-s", "--signal"];

/// Whether the value of `flag` is the next word: of `-itu` its last letter tells, `-uroot` has it.
fn takes_next(flag: &str, valued: &[&str]) -> bool {
    if flag.starts_with("--") {
        return valued.contains(&flag);
    }
    let letters = flag.trim_start_matches('-');
    let first = letters.find(|c| valued.contains(&&*format!("-{c}")));
    first.is_some_and(|at| at + 1 == letters.len())
}

/// How many of the first `words` are flags and their values.
fn flags(words: &[String], valued: &[&str]) -> usize {
    let mut at = 0;
    while let Some(flag) = words.get(at).filter(|w| w.starts_with('-')) {
        at += 1 + takes_next(flag, valued) as usize;
    }
    at.min(words.len())
}

/// Takes the way to where the command runs off `words` into `via`, from which another command gets
/// to the same place. True when that is a container, whose command `words` then is.
pub(super) fn enter(words: &mut Vec<String>, via: &mut Vec<String>) -> bool {
    let Some(program) = words.first().map(|w| shell::name(w)) else {
        return false;
    };
    if !["docker", "podman", "docker-compose"].contains(&&*program) {
        return false;
    }
    let is = |at: usize, word: &str| words.get(at).is_some_and(|w| w == word);
    let mut at = 1;
    if program != "docker-compose" {
        at += flags(&words[1..], DOCKER);
    }
    let own = at;
    let compose = program == "docker-compose" || is(at, "compose");
    if compose {
        at += (program != "docker-compose") as usize;
        at += flags(&words[at..], COMPOSE);
    } else if is(at, "container") {
        at += 1;
    }
    let to = at + 1 + words.get(at + 1..).map_or(0, |rest| flags(rest, EXEC));
    via.push(program);
    if !is(at, "exec") || to + 1 >= words.len() {
        via.extend(words.drain(1..own));
        return false;
    }
    let mut way = words.drain(..=to).skip(1);
    via.extend(way.by_ref().take(at).filter(|w| w != "container"));
    via.extend(compose.then(|| "-T".into()));
    while let Some(word) = way.next() {
        if takes_next(&word, EXEC) {
            let flag = match word.strip_prefix("--") {
                Some(_) => word,
                None => format!("-{}", &word[word.len() - 1..]),
            };
            via.extend([flag, way.next().unwrap_or_default()]);
        } else if !word.starts_with('-') || word.contains('=') {
            via.push(word);
        }
    }
    true
}

/// The words of a `docker compose` call that name its project: all before what it does.
pub(super) fn project(cmd: &Cmd) -> &[String] {
    let own = 1 + usize::from(cmd.words[0] != "docker-compose");
    &cmd.words[1..own + flags(&cmd.words[own..], COMPOSE)]
}

/// Whether the command runs in a container.
pub(super) fn inside(cmd: &Cmd) -> bool {
    cmd.via.iter().any(|w| w == "exec")
}

/// The docker command around `cmd`, and the container or service it goes into.
pub(super) fn around(cmd: &Cmd) -> Option<(Cmd, &str)> {
    let exec = cmd.via.iter().rposition(|w| w == "exec")?;
    let way = cmd.via[..exec].iter().take_while(|w| *w != "compose");
    let docker = Cmd {
        words: cmd.via.clone(),
        via: way.cloned().collect(),
        dir: cmd.dir.clone(),
        ..Cmd::default()
    };
    Some((docker, cmd.via.last()?))
}

/// Where docker's part of the way leads; empty for this machine's own docker.
pub(super) fn place(cmd: &Cmd) -> String {
    let via = &cmd.via;
    match via.iter().rposition(|w| w == "exec") {
        Some(exec) => {
            let compose = via[..exec].iter().any(|w| w.ends_with("compose"));
            let folder = compose.then(|| cmd.dir.to_string_lossy());
            let way = via[..exec].join(" ");
            let last = via.last().map_or("", String::as_str);
            format!("{way} {} {last}", folder.unwrap_or_default())
        }
        None if via.len() < 2 => String::new(),
        None => via.join(" "),
    }
}

/// What a docker command does, and the words after: `rm` of `docker container rm -f x`.
pub(super) fn act(cmd: &Cmd) -> Option<(&str, &[String])> {
    let (program, words) = cmd.words.split_first()?;
    if !["docker", "podman"].contains(&program.as_str()) {
        return None;
    }
    let (act, rest) = words.split_first()?;
    let (act, rest) = match act.as_str() {
        "container" => rest.split_first()?,
        _ => (act, rest),
    };
    Some((act, rest))
}

/// The containers that a command stops or removes, and whether it removes them.
pub(super) fn stopped(cmd: &Cmd) -> Option<(bool, Vec<&str>)> {
    let (act, rest) = act(cmd)?;
    let removes = ["rm", "remove"].contains(&act);
    (removes || ["stop", "kill", "restart"].contains(&act)).then(|| (removes, names(rest, STOP)))
}

/// The words that are neither flags nor the values of `valued` ones.
pub(super) fn names<'a>(words: &'a [String], valued: &[&str]) -> Vec<&'a str> {
    let (mut out, mut at) = (vec![], 0);
    while let Some(word) = words.get(at) {
        if word == "--" {
            out.extend(words[at + 1..].iter().map(String::as_str));
            break;
        }
        if word.starts_with('-') {
            at += takes_next(word, valued) as usize;
        } else {
            out.push(word);
        }
        at += 1;
    }
    out
}
