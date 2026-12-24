//! A file its plugin gives as cards: with no environment, with one, with a popover open, narrow.

use std::path::Path;

use detached_core::git::testutil::Sandbox;
use detached_core::plugins::{self, Scope};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AnyWindowHandle, HeadlessAppContext};
use kernel::doc::Location;

use super::{common, save, shows, wait_until, widen};

const FLOW: &str = "form
run Get a token
# Every other step needs it. Sent as a form.
POST {{host}}/oauth/token
client_id: {{client_id}}
client_secret: {{client_secret}}
scope: orders:read orders:write
sets auth
run Create the import
# The file goes up first, then the import starts.
PUT {{host}}/v2/shops/{{shop}}/imports
Authorization: Bearer {{auth}}
code json
{
  \"source\": \"catalog\",
  \"dry_run\": true,
  \"currency\": \"EUR\",
  \"rows\": [
    { \"sku\": \"A-100\", \"price\": 1290 },
    { \"sku\": \"A-101\", \"price\": 990 },
    { \"sku\": \"A-102\", \"price\": 450 }
  ],
  \"notify\": true
}
end
sets import
run Read the import
GET {{host}}/v2/imports/{{import}}
Authorization: Bearer {{auth}}
run Drop the import
DELETE {{host}}/v2/imports/{{import}}
Authorization: Bearer {{auth}}
";

pub fn seed(sb: &Sandbox, repo: &str) {
    let repo = Path::new(repo);
    std::fs::write(repo.join("imports.demo"), FLOW).unwrap();
    let env = r#"{"dev": {"host": "https://api.dev.test", "client_id": "orders"}}"#;
    std::fs::write(repo.join("http-client.env.json"), env).unwrap();
    let bin = sb.path("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::copy(
        detached_core::testutil::fake_files(),
        bin.join("fake-files"),
    )
    .unwrap();
    let path = &mut sb.state.env.write().unwrap().path;
    *path = format!("{}:{path}", bin.display());
    let dir = sb.path("demo");
    std::fs::create_dir(&dir).unwrap();
    let manifest = "detached = 3\nid = \"demo\"\nname = \"Demo\"\n\
                    [[files]]\nextensions = [\"demo\"]\nrun = [\"fake-files\"]\n";
    std::fs::write(dir.join("plugin.toml"), manifest).unwrap();
    let plugin = plugins::install(&sb.state, &dir, &Scope::Global).unwrap();
    plugins::accept(&sb.state, &plugin).unwrap();
    plugins::set_on(&sb.state, &plugin, true).unwrap();
}

pub fn draw(cx: &mut HeadlessAppContext, window: AnyWindowHandle, out: &Path, repo: &str) {
    let loc = Location {
        repo: repo.into(),
        rev: None,
        path: "imports.demo".into(),
        line: None,
        doc: None,
    };
    let click = |cx: &mut HeadlessAppContext, id: &'static str| {
        cx.update_window(window, |_, w, cx| w.click(id, cx))
            .unwrap();
        (0..20).for_each(|_| common::tick(cx));
    };
    widen(cx, window, 1600.);
    cx.update(|cx| detached_app::files::open(cx, loc));
    wait_until(cx, |cx| shows(cx, window, "plugin.form.needs".into(), ""));
    save(cx, window, out, "form-first");
    click(cx, "plugin.form.env");
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.within(("menu", 0usize)).click(("option", 0usize), cx);
    })
    .unwrap();
    wait_until(cx, |cx| {
        shows(cx, window, "plugin.chip.2.0".into(), "https://api.dev.test")
    });
    save(cx, window, out, "form");
    click(cx, "plugin.send.9");
    save(cx, window, out, "form-ask");
    for text in ["hunter2", "berlin-1"] {
        cx.update_window(window, |_, w, cx| w.input(text, cx))
            .unwrap();
        (0..20).for_each(|_| common::tick(cx));
        cx.update_window(window, |_, w, cx| w.press("enter", cx))
            .unwrap();
        (0..20).for_each(|_| common::tick(cx));
    }
    wait_until(cx, |cx| shows(cx, window, "plugin.last.9".into(), ""));
    save(cx, window, out, "form-sent");
    widen(cx, window, 900.);
    save(cx, window, out, "form-narrow");
}
