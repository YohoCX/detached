//! Fixtures for the UI tests: real repos in a sandbox, the app in a headless window over it, the
//! fake forge, and helpers that drive the window and wait on core's threads.
#![allow(dead_code)] // Each test file uses some of them.

pub mod mission;

use std::cell::{Cell, RefCell};
use std::fs;
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use detached_app::{actions, keymap, pages, shell};
use detached_core::api;
use detached_core::sessions::MAIN;
use detached_core::settings::Settings;
use detached_core::state::AppState;
use detached_core::types::{AccountInput, Provider};
use detached_forge_fake::{Forge, Job, Kind, Mr, MrState, Pipeline, Project, Seed, Status};
use futures::channel::mpsc::UnboundedSender;
use futures::{SinkExt, StreamExt};
use gpui_kit::base::dock::{DockPlacement, PaneRef};
use gpui_kit::base::test_support::texts;
use gpui_kit::platform::{current_headless_renderer, current_platform};
use gpui_kit::test::{ElementSnapshot, TestQueryExt, TestWindowExt};
use gpui_kit::{
    AnyWindowHandle, App, Context, ElementId, HeadlessAppContext, Modifiers, Role, ScrollDelta,
    SharedString, Task, TestAppContext, VisualTestContext, Window, point, px,
};
use kernel::activity::{Activity, Level};
use kernel::calls::{Pipe, ScopeId};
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

/// The line from a client to `host`, which a test cuts and mends.
pub struct Line {
    up: Rc<Cell<bool>>,
    /// The host names the level of its version as an older one does.
    pub older: Rc<Cell<bool>>,
    served: Rc<RefCell<Vec<Task<detached_core::error::Result<()>>>>>,
    tx: UnboundedSender<Pipe>,
    _accept: Task<()>,
}

impl Line {
    pub fn to(host: &mut TestAppContext) -> Self {
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<Pipe>();
        let served = Rc::new(RefCell::new(Vec::new()));
        let all = served.clone();
        let older = Rc::new(Cell::new(false));
        let old = older.clone();
        let accept = host.update(|cx| {
            kernel::spawn(cx, async move |cx| {
                while let Some(mut pipe) = rx.next().await {
                    if old.get() {
                        let (tx, mut said) = futures::channel::mpsc::channel::<Vec<u8>>(8);
                        let mut out = std::mem::replace(&mut pipe.tx, tx);
                        cx.spawn(async move |_| {
                            let Some(mut first) = said.next().await else {
                                return;
                            };
                            // The first frame of a feed is the host's version, of a call its answer.
                            if let Ok(welcome) = str::from_utf8(&first) {
                                first = welcome.replace(r#""level":1"#, r#""level":0"#).into();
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
        Self {
            up: Rc::new(Cell::new(true)),
            older,
            served,
            tx,
            _accept: accept,
        }
    }

    pub fn dial(&self) -> impl Fn() -> detached_core::error::Result<Pipe> + 'static {
        let (up, tx) = (self.up.clone(), self.tx.clone());
        move || match up.get() {
            true => open_test_pipe(&tx),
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
        out = Some(make_forge(sb));
    });
    let (forge, seed) = out.unwrap();
    (app, forge, seed)
}

#[track_caller]
pub fn open_forge_setup(
    cx: &mut TestAppContext,
    setup: impl FnOnce(&Sandbox, &Forge, &mut Seed),
) -> (TestApp, Forge, Seed) {
    let mut out = None;
    let app = open_app_with(cx, |sb| {
        let (forge, mut seed) = make_forge(sb);
        setup(sb, &forge, &mut seed);
        forge.reset(seed.clone());
        out = Some((forge, seed));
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

fn make_forge(sb: &Sandbox) -> (Forge, Seed) {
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
            let repo = sb.forge_dir().join(dir);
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
    folders(sb, &[sb.forge_dir()]);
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
pub fn launch(
    cx: &mut TestAppContext,
    sb: &Sandbox,
    before: impl FnOnce(&mut App),
) -> VisualTestContext {
    let s = &sb.state;
    let dir = s.config_dir.clone();
    let core = AppState::new(dir.clone(), Settings::load(&dir), s.env(), s.tokens.clone());
    let core = Arc::new(core);
    api::assign_ids(&core).unwrap();
    let text_size = api::get_settings(&core).text_size();
    cx.executor().allow_parking();
    let (ui, ui_problem) = ui_state::load(&dir);
    let keys = cx.update(|cx| {
        gpui_kit::init(cx);
        // The test clock stands still, so an animation would stay on its first frame.
        cx.set_reduce_motion(true);
        cx.set_app_identity("com.w-devs.detached", "Detached");
        actions::init(cx);
        ui_state::install(ui, cx);
        detached_app::appearance::seed_text_size(text_size, cx);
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
    wait_until(&mut cx, |cx| {
        let settings = cx.settings(|s| s.workspaces == workspaces);
        cx.update(|_, cx| {
            let w = Workspace::get(cx);
            let loaded = w
                .repos()
                .iter()
                .all(|r| Repo::get(cx, &r.path).is_some_and(|r| r.status.is_some()));
            settings
                && w.id() == first.map(|first| first.id.as_str())
                && w.repos() == repos
                && loaded
                && detached_app::appearance::ready(cx)
        })
    });
    cx
}

/// The app over `sb` in a headless window that draws, for pictures (macOS); `ui` runs once the UI
/// state is in. Returns once the workspace has listed the repos and loaded their statuses.
pub fn headless(sb: &Sandbox, ui: impl FnOnce(&mut App)) -> (HeadlessAppContext, AnyWindowHandle) {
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

/// Whether the app with tab id `id` (`tool.Changes`, `bottom.Log`, ...) is on screen.
pub fn on_screen(cx: &mut VisualTestContext, id: &str) -> bool {
    let name = app_name(cx, id);
    cx.update(|_, cx| detached_app::dock::is_shown(name, cx))
}

/// Shows the app with tab id `id`.
pub fn open_tab(cx: &mut VisualTestContext, id: &str) {
    let name = app_name(cx, id);
    cx.update(|w, cx| detached_app::dock::open(name, w, cx));
    settle(cx);
}

/// Whether the menu says that the page `id` is open.
pub fn on_page(cx: &mut VisualTestContext, id: &str) -> bool {
    let row = cx.find(format!("page.{id}"));
    row.is_some_and(|row| row.selected() == Some(true))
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

/// Opens the chats and the panel of all repositories, which belong to no mission.
pub fn open_all(cx: &mut VisualTestContext) {
    cx.update(enter_all);
    settle(cx);
}

pub fn enter_all(window: &mut Window, cx: &mut App) {
    Workspace::global(cx).update(cx, |w, cx| w.switch_session(MAIN, cx));
    pages::open(pages::MISSION, window, cx);
}

/// Opens the page of repositories.
pub fn open_repositories(cx: &mut VisualTestContext) {
    cx.update(|w, cx| pages::open(pages::REPOSITORIES, w, cx));
    settle(cx);
}

/// The path, name and id of each repository on the page.
pub fn listed_repos(cx: &mut VisualTestContext) -> Vec<(String, String, ElementId)> {
    let row = |w: &mut gpui_kit::Window, i: usize| {
        let id = ElementId::from(("repository", i));
        let row = w.try_find(id.clone())?;
        let path = row.description().unwrap_or_default().to_owned();
        Some((path, row.label().unwrap_or_default().to_owned(), id))
    };
    cx.update(|w, cx| {
        w.render_frame(cx);
        // A folded section draws no rows and leaves a hole in the numbers.
        (0..60).filter_map(|i| row(w, i)).collect()
    })
}

/// Opens the menu of the repository at `path` on the page and picks `item`.
pub fn pick_for_repo(cx: &mut VisualTestContext, path: &str, item: &'static str) {
    repo_menu(cx, path);
    if ["branches", "prune"].contains(&item) {
        cx.click("branch");
    }
    cx.click(item);
    settle(cx);
}

pub fn repo_menu(cx: &mut VisualTestContext, path: &str) {
    let row = listed_repos(cx).into_iter().find(|r| r.0 == path);
    let (_, _, id) = row.unwrap_or_else(|| panic!("no row for {path}"));
    cx.update(|w, cx| w.right_click(id, cx));
    settle(cx);
}

/// How many tab strips the panel has.
pub fn pane_count(app: &mut VisualTestContext) -> usize {
    app.update(|_, cx| {
        let area = detached_app::dock::current_area(cx).unwrap();
        let mut count = 0;
        area.read(cx)
            .layout(DockPlacement::Center)
            .unwrap()
            .root()
            .walk(&mut |node| count += usize::from(matches!(node.kind(), PaneRef::Tabs { .. })));
        count
    })
}

/// Runs the action `id`, as its key or the palette would.
pub fn act(cx: &mut VisualTestContext, id: &str) {
    cx.update(|w, cx| actions::dispatch(w, cx, id));
    settle(cx);
}

/// Starts a mission on Home over the named repositories and waits for its worktrees. Its name is
/// the message until the agent gives another.
pub fn start_mission(cx: &mut VisualTestContext, message: &str, repos: &[&str]) {
    act(cx, "mission.new");
    for name in repos {
        let id = SharedString::from(format!("today.repo.{name}"));
        wait_until(cx, |cx| cx.find(id.clone()).is_some());
        if cx.find(id.clone()).unwrap().checked() != Some(true) {
            cx.click(id);
        }
    }
    act(cx, "mission.new");
    cx.input(message);
    cx.press("enter");
    wait_until(cx, |cx| {
        cx.workspace(|w, cx| {
            let set = w
                .view(cx)
                .sessions()
                .iter()
                .find(|s| s.id == w.view(cx).session_id());
            set.is_some_and(|s| {
                s.members.len() == repos.len() && s.members.iter().all(|m| m.state.usable())
            })
        }) && cx.find("chat.preparing").is_none()
    });
}

/// What the dot on the tab `id` says.
pub fn tab_state(cx: &mut VisualTestContext, id: &str) -> Option<String> {
    let id = ElementId::from(SharedString::from(id.to_string()));
    cx.update(|w, cx| {
        w.render_frame(cx);
        let mut all = w.find_all("tab.state").into_iter();
        let dot = all.find(|e| e.path().contains(&id))?;
        dot.label().map(String::from)
    })
}

/// Chooses `to` in the open menu of an issue's tag.
pub fn move_issue(cx: &mut VisualTestContext, to: &str) {
    let mut at = None;
    wait_until(cx, |cx| {
        at = (0usize..20).map(|n| ("issue.move", n)).find(|&id| {
            let item = cx.find(id);
            item.is_some_and(|item| item.label() == Some(to))
        });
        at.is_some()
    });
    cx.click(at.unwrap());
}

fn app_name(cx: &mut VisualTestContext, id: &str) -> &'static str {
    let apps = cx.update(|_, cx| detached_app::panel::tools(cx));
    apps.into_iter()
        .find(|a| a.id == id)
        .expect("an app's tab id")
        .name
}

/// Shrinks the window to 720×480 and raises text size three times.
pub fn compact_large_text(cx: &mut VisualTestContext) {
    cx.simulate_resize(gpui_kit::size(px(720.), px(480.)));
    let start = cx.settings(|s| s.text_size());
    let target = (start + 3 * detached_core::settings::TEXT_SIZE_STEP)
        .min(detached_core::settings::MAX_TEXT_SIZE);
    for _ in 0..3 {
        cx.update(|w, cx| actions::dispatch(w, cx, "text.increase"));
    }
    wait_until(cx, |cx| cx.settings(|s| s.text_size() == target));
}

/// Asserts that `id` is drawn, visible, non-empty, inside the viewport, and inside every
/// enclosing container/scroll parent at or below its nearest floating surface.
#[track_caller]
pub fn assert_reachable(cx: &mut VisualTestContext, id: impl Into<ElementId>) {
    let id = id.into();
    let (el, vp, ancestors) = cx.update(|w, cx| {
        w.render_frame(cx);
        let el = w
            .try_find(id.clone())
            .unwrap_or_else(|| panic!("element {id:?} not found"));
        let vp = w.viewport_size();
        let path = el.path();
        let floating = |seg: &ElementId| {
            matches!(
                seg,
                ElementId::Name(name)
                    if matches!(
                        name.as_ref(),
                        "overlay"
                            | "overlay.panel"
                            | "notices"
                            | "modal.panel"
                            | "popup.panel"
                    )
            )
        };
        let min_len = path.iter().rposition(floating).map_or(0, |i| i + 1);
        let ancestors: Vec<_> = w
            .elements()
            .into_iter()
            .filter(|a| {
                let ap = a.path();
                ap.len() >= min_len && ap.len() < path.len() && path.starts_with(ap)
            })
            .map(|a| (a.path().last().cloned(), a.bounds()))
            .collect();
        (el, vp, ancestors)
    });
    assert!(el.visible(), "element {id:?} is not visible");
    let b = el.bounds();
    assert!(
        b.size.width > px(0.) && b.size.height > px(0.),
        "element {id:?} has empty bounds: {b:?}"
    );
    let tol = px(1.);
    assert!(
        b.left() >= -tol
            && b.top() >= -tol
            && b.right() <= vp.width + tol
            && b.bottom() <= vp.height + tol,
        "element {id:?} ({b:?}) lies outside viewport ({vp:?})"
    );
    for (aid, ab) in ancestors {
        if ab.size.width <= px(0.) || ab.size.height <= px(0.) {
            continue;
        }
        assert!(
            b.left() >= ab.left() - tol
                && b.top() >= ab.top() - tol
                && b.right() <= ab.right() + tol
                && b.bottom() <= ab.bottom() + tol,
            "element {id:?} ({b:?}) lies outside ancestor {aid:?} ({ab:?})"
        );
    }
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

/// The words that show inside `id`.
pub fn row_texts(cx: &mut VisualTestContext, id: impl Into<ElementId>) -> Vec<String> {
    let id = id.into();
    cx.update(|w, cx| {
        w.render_frame(cx);
        gpui_kit::base::test_support::texts(w)
            .into_iter()
            .filter(|t| t.visible() && t.path().contains(&id))
            .map(|t| t.text().to_string())
            .collect()
    })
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

/// Clicks `label` in the list of workspaces, opening it if needed.
pub fn pick_place(cx: &mut VisualTestContext, label: &str) {
    if cx.find("places").is_none() {
        cx.press("secondary-o");
    }
    let lines = |cx: &mut VisualTestContext| {
        let rows = (0..40usize).filter_map(|n| cx.find(("places.row", n)));
        let labels: Vec<_> = rows.map(|r| r.label().map(String::from)).collect();
        format!("{labels:?}")
    };
    let there = |cx: &mut VisualTestContext| row_of(cx, "places.row", label).is_some();
    wait_until_or(cx, there, lines);
    let row = row_of(cx, "places.row", label).unwrap();
    cx.click(row);
    settle(cx);
}

/// Goes into the workspace `name` and picks `act` there.
pub fn in_place(cx: &mut VisualTestContext, name: &str, act: &str) {
    if cx.find("places").is_none() {
        cx.press("secondary-o");
    }
    cx.input(name);
    wait_until(cx, |cx| {
        (0..40usize).any(|n| {
            cx.find(("places.row", n))
                .is_some_and(|r| r.selected() == Some(true) && r.label() == Some(name))
        })
    });
    cx.press("right");
    pick_place(cx, act);
}

/// Opens a repository picker by id and clicks the item matching `label`.
pub fn pick_repo(cx: &mut VisualTestContext, picker: &'static str, label: &str) {
    cx.click(picker);
    let items = |cx: &mut VisualTestContext| {
        ["menu.item", "repo"]
            .into_iter()
            .flat_map(|name| (0usize..16).map(move |i| (name, i)))
            .filter_map(|id| Some((id, cx.find(id)?.label()?.to_owned())))
            .collect::<Vec<_>>()
    };
    let find = |cx: &mut VisualTestContext| items(cx).into_iter().find(|(_, l)| l == label);
    // The repo list loads late on a busy runner, and a menu that closed meanwhile opens again.
    wait_until_or(
        cx,
        |cx| {
            let open = !items(cx).is_empty();
            if !open && cx.find(picker).is_some() {
                cx.click(picker);
            }
            open && find(cx).is_some()
        },
        |cx| {
            format!(
                "picker={picker:?}, target={label:?}, picker_label={:?}, items={:?}",
                cx.find(picker).and_then(|e| e.label().map(str::to_owned)),
                items(cx),
            )
        },
    );
    let (id, _) = find(cx).unwrap();
    cx.click(id);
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

/// `id` below `scope` in a fresh frame.
pub fn find_in(
    cx: &mut VisualTestContext,
    scope: impl Into<ElementId>,
    id: impl Into<ElementId>,
) -> Option<ElementSnapshot> {
    let (scope, id) = (scope.into(), id.into());
    cx.update(|w, cx| {
        w.render_frame(cx);
        let mut all = w.find_all(id).into_iter();
        all.find(|e| e.path().contains(&scope))
    })
}

/// The notice whose title has `words`.
pub fn notice(cx: &mut VisualTestContext, words: &str) -> Option<ElementId> {
    cx.activity(|a, _| {
        let told = a.notices.iter().find(|n| n.title.contains(words));
        told.map(|n| ("notice", n.id as usize).into())
    })
}

/// What is typed in the field `id`.
pub fn field_value(cx: &mut VisualTestContext, id: &str) -> Option<String> {
    let id = ElementId::from(id.to_string());
    cx.update(|w, cx| {
        w.render_frame(cx);
        w.find_all_by_role(Role::TextInput)
            .into_iter()
            .find(|e| e.path().contains(&id))
            .and_then(|e| e.value().map(String::from))
    })
}

pub fn reveal_setting(cx: &mut VisualTestContext, id: impl Into<ElementId>) {
    let bodies = ["settings.body", "sharing.body", "worktrees.body"];
    let body = bodies.into_iter().find(|body| cx.find(*body).is_some());
    reveal(cx, body.expect("a page of settings is open"), id);
}

/// Opens the page of the repository at `path` with its tab `tab` in sight.
pub fn open_repo_tab(cx: &mut VisualTestContext, path: &str, tab: &'static str) {
    cx.update(|w, cx| {
        detached_app::settings::close(cx);
        detached_app::repos::open_tab(path, tab, w, cx);
    });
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

pub fn assert_sharing_preview(cx: &mut VisualTestContext, expected: &str) {
    let content = cx.find("sharing.preview.content").unwrap();
    assert!(
        content.visible(),
        "The selected version's contents must be visible"
    );
    assert!(
        content
            .label()
            .is_some_and(|label| label.contains(expected)),
        "{content:?}"
    );
}

/// `wait_until` for what the OS's file events deliver, which a loaded machine can hold back.
#[track_caller]
pub fn wait_watched(cx: &mut VisualTestContext, done: impl FnMut(&mut VisualTestContext) -> bool) {
    wait_for(cx, Duration::from_secs(60), done, |_| String::new());
}

/// Closes the first terminal under the chat by its tab.
pub fn close_terminal(cx: &mut VisualTestContext) {
    cx.update(|w, cx| w.within("terminal.tabs").click("tab.close", cx));
}

/// Whether the round on the screen has ended.
pub fn round_over(cx: &mut VisualTestContext) -> bool {
    cx.find("council.live").is_some() && cx.find("council.rail").is_none()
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

/// The text of the line the diff marks as the current change; empty without one.
pub fn current_line(cx: &mut VisualTestContext) -> String {
    cx.update(|w, cx| {
        w.render_frame(cx);
        let Some(bar) = w.try_find("diff.current") else {
            return String::new();
        };
        let line = bar.path().iter().find_map(|id| match id {
            ElementId::NamedChild(at, side) => match &**at {
                ElementId::NamedInteger(name, n) if name == "line" => Some((*n, side.clone())),
                _ => None,
            },
            _ => None,
        });
        let Some((n, side)) = line else {
            return String::new();
        };
        let text = ElementId::NamedChild(ElementId::from(("text", n as usize)).into(), side);
        let text = w.try_find(text);
        text.and_then(|e| e.label().map(String::from))
            .unwrap_or_default()
    })
}

/// Whether the diff on the screen has the keyboard; None without a diff.
pub fn diff_focused(cx: &mut VisualTestContext) -> Option<bool> {
    let all = cx.update(|w, cx| {
        w.render_frame(cx);
        w.find_all_by_role(gpui_kit::Role::Document)
    });
    let is_diff = |id: Option<&ElementId>| matches!(id, Some(ElementId::NamedInteger(name, _)) if name == "diff");
    let diffs = all.iter().filter(|e| is_diff(e.path().last()));
    diffs.filter_map(|e| e.focused()).max()
}

/// The element of line `n` on `side` ("old" or "new") in a diff.
pub fn diff_line(side: &'static str, n: usize) -> ElementId {
    (ElementId::from(("text", n)), side).into()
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

/// Opens a plugin's tab, `plugin.tab`, behind the menu's More.
#[track_caller]
pub fn plugin_tab(cx: &mut VisualTestContext, tab: &str) {
    let row = SharedString::from(format!("page.plugin.{tab}"));
    if cx.find("menu.more").unwrap().label() == Some("More") {
        cx.click("menu.more");
    }
    wait_until(cx, |cx| cx.find(row.clone()).is_some());
    cx.click(row);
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

/// The lines of the open list of branches.
pub fn branches_offered(cx: &mut VisualTestContext) -> Vec<String> {
    (0usize..)
        .map_while(|n| label(cx, ("branch.pick.row", n)))
        .collect()
}

pub fn pick_branch(cx: &mut VisualTestContext, name: &str) {
    let row = |cx: &mut VisualTestContext| branches_offered(cx).iter().position(|b| b == name);
    wait_until(cx, |cx| row(cx).is_some());
    let n = row(cx).unwrap();
    cx.click(("branch.pick.row", n));
}

/// Clicks the cross of the tab `id` in a strip of the kit.
pub fn close_tab(cx: &mut VisualTestContext, id: impl Into<ElementId>) {
    let id = id.into();
    cx.update(|w, cx| {
        w.render_frame(cx);
        let cross = (0usize..99).map(|ix| ("close", ix));
        let cross = cross
            .into_iter()
            .find(|c| w.within(id.clone()).try_find(*c).is_some());
        // The mark of what is not saved is in its place until the pointer comes.
        w.hover(id.clone(), cx);
        w.render_frame(cx);
        w.within(id).click(cross.expect("the tab is drawn"), cx);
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

/// Shows a mission with its room in the panel.
pub fn enter_room(cx: &mut VisualTestContext, session: &str) {
    cx.update(|_, cx| {
        Workspace::global(cx).update(cx, |w, cx| w.switch_session(session, cx));
    });
    settle(cx);
    // A narrow window hides the list; the mission is on screen all the same.
    let row = format!("sessions.row.{session}");
    if cx.find(row.clone()).is_some() {
        cx.click(row);
    }
    settle(cx);
}

/// Presses a link of the chat on screen.
pub fn click_agent_link(cx: &mut VisualTestContext, label: &str) {
    let link = |cx: &mut VisualTestContext| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            texts(w)
                .into_iter()
                .find(|t| t.visible() && t.text() == label)
                .map(|t| t.bounds())
        })
    };
    wait_until(cx, |cx| link(cx).is_some());
    let b = link(cx).unwrap();
    let at = point(b.left() + px(3.), b.center().y);
    cx.simulate_click(at, Modifiers::none());
}
