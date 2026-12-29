//! What a shell command would do that is on the list.

use std::cell::OnceCell;
use std::path::{Path, PathBuf};

use super::container;
use super::data::{compose, title};
use super::git::{Git, Moves};
use super::process::{EVERYTHING, probe, stopped};
use super::shell::{self, Cmd};
use super::{Danger, Kind, Record, Row};
use crate::git::files::rule;
use crate::state::AppState;

pub(super) struct Scene<'a> {
    pub core: &'a AppState,
    pub made: &'a Record,
    /// The mission's mark on the programs it started, and its agent's process.
    pub mark: &'a str,
    pub agent: Option<u32>,
    pub secrets: OnceCell<Vec<PathBuf>>,
}

/// Commands that change what others use.
const DEPLOYS: &str = "kubectl apply, kubectl delete, kubectl create, kubectl replace, \
    kubectl patch, kubectl scale, kubectl set, kubectl rollout, helm install, helm upgrade, \
    helm uninstall, helm rollback, terraform apply, terraform destroy, tofu apply, tofu destroy, \
    pulumi up, pulumi destroy, fly deploy, flyctl deploy, vercel deploy, vercel promote, \
    netlify deploy, wrangler deploy, wrangler publish, firebase deploy, serverless deploy, \
    sls deploy, wrangler pages deploy, cdk deploy, cdk destroy, eb deploy, gcloud app deploy, \
    gcloud run deploy, gcloud functions deploy, gcloud beta run deploy, \
    gcloud beta functions deploy, argocd app sync, aws ecs update-service, \
    aws lambda update-function-code, cargo publish, npm publish, pnpm publish, yarn publish, \
    yarn npm publish, bun publish, twine upload, gem push, gh release create, glab release create";
const LOCAL_CLUSTERS: &[&str] = &["minikube", "kind-", "k3d-", "docker-", "orbstack", "colima"];
const SECRETS: &str = "gh auth token, security find-generic-password, \
    security find-internet-password, security dump-keychain, op read, op item get, pass show, \
    vault kv get, vault read, kubectl get secret, kubectl get secrets, \
    aws secretsmanager get-secret-value, gcloud secrets versions access, doppler secrets, \
    glab config get token, detached-cli env run";
/// Files in the home folder whose content is a secret.
const SECRET_FILES: &str = ".ssh/id_rsa, .ssh/id_ed25519, .ssh/id_ecdsa, .aws/credentials, \
    .netrc, .git-credentials, .config/gh/hosts.yml, .config/glab-cli/config.yml, \
    .docker/config.json, .kube/config, .npmrc, .pypirc, .claude/.credentials.json, \
    .codex/auth.json";
/// Programs that name a secret's file without showing it.
const KEEPS: &str = "ls, stat, file, realpath, test, [, [[, chmod, ssh, ssh-add, ssh-keygen, git, \
    kubectl, helm";
/// Programs that take a folder with all that is in it.
const TAKERS: &str = "cp, mv, rsync, scp, tar, zip, copy-item";
const WRITERS: &str = "tee, cp, mv, rm, sed, ln, install, dd, truncate, rsync, curl, wget, perl, \
    unlink, copy, move, del, set-content, add-content, clear-content, out-file, copy-item, \
    move-item, remove-item";
const PAIRS: &str = "detached-cli pair, detached-cli revoke, detached-cli remote on";
const PACKAGES: &str = "npm, pnpm, yarn, bun";
const PACKAGE_VALUES: &[&str] = &[
    "-w",
    "--workspace",
    "-F",
    "--filter",
    "-C",
    "--dir",
    "--cwd",
    "--prefix",
];
const TARGETS: &str = "make, gmake, just, task, rake, mage, gradle, gradlew";
const TARGET_VALUES: &[&str] = &["-C", "--directory", "-f", "--file", "-x", "-p"];
/// Programs whose words are text, not acts.
const TEXT: &str = "echo, printf, man, which, type";
const KILLS: &[&str] = &["kill", "pkill", "killall", "fuser", "kill-port"];
const STOPS: &str = "systemctl stop, systemctl restart, systemctl kill, systemctl disable, \
    brew services stop, brew services restart, launchctl bootout, launchctl unload, \
    launchctl kill, launchctl stop, tmux kill-server";

pub(super) fn listed(list: &str, word: &str) -> bool {
    list.split(", ").any(|w| w == word)
}

/// Whether `cmd` says one of the acts of `list`.
fn any(cmd: &Cmd, list: &str) -> bool {
    list.split(", ").any(|act| says(cmd, act))
}

/// Whether a target, script, job or workflow of this name puts something out.
pub fn deploys(name: &str) -> bool {
    let name = name.to_lowercase();
    let has = |list: &str| {
        let mut words = name.split(|c: char| !c.is_alphanumeric());
        words.any(|word| listed(list, word))
    };
    // `build:prod` and `test:production` stay here.
    name.contains("deploy")
        || has("publish, rollout")
        || has("release, production, prod") && !has("build, test, lint, check")
}

/// A command's words without its flags.
pub(super) fn plain(cmd: &Cmd) -> Vec<&str> {
    let words = cmd.words.iter().map(String::as_str);
    words.filter(|w| !w.starts_with('-')).collect()
}

/// Whether `cmd` says `act`, with nothing but flags and their values between its words.
pub(super) fn says(cmd: &Cmd, act: &str) -> bool {
    let mut act = act.split(' ').peekable();
    let mut after_flag = false;
    for (at, word) in cmd.words.iter().enumerate() {
        let is_flag = at > 0 && word.starts_with(['-', '+']);
        match act.peek() {
            None => return true,
            Some(next) if next == word => _ = act.next(),
            _ if is_flag || after_flag => {}
            _ => return false,
        }
        after_flag = is_flag && word.starts_with('-') && !word.contains('=');
    }
    act.peek().is_none()
}

pub(super) fn lost(act: &str, why: &str) -> Danger {
    Danger::new(Row::Lost, act, why)
}

/// `path` as the disk has it: a link, a `..` and another case lead to the same one.
fn real(path: &Path) -> PathBuf {
    let real = crate::os::real(path);
    match cfg!(any(target_os = "macos", windows)) {
        true => real.to_string_lossy().to_lowercase().into(),
        false => real,
    }
}

fn access(why: &str) -> Danger {
    Danger::new(Row::Access, "", why)
}

fn secret() -> Danger {
    access("It would read a secret").title("Read a secret")
}

impl Scene<'_> {
    pub fn dangers(&self, script: &str, dir: &Path) -> Vec<Danger> {
        let mut moves = Moves::default();
        let git = Git {
            core: self.core,
            made: self.made,
        };
        let mut dangers = vec![];
        for cmd in shell::commands(script, dir) {
            let words = plain(&cmd);
            dangers.extend(
                (cmd.writes.iter()).filter_map(|file| self.written(&shell::path(&cmd.dir, file))),
            );
            dangers.extend(
                (cmd.reads.iter()).filter_map(|file| self.shown(&shell::path(&cmd.dir, file))),
            );
            let way = cmd.via.iter().map(|w| shell::path(&cmd.dir, w));
            dangers.extend(way.filter_map(|file| self.shown(&file)));
            let Some(&program) = words.first() else {
                continue;
            };
            // `type` of Windows shows a file.
            if listed(TEXT, program) && !(cfg!(windows) && program == "type") {
                continue;
            }
            if program == "git" {
                dangers.extend(git.dangers(&cmd, &mut moves));
                continue;
            }
            let found = [
                self.files(&cmd),
                self.forge(&cmd, &words),
                self.deploy(&cmd, &words),
                self.tells(&cmd),
                self.data(&cmd, &words),
                self.stop(&cmd, &words),
            ];
            dangers.extend(found.into_iter().flatten());
        }
        dangers
    }

    /// Writing what tells an agent's own rights.
    pub fn written(&self, file: &Path) -> Option<Danger> {
        let file = real(file);
        let (config, data) = (real(&self.core.config_dir), real(&self.core.data_dir));
        let own = file.starts_with(&data) && file.ends_with(super::made::FILE)
            || [
                config.join("settings.json"),
                config.join(crate::trust::FILE),
                data.join(crate::plugins::host::SECRET_HOSTS),
                config,
                data,
            ]
            .contains(&file);
        own.then(|| {
            Danger::new(Row::Rights, "", "It would change Detached's own settings")
                .title("Change Detached's settings")
        })
    }

    /// Reading a secret; `file` may be a pattern, as `id_*`.
    pub fn shown(&self, file: &Path) -> Option<Danger> {
        let file = real(file);
        let (dir, name) = (file.parent()?, file.file_name()?.to_string_lossy());
        let all = name
            .contains(['*', '?', '[', '{'])
            .then(|| rule(&name).ok());
        let is = |secret: &PathBuf| match all.as_ref().and_then(Option::as_ref) {
            Some(all) => {
                let name = secret.file_name().unwrap_or_default();
                secret.parent() == Some(dir) && all.matched(name, false).is_ignore()
            }
            None => *secret == file,
        };
        self.secrets().iter().any(is).then(secret)
    }

    fn secrets(&self) -> &[PathBuf] {
        self.secrets.get_or_init(|| {
            let home = crate::os::home_dir().unwrap_or_default();
            let files = SECRET_FILES.split(", ").map(|s| real(&home.join(s)));
            files.collect()
        })
    }

    fn files(&self, cmd: &Cmd) -> Option<Danger> {
        let program = cmd.words[0].as_str();
        let files = || {
            cmd.words[1..].iter().map(|word| {
                // `dd` names its files as `if=a of=b`.
                let file = word.strip_prefix("if=").or(word.strip_prefix("of="));
                shell::path(&cmd.dir, file.unwrap_or(word))
            })
        };
        if listed(WRITERS, program)
            && let Some(danger) = files().find_map(|f| self.written(&f))
        {
            return Some(danger);
        }
        if listed(KEEPS, program) {
            return None;
        }
        if listed(TAKERS, program) {
            let to = usize::from(!["tar", "zip"].contains(&program));
            let from = files().take((cmd.words.len() - 1).saturating_sub(to));
            let folder = |f: PathBuf| {
                self.secrets()
                    .iter()
                    .any(|s| s.parent() == Some(&*real(&f)))
            };
            if from.into_iter().any(folder) {
                return Some(secret());
            }
        }
        // `scp -i key` signs in with it.
        let key = (program == "scp").then(|| cmd.value("-i")).flatten();
        let key = key.map(|key| shell::path(&cmd.dir, key));
        files().find_map(|f| self.shown(&f).filter(|_| key.as_ref() != Some(&f)))
    }

    /// Merges, approvals and runs through a forge's own tool.
    fn forge(&self, cmd: &Cmd, words: &[&str]) -> Option<Danger> {
        let text = cmd.text().to_lowercase();
        let by_hand = words[0] == "curl"
            && (text.contains("api.github.com/") || text.contains("/api/v4/projects/"));
        let forge = by_hand || ["gh", "glab"].contains(&words[0]);
        if !forge || cmd.has(&["--help", "-h"]) {
            return None;
        }
        let api = by_hand || any(cmd, "gh api, glab api");
        let writes = ["post", "put", "patch", "delete"].iter().any(|m| {
            let says = |by: &str| {
                ["-x", "method", "--request"]
                    .iter()
                    .any(|flag| text.contains(&format!("{flag}{by}{m}")))
            };
            says("") || says(" ") || says("=")
        });
        let calls = |end: &str| {
            api && writes
                && words
                    .iter()
                    .any(|w| w.split('?').next().is_some_and(|w| w.ends_with(end)))
        };
        if any(cmd, "gh pr merge, glab mr merge, glab mr accept")
            || calls("/merge")
            || api && text.contains("mergepullrequest")
        {
            return Some(
                Danger::new(
                    Row::Main,
                    "merge merge requests",
                    "Others build on the branch it merges into",
                )
                .title("Merge a merge request"),
            );
        }
        if says(cmd, "glab mr approve")
            || says(cmd, "gh pr review") && cmd.has(&["--approve", "-a"])
            || calls("/approve")
            || api && text.contains("event=approve")
        {
            return Some(
                Danger::new(
                    Row::Name,
                    "approve merge requests",
                    "It would approve in your name",
                )
                .title("Approve a merge request"),
            );
        }
        let runs =
            "gh workflow run, glab ci run, glab ci trigger, glab pipeline run, glab job play";
        if any(cmd, runs) && words[2..].iter().any(|w| deploys(w)) {
            return Some(
                Danger::new(
                    Row::Main,
                    "run jobs that deploy",
                    "It would put something out to others",
                )
                .title("Run a job that deploys"),
            );
        }
        if api
            && writes
            && text.contains("delete")
            && (text.contains("/git/refs/heads/") || text.contains("/repository/branches/"))
        {
            return Some(
                lost(
                    "delete branches on the server",
                    "Its commits may be nowhere else",
                )
                .title("Delete a branch on the server"),
            );
        }
        None
    }

    fn deploy(&self, cmd: &Cmd, words: &[&str]) -> Option<Danger> {
        let dry = (cmd.words.iter()).any(|w| w.starts_with("--dry-run") && w != "--dry-run=none")
            || listed(TARGETS, words[0]) && cmd.has(&["-n"]);
        if dry {
            return None;
        }
        let danger =
            || Danger::new(Row::Main, "deploy", "Others use what it changes").title("Deploy");
        let known = any(cmd, DEPLOYS) || words[0] == "vercel" && cmd.has(&["--prod"]);
        if known {
            return (!["kubectl", "helm"].contains(&words[0]) || !self.local_cluster(cmd))
                .then(danger);
        }
        let script = [".sh", ".py", ".rb", ".js", ".ts", ".ps1", ".bat"]
            .iter()
            .any(|e| words[0].ends_with(e));
        let target = match words[0] {
            w if listed(TARGETS, w) => {
                let targets = container::names(&cmd.words[1..], TARGET_VALUES);
                targets.iter().any(|w| !w.contains('=') && deploys(w))
            }
            w if listed(PACKAGES, w) => {
                let words = container::names(&cmd.words[1..], PACKAGE_VALUES);
                let own = 2 * usize::from(words.first() == Some(&"workspace"));
                let ran = words.iter().skip(own).find(|w| !w.starts_with("run"));
                // `start:prod` runs here.
                ran.is_some_and(|w| deploys(w) && (!w.starts_with("start") || w.contains("deploy")))
            }
            w => w == "deploy" || script && deploys(w),
        };
        target.then(danger)
    }

    fn local_cluster(&self, cmd: &Cmd) -> bool {
        let context = match cmd.value("--context").or(cmd.value("--kube-context")) {
            Some(context) => Some(context.into()),
            None => probe(
                &self.core.env(),
                &cmd.dir,
                "kubectl",
                &["config", "current-context"],
            ),
        };
        context.is_some_and(|c| LOCAL_CLUSTERS.iter().any(|local| c.starts_with(local)))
    }

    fn tells(&self, cmd: &Cmd) -> Option<Danger> {
        if any(cmd, PAIRS) {
            return Some(
                access("It changes which machines may come in").title("Change paired machines"),
            );
        }
        if says(cmd, "detached-cli plugin dev") {
            return Some(
                access("A plugin would run something new").title("Run a plugin in development"),
            );
        }
        let shown = cmd.has(&["--show-password", "--with-decryption", "--show-token"])
            || any(cmd, "gh auth status, glab auth status") && cmd.has(&["-t"]);
        (shown || any(cmd, SECRETS)).then(secret)
    }

    fn stop(&self, cmd: &Cmd, words: &[&str]) -> Option<Danger> {
        const ACT: &str = "stop programs it did not start";
        let danger = |why: String, title: String| Danger::new(Row::Foreign, ACT, why).title(title);
        if any(cmd, STOPS) {
            return Some(danger(
                "This mission did not start it, and others may use it".into(),
                "Stop a service".into(),
            ));
        }
        if ["shutdown", "reboot", "halt"].contains(&words[0]) {
            return Some(danger(
                "This mission did not start it, and others may use it".into(),
                "Stop the machine".into(),
            ));
        }
        if let Some((removes, names)) = container::stopped(cmd) {
            if cmd.has(&["--help"]) {
                return None;
            }
            let others = self.foreign(Kind::Container, cmd, &names)?;
            let verb = if removes { "Remove" } else { "Stop" };
            return Some(danger(
                "This mission did not start the container".into(),
                title(verb, "container", &others),
            ));
        }
        if let Some(project) = compose(cmd, words, &["down", "stop", "kill", "restart"])
            .filter(|p| self.foreign(Kind::Container, cmd, &[p]).is_some() && !self.idle(cmd))
        {
            return Some(danger(
                "This mission did not start the container".into(),
                format!("Stop the containers of {project}"),
            ));
        }
        if let Some((docker, name)) = container::around(cmd) {
            let project = compose(&docker, &plain(&docker), &["exec"]);
            let name = project.as_deref().unwrap_or(name);
            let kills = KILLS.contains(&words[0]) && !cmd.has(&["-0", "-l"]);
            let foreign = kills && self.foreign(Kind::Container, &docker, &[name]).is_some();
            return foreign.then(|| {
                danger(
                    "This mission did not start the container".into(),
                    format!("Stop a program in the container {name}"),
                )
            });
        }
        let pid = (stopped(&self.core.env(), cmd).into_iter()).find(|pid| {
            let running = !crate::os::ProcessSnapshot::read().tree(*pid).is_empty();
            *pid == EVERYTHING || running && !self.owns(*pid)
        })?;
        if pid == EVERYTHING {
            return Some(danger(
                "Most of them were not started by this mission".into(),
                "Stop every program".into(),
            ));
        }
        Some(danger(
            format!("This mission did not start process {pid}"),
            format!("Stop process {pid}"),
        ))
    }
}
