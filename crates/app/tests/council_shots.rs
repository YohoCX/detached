//! Pictures of Council: its rounds, a live run, a round's findings and a Fix, drawn by
//! `PAGES=council`.

use std::fs;
use std::path::Path;

use crate::common::{self, write};
use crate::shots::{save, shows, wait_until};

use detached_app::dock;
use detached_core::api;
use detached_core::council::marks;
use detached_core::git::testutil::Sandbox;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AnyWindowHandle, ElementId, HeadlessAppContext, px, size};
use kernel::doc::Doc;
use kernel::ui_state;
use kernel::workspace::Workspace;
use serde_json::json;

const DONE: &str = r#"{"action": "done", "args": {"nothing_found": false}}"#;
const ROUND: [&str; 2] = ["foundation-8-watcher", "03-after-fix-retry"];

struct Stand<'a> {
    cx: HeadlessAppContext,
    window: AnyWindowHandle,
    out: &'a Path,
}

impl Stand<'_> {
    fn settle(&mut self) {
        (0..40).for_each(|_| common::tick(&mut self.cx));
    }

    #[track_caller]
    fn click(&mut self, id: impl Into<ElementId> + Clone) {
        let window = self.window;
        wait_until(&mut self.cx, |cx| shows(cx, window, id.clone().into(), ""));
        self.cx
            .update_window(window, |_, w, cx| w.click(id, cx))
            .unwrap();
        self.settle();
    }

    #[track_caller]
    fn wait(&mut self, id: impl Into<ElementId>, text: &str) {
        let (window, id) = (self.window, id.into());
        wait_until(&mut self.cx, |cx| shows(cx, window, id.clone(), text));
    }

    /// The window as it is, wide and narrow.
    fn save(&mut self, name: &str) {
        for width in [1440, 900] {
            self.cx
                .update_window(self.window, |_, w, cx| {
                    w.resize(size(px(width as f32), px(900.)));
                    w.bounds_changed(cx);
                    w.refresh();
                })
                .unwrap();
            self.settle();
            let name = format!("council-{name}-{width}");
            save(&mut self.cx, self.window, self.out, &name);
        }
    }

    fn mode(&mut self, n: usize) {
        self.cx
            .update_window(self.window, |_, w, cx| {
                w.render_frame(cx);
                w.within("council.modes").click(("option", n), cx)
            })
            .unwrap();
        self.settle();
    }
}

fn seed(sb: &Sandbox) -> String {
    let repo = sb.path("repos/api");
    fs::create_dir_all(repo.join("crates/core/src")).unwrap();
    sb.git(&repo, &["init", "-qb", "main"]);
    let text = (1..=300)
        .map(|i| format!("let line_{i} = read({i});\n"))
        .collect::<String>();
    sb.commit(&repo, "crates/core/src/watch.rs", &text, "Watch the tree");
    sb.git(&repo, &["switch", "-qc", "watcher"]);
    let text = text.replace("read(228)", "read_or(228, 0)");
    sb.commit(&repo, "crates/core/src/watch.rs", &text, "Read or default");
    let archive = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../core/tests/fixtures/revmux")
        .join(ROUND.join("/"));
    let to = repo.join(".revmux/tasks").join(ROUND.join("/"));
    copy(&archive, &to);
    fs::create_dir_all(to.join("input")).unwrap();

    let finding = json!({"action": "report_finding", "args": {"severity": "major",
        "class": "correctness", "title": "A missing line reads as zero",
        "body": "`read_or` hides the failure: the caller cannot tell an **empty** line from a missing one.",
        "file": "crates/core/src/watch.rs", "line": 228, "quote": "read_or(228, 0)",
        "lenses": ["bugs"]}});
    let verdict = json!({"action": "report_verdict", "args": {"finding": "f1-1",
        "verdict": "confirmed", "quote": "read_or(228, 0)"}});
    let mode = |more: &str| {
        format!(
            "+++\ngraph = [\"find\", \"verify\"{more}\n[[seat]]\nrole = \"f1\"\nmodel = \"opus\"\n+++\nReview it.\n"
        )
    };
    let gate = ", \"gate\"]\nverifiers = [\"sonnet\"]\nblock = [\"critical\", \"major\"]";
    let dir = &sb.state.config_dir;
    write(
        &dir.join("modes"),
        [
            ("review.md", mode("]\nverifiers = [\"sonnet\"]")),
            ("recheck.md", mode(gate)),
        ],
    );
    let role = |script: String| format!("+++\nlenses = [\"bugs\"]\n+++\nfake: {script}\n");
    write(
        &dir.join("roles"),
        [
            ("f1.md", role(format!("act {finding};act {DONE}"))),
            ("verifier.md", role(format!("act {verdict};act {DONE}"))),
        ],
    );
    let mark = marks::Mark {
        name: repo.display().to_string(),
        ..marks::Mark::default()
    };
    marks::change(&sb.state, |p| p.repos.push(mark.clone())).unwrap();
    repo.display().to_string()
}

fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for e in fs::read_dir(from).unwrap().flatten() {
        match e.path().is_dir() {
            true => copy(&e.path(), &to.join(e.file_name())),
            false => drop(fs::copy(e.path(), to.join(e.file_name())).unwrap()),
        }
    }
}

pub fn draw(out: &Path) {
    let sb = Sandbox::new();
    fs::create_dir_all(sb.path("repos")).unwrap();
    api::add_folder(&sb.state, None, sb.path("repos").display().to_string()).unwrap();
    let repo = seed(&sb);
    common::claude(&sb, &detached_core::testutil::claude::fake());
    let (cx, window) = common::headless(&sb, |cx| {
        if let Ok(mode) = std::env::var("MODE") {
            ui_state::set("theme.mode", mode, cx);
        }
    });
    let mut s = Stand { cx, window, out };
    s.cx.update(|cx| {
        Workspace::global(cx).update(cx, |w, cx| w.set_current(Some(repo.clone()), cx))
    });
    s.cx.update_window(window, |_, w, cx| dock::open("council", w, cx))
        .unwrap();
    s.wait("council.new", "");
    s.settle();
    s.save("list");
    s.click("council.new");
    s.save("form");
    s.click("council.form.start");
    s.wait("council.live", "");
    s.save("live");
    s.wait("council.ended", "");
    s.click("council.finding.f1-1");
    s.save("found");
    s.mode(1);
    s.save("times");
    s.mode(2);
    s.save("graph");
    s.mode(0);
    s.click("council.fix");
    s.save("brief");

    let [task, round] = ROUND.map(str::to_owned);
    let doc = Doc::Council { repo, task, round };
    s.cx.update(|cx| Workspace::global(cx).update(cx, |w, cx| w.show(doc, cx)));
    s.wait("council.finding.bugs+impl-2", "");
    s.save("round");
    s.click("council.finding.bugs+impl-2");
    s.save("finding");
    s.mode(2);
    s.save("flow");
    s.mode(1);
    s.save("timeline");
    s.click("council.more");
    s.save("more");
    s.click("council.more.stats");
    s.save("stats");
}
