//! Pictures of the window over a seeded sandbox, for a look by eye:
//! `SHOTS=<dir> cargo test -p detached-app --test drive` writes `main.png` (a diff), `notices.png`,
//! `chat.png`, `history.png` with its parts, the panel's tools (`PAGES=mission`), a mission's chat (`PAGES=mission-chat`), a plugin's tabs (`PAGES=plugin`), a file as cards (`PAGES=form`), Council (`PAGES=council`), the issues (`PAGES=issues`), a machine that is away (`PAGES=away`), the chooser of workspaces (`PAGES=places`) and each Settings page as `<dir>/<page id>.png` (Chat's as `chat-settings.png`), and
//! `<id>-end.png` scrolled down when the page is taller; `PAGES=main,skills` draws only those ids,
//! `MODE=light|dark` in that mode, `THEME=<name>` in that theme.
//! macOS only, on the main thread its platform needs (shares the `drive` test binary).

mod form;
mod history;
mod plugins;

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use crate::common;

use detached_app::files::{self, DiffDoc, Side};
use detached_app::{pages, remote, repos, settings};
use detached_core::api;
use detached_core::error::Error;
use detached_core::git::files::TreeSettings;
use detached_core::git::testutil::Sandbox;
use detached_core::git::worktree::RECIPE;
use detached_core::store::{Files, Kind, RepoStore};
use detached_core::types::{AccountInput, Provider};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AnyWindowHandle, ElementId, HeadlessAppContext, ScrollDelta, point, px, size};
use kernel::activity::{Activity, Level, Notice};
use kernel::remote::{LinkState, Remote};
use kernel::ui_state;
use kernel::workspace::Workspace;

/// Each page's id, and what shows once it has loaded: an element, and a text its label holds.
const PAGES: [(&str, &str, &str); 19] = [
    ("accounts", "accounts.row", ""),
    ("appearance", "settings.textSize", ""),
    ("keymap", "keymap.app.settings", ""),
    ("updates", "settings.update.state", ""),
    ("agents", "agents.claude.state", "2.1.400"),
    ("chat", "chat.defaults.works.row", ""),
    ("remote", "network.access", ""),
    ("alerts", "settings.alert", ""),
    ("asks", "settings.asks", ""),
    ("usage", "limits.workers.row", ""),
    ("workspace", "settings.workspace.new", ""),
    ("plugins", "settings.plugins", ""),
    ("catalog", "plugins.catalog.browse", ""),
    ("env", "env.profile.dev", ""),
    ("files", "files.hidden.remove.0", ""),
    ("repository", "settings.repo.knowledge", ""),
    ("sharing", "sharing.local", ""),
    ("repositories", "repos.default.trust", ""),
    ("worktrees", "worktrees.recipe", "Recipe:"),
];

const LIB: &str = "/// Adds two counts.\npub fn add(a: u32, b: u32) -> u32 {\n    a + b\n}\n\n\
                   #[test]\nfn adds() {\n    assert_eq!(add(2, 2), 4);\n}\n";

fn skill(dir: &Path, description: &str) {
    std::fs::create_dir_all(dir).unwrap();
    let text = format!("---\ndescription: {description}\n---\n");
    std::fs::write(dir.join("SKILL.md"), text).unwrap();
}

fn seed(sb: &Sandbox, history: bool) -> String {
    let r = sb.path("repos/storefront");
    std::fs::create_dir_all(&r).unwrap();
    sb.git(&r, &["init", "-q"]);
    sb.commit(&r, "README.md", "hello\n", "initial");
    sb.commit(&r, "lib.rs", LIB, "lib");
    std::fs::write(
        r.join("lib.rs"),
        LIB.replace("a + b", "a.saturating_add(b)"),
    )
    .unwrap();
    skill(
        &r.join(".claude/skills/review-pr"),
        "Reviews the open pull request against the team's checklist. Use when asked to review, \
         to check a diff before merge, or to look for regressions in a branch.",
    );
    skill(
        &r.join(".claude/skills/release-notes"),
        "Writes release notes from the commits since the last tag.",
    );
    skill(
        &sb.path("home/.agents/skills/lint"),
        "Runs the linters and fixes what they report.",
    );
    let store = RepoStore::open(&sb.state, &r).unwrap();
    let files = |t: &str| -> Files { [(Default::default(), t.as_bytes().to_vec())].into() };
    store
        .write(&sb.state, Kind::Skills, "lint", &files("local lint"))
        .unwrap();
    store
        .write(&sb.state, Kind::Roles, "reviewer.md", &files("review"))
        .unwrap();
    let recipe = files("copies = [\".env\"]\n");
    store
        .write(&sb.state, Kind::Recipes, RECIPE, &recipe)
        .unwrap();
    let claude = common::claude(sb, &detached_core::testutil::claude::fake());
    if history {
        history::seed(sb, &claude);
    }
    let input = AccountInput {
        id: None,
        provider: Provider::GitlabSelfHosted,
        base_url: "https://gitlab.example.com".into(),
        username: "tester".into(),
        label: "Work GitLab".into(),
        token: Some("token".into()),
    };
    api::save_account(&sb.state, input).unwrap();
    let files = TreeSettings {
        hidden: vec![".claude".into(), "*.log".into()],
        ..TreeSettings::default()
    };
    sb.state.set_block("files", files).unwrap();
    let env: BTreeMap<String, Vec<String>> =
        [("dev".into(), vec!["API_TOKEN".into(), "PORT".into()])].into();
    sb.state
        .set_block(detached_core::secrets::BLOCK, env)
        .unwrap();
    r.display().to_string()
}

fn seed_docs(sb: &Sandbox, repo: &str) {
    let r = Path::new(repo);
    let src = "---\ncovers:\n  - src\n---\n# Watcher\n\n## Purpose\nSees changes.\n\n## Flow\n\
               Debounced in `src/w.rs:3`.\n";
    let index = "- docs/watcher.md — watcher — read when the watcher misses events.\n";
    for (path, text) in [
        ("docs/INDEX.md", index),
        ("docs/watcher.md", src),
        ("src/w.rs", "1\n2\n3\n"),
        ("docs/plans/0.4.0.md", "# Release 0.4.0\n\n## Steps\nOne.\n"),
        (
            "docs/decisions/2026-01-14-store.md",
            "# One store for a repository\n",
        ),
        (
            "docs/decisions/2026-02-01-remote.md",
            "# The host keeps the chats\n",
        ),
        ("docs/KEYMAP.md", "# Keymap\n\n## Pages\n"),
        ("src/w.rs", "1\n2\n3\n4\n"),
    ] {
        std::fs::create_dir_all(r.join(path).parent().unwrap()).unwrap();
        sb.commit(r, path, text, &format!("Write {path}"));
    }
}

/// Runs the app until `done` holds; panics after 30 s.
#[track_caller]
pub fn wait_until(
    cx: &mut HeadlessAppContext,
    mut done: impl FnMut(&mut HeadlessAppContext) -> bool,
) {
    let start = cx.background_executor().now();
    while !done(cx) {
        let waited = cx.background_executor().now() - start;
        assert!(waited < Duration::from_secs(30), "wait_until timed out");
        common::tick(cx);
    }
}

pub fn save(cx: &mut HeadlessAppContext, window: AnyWindowHandle, out: &Path, name: &str) {
    let img = cx.capture_screenshot(window).unwrap();
    img.save(out.join(format!("{name}.png"))).unwrap();
}

/// Draws the window `width` wide, and lets it settle.
fn widen(cx: &mut HeadlessAppContext, window: AnyWindowHandle, width: f32) {
    cx.update_window(window, |_, w, cx| {
        w.resize(size(px(width), px(900.)));
        w.bounds_changed(cx);
        w.refresh();
    })
    .unwrap();
    (0..20).for_each(|_| common::tick(cx));
}

/// Whether the element `id` is drawn with `text` in its label.
pub fn shows(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    id: ElementId,
    text: &str,
) -> bool {
    let label = cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        let e = w.try_find(id)?;
        Some(e.label().unwrap_or_default().to_string())
    });
    label.ok().flatten().is_some_and(|l| l.contains(text))
}

/// A machine that does not answer: the band while it is tried, the page once it is given up.
fn away(cx: &mut HeadlessAppContext, window: AnyWindowHandle, out: &Path) {
    let gone = || std::future::ready(Err(Error::Other("no answer".into())));
    let machine = cx.update(|cx| {
        let machine = Remote::connect("home".into(), "ws".into(), gone, cx);
        remote::register_host("Home".into(), machine.clone(), cx);
        remote::switch_to_host(machine.clone(), cx);
        machine
    });
    let band = "shell.linkBanner";
    wait_until(cx, |cx| shows(cx, window, band.into(), "Connecting"));
    save(cx, window, out, "away-band");
    cx.background_executor()
        .advance_clock(Duration::from_secs(30));
    wait_until(cx, |cx| shows(cx, window, "shell.hostDown".into(), ""));
    save(cx, window, out, "away");
    cx.update(|cx| {
        remote::set_browse_cached("home", true, cx);
        assert_eq!(machine.read(cx).state(), &LinkState::Down);
    });
    wait_until(cx, |cx| shows(cx, window, band.into(), "unreachable"));
    save(cx, window, out, "away-saved");
    cx.update(remote::switch_to_local);
}

/// The chooser of workspaces over this machine and one that is away.
fn places(cx: &mut HeadlessAppContext, window: AnyWindowHandle, out: &Path) {
    let gone = || std::future::ready(Err(Error::Other("no answer".into())));
    cx.update(|cx| {
        let machine = Remote::connect("studio".into(), "ws".into(), gone, cx);
        remote::register_host("Studio".into(), machine, cx);
    });
    cx.background_executor()
        .advance_clock(Duration::from_secs(30));
    cx.update_window(window, |_, w, cx| w.press("secondary-o", cx))
        .unwrap();
    wait_until(cx, |cx| shows(cx, window, "places".into(), ""));
    save(cx, window, out, "places");
    cx.update_window(window, |_, w, cx| w.press("escape", cx))
        .unwrap();
}

pub fn main() {
    let Some(out) = std::env::var_os("SHOTS").filter(|_| cfg!(target_os = "macos")) else {
        return;
    };
    let out = std::path::PathBuf::from(out);
    std::fs::create_dir_all(&out).unwrap();
    let sb = Sandbox::new();
    let folder = sb.path("repos");
    std::fs::create_dir(&folder).unwrap();
    api::add_folder(&sb.state, None, folder.display().to_string()).unwrap();
    let only = std::env::var("PAGES").ok();
    let wanted = |page: &str| {
        only.as_ref()
            .is_none_or(|o| o.split(',').any(|p| p == page))
    };
    for name in ["Work", "Open source"] {
        api::save_workspace(&sb.state, name.into(), None).unwrap();
    }
    let repo = seed(&sb, wanted("history"));
    if wanted("plugin") {
        plugins::seed(&sb);
    }
    if wanted("form") {
        form::seed(&sb, &repo);
    }
    if wanted("docs") {
        seed_docs(&sb, &repo);
    }
    let (mut cx, window) = common::headless(&sb, |cx| {
        if let Ok(mode) = std::env::var("MODE") {
            ui_state::set("theme.mode", mode, cx);
        }
        if let Ok(name) = std::env::var("THEME") {
            ui_state::set("theme.name", name, cx);
        }
        if let Ok(ground) = std::env::var("GROUND") {
            ui_state::set("ground.kind", ground, cx);
        }
    });
    let r = repo.clone();
    cx.update(|cx| Workspace::global(cx).update(cx, |w, cx| w.set_current(Some(r), cx)));
    if wanted("main") {
        let doc = DiffDoc {
            repo: repo.clone(),
            path: "lib.rs".into(),
            orig_path: None,
            left: Side::Head,
            right: Side::Worktree,
        };
        cx.update(|cx| files::show_diff(cx, doc, false));
        wait_until(&mut cx, |cx| shows(cx, window, "diff.current".into(), ""));
        save(&mut cx, window, &out, "main");
    }
    if wanted("mission") {
        crate::mission_shots::draw(&out);
    }
    if wanted("mission-chat") {
        crate::chat_shots::draw(&out);
    }
    if wanted("council") {
        crate::council_shots::draw(&out);
    }
    if wanted("issues") {
        crate::issues_shots::draw(&out);
    }
    if wanted("mr") {
        crate::mr_shots::draw(&out);
    }
    if wanted("notices") {
        let notices = [
            (Level::Info, "Fetched 3 of 3 repositories", None),
            (
                Level::Warn,
                "Fetch all: 1 not updated",
                Some("api: diverged"),
            ),
            (
                Level::Error,
                "Pull failed",
                Some("fatal: couldn't find remote ref main"),
            ),
        ];
        let ids: Vec<u64> = cx.update(|cx| {
            let a = Activity::global(cx);
            let notify = |(level, title, body): (Level, &str, Option<&str>)| {
                let n = Notice {
                    level,
                    title: title.into(),
                    body: body.map(Into::into),
                    ..Notice::default()
                };
                a.update(cx, |a, cx| a.notify(n, cx))
            };
            notices.into_iter().map(notify).collect()
        });
        common::tick(&mut cx);
        save(&mut cx, window, &out, "notices");
        cx.update(|cx| {
            let a = Activity::global(cx);
            ids.into_iter()
                .for_each(|id| a.update(cx, |a, cx| a.dismiss(id, cx)));
        });
    }
    if wanted("chat") {
        let turn = |cx: &mut HeadlessAppContext, prompt: &str, done: &str| {
            cx.update_window(window, |_, w, cx| {
                w.input(prompt, cx);
                w.press("enter", cx);
            })
            .unwrap();
            wait_until(cx, |cx| {
                (0usize..20).any(|i| shows(cx, window, ("chat.item", i).into(), done))
            });
            // A busy chat drops the next Enter.
            wait_until(cx, |cx| !shows(cx, window, "chat.stop".into(), ""));
        };
        cx.update_window(window, |_, w, cx| {
            detached_app::actions::dispatch(w, cx, "agent.chat")
        })
        .unwrap();
        turn(&mut cx, "tools", "Done in");
        let say = "say Done: `add` now saturates, and **the test** still passes.";
        turn(&mut cx, say, "still passes");
        save(&mut cx, window, &out, "chat");
    }
    if wanted("history") {
        history::draw(&mut cx, window, &out);
    }
    for (name, page, ready) in [
        ("machines", pages::MACHINES, "machine.row"),
        ("first", pages::FIRST, "first.start"),
        ("ports", pages::PORTS, "ports.detail"),
        ("docs", pages::DOCS, "docs.doc.docs/watcher.md"),
    ] {
        if wanted(name) {
            cx.update_window(window, |_, w, cx| pages::open(page, w, cx))
                .unwrap();
            wait_until(&mut cx, |cx| shows(cx, window, ready.into(), ""));
            if name == "docs" {
                cx.update_window(window, |_, w, cx| w.click(ready, cx))
                    .unwrap();
            }
            for width in [800., 1400.] {
                widen(&mut cx, window, width);
                save(&mut cx, window, &out, &format!("{name}-{width}"));
            }
        }
    }
    if wanted("places") {
        places(&mut cx, window, &out);
    }
    if wanted("away") {
        away(&mut cx, window, &out);
    }
    if wanted("plugin") {
        plugins::draw(&mut cx, window, &out, &repo);
    }
    if wanted("form") {
        form::draw(&mut cx, window, &out, &repo);
    }
    for (page, ready, text) in PAGES {
        if !wanted(page) {
            continue;
        }
        let body = match page {
            "sharing" => "sharing.body",
            "worktrees" => "worktrees.body",
            "repository" => "repository.settings",
            _ => "settings.body",
        };
        cx.update_window(window, |_, w, cx| match body {
            "settings.body" => settings::open(cx, page),
            _ => {
                settings::close(cx);
                let tab = if page == "repository" {
                    "settings"
                } else {
                    page
                };
                repos::open_tab(&repo, tab, w, cx);
            }
        })
        .unwrap();
        let id = match page {
            "accounts" => ElementId::from((ready, 0usize)),
            _ => ElementId::from(ready),
        };
        wait_until(&mut cx, |cx| shows(cx, window, id.clone(), text));
        // Themes and backgrounds in the tiles are drawn once a frame has asked for them.
        for _ in 0..20 {
            common::tick(&mut cx);
        }
        let img = cx.capture_screenshot(window).unwrap();
        // The chat transcript's shot has the plain name.
        let page = if page == "chat" {
            "chat-settings"
        } else {
            page
        };
        img.save(out.join(format!("{page}.png"))).unwrap();
        let down = ScrollDelta::Pixels(point(px(0.), px(-2000.)));
        cx.update_window(window, |_, w, cx| {
            w.scroll(body, down, cx);
            w.render_frame(cx);
        })
        .unwrap();
        let end = cx.capture_screenshot(window).unwrap();
        if end != img {
            end.save(out.join(format!("{page}-end.png"))).unwrap();
        }
    }
}
