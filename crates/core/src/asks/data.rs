//! Databases, volumes and containers: what a command would delete, and what it makes.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use super::command::{Scene, lost, plain, says};
use super::container;
use super::git::Git;
use super::process::probe;
use super::shell::{self, Cmd};
use super::{Danger, Kind};
use crate::env::Env;

const DROP: &str = "drop databases";
const VOLUMES: &str = "delete volumes";
/// The last word of a psql list.
const PG_LIST: &str = "-l";
const WHY: &str = "It can't be brought back, and this mission did not make it";
const SQL: &[&str] = &["psql", "mysql", "mariadb", "clickhouse-client", "mongosh"];
const PG_VALUES: &[&str] = &[
    "-D",
    "--tablespace",
    "-E",
    "--encoding",
    "-l",
    "--locale",
    "--lc-collate",
    "--lc-ctype",
    "--builtin-locale",
    "--icu-locale",
    "--icu-rules",
    "--locale-provider",
    "-O",
    "--owner",
    "-T",
    "--template",
    "-S",
    "--strategy",
    "-h",
    "--host",
    "-p",
    "--port",
    "-U",
    "--username",
    "--maintenance-db",
];
/// What a tool call is about to make: by its words, and by what is new in the lists after it.
#[derive(Default)]
pub(super) struct Begun {
    /// Compose projects of which nothing was there: theirs, however the call ends.
    projects: Vec<(Kind, String)>,
    known: Vec<(Kind, String)>,
    watches: Vec<Watch>,
}

struct Watch {
    list: List,
    /// The names the script says, with what it leaves open as `app_$n`.
    said: Vec<String>,
    before: BTreeSet<String>,
}

/// A command that lists all there is of a kind.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct List {
    kind: Kind,
    server: String,
    dir: PathBuf,
    line: Vec<String>,
}

impl List {
    fn of(kind: Kind, cmd: &Cmd, args: &[&str]) -> List {
        let args = args.iter().map(|a| a.to_string());
        List {
            kind,
            server: server(cmd),
            dir: cmd.dir.clone(),
            line: cmd.via.iter().cloned().chain(args).collect(),
        }
    }

    fn read(&self, env: &Env) -> Option<BTreeSet<String>> {
        let (program, args) = self.line.split_first()?;
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let text = probe(env, &self.dir, program, &args)?;
        // psql puts the owner and the rights after a `|`, the rights on lines of their own.
        let rows = self.line.last().is_some_and(|w| w == PG_LIST);
        let lines = text.lines().filter(|l| !rows || l.contains('|'));
        let names = lines.filter_map(|l| l.split('|').next().map(str::trim));
        let names = names.filter(|n| !n.is_empty() && !n.contains('='));
        Some(names.map(String::from).collect())
    }
}

/// Whether a script that says `said` may have made `name`.
fn fits(said: &str, name: &str) -> bool {
    let (said, name) = (said.to_lowercase(), name.to_lowercase());
    match said.find(['$', '`']) {
        Some(open) => name.starts_with(&said[..open]),
        None => said == name,
    }
}

/// The server a command speaks to; empty for this machine's own.
fn server(cmd: &Cmd) -> String {
    let place = container::place(cmd);
    if container::act(cmd).is_some() {
        return place;
    }
    let word = |from: &str| cmd.words.iter().find_map(|w| w.split_once(from));
    let host = (cmd.value("-h").or(cmd.value("--host")))
        .or_else(|| cmd.words.iter().find_map(|w| w.strip_prefix("-h")))
        .or_else(|| word("host=").map(|(_, rest)| rest))
        .or_else(|| word("://").map(|(_, rest)| rest.rsplit('@').next().unwrap_or(rest)));
    let host = host.unwrap_or_default();
    let host = host.split([' ', '/', ':', '?']).next().unwrap_or_default();
    let host = match host {
        "localhost" | "127.0.0.1" => "",
        host => host,
    };
    [place.as_str(), host].join(" ").trim().to_owned()
}

/// `name` as the record keeps it: with its server, as another one may have the same.
fn key(server: &str, name: &str) -> String {
    match server {
        "" => name.into(),
        server => format!("{server}/{name}"),
    }
}

/// `Delete the database x`, or `a database` when a name is not known.
pub(super) fn title(verb: &str, one: &str, names: &[&str]) -> String {
    match names {
        names if names.is_empty() || !names.iter().all(|n| is_plain(n)) => {
            format!("{verb} a {one}")
        }
        [name] => format!("{verb} the {one} {name}"),
        names => format!("{verb} the {one}s {}", names.join(", ")),
    }
}

fn is_plain(name: &str) -> bool {
    !name.is_empty() && !name.contains(['$', '`', '*', '?', '['])
}

impl Scene<'_> {
    /// Databases and volumes that the mission did not make.
    pub(super) fn data(&self, cmd: &Cmd, words: &[&str]) -> Option<Danger> {
        let foreign = |kind: Kind, names: &[&str]| {
            let (act, one) = match kind {
                Kind::Volume => (VOLUMES, "volume"),
                _ => (DROP, "database"),
            };
            let others = self.foreign(kind, cmd, names)?;
            Some(lost(act, WHY).title(title("Delete", one, &others)))
        };
        if words[0] == "dropdb" {
            return foreign(
                Kind::Database,
                &container::names(&cmd.words[1..], PG_VALUES),
            );
        }
        let after = |act: &str| {
            let last = act.rsplit(' ').next();
            let at = says(cmd, act).then(|| words.iter().position(|w| Some(*w) == last))??;
            Some(&words[at + 1..])
        };
        for act in ["pg-dev db drop", "redis-dev clear", "mysqladmin drop"] {
            if let Some(names) = after(act) {
                return foreign(Kind::Database, &names[..names.len().min(1)]);
            }
        }
        let docker = ["docker", "podman"].contains(&words[0]);
        if docker && let ["volume", "rm" | "remove", names @ ..] = &words[1..] {
            return foreign(Kind::Volume, names);
        }
        if docker
            && (words[1..].starts_with(&["volume", "prune"])
                || words[1..].starts_with(&["system", "prune"]) && cmd.has(&["--volumes"]))
        {
            return Some(lost(VOLUMES, WHY).title("Delete Docker volumes"));
        }
        if let Some(project) =
            compose(cmd, words, &["down", "rm"]).filter(|_| cmd.has(&["-v", "--volumes"]))
        {
            return foreign(Kind::Volume, &[&project]);
        }
        let text = cmd.text() + " " + &cmd.stdin;
        if words[0] == "redis-cli"
            && ["flushall", "flushdb"]
                .iter()
                .any(|f| text.to_lowercase().contains(f))
        {
            return Some(lost(DROP, WHY).title("Clear a Redis database"));
        }
        let searches = ["grep", "egrep", "rg", "ag", "ack"].contains(&words[0]);
        if !searches
            && words
                .iter()
                .any(|w| ["db:drop", "db:reset", "db:drop:all"].contains(w))
            || words.windows(2).any(|w| w == ["migrate", "reset"]) && words.contains(&"prisma")
        {
            return Some(lost(DROP, WHY).title("Delete a database"));
        }
        let mut said = words
            .iter()
            .copied()
            .chain(cmd.via.iter().map(String::as_str));
        if SQL.contains(&words[0])
            || (docker || container::inside(cmd)) && said.any(|w| SQL.contains(&w))
        {
            if text.contains("dropDatabase") {
                return Some(lost(DROP, WHY).title("Delete a database"));
            }
            let names = databases(&text, "drop");
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            return foreign(Kind::Database, &names).filter(|_| !names.is_empty());
        }
        None
    }

    /// Those of `names` that the mission did not make; none only when it made them all, or they are
    /// not there, as in `docker rm -f x; docker run --name x`.
    pub(super) fn foreign<'a>(
        &self,
        kind: Kind,
        cmd: &Cmd,
        names: &[&'a str],
    ) -> Option<Vec<&'a str>> {
        let server = server(cmd);
        let own = |name: &str| self.made.has(kind, &key(&server, name));
        let mut others: Vec<&str> = names.iter().copied().filter(|n| !own(n)).collect();
        let list: Option<&[&str]> = match kind {
            Kind::Container => Some(&["ps", "-a", "--no-trunc", "--format", "{{.ID}} {{.Names}}"]),
            Kind::Volume => Some(&["volume", "ls", "-q"]),
            _ => None,
        };
        let list = list.filter(|_| !others.is_empty() && !cmd.elsewhere);
        let there = list.and_then(|args| List::of(kind, &docker(cmd), args).read(&self.core.env()));
        if let Some(there) = there {
            let plain = |c: char| c.is_alphanumeric() || "_.-".contains(c);
            let is = |row: &str, name: &str| {
                let mut words = row.split([' ', ',']);
                words.any(|w| w == name || w.len() == 64 && w.starts_with(name))
            };
            others.retain(|n| !n.chars().all(plain) || there.iter().any(|row| is(row, n)));
        }
        (names.is_empty() || !others.is_empty()).then_some(others)
    }

    /// Whether the project of a `docker compose` call has no containers.
    pub(super) fn idle(&self, cmd: &Cmd) -> bool {
        let list = [
            container::project(cmd),
            &["ps", "-a", "-q"].map(String::from),
        ]
        .concat();
        let list: Vec<&str> = list.iter().map(String::as_str).collect();
        let there = List::of(Kind::Container, cmd, &list).read(&self.core.env());
        !cmd.elsewhere && cmd.or.is_none() && there.is_some_and(|there| there.is_empty())
    }

    /// Notes what `script` is about to make; what is there already is not its own.
    pub(super) fn begin(&self, script: &str, dir: &Path) -> Begun {
        let all = shell::commands(script, dir);
        let all: Vec<_> = all.iter().filter(|c| !c.words.is_empty()).collect();
        let mut lists = BTreeMap::<List, Vec<String>>::new();
        for (list, said) in all.iter().flat_map(|cmd| shown_by(cmd)) {
            lists.entry(list).or_default().extend(said);
        }
        let env = self.core.env();
        let watch = |(list, said): (List, _)| {
            let before = list.read(&env)?;
            Some(Watch { list, said, before })
        };
        let watches: Vec<_> = lists.into_iter().filter_map(watch).collect();
        let there = |kind: Kind, name: &str| {
            let has = |w: &Watch| w.before.iter().any(|n| key(&w.list.server, n) == name);
            watches.iter().any(|w| w.list.kind == kind && has(w))
        };
        let sure = all.iter().filter(|c| c.decides);
        let known = sure.flat_map(|cmd| self.made_by(cmd));
        let known = known.filter(|(kind, name)| !there(*kind, name)).collect();
        let projects = all.iter().flat_map(|cmd| self.composed(cmd)).collect();
        Begun {
            projects,
            known,
            watches,
        }
    }

    /// What the call made, now that it is over.
    pub(super) fn made(&self, begun: Begun, succeeded: bool) -> Vec<(Kind, String)> {
        let mut made = begun.projects;
        made.extend(begun.known.into_iter().filter(|_| succeeded));
        let env = self.core.env();
        for Watch { list, said, before } in begun.watches {
            let after = list.read(&env).unwrap_or_default();
            let new = after.difference(&before);
            let new = new.filter(|name| said.iter().any(|s| fits(s, name)));
            made.extend(new.map(|name| (list.kind, key(&list.server, name))));
        }
        made.retain(|(kind, name)| matches!(kind, Kind::Branch | Kind::Worktree) || is_plain(name));
        made
    }

    fn made_by(&self, cmd: &Cmd) -> Vec<(Kind, String)> {
        let words = plain(cmd);
        let Some(&program) = words.first() else {
            return vec![];
        };
        let text = cmd.text();
        let runs = ["-c", "-e", "--command", "--execute"];
        let runs = |w: &&String| w.split('=').next().is_some_and(|w| runs.contains(&w));
        // A script goes on after an error, and `if not exists` is no error.
        let sure = cmd.words.iter().filter(runs).count() == 1
            && !text.to_lowercase().contains("not exists");
        let names = match program {
            "git" if !container::inside(cmd) => {
                let git = Git {
                    core: self.core,
                    made: self.made,
                };
                return git.makes(cmd);
            }
            "createdb" => {
                let names = container::names(&cmd.words[1..], PG_VALUES);
                names.first().map(|n| n.to_string()).into_iter().collect()
            }
            "psql" | "mysql" | "mariadb" if sure => databases(&text, "create"),
            "pg-dev" => self.provisioned(cmd, &words).into_iter().collect(),
            "docker" | "podman" => {
                let runs =
                    container::act(cmd).is_some_and(|(act, _)| ["run", "create"].contains(&act));
                let name = cmd.value("--name").filter(|_| runs);
                let own = name.map(|n| (Kind::Container, key(&server(cmd), n)));
                return own.into_iter().collect();
            }
            _ => vec![],
        };
        let server = server(cmd);
        let named = names
            .iter()
            .map(|name| (Kind::Database, key(&server, name)));
        named.collect()
    }

    fn provisioned(&self, cmd: &Cmd, words: &[&str]) -> Option<String> {
        let name = if says(cmd, "pg-dev db create") {
            words.get(3)?.to_string()
        } else if says(cmd, "pg-dev provision") {
            let tree = cmd
                .value("--worktree")
                .map_or(String::new(), |w| format!("_{w}"));
            format!("{}{tree}_dev", cmd.value("--project")?)
        } else {
            return None;
        };
        let list = ["db", "list", "--version", cmd.value("--version")?];
        let there = probe(&self.core.env(), &cmd.dir, "pg-dev", &list)?;
        (!there.contains(&format!("\"{name}\""))).then_some(name)
    }

    /// The project that `docker compose up` makes, when nothing of it is there.
    fn composed(&self, cmd: &Cmd) -> Vec<(Kind, String)> {
        let words = plain(cmd);
        let project = (!words.is_empty()).then(|| compose(cmd, &words, &["up"]));
        let Some(project) = project.flatten() else {
            return vec![];
        };
        let label = format!("label=com.docker.compose.project={project}");
        let docker = docker(cmd);
        let lists = [
            (Kind::Volume, vec!["volume", "ls"]),
            (Kind::Container, vec!["ps"]),
        ];
        let lists = lists.into_iter().filter(|(kind, list)| {
            let list = [list, &["-q", "-f", &label][..]].concat();
            let there = List::of(*kind, &docker, &list).read(&self.core.env());
            there.is_some_and(|there| there.is_empty())
        });
        let name = key(&server(cmd), &project);
        lists.map(|(kind, _)| (kind, name.clone())).collect()
    }
}

/// The lists that show what `cmd` makes, each with the names it says.
fn shown_by(cmd: &Cmd) -> Vec<(List, Vec<String>)> {
    let words = plain(cmd);
    let Some(&program) = words.first() else {
        return vec![];
    };
    // A name that is not said may be any.
    let named = |name: Option<&str>| vec![name.unwrap_or("$").to_owned()];
    let created = || databases(&(cmd.text() + " " + &cmd.stdin), "create");
    match program {
        "createdb" => {
            let names = container::names(&cmd.words[1..], PG_VALUES);
            vec![(postgres(cmd), named(names.first().copied()))]
        }
        "psql" if !created().is_empty() => vec![(postgres(cmd), created())],
        "mysql" | "mariadb" if !created().is_empty() => vec![(mysql(cmd, program), created())],
        "mysqladmin" => match words.iter().position(|w| *w == "create") {
            Some(at) => vec![(mysql(cmd, "mysql"), named(words.get(at + 1).copied()))],
            None => vec![],
        },
        "docker" | "podman" | "docker-compose" => {
            let docker = docker(cmd);
            let list = |kind, args: &[&str]| List::of(kind, &docker, args);
            let containers = || list(Kind::Container, &["ps", "-a", "--format", "{{.Names}}"]);
            let volumes = || list(Kind::Volume, &["volume", "ls", "-q"]);
            if let Some(project) = compose(cmd, &words, &["up"]) {
                let said = vec![format!("{project}$")];
                return vec![(containers(), said.clone()), (volumes(), said)];
            }
            if words.get(1..3) == Some(&["volume", "create"]) {
                return vec![(volumes(), named(words.get(3).copied()))];
            }
            if container::act(cmd).is_none_or(|(act, _)| !["run", "create"].contains(&act)) {
                return vec![];
            }
            let mut out = vec![(containers(), named(cmd.value("--name")))];
            let mounts = |w: &String| {
                ["-v", "--volume", "--mount"]
                    .iter()
                    .any(|m| w.starts_with(m))
            };
            if cmd.words.iter().any(mounts) {
                let parts = cmd.words.iter().flat_map(|w| w.split([':', '=', ',']));
                let parts = parts.filter(|p| is_plain(p)).map(String::from);
                out.push((volumes(), parts.collect()));
            }
            out
        }
        _ => vec![],
    }
}

/// `cmd` with the way that docker's own lists take.
fn docker(cmd: &Cmd) -> Cmd {
    let mut docker = cmd.clone();
    if let Some(program) = docker.via.last_mut().filter(|p| *p == "docker-compose") {
        *program = "docker".into();
    }
    docker
}

/// The flags of `cmd` that say which server it speaks to and as whom.
fn login(cmd: &Cmd, flags: &[(&str, &str)]) -> Vec<String> {
    let said = flags.iter().filter_map(|(short, long)| {
        let value = cmd.value(short).or(cmd.value(long));
        Some([short.to_string(), value.filter(|v| is_plain(v))?.into()])
    });
    said.flatten().collect()
}

fn postgres(cmd: &Cmd) -> List {
    let mut line = login(
        cmd,
        &[("-U", "--username"), ("-h", "--host"), ("-p", "--port")],
    );
    let base = match cmd.words[0].as_str() {
        "createdb" => cmd.value("--maintenance-db"),
        _ => (cmd.value("-d").or(cmd.value("--dbname"))).or_else(|| {
            cmd.words
                .iter()
                .map(String::as_str)
                .find(|w| w.contains("://"))
        }),
    };
    line.extend(
        base.filter(|b| is_plain(b))
            .map(|b| format!("--dbname={b}")),
    );
    let line: Vec<&str> = line.iter().map(String::as_str).collect();
    let line = [&["psql"], &line[..], &["-w", "-At", PG_LIST]].concat();
    List::of(Kind::Database, cmd, &line)
}

fn mysql(cmd: &Cmd, program: &str) -> List {
    let login = login(
        cmd,
        &[
            ("-u", "--user"),
            ("-h", "--host"),
            ("-P", "--port"),
            ("-S", "--socket"),
        ],
    );
    let login: Vec<&str> = login.iter().map(String::as_str).collect();
    let line = [
        &[program],
        &login[..],
        &["-N", "-B", "-e", "SHOW DATABASES"],
    ]
    .concat();
    List::of(Kind::Database, cmd, &line)
}

/// The project of a `docker compose` call that says one of `acts`.
pub(super) fn compose(cmd: &Cmd, words: &[&str], acts: &[&str]) -> Option<String> {
    let compose = words[0] == "docker-compose" || words.get(1) == Some(&"compose");
    if !compose || !words.iter().any(|w| acts.contains(w)) {
        return None;
    }
    let folder = || Some(cmd.dir.file_name()?.to_string_lossy().into_owned());
    let named = cmd.value("-p").or(cmd.value("--project-name"));
    let name = named.map(String::from).or_else(folder)?.to_lowercase();
    Some(
        name.chars()
            .filter(|c| c.is_alphanumeric() || "-_".contains(*c))
            .collect(),
    )
}

/// The databases that `sql` drops or creates.
fn databases(sql: &str, act: &str) -> Vec<String> {
    let words: Vec<&str> = sql
        .split(|c: char| c.is_whitespace() || "\"'`;=".contains(c))
        .filter(|w| !w.is_empty())
        .collect();
    let mut names = vec![];
    for (at, pair) in words.windows(2).enumerate() {
        if pair[0].eq_ignore_ascii_case(act) && pair[1].eq_ignore_ascii_case("database") {
            let rest = words[at + 2..].iter();
            let name = rest
                .clone()
                .find(|w| !["if", "exists", "not"].contains(&w.to_lowercase().as_str()));
            names.push(name.map_or(String::new(), |n| n.to_string()));
        }
    }
    names
}
