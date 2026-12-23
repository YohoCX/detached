//! A plugin's tab, its log and a document from a plugin, wide and narrow.

use std::path::Path;

use detached_core::git::testutil::Sandbox;
use detached_core::plugins::{self, Scope};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AnyWindowHandle, HeadlessAppContext};
use kernel::doc::Doc;
use kernel::workspace::Workspace;
use serde_json::json;

use super::{common, save, shows, wait_until, widen};

pub fn seed(sb: &Sandbox) {
    let rows: Vec<_> = (1..=40)
        .map(|n| {
            let owner = if n % 2 == 0 { "alice" } else { "bob" };
            json!({
                "id": n,
                "name": format!("Payments answer slowly {n}"),
                "owner": owner,
                "notes": "# What happened\n\nThe queue grew to **900** jobs.\n\n- the pool was full\n- no retry was made",
                "link": "https://example.com/alerts",
            })
        })
        .collect();
    let list = sb.path("alerts.json");
    std::fs::write(&list, serde_json::to_string(&rows).unwrap()).unwrap();
    let bin = sb.path("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::copy(detached_core::testutil::fake_mcp(), bin.join("fake-mcp")).unwrap();
    let env = &mut sb.state.env.write().unwrap().path;
    *env = format!("{}:{env}", bin.display());
    let dir = sb.path("ops");
    std::fs::create_dir(&dir).unwrap();
    let manifest = format!(
        r#"detached = 2
id = "ops"
name = "Operations"

[docs]
run = ["fake-mcp", "--reject-init"]

[[tabs]]
id = "alerts"
title = "Alerts"
source = ["cat", {list:?}]
columns = [["name", "Alert"], ["owner", "Owner"]]
detail = "notes"
url = "link"

[[tabs.actions]]
id = "close"
title = "Close"
run = ["true"]
confirm = "Close it?"
"#
    );
    std::fs::write(dir.join("plugin.toml"), manifest).unwrap();
    let plugin = plugins::install(&sb.state, &dir, &Scope::Global).unwrap();
    plugins::accept(&sb.state, &plugin).unwrap();
    plugins::set_on(&sb.state, &plugin, true).unwrap();
}

pub fn draw(cx: &mut HeadlessAppContext, window: AnyWindowHandle, out: &Path, repo: &str) {
    let workspace = cx.update(|cx| Workspace::get(cx).scope().id().workspace.clone());
    let tab = |tab: &str| Doc::Plugin {
        workspace: workspace.clone(),
        plugin: "ops".into(),
        tab: tab.into(),
        cwd: repo.into(),
    };
    let doc = Doc::ExternalDoc {
        workspace: workspace.clone(),
        provider: "ops".into(),
        id: "doc_rate_limit".into(),
        title: "API Rate Limits".into(),
    };
    let docs = [
        ("plugin", tab("alerts"), "plugin.row.0"),
        ("plugin-doc", doc, "ext_doc.body"),
        ("plugin-log", tab("__log_global"), "plugin.log"),
    ];
    for width in [1600., 800.] {
        widen(cx, window, width);
        for (name, doc, ready) in &docs {
            cx.update(|cx| Workspace::global(cx).update(cx, |w, cx| w.show(doc.clone(), cx)));
            wait_until(cx, |cx| shows(cx, window, (*ready).into(), ""));
            if *name == "plugin" {
                cx.update_window(window, |_, w, cx| w.click("plugin.row.2", cx))
                    .unwrap();
            }
            for _ in 0..20 {
                common::tick(cx);
            }
            save(cx, window, out, &format!("{name}-{width}"));
        }
    }
}
