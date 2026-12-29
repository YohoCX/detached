//! Fixtures for the UI tests: real repos in a sandbox, the app in a headless window over it, the
//! fake forge, and helpers that drive the window and wait on core's threads.
#![allow(dead_code)] // Each test file uses some of them.

pub mod mission;

use std::cell::{Cell, RefCell};
use std::fs;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpStream};
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use detached_app::remote::ports;
use detached_app::{actions, keymap, shell};
use detached_core::api;
use detached_core::backend::StopReason;
use detached_core::error::Error;
use detached_core::run_record::{LimitShare, Metrics, TurnKind, TurnOutcome, TurnRecord};
use detached_core::settings::Settings;
use detached_core::state::AppState;
use detached_core::types::{AccountInput, Provider, RepoInfo};
use detached_forge_fake::{Forge, Job, Kind, Mr, MrState, Pipeline, Project, Seed, Status};
use detached_remote::{EndpointAddr, Incoming, Link, Relays, SecretKey};
use futures::channel::mpsc::UnboundedSender;
use futures::{SinkExt, StreamExt};
use gpui_kit::platform::{current_headless_renderer, current_platform};
use gpui_kit::test::{ElementSnapshot, TestWindowExt};
use gpui_kit::{
    AnyWindowHandle, App, Context, ElementId, HeadlessAppContext, ScrollDelta, SharedString, Task,
    TestAppContext, VisualTestContext, point, px,
};
use kernel::activity::{Activity, Level};
use kernel::calls::{Pipe, ScopeId};
use kernel::plugins::CatalogSource;
use kernel::remote::{LinkState, Remote};
use kernel::repo::Repo;
use kernel::ui_state;
use kernel::workspace::Workspace;

pub use detached_core::git::testutil::{Sandbox, Template};

#[cfg(unix)]
pub const POSIX_SHELL: &str = "exec env ENV= 'PS1=detached-test-shell> ' /bin/sh";

#[cfg(unix)]
pub fn enter_posix_shell(cx: &mut VisualTestContext) {
    cx.input(POSIX_SHELL);
    cx.press("enter");
    wait_until(cx, |cx| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            (0usize..)
                .map_while(|i| w.try_find(("terminal.row", i)))
                .any(|e| e.label().map(str::trim) == Some("detached-test-shell>"))
        })
    });
}

pub fn open_test_pipe(tx: &UnboundedSender<Pipe>) -> detached_core::error::Result<Pipe> {
    let (client, server) = Pipe::pair();
    tx.unbounded_send(server)
        .map(|_| client)
        .map_err(|_| detached_core::error::Error::Other("Test host closed".into()))
}

/// The pulse of the link in the place of a frame that brings news.
fn without_news(frame: Vec<u8>) -> Vec<u8> {
    // Its length stands before a frame.
    let Ok(mut said) = serde_json::from_slice::<serde_json::Value>(&frame[4..]) else {
        return frame;
    };
    if !said["body"]["Update"].is_object() {
        return frame;
    }
    said["body"] = "Pulse".into();
    framed(said.to_string().as_bytes())
}

/// `said` with its length before it.
fn framed(said: &[u8]) -> Vec<u8> {
    [&(said.len() as u32).to_be_bytes()[..], said].concat()
}

/// The line from a client to `host`, which a test cuts and mends.
pub struct Line {
    up: Rc<Cell<bool>>,
    /// The level of its version that the host names, when it is not its own.
    pub older: Rc<Cell<Option<u32>>>,
    /// The host names an incompatible protocol version.
    pub incompatible: Rc<Cell<bool>>,
    /// The host does not answer who asks for a shell's screen.
    pub mute: Rc<Cell<bool>>,
    /// A link made now tells what there is, and then no news.
    pub late: Rc<Cell<bool>>,
    /// What the host is asked does not reach it, and nobody is told.
    pub deaf: Rc<Cell<bool>>,
    /// The host does what it is asked, and its answers are lost on the way.
    pub one_way: Rc<Cell<bool>>,
    served: Rc<RefCell<Vec<Task<detached_core::error::Result<()>>>>>,
    tx: Rc<RefCell<UnboundedSender<Pipe>>>,
    accept: Task<()>,
}

impl Line {
    pub fn to(host: &mut TestAppContext) -> Self {
        let mut line = Self {
            up: Rc::new(Cell::new(true)),
            older: Rc::default(),
            incompatible: Rc::default(),
            mute: Rc::default(),
            late: Rc::default(),
            deaf: Rc::default(),
            one_way: Rc::default(),
            served: Rc::default(),
            tx: Rc::new(RefCell::new(futures::channel::mpsc::unbounded().0)),
            accept: Task::ready(()),
        };
        line.leads_to(host);
        line
    }

    /// Whoever dials reaches `host` from now on, such as the same machine after a restart.
    pub fn leads_to(&mut self, host: &mut TestAppContext) {
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<Pipe>();
        *self.tx.borrow_mut() = tx;
        let (all, old, mismatch, silent) = (
            self.served.clone(),
            self.older.clone(),
            self.incompatible.clone(),
            self.mute.clone(),
        );
        let (deaf, one_way) = (self.deaf.clone(), self.one_way.clone());
        let late = self.late.clone();
        self.accept = host.update(|cx| {
            kernel::spawn(cx, async move |cx| {
                while let Some(mut pipe) = rx.next().await {
                    if deaf.get() {
                        let held = cx.spawn(async move |_| {
                            let _pipe = pipe;
                            std::future::pending().await
                        });
                        all.borrow_mut().push(held);
                        continue;
                    }
                    if silent.get() {
                        let Some(first) = pipe.rx.next().await else {
                            continue;
                        };
                        // Its length stands before a frame.
                        if first[4..].starts_with(br#"{"attachPty""#) {
                            continue;
                        }
                        let (mut tx, rx) = futures::channel::mpsc::channel::<Vec<u8>>(8);
                        let rest = std::mem::replace(&mut pipe.rx, rx);
                        cx.spawn(async move |_| {
                            _ = tx.send(first).await;
                            _ = rest.map(Ok).forward(tx).await;
                        })
                        .detach();
                    }
                    if late.get() {
                        let (tx, mut said) = futures::channel::mpsc::channel::<Vec<u8>>(8);
                        let mut out = std::mem::replace(&mut pipe.tx, tx);
                        cx.spawn(async move |_| {
                            while let Some(frame) = said.next().await {
                                _ = out.send(without_news(frame)).await;
                            }
                        })
                        .detach();
                    }
                    if one_way.get() {
                        let (tx, said) = futures::channel::mpsc::channel::<Vec<u8>>(8);
                        let out = std::mem::replace(&mut pipe.tx, tx);
                        cx.spawn(async move |_| {
                            said.for_each(|_| std::future::ready(())).await;
                            drop(out);
                        })
                        .detach();
                    }
                    if old.get().is_some() || mismatch.get() {
                        let level = old.get();
                        let incompatible = mismatch.get();
                        let (tx, mut said) = futures::channel::mpsc::channel::<Vec<u8>>(8);
                        let mut out = std::mem::replace(&mut pipe.tx, tx);
                        cx.spawn(async move |_| {
                            let Some(mut first) = said.next().await else {
                                return;
                            };
                            // The first frame of a feed is the host's version, of a call its answer.
                            if let Ok(welcome) = str::from_utf8(&first[4..]) {
                                let own = kernel::remote::Version::current();
                                let mut body = welcome.to_owned();
                                if let Some(level) = level {
                                    body = body
                                        .replace(
                                            &format!(r#""level":{}"#, own.level),
                                            &format!(r#""level":{level}"#),
                                        )
                                        .replace(
                                            &format!(r#""build":"{}""#, own.build),
                                            r#""build":"0.11.3""#,
                                        );
                                }
                                if incompatible {
                                    body = body.replace(
                                        &format!(r#""protocol":{}"#, own.protocol),
                                        &format!(r#""protocol":{}"#, own.protocol - 1),
                                    );
                                }
                                first = framed(body.as_bytes());
                            }
                            _ = out.send(first).await;
                            _ = said.map(Ok).forward(out).await;
                        })
                        .detach();
                    }
                    let task = cx.update(|cx| kernel::calls::serve_local(cx, pipe));
                    all.borrow_mut().push(task);
                }
            })
        });
    }

    pub fn dial(&self) -> impl Fn() -> detached_core::error::Result<Pipe> + 'static {
        let (up, tx) = (self.up.clone(), self.tx.clone());
        move || match up.get() {
            true => open_test_pipe(&tx.borrow()),
            false => Err(detached_core::error::Error::Other(
                "Test line is cut".into(),
            )),
        }
    }

    /// Pairs `client` with the host as "Home" and waits for the link to `workspace`.
    pub fn pair(&self, client: &mut VisualTestContext, workspace: &str) -> ScopeId {
        let dial = self.dial();
        let scope = client.update(|_, cx| {
            let open = move || std::future::ready(dial());
            let remote = Remote::connect("home".into(), workspace.into(), open, cx);
            detached_app::remote::register_host("Home".into(), remote.clone(), cx);
            remote.read(cx).scope().id().clone()
        });
        wait_until(client, |cx| linked(cx, &scope));
        scope
    }

    pub fn cut(&self) {
        self.up.set(false);
        self.served.borrow_mut().clear();
    }

    pub fn mend(&self, client: &mut VisualTestContext) {
        self.up.set(true);
        client.update(|_, cx| {
            for remote in Remote::all(cx) {
                remote.read(cx).retry();
            }
        });
    }
}

pub fn linked(cx: &mut VisualTestContext, scope: &ScopeId) -> bool {
    cx.update(|_, cx| {
        Remote::get(scope, cx).is_some_and(|r| r.read(cx).state() == &LinkState::Online)
    })
}

/// Makes `claude` the only agent there is: those of this computer are not found.
fn agents(sb: &Sandbox, claude: &str) {
    use detached_core::adapters::{BLOCK, Config, PROVIDERS};
    let mut all = PROVIDERS.map(|p| (p.id.into(), "/nowhere/agent".into()));
    all[0].1 = claude.into();
    let config = Config {
        cli: all.into(),
        ..Config::default()
    };
    sb.state.set_block(BLOCK, config).unwrap();
}

/// Makes `cli` Claude's CLI, with its config dir `claude/` in the sandbox and every other name of
/// its manifest empty, so nothing of the caller's login or cloud reaches it. Returns the config dir.
pub fn claude(sb: &Sandbox, cli: &Path) -> PathBuf {
    use detached_core::adapters::CLAUDE;
    agents(sb, &cli.display().to_string());
    let dir = sb.path("claude");
    fs::create_dir_all(&dir).unwrap();
    let mut env = sb.state.env.write().unwrap();
    env.vars
        .push(("CLAUDE_CONFIG_DIR".into(), dir.display().to_string()));
    for k in CLAUDE.env {
        if !env.vars.iter().any(|(n, _)| n == k) {
            env.vars.push((k.to_string(), String::new()));
        }
    }
    dir
}

/// New chats ask before each act.
pub fn step_by_step(sb: &Sandbox) {
    detached_core::chat_settings::Preset::save(&sb.state, |p| {
        for agent in ["claude", "codex"] {
            p.choices(agent).mode = Some("ask".into());
        }
    })
    .unwrap();
}

/// A Council of one finder and a verifier, each with what it does.
pub fn live_mode(sb: &Sandbox, finder: &str, verifier: &str) {
    let dir = &sb.state.config_dir;
    let mode = "+++\ngraph = [\"find\", \"verify\"]\nverifiers = [\"sonnet\"]\n[[seat]]\nrole = \"f1\"\nmodel = \"opus\"\n+++\nReview it.\n";
    write(&dir.join("modes"), [("review.md", mode)]);
    let role = |script: &str| format!("+++\nlenses = [\"bugs\"]\n+++\nfake: {script}\n");
    write(
        &dir.join("roles"),
        [("f1.md", role(finder)), ("verifier.md", role(verifier))],
    );
}

/// Codex on, `fake_acp` its adapter and CLI beside `fake_claude`, its sessions in a Codex home.
pub fn codex(sb: &Sandbox) {
    use detached_core::adapters::{self, BLOCK, CLAUDE, CODEX, Config, Installed, Version};
    let fake = detached_core::testutil::bin("detached-fakes", "fake_acp");
    let adapter = CODEX.adapter().unwrap();
    let v = Version::new(2, 6, 0);
    let exe = adapters::exe(&sb.state.data_dir, adapter, &v);
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    std::fs::copy(&fake, &exe).unwrap();
    let installed = Installed {
        current: Some(v),
        previous: None,
    };
    let folder = sb.state.data_dir.join("adapters").join(adapter);
    std::fs::write(
        folder.join("installed.json"),
        serde_json::to_vec(&installed).unwrap(),
    )
    .unwrap();
    let cli = detached_core::testutil::claude::fake()
        .display()
        .to_string();
    let config = Config {
        cli: [
            (CLAUDE.id.into(), cli),
            (CODEX.id.into(), fake.display().to_string()),
        ]
        .into(),
        codex: true,
        codex_acp: true,
        ..Config::default()
    };
    sb.state.set_block(BLOCK, config).unwrap();
    let home = sb.path("codex-home");
    std::fs::create_dir_all(&home).unwrap();
    let home = ("CODEX_HOME".into(), home.display().to_string());
    sb.state.env.write().unwrap().vars.push(home);
}

pub fn mark_trusted(sb: &Sandbox, repo: &Path) {
    use detached_core::council::marks::{BLOCK, Council, Mark};
    let mark = Mark {
        name: repo.display().to_string(),
        ..Mark::default()
    };
    let p = Council {
        repos: vec![mark],
        ..Council::default()
    };
    sb.state.set_block(BLOCK, p).unwrap();
}

/// `repos/<name>` with one commit on main.
pub fn repo(sb: &Sandbox, name: &str) -> PathBuf {
    static TEMPLATE: OnceLock<Template> = OnceLock::new();
    let tpl = TEMPLATE.get_or_init(|| {
        Sandbox::template("app-repo", |tpl| {
            let repo = tpl.path("repo");
            fs::create_dir_all(&repo).unwrap();
            tpl.git(&repo, &["init", "-q"]);
            tpl.commit(&repo, "README.md", "hello\n", "initial");
        })
    });
    let repo = sb.path("repos").join(name);
    Sandbox::copy_tree(&tpl.path().join("repo"), &repo);
    repo
}

/// `repos/<name>` whose main is pushed to a server of its own.
pub fn pushed(sb: &Sandbox, name: &str) -> PathBuf {
    let at = repo(sb, name);
    sb.git(&at, &["branch", "-M", "main"]);
    let bare = sb.path(&format!("{name}.git"));
    let ends = [at.to_str().unwrap(), bare.to_str().unwrap()];
    sb.git(&sb.root(), &["clone", "-q", "--bare", ends[0], ends[1]]);
    sb.git(&at, &["remote", "add", "origin", ends[1]]);
    sb.git(&at, &["push", "-qu", "origin", "main"]);
    at
}

/// `repos/<name>` with one commit to pull.
pub fn behind(sb: &Sandbox, name: &str) {
    let at = pushed(sb, name);
    sb.git(&at, &["commit", "-q", "--allow-empty", "-m", "later"]);
    sb.git(&at, &["push", "-q", "origin", "main"]);
    sb.git(&at, &["reset", "-q", "--hard", "HEAD~1"]);
}

/// The fake forge seeded with `seed`; `sb`'s config gets a GitLab and a GHE account on it.
pub fn forge(sb: &Sandbox, seed: Seed) -> Forge {
    let forge = Forge::start().expect("the fake forge starts");
    let user = seed.user.clone();
    forge.reset(seed);
    let accounts = [
        (Provider::GitlabSelfHosted, "gitlab", "Fake GitLab"),
        (Provider::GithubEnterprise, "ghe", "Fake GitHub"),
    ];
    for (provider, kind, label) in accounts {
        let input = AccountInput {
            id: None,
            provider,
            base_url: format!("{}/{kind}", forge.url()),
            username: user.clone(),
            label: label.into(),
            token: Some(format!("{kind}-token")),
        };
        api::save_account(&sb.state, input).unwrap();
    }
    forge
}

/// The sandbox's fixture paths, filled by `layout` and `open_forge`.
pub trait Fixture {
    fn root(&self) -> PathBuf;
    /// Writes `files` below `repo`, stages everything and commits.
    fn commit_files<P: AsRef<Path>, T: AsRef<[u8]>>(
        &self,
        repo: &Path,
        msg: &str,
        files: impl IntoIterator<Item = (P, T)>,
    );
    fn ws(&self) -> PathBuf {
        self.root().join("ws")
    }
    fn solo(&self) -> PathBuf {
        self.root().join("solo")
    }
    fn forge_dir(&self) -> PathBuf {
        self.root().join("forge")
    }
    /// `ws/<name>`, such as `group/api`.
    fn repo(&self, name: &str) -> PathBuf {
        name.split('/').fold(self.ws(), |p, c| p.join(c))
    }
}

impl Fixture for Sandbox {
    fn root(&self) -> PathBuf {
        // Git records worktrees by real path (/var is a symlink on macOS); Windows' is `\\?\`.
        let dir = self.dir.path();
        if cfg!(unix) {
            dir.canonicalize().unwrap()
        } else {
            dir.into()
        }
    }

    fn commit_files<P: AsRef<Path>, T: AsRef<[u8]>>(
        &self,
        repo: &Path,
        msg: &str,
        files: impl IntoIterator<Item = (P, T)>,
    ) {
        write(repo, files);
        self.git(repo, &["add", "-A"]);
        self.git(repo, &["commit", "-qm", msg]);
    }
}

/// Writes `files` below `dir`, making their folders.
pub fn write<P: AsRef<Path>, T: AsRef<[u8]>>(dir: &Path, files: impl IntoIterator<Item = (P, T)>) {
    for (path, text) in files {
        let path = dir.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
}

/// `line 1` to `line <n>`, with the numbered `edit`s in place.
fn lines(n: usize, edit: &[(usize, &str)]) -> String {
    let line = |i| {
        edit.iter()
            .find(|e| e.0 == i)
            .map_or(format!("line {i}"), |e| e.1.into())
    };
    (1..=n).map(|i| line(i) + "\n").collect()
}

/// Makes `folders` the Default workspace's, in place of `repos/`.
fn folders(sb: &Sandbox, folders: &[PathBuf]) {
    let s = &sb.state;
    let ws = api::get_settings(s).workspaces[0].id.clone();
    api::remove_folder(s, ws.clone(), sb.path("repos").display().to_string()).unwrap();
    for f in folders {
        api::add_folder(s, Some(ws.clone()), f.display().to_string()).unwrap();
    }
}

fn layout_template() -> &'static Path {
    static TEMPLATE: OnceLock<Template> = OnceLock::new();
    TEMPLATE
        .get_or_init(|| {
            Sandbox::template("app-layout", |sb| {
                let (root, g) = (sb.root(), |cwd: &Path, args: &[&str]| sb.git(cwd, args));
                let clone = |to: &Path| {
                    g(
                        &root,
                        &["clone", "-q", "origin.git", &to.display().to_string()],
                    )
                };
                fs::create_dir_all(sb.repo("group")).unwrap();
                g(&root, &["init", "-q", "--bare", "origin.git"]);
                g(&root, &["clone", "-q", "origin.git", "seed"]);
                let seed = root.join("seed");
                let comps = (0..40).map(|i| {
                    let path = format!("src/components/comp-{:02}.ts", i + 1);
                    (path, format!("export const c{i} = {i}\n"))
                });
                let files = [
                    ("README.md", lines(60, &[])),
                    ("src/old.ts", "export const old = 1\n".into()),
                    ("src/index.ts", "export {}\n".into()),
                ];
                sb.commit_files(
                    &seed,
                    "initial",
                    files.map(|(p, t)| (p.into(), t)).into_iter().chain(comps),
                );
                g(&seed, &["push", "-q", "origin", "main"]);
                let (api, web) = (sb.repo("group/api"), sb.repo("group/web"));
                clone(&api);
                clone(&web);
                sb.commit_files(&seed, "upstream change", [("CHANGELOG.md", "upstream\n")]);
                g(&seed, &["push", "-q", "origin", "main"]);
                sb.commit_files(&web, "web local", [("web.txt", "web\n")]);
                for r in [&api, &web] {
                    g(r, &["fetch", "-q"]);
                }

                let app = sb.repo("app");
                clone(&app);
                g(&app, &["switch", "-qc", "other"]);
                let readme = lines(60, &[(5, "line 5 on other")]);
                sb.commit_files(&app, "other readme", [("README.md", readme)]);
                g(&app, &["switch", "-qc", "spike", "main"]);
                sb.commit_files(&app, "spike work", [("spike.txt", "spike\n")]);
                g(&app, &["switch", "-q", "main"]);
                g(&app, &["worktree", "add", "-q", "../app-wt", "-b", "wt"]);
                let readme = lines(60, &[(5, "line 5 changed"), (50, "line 50 changed")]);
                write(
                    &app,
                    [("README.md", readme), ("notes.txt", "notes\n".into())],
                );
                g(&app, &["mv", "src/old.ts", "src/new.ts"]);

                let lib = sb.repo("lib");
                clone(&lib);
                g(&lib, &["switch", "-qc", "feature", "HEAD~1"]);
                sb.commit_files(&lib, "add feature", [("feature.txt", "feature\n")]);
                let index = "export const touched = true\n";
                sb.commit_files(&lib, "touch index", [("src/index.ts", index)]);

                let solo = sb.solo();
                clone(&solo);
                let beta = [
                    ("data/beta-a.txt", "beta-42 first\n"),
                    ("data/beta-b.txt", "x\nbeta-7 second\n"),
                ];
                sb.commit_files(&solo, "data", beta);
                for r in [&seed, &api, &web, &app, &lib, &solo] {
                    g(r, &["remote", "set-url", "origin", "__ORIGIN__"]);
                }
                fs::write(
                    sb.repo("app-wt").join(".git"),
                    "gitdir: __ROOT__/ws/app/.git/worktrees/app-wt\n",
                )
                .unwrap();
                fs::write(
                    app.join(".git/worktrees/app-wt/gitdir"),
                    "__ROOT__/ws/app-wt/.git\n",
                )
                .unwrap();
            })
        })
        .path()
}

/// The fixture repos, with `ws/` and `solo` the workspace's folders: `ws/` holds app
/// (with worktree app-wt), group/api (behind), group/web (diverged) and lib (on feature); `solo`
/// is a repo added as its own folder. All clone the bare `origin.git`. A seed for `open_app_with`.
pub fn layout(sb: &Sandbox) {
    let tpl = layout_template();
    let root = sb.root();
    let root_s = root.to_string_lossy().replace('\\', "/");
    let origin = format!("{root_s}/origin.git");
    for name in ["origin.git", "seed", "ws", "solo"] {
        Sandbox::copy_tree(&tpl.join(name), &root.join(name));
    }
    for parts in [
        &["seed", ".git", "config"][..],
        &["ws", "group", "api", ".git", "config"],
        &["ws", "group", "web", ".git", "config"],
        &["ws", "app", ".git", "config"],
        &["ws", "lib", ".git", "config"],
        &["solo", ".git", "config"],
    ] {
        let p = parts.iter().fold(root.clone(), |p, s| p.join(s));
        Sandbox::rewrite(&p, "__ORIGIN__", &origin);
    }
    Sandbox::rewrite(
        &root.join("ws").join("app-wt").join(".git"),
        "__ROOT__",
        &root_s,
    );
    Sandbox::rewrite(
        &root
            .join("ws")
            .join("app")
            .join(".git")
            .join("worktrees")
            .join("app-wt")
            .join("gitdir"),
        "__ROOT__",
        &root_s,
    );
    folders(sb, &[sb.ws(), sb.solo()]);
}

/// Only `solo` (and its bare `origin.git`) from `layout`, for tests that need one repo.
pub fn solo_layout(sb: &Sandbox) {
    let tpl = layout_template();
    let root = sb.root();
    let root_s = root.to_string_lossy().replace('\\', "/");
    let origin = format!("{root_s}/origin.git");
    for name in ["origin.git", "solo"] {
        Sandbox::copy_tree(&tpl.join(name), &root.join(name));
    }
    Sandbox::rewrite(
        &root.join("solo").join(".git").join("config"),
        "__ORIGIN__",
        &origin,
    );
    folders(sb, &[sb.solo()]);
}

/// `forge/gitlab` and `forge/github`, each on `feature` tracking `origin`, which
/// points at a fresh fake seeded from them, with an account on each of its mounts and `forge/` the
/// only folder. MR 1 is `feature` (head) into `main` (base) and both commits are local, so nothing
/// fetches from the fake. Keep the `Forge` bound: dropping it stops the fake.
#[track_caller]
pub fn open_forge(cx: &mut TestAppContext) -> (TestApp, Forge, Seed) {
    open_forge_with(cx, |_| {})
}

#[track_caller]
pub fn open_forge_with(
    cx: &mut TestAppContext,
    init: impl FnOnce(&Sandbox),
) -> (TestApp, Forge, Seed) {
    let mut out = None;
    let app = open_app_with(cx, |sb| {
        init(sb);
        out = Some(make_forge(sb, &sb.forge_dir()));
        folders(sb, &[sb.forge_dir()]);
    });
    let (forge, seed) = out.unwrap();
    (app, forge, seed)
}

struct ForgeTemplate {
    dir: Template,
    base_sha: String,
    head_sha: String,
}

fn forge_template() -> &'static ForgeTemplate {
    static TEMPLATE: OnceLock<ForgeTemplate> = OnceLock::new();
    TEMPLATE.get_or_init(|| {
        let dir = Sandbox::template("app-forge", |sb| {
            let g = |cwd: &Path, args: &[&str]| sb.git(cwd, args);
            let repo = sb.path("repo");
            fs::create_dir_all(&repo).unwrap();
            g(&repo, &["init", "-q"]);
            let files = [
                ("README.md", lines(30, &[])),
                ("src/old.ts", lines(10, &[])),
            ];
            sb.commit_files(&repo, "initial", files);
            let base_sha = g(&repo, &["rev-parse", "HEAD"]);
            g(&repo, &["switch", "-qc", "feature"]);
            g(&repo, &["mv", "src/old.ts", "src/new.ts"]);
            let files = [
                ("README.md", lines(30, &[(3, "line 3 changed")])),
                ("src/new.ts", lines(10, &[(10, "line 10 changed")])),
                ("added.txt", "added\n".into()),
            ];
            sb.commit_files(&repo, "feature work", files);
            let head_sha = g(&repo, &["rev-parse", "HEAD"]);
            g(&repo, &["remote", "add", "origin", "__URL__"]);
            g(
                &repo,
                &["update-ref", "refs/remotes/origin/main", &base_sha],
            );
            g(
                &repo,
                &["update-ref", "refs/remotes/origin/feature", &head_sha],
            );
            g(
                &repo,
                &[
                    "symbolic-ref",
                    "refs/remotes/origin/HEAD",
                    "refs/remotes/origin/main",
                ],
            );
            g(
                &repo,
                &["branch", "-q", "--set-upstream-to", "origin/feature"],
            );
            fs::write(sb.path("shas"), format!("{base_sha}\n{head_sha}\n")).unwrap();
        });
        let shas = fs::read_to_string(dir.path().join("shas")).unwrap();
        let mut lines = shas.lines();
        let base_sha = lines.next().unwrap().to_string();
        let head_sha = lines.next().unwrap().to_string();
        ForgeTemplate {
            dir,
            base_sha,
            head_sha,
        }
    })
}

/// `gitlab` and `github` in the folder `at`, as `open_forge` has them.
pub fn make_forge(sb: &Sandbox, at: &Path) -> (Forge, Seed) {
    let user = "tester".to_string();
    // Started first, since the repos' origin holds its port.
    let forge = forge(
        sb,
        Seed {
            user: user.clone(),
            projects: vec![],
        },
    );
    let tpl = forge_template();
    let xss = "<img src=x onerror=alert(1)>";
    let mounts = [
        (Kind::Gitlab, "gitlab", "group/app", forge.gitlab()),
        (Kind::Ghe, "github", "owner/app", forge.ghe()),
    ];
    let projects = mounts
        .into_iter()
        .zip(1..)
        .map(|((kind, dir, path, base), i)| {
            let repo = at.join(dir);
            Sandbox::copy_tree(&tpl.dir.path().join("repo"), &repo);
            Sandbox::rewrite(
                &repo.join(".git").join("config"),
                "__URL__",
                &format!("{base}/{path}.git"),
            );
            let id = i * 100;
            let job = Job {
                id: id + 1,
                name: "build".into(),
                stage: "build".into(),
                status: Status::Success,
                log: format!("\x1b[32mbuilt\x1b[0m {xss}\n"),
                downstream: false,
            };
            Project {
                forge: kind,
                path: path.into(),
                default_branch: "main".into(),
                mrs: vec![Mr {
                    number: 1,
                    title: "Add feature".into(),
                    description: format!("Adds the feature. {xss}"),
                    author: user.clone(),
                    state: MrState::Open,
                    draft: false,
                    source_branch: "feature".into(),
                    target_branch: "main".into(),
                    base_sha: tpl.base_sha.clone(),
                    head_sha: tpl.head_sha.clone(),
                    source: None,
                }],
                pipelines: vec![Pipeline {
                    id,
                    r#ref: "feature".into(),
                    sha: tpl.head_sha.clone(),
                    status: Status::Success,
                    jobs: vec![job],
                    source: None,
                }],
                issues: vec![],
                git: None,
            }
        });
    let projects = projects.collect();
    let seed = Seed { user, projects };
    forge.reset(seed.clone());
    (forge, seed)
}

/// The app in a headless window over its own sandbox, whose config has the active workspace
/// "Default" over the folder `repos/`. Repos and accounts added through `sb` show once the workspace
/// refreshes; what is read only at boot, such as `keymap.json`, goes in through `open_app_with`.
pub struct TestApp {
    pub cx: VisualTestContext,
    pub sb: Sandbox,
}

impl Deref for TestApp {
    type Target = VisualTestContext;
    fn deref(&self) -> &VisualTestContext {
        &self.cx
    }
}

impl DerefMut for TestApp {
    fn deref_mut(&mut self) -> &mut VisualTestContext {
        &mut self.cx
    }
}

#[track_caller]
pub fn open_app(cx: &mut TestAppContext) -> TestApp {
    open_app_with(cx, |_| {})
}

/// `open_app` once `seed` has filled the sandbox; the workspace has listed the repos and loaded their
/// statuses. The app boots its own core from `sb`'s config dir with `sb`'s git environment and
/// token store, so settings it changes are not seen by `sb.state`.
#[track_caller]
pub fn open_app_with(cx: &mut TestAppContext, seed: impl FnOnce(&Sandbox)) -> TestApp {
    let sb = Sandbox::new();
    let folder = sb.path("repos");
    std::fs::create_dir(&folder).unwrap();
    api::add_folder(&sb.state, None, folder.display().to_string()).unwrap();
    agents(&sb, "/nowhere/agent");
    seed(&sb);
    let cx = boot_app(cx, &sb);
    TestApp { cx, sb }
}

/// Starts the app over `sb`; `before` runs just before its windows open. Gives the one in front.
/// Whether an agent of an app that just closed still runs.
fn agents_live(sb: &Sandbox) -> bool {
    let files = fs::read_dir(sb.path("claude"))
        .into_iter()
        .flatten()
        .flatten();
    files.map(|f| f.path()).any(|path| {
        path.extension().is_some_and(|e| e == "live")
            && fs::File::open(path).is_ok_and(|f| f.try_lock().is_err())
    })
}

pub fn launch(
    cx: &mut TestAppContext,
    sb: &Sandbox,
    before: impl FnOnce(&mut App),
) -> VisualTestContext {
    #[cfg(unix)]
    detached_core::os::pin_shell("/bin/sh");
    let s = &sb.state;
    let dir = s.config_dir.clone();
    let core = AppState::new(dir.clone(), Settings::load(&dir), s.env(), s.tokens.clone());
    let core = Arc::new(core);
    api::assign_ids(&core).unwrap();
    let text_size = api::get_settings(&core).text_size();
    cx.executor().allow_parking();
    let started = Instant::now();
    while agents_live(sb) {
        let waited = started.elapsed();
        assert!(
            waited < Duration::from_secs(30),
            "an agent outlives its app"
        );
        let tick = cx.executor().timer(Duration::from_millis(5));
        cx.foreground_executor().block_test(tick);
    }
    let (ui, ui_problem) = ui_state::load(&dir);
    let keys = cx.update(|cx| {
        gpui_kit::init(cx);
        // The test clock stands still, so an animation would stay on its first frame.
        cx.set_reduce_motion(true);
        cx.set_app_identity("com.w-devs.detached", "Detached");
        actions::init(cx);
        ui_state::install(ui, cx);
        detached_app::appearance::seed_text_size(text_size, cx);
        // The catalog is on the network; a test that needs one brings its own.
        let (url, key) = Default::default();
        cx.set_global(CatalogSource { url, key });
        kernel::init(core.clone(), cx);
        if let Some(problem) = ui_problem {
            kernel::activity::Activity::config_problem(&problem, cx);
        }
        let keys = keymap::load(core, cx);
        detached_app::register(cx);
        keys
    });
    cx.foreground_executor().block_test(keys);
    cx.update(before);
    let window = cx.update(shell::open).expect("the window opens");
    VisualTestContext::from_window(window, cx)
}

#[track_caller]
pub fn boot_app(cx: &mut TestAppContext, sb: &Sandbox) -> VisualTestContext {
    let mut cx = launch(cx, sb, |_| ());
    let core = cx.update(|_, cx| kernel::core(cx).clone());
    let workspaces = api::get_settings(&core).workspaces;
    let first = workspaces.iter().find(|w| w.active).or(workspaces.first());
    let repos = first.map_or(vec![], |w| api::list_repos(&core, &w.id));
    let paths = |repos: &[RepoInfo]| repos.iter().map(|r| r.path.clone()).collect::<Vec<_>>();
    let missing = |cx: &mut VisualTestContext| {
        if !cx.settings(|s| s.workspaces == workspaces) {
            return Some("the settings".into());
        }
        cx.update(|_, cx| {
            let w = Workspace::get(cx);
            if w.id() != first.map(|first| first.id.as_str()) {
                return Some(format!("the workspace, it is {:?}", w.id()));
            }
            if paths(w.repos()) != paths(&repos) {
                return Some(format!(
                    "the repositories, there are {:?}",
                    paths(w.repos())
                ));
            }
            let read = |r: &&RepoInfo| Repo::get(cx, &r.path).is_some_and(|r| r.status.is_some());
            let unread = w.repos().iter().find(|r| !read(r));
            unread
                .map(|r| format!("the status of {}", r.path))
                .or_else(|| (!detached_app::appearance::ready(cx)).then(|| "the theme".into()))
        })
    };
    wait_until_or(
        &mut cx,
        |cx| missing(cx).is_none(),
        |cx| format!("still missing: {:?}", missing(cx)),
    );
    cx
}

/// The app over `sb` in a headless window that draws, for pictures (macOS); `ui` runs once the UI
/// state is in. Returns once the workspace has listed the repos and loaded their statuses.
pub fn headless(sb: &Sandbox, ui: impl FnOnce(&mut App)) -> (HeadlessAppContext, AnyWindowHandle) {
    #[cfg(unix)]
    detached_core::os::pin_shell("/bin/sh");
    let dir = sb.state.config_dir.clone();
    let s = &sb.state;
    let core = AppState::new(dir.clone(), Settings::load(&dir), s.env(), s.tokens.clone());
    let core = Arc::new(core);
    api::assign_ids(&core).unwrap();
    let workspaces = api::get_settings(&core).workspaces;
    let first = workspaces.iter().find(|w| w.active).or(workspaces.first());
    let repos = first.map_or(vec![], |w| api::list_repos(&core, &w.id));
    let text = current_platform(true).text_system();
    let assets = Arc::new(gpui_kit::assets::Assets);
    let mut cx = HeadlessAppContext::with_platform(text, assets, current_headless_renderer);
    cx.allow_parking();
    let keys = cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
        cx.set_app_identity("com.w-devs.detached", "Detached");
        actions::init(cx);
        ui_state::init(&dir, cx);
        ui(cx);
        kernel::init(core.clone(), cx);
        let keys = keymap::load(core, cx);
        detached_app::register(cx);
        keys
    });
    cx.foreground_executor().block_test(keys);
    let window = cx.update(shell::open).expect("the window opens");
    let start = cx.background_executor().now();
    while !cx.update(|cx| {
        let w = Workspace::get(cx);
        let loaded =
            (w.repos().iter()).all(|r| Repo::get(cx, &r.path).is_some_and(|r| r.status.is_some()));
        loaded && w.repos() == repos && detached_app::appearance::ready(cx)
    }) {
        let waited = cx.background_executor().now() - start;
        assert!(waited < Duration::from_secs(30), "the repos did not load");
        tick(&mut cx);
    }
    (cx, window)
}

/// Lets the headless app and core's threads run for 10 ms.
pub fn tick(cx: &mut HeadlessAppContext) {
    let tick = cx.background_executor().timer(Duration::from_millis(10));
    cx.foreground_executor().block_test(tick);
}

/// Shows the app with tab id `id`.
pub fn open_tab(cx: &mut VisualTestContext, id: &str) {
    let name = app_name(cx, id);
    cx.update(|w, cx| detached_app::dock::open(name, w, cx));
    settle(cx);
}

/// What was said last, while it is in sight.
#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub text: String,
    pub error: bool,
}

pub trait Said {
    fn message(&self) -> Option<Message>;
}

impl Said for Activity {
    fn message(&self) -> Option<Message> {
        self.notices.last().map(|n| Message {
            text: n.title.clone(),
            error: n.level == Level::Error,
        })
    }
}

/// Runs the action `id`, as its key or the palette would.
pub fn act(cx: &mut VisualTestContext, id: &str) {
    cx.update(|w, cx| actions::dispatch(w, cx, id));
    settle(cx);
}

fn app_name(cx: &mut VisualTestContext, id: &str) -> &'static str {
    let apps = cx.update(|_, cx| detached_app::panel::tools(cx));
    apps.into_iter()
        .find(|a| a.id == id)
        .expect("an app's tab id")
        .name
}

/// Runs what is ready on the executor; core's threads go on meanwhile.
pub fn settle(cx: &TestAppContext) {
    cx.executor().allow_parking();
    cx.run_until_parked();
}

/// Text fields of the kit keep what is typed in an element of their own inside `id`.
pub fn text_in(cx: &mut VisualTestContext, id: impl Into<ElementId>) -> Option<ElementSnapshot> {
    let id = id.into();
    cx.update(|w, cx| {
        w.render_frame(cx);
        w.try_find(id.clone())?;
        w.within(id).try_find("input-state")
    })
}

/// Waits for the bar that finds words, with the keyboard in it, and closes it.
pub fn find_opens(cx: &mut VisualTestContext) {
    for _ in 0..4 {
        cx.update(|w, cx| w.simulate_next_frame(cx));
    }
    wait_until(cx, |cx| {
        text_in(cx, "find.words").is_some_and(|words| words.focused() == Some(true))
    });
    cx.press("escape");
    assert!(cx.find("find.words").is_none());
}

/// This computer among the machines.
pub const HERE: &str = if cfg!(target_os = "macos") {
    "This Mac"
} else {
    "This computer"
};

/// The row of the open list `list` that reads `label`.
pub fn row_of(cx: &mut VisualTestContext, list: &'static str, label: &str) -> Option<ElementId> {
    cx.update(|w, cx| {
        w.render_frame(cx);
        let mut ids = (0..40usize).map(|n| ElementId::from((list, n)));
        ids.find(|id| (w.try_find(id.clone())).is_some_and(|e| e.label() == Some(label)))
    })
}

/// `id` is shown and not disabled.
pub fn ready(cx: &mut VisualTestContext, id: impl Into<ElementId>) -> bool {
    cx.find(id).is_some_and(|e| e.disabled() != Some(true))
}

/// Tells of what waits by the system's notification or, with `window`, in the window over other apps.
pub fn start_alerts(cx: &mut VisualTestContext, window: bool) {
    cx.update(|_, cx| {
        kernel::ui_state::set("alerts.answerWindow", window, cx);
        detached_app::shell::start_waiting_alerts(cx);
    });
}

/// Runs the app and lets core's threads work until `done` holds; panics after 30 s of waiting, more
/// on a loaded machine, whose load average shows a burst only a minute late.
#[track_caller]
pub fn wait_until(cx: &mut VisualTestContext, done: impl FnMut(&mut VisualTestContext) -> bool) {
    wait_for(cx, Duration::from_secs(30), done, |_| String::new());
}

/// `wait_until` whose timeout also prints `why`: the state the wait saw last.
#[track_caller]
pub fn wait_until_or(
    cx: &mut VisualTestContext,
    done: impl FnMut(&mut VisualTestContext) -> bool,
    why: impl FnMut(&mut VisualTestContext) -> String,
) {
    wait_for(cx, Duration::from_secs(30), done, why);
}

/// Scrolls `id` into the middle of `body` when an edge hides a part of it.
pub fn reveal(cx: &mut VisualTestContext, body: &'static str, id: impl Into<ElementId>) {
    let id = id.into();
    wait_until_or(
        cx,
        |cx| cx.find(id.clone()).is_some(),
        |cx| {
            format!(
                "missing {id:?}, body={:?}",
                cx.find(body).map(|e| e.bounds())
            )
        },
    );
    let bounds = cx.find(id.clone()).unwrap().bounds();
    let shown = cx.find(body).unwrap().bounds();
    if bounds.top() < shown.top() || bounds.bottom() > shown.bottom() {
        let scroll = shown.center().y - bounds.center().y;
        cx.update(|w, cx| {
            w.scroll(body, ScrollDelta::Pixels(point(px(0.), scroll)), cx);
        });
    }
    wait_until_or(
        cx,
        |cx| {
            cx.find(id.clone()).is_some_and(|control| {
                control.visible() && shown.contains(&control.bounds().center())
            })
        },
        |cx| {
            format!(
                "id={id:?}, control={:?}, body={shown:?}",
                cx.find(id.clone()).map(|e| (e.visible(), e.bounds()))
            )
        },
    );
}

#[track_caller]
fn wait_for(
    cx: &mut VisualTestContext,
    limit: Duration,
    mut done: impl FnMut(&mut VisualTestContext) -> bool,
    mut why: impl FnMut(&mut VisualTestContext) -> String,
) {
    cx.executor().allow_parking();
    // The executor's clock follows real time while it parks, and a test can move it on.
    let start = cx.executor().now();
    let mut step = Duration::from_millis(1);
    let mut parked = false;
    while !done(cx) {
        if !parked {
            parked = true;
            cx.run_until_parked();
            continue;
        }
        let waited = cx.executor().now() - start;
        if waited >= limit {
            let scaled = detached_core::testutil::scaled(limit);
            if waited >= scaled {
                let why = why(cx);
                panic!("wait_until timed out after {limit:?} ({scaled:?}) {why}");
            }
        }
        let tick = cx.executor().timer(step);
        cx.foreground_executor().block_test(tick);
        step = (step * 2).min(Duration::from_millis(10));
    }
}

/// What the kit's select `id` offers, in its order; its menu is closed again.
pub fn choices(cx: &mut VisualTestContext, id: &str) -> Vec<String> {
    let id = SharedString::from(id.to_owned());
    cx.click(id.clone());
    let names = cx.update(|w, cx| {
        w.render_frame(cx);
        let menu = w.within(("menu", 0usize));
        let shown = |n: usize| menu.try_find(("option", n))?.label().map(str::to_owned);
        (0..).map_while(shown).collect()
    });
    cx.press("escape");
    names
}

/// Picks `option` in the kit's select `id`.
#[track_caller]
pub fn choose(cx: &mut VisualTestContext, id: &str, option: &str) {
    let names = choices(cx, id);
    let n = names.iter().position(|o| o == option);
    let n = n.unwrap_or_else(|| panic!("{option} is not in {names:?}"));
    cx.click(SharedString::from(id.to_owned()));
    cx.update(|w, cx| {
        w.render_frame(cx);
        w.within(("menu", 0usize)).click(("option", n), cx);
    });
    settle(cx);
}

/// Drives the window as a user does; each step runs the app until it is idle.
pub trait Drive {
    fn click(&mut self, id: impl Into<ElementId>);
    /// A GPUI keystroke such as `secondary-9`: Cmd+9 on macOS, Ctrl+9 elsewhere.
    fn press(&mut self, key: &str);
    /// The leader and `key` at once: the leader waits for one second only.
    fn leader(&mut self, key: &str);
    /// Types into the focused element.
    fn input(&mut self, text: &str);
    /// The element in a fresh frame; None when it is not drawn.
    fn find(&mut self, id: impl Into<ElementId>) -> Option<ElementSnapshot>;
    fn workspace<R>(&mut self, f: impl FnOnce(&mut Workspace, &mut Context<Workspace>) -> R) -> R;
    /// Updates the listed repo at `path`.
    fn repo<R>(&mut self, path: &str, f: impl FnOnce(&mut Repo, &mut Context<Repo>) -> R) -> R;
    fn activity<R>(&mut self, f: impl FnOnce(&mut Activity, &mut Context<Activity>) -> R) -> R;
    fn settings<R>(&mut self, f: impl FnOnce(&Settings) -> R) -> R;
}

impl Drive for VisualTestContext {
    fn click(&mut self, id: impl Into<ElementId>) {
        self.update(|w, cx| w.click(id, cx));
        settle(self);
    }

    fn press(&mut self, key: &str) {
        self.update(|w, cx| w.press(key, cx));
        settle(self);
    }

    fn leader(&mut self, key: &str) {
        self.update(|w, cx| {
            w.press("secondary-shift-space", cx);
            w.press(key, cx);
        });
        settle(self);
    }

    fn input(&mut self, text: &str) {
        self.update(|w, cx| w.input(text, cx));
        settle(self);
    }

    fn find(&mut self, id: impl Into<ElementId>) -> Option<ElementSnapshot> {
        self.update(|w, cx| {
            w.render_frame(cx);
            w.try_find(id)
        })
    }

    fn workspace<R>(&mut self, f: impl FnOnce(&mut Workspace, &mut Context<Workspace>) -> R) -> R {
        self.update(|_, cx| Workspace::global(cx).update(cx, f))
    }

    fn repo<R>(&mut self, path: &str, f: impl FnOnce(&mut Repo, &mut Context<Repo>) -> R) -> R {
        self.update(|_, cx| Repo::update(cx, path, f).expect("a listed repo"))
    }

    fn activity<R>(&mut self, f: impl FnOnce(&mut Activity, &mut Context<Activity>) -> R) -> R {
        self.update(|_, cx| Activity::global(cx).update(cx, f))
    }

    /// Reads the kernel's settings snapshot.
    fn settings<R>(&mut self, f: impl FnOnce(&Settings) -> R) -> R {
        self.update(|_, cx| f(kernel::settings::Settings::get(cx)))
    }
}

pub fn label(cx: &mut VisualTestContext, id: impl Into<ElementId>) -> Option<String> {
    cx.find(id).and_then(|e| e.label().map(String::from))
}

/// Opens History.
pub fn history(cx: &mut VisualTestContext) {
    cx.click("page.history");
    wait_until(cx, |cx| cx.find("history.page").is_some());
}

/// Picks `act` in the menu of the mission `name` in History.
pub fn history_act(cx: &mut VisualTestContext, name: &str, act: &'static str) {
    let row = |cx: &mut VisualTestContext| {
        let mut names = (0usize..).map_while(|n| label(cx, ("history.mission", n)));
        names.position(|words| words.starts_with(name))
    };
    wait_until(cx, |cx| row(cx).is_some());
    let n = row(cx).unwrap();
    cx.click(("history.more", n));
    cx.click(act);
}

fn no_relays() -> Relays {
    Relays {
        public: false,
        owned: Vec::new(),
    }
}

/// The ends of a real link within this computer, the first with its ports.
pub fn loopback_links(cx: &TestAppContext) -> (Link, Link, EndpointAddr) {
    let (host, mut incoming) = cx
        .foreground_executor()
        .block_test(Link::bind(SecretKey::generate(), no_relays(), 1024 * 1024))
        .expect("host link binds");
    let (client, _client_in) = cx
        .foreground_executor()
        .block_test(Link::bind(SecretKey::generate(), no_relays(), 1024 * 1024))
        .expect("client link binds");
    let addr = host.addr();
    // Accept tunnels on a real OS thread so blocking TcpStream calls in tests do not starve it.
    std::thread::spawn(move || {
        futures::executor::block_on(async move {
            let mut tunnels = Vec::new();
            while let Some(item) = incoming.recv().await {
                if let Incoming::Tcp(req) = item {
                    tunnels.push(req.accept());
                }
            }
        });
    });
    (host, client, addr)
}

/// The ports of a machine come through `client_link`.
pub fn install_loopback_forwarder(
    client_link: Link,
    addr: EndpointAddr,
    cx: &mut App,
) -> Arc<Mutex<Vec<(u16, u16)>>> {
    let requested = Arc::new(Mutex::new(Vec::new()));
    let log = requested.clone();
    ports::set_forward_opener(
        move |_host_id, remote, local, cx| {
            log.lock().unwrap().push((remote, local));
            let link = client_link.clone();
            let target = Arc::new(Mutex::new(addr.clone()));
            cx.spawn(async move |_| {
                link.forward(target, remote, local)
                    .await
                    .map_err(|e| Error::Other(e.to_string()))
            })
        },
        cx,
    );
    requested
}

/// What the server behind `port` gives back.
pub fn echo_round_trip(port: u16, payload: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect forwarded port");
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok();
    stream.set_write_timeout(Some(Duration::from_secs(5))).ok();
    stream.write_all(payload.as_bytes()).expect("write payload");
    stream.shutdown(Shutdown::Write).expect("half-close write");
    let mut reply = String::new();
    stream.read_to_string(&mut reply).expect("read echo reply");
    reply
}

pub fn seed_turn(
    id: &str,
    provider: &str,
    finished_at_ms: i64,
    input: u64,
    output: u64,
    cost: Option<f64>,
) -> TurnRecord {
    TurnRecord {
        id: id.into(),
        session: format!("sess-{id}"),
        provider: provider.into(),
        kind: TurnKind::Chat,
        finished_at_ms,
        metrics: Metrics {
            model: Some(format!("{provider}-model")),
            tokens: Some((input, output)),
            cache_read: Some(50),
            cache_write: None,
            duration_ms: 2_000,
            limit_share: vec![LimitShare {
                window: "5h".into(),
                percent: 3.0,
                resets_at_ms: 99,
            }],
        },
        outcome: TurnOutcome::Stopped(StopReason::EndTurn),
        cost,
        cost_per_turn: true,
        scope: None,
        effort: None,
        mission: None,
    }
}
