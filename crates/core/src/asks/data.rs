//! Databases, volumes and containers: what a command would delete, and what it makes.

use std::path::Path;

use super::command::{Scene, lost, plain, says};
use super::git::Git;
use super::process::probe;
use super::shell::{self, Cmd};
use super::{Danger, Kind};

const DROP: &str = "drop databases";
const VOLUMES: &str = "delete volumes";
const WHY: &str = "It can't be brought back, and this mission did not make it";
const SQL: &[&str] = &["psql", "mysql", "mariadb", "clickhouse-client", "mongosh"];

impl Scene<'_> {
    /// Databases and volumes that the mission did not make.
    pub(super) fn data(&self, cmd: &Cmd, words: &[&str]) -> Option<Danger> {
        let foreign = |kind: Kind, act: &str, names: &[&str]| {
            let own = !names.is_empty() && names.iter().all(|n| self.made.has(kind, n));
            (!own).then(|| lost(act, WHY))
        };
        if words[0] == "dropdb" {
            return foreign(Kind::Database, DROP, &words[words.len().max(2) - 1..]);
        }
        let after = |act: &str| {
            let last = act.rsplit(' ').next();
            let at = says(words, act).then(|| words.iter().position(|w| Some(*w) == last))??;
            Some(&words[at + 1..])
        };
        for act in ["pg-dev db drop", "redis-dev clear", "mysqladmin drop"] {
            if let Some(names) = after(act) {
                return foreign(Kind::Database, DROP, &names[..names.len().min(1)]);
            }
        }
        if let Some(names) = after("docker volume rm").or_else(|| after("podman volume rm")) {
            return foreign(Kind::Volume, VOLUMES, names);
        }
        let docker = ["docker", "podman"].contains(&words[0]);
        if docker
            && (says(words, "docker volume prune")
                || says(words, "docker system prune") && cmd.has(&["--volumes"]))
        {
            return Some(lost(VOLUMES, WHY));
        }
        if let Some(project) =
            compose(cmd, words, &["down", "rm"]).filter(|_| cmd.has(&["-v", "--volumes"]))
        {
            return foreign(Kind::Volume, VOLUMES, &[&project]);
        }
        let text = cmd.text() + " " + &cmd.stdin;
        if words[0] == "redis-cli"
            && ["flushall", "flushdb"]
                .iter()
                .any(|f| text.to_lowercase().contains(f))
        {
            return Some(lost(DROP, WHY));
        }
        if words
            .iter()
            .any(|w| ["db:drop", "db:reset", "db:drop:all"].contains(w))
            || words.windows(2).any(|w| w == ["migrate", "reset"]) && words.contains(&"prisma")
        {
            return Some(lost(DROP, WHY));
        }
        if SQL.contains(&words[0]) || docker && words.iter().any(|w| SQL.contains(w)) {
            if text.contains("dropDatabase") {
                return Some(lost(DROP, WHY));
            }
            let names = databases(&text, "drop");
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            return foreign(Kind::Database, DROP, &names).filter(|_| !names.is_empty());
        }
        None
    }

    /// What the script makes and does not find there already, for the record once it succeeds.
    pub fn makes(&self, script: &str, dir: &Path) -> Vec<(Kind, String)> {
        let all = shell::commands(script, dir);
        let sure = all.iter().filter(|c| c.decides && !c.words.is_empty());
        sure.flat_map(|cmd| self.made_by(cmd)).collect()
    }

    fn made_by(&self, cmd: &Cmd) -> Vec<(Kind, String)> {
        let words = plain(cmd);
        let Some(&program) = words.first() else {
            return vec![];
        };
        let databases_of = |names: Vec<String>| names.into_iter().map(|n| (Kind::Database, n));
        match program {
            "git" => Git {
                core: self.core,
                made: self.made,
            }
            .makes(cmd),
            "createdb" => {
                databases_of(words[1..].iter().take(1).map(|n| n.to_string()).collect()).collect()
            }
            "psql" | "mysql" | "mariadb" => {
                databases_of(databases(&(cmd.text() + " " + &cmd.stdin), "create")).collect()
            }
            "pg-dev" => databases_of(self.provisioned(cmd, &words).into_iter().collect()).collect(),
            "docker" | "podman" | "docker-compose" => self.contained(cmd, &words),
            _ => vec![],
        }
    }

    fn provisioned(&self, cmd: &Cmd, words: &[&str]) -> Option<String> {
        let name = if says(words, "pg-dev db create") {
            words.get(3)?.to_string()
        } else if says(words, "pg-dev provision") {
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

    fn contained(&self, cmd: &Cmd, words: &[&str]) -> Vec<(Kind, String)> {
        let program = if words[0] == "podman" {
            "podman"
        } else {
            "docker"
        };
        let read = |args: &[&str]| probe(&self.core.env(), &cmd.dir, program, args);
        let verb = words.get(1).copied().unwrap_or_default();
        let mut makes = vec![];
        if let Some(project) = compose(cmd, words, &["up"]) {
            let label = format!("label=com.docker.compose.project={project}");
            let none = |args: &[&str]| read(args).is_some_and(|o| o.trim().is_empty());
            if none(&["volume", "ls", "-q", "-f", &label]) {
                makes.push((Kind::Volume, project.clone()));
            }
            if none(&["ps", "-q", "-f", &label]) {
                makes.push((Kind::Container, project));
            }
        } else if verb == "run" {
            makes.extend(cmd.value("--name").map(|n| (Kind::Container, n.into())));
        } else if words.get(1..3) == Some(&["volume", "create"])
            && let Some(name) = words.get(3)
            && read(&["volume", "inspect", name]).is_none()
        {
            makes.push((Kind::Volume, name.to_string()));
        }
        makes
    }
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
