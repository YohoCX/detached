//! The app for an agent to drive: `DRIVE=<dir> [REPOS=<n>] cargo test -p detached-app --test drive`
//! (`make drive`) seeds a sandbox with n repos (3), each with a diff, and the fake Claude, or with
//! nothing for `REPOS=0`, as a new user has it, opens the app over it in a headless window, and
//! answers one command per connection on `<dir>/sock` with one JSON line; shots go to `<dir>`.
//! `REAL=1` seeds data like a person's in their place (`real`).
//! `PLUGIN=<dir>` is installed and allowed, as the system's prompt cannot be answered here.
//! Without DRIVE it drives itself once, as the test.
//! macOS and Linux, on the main thread macOS's platform needs.

mod chat_shots;
mod common;
mod council_shots;
mod issues_shots;
mod mission_shots;
mod mr_shots;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod real;
mod shots;

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn main() {
    if std::env::var_os("SHOTS").is_some() {
        shots::main();
    } else {
        drive::main();
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn main() {
    shots::main();
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod drive {
    use std::fs::{self, Permissions};
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    use crate::{common, real};
    use detached_app::appearance::{self, Mode};
    use detached_core::api;
    use detached_core::git::testutil::Sandbox;
    use detached_core::plugins;
    use gpui_kit::base::Root;
    use gpui_kit::test::{ElementSnapshot, TestEventExt, TestQueryExt, TestWindowExt};
    use gpui_kit::{
        AnyWindowHandle, App, ElementId, HeadlessAppContext, InputEvent, Keystroke, MouseButton,
        PinchEvent, Pixels, ScrollDelta, ScrollEvent, Window, point, px, size,
    };
    use kit::frame::{Chrome, set_chrome};
    use serde_json::{Value, json};

    pub fn main() {
        let Some(dir) = std::env::var_os("DRIVE").map(PathBuf::from) else {
            return selftest();
        };
        let repos = std::env::var("REPOS").map_or(3, |n| n.parse().expect("REPOS is a count"));
        let sock = socket(&dir);
        let listener = listen(&dir, &sock);
        println!("ready {}", sock.display());
        serve(listener, &dir, &sock, repos);
    }

    /// `<dir>/sock`, or one in /tmp when that path is too long for a socket.
    fn socket(dir: &Path) -> PathBuf {
        let sock = dir.join("sock");
        if sock.as_os_str().len() < 104 {
            return sock;
        }
        PathBuf::from(format!("/tmp/detached-drive-{}.sock", std::process::id()))
    }

    fn listen(dir: &Path, sock: &Path) -> UnixListener {
        fs::create_dir_all(dir).unwrap();
        let _ = fs::remove_file(sock);
        let listener = UnixListener::bind(sock).expect("binds the socket");
        fs::set_permissions(sock, Permissions::from_mode(0o600)).unwrap();
        listener
    }

    /// Connections queue in `listener` until the app has loaded its repos.
    fn serve(listener: UnixListener, dir: &Path, sock: &Path, repos: usize) {
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                if tx.send(stream).is_err() {
                    break;
                }
            }
        });
        let sb = Sandbox::new();
        let forge = std::env::var_os("REAL").map(|_| real::seed(&sb));
        if forge.is_none() {
            seed(&sb, repos);
        }
        let (mut cx, window) = common::headless(&sb, |_| {});
        if forge.is_some() {
            cx.update(real::machines);
        }
        // As the app does, so edits in the repos show without a Fetch.
        cx.update(kernel::invalidate::watch);
        cx.update(detached_app::shell::start_waiting_alerts);
        if repos == 0 {
            cx.update(detached_app::today::welcome);
        }
        let mut d = Driver {
            cx,
            window,
            main: window,
            dir,
        };
        loop {
            let Ok(stream) = rx.try_recv() else {
                common::tick(&mut d.cx);
                continue;
            };
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let mut line = String::new();
            if BufReader::new(&stream).read_line(&mut line).is_err() {
                continue;
            }
            let line = line.trim_end_matches(['\r', '\n']);
            let reply = match d.run(line) {
                Ok(v) => json!({ "ok": v }),
                Err(e) => json!({ "error": e }),
            };
            let _ = writeln!(&stream, "{reply}");
            if line == "quit" {
                break;
            }
        }
        let _ = fs::remove_file(sock);
    }

    fn seed(sb: &Sandbox, repos: usize) {
        if repos == 0 {
            // No agent of the caller's is found.
            sb.state.env.write().unwrap().path = "/usr/bin:/bin".into();
            return;
        }
        let folder = sb.path("repos");
        fs::create_dir_all(&folder).unwrap();
        api::add_folder(&sb.state, None, folder.display().to_string()).unwrap();
        for i in 1..=repos {
            let repo = common::repo(sb, &format!("repo-{i}"));
            fs::write(repo.join("README.md"), "hello\nchanged\n").unwrap();
        }
        let main = folder.join("repo-1");
        let tree = sb.path("renewal");
        sb.git(
            &main,
            &[
                "worktree",
                "add",
                "-b",
                "feature/renewal",
                &tree.display().to_string(),
            ],
        );
        fs::write(tree.join("renewal.txt"), "Notes for the renewal.\n").unwrap();
        common::claude(sb, &detached_core::testutil::claude::fake());
        if let Some(dir) = std::env::var_os("PLUGIN") {
            let plugin = plugins::install(&sb.state, Path::new(&dir), &plugins::Scope::Global);
            let plugin = plugin.unwrap();
            plugins::accept(&sb.state, &plugin).unwrap();
            plugins::set_on(&sb.state, &plugin, true).unwrap();
        }
    }

    struct Driver<'a> {
        cx: HeadlessAppContext,
        window: AnyWindowHandle,
        main: AnyWindowHandle,
        dir: &'a Path,
    }

    impl Driver<'_> {
        /// Runs `f` on a fresh frame, then lets the app run until it is idle.
        fn with<R>(&mut self, f: impl FnOnce(&mut Window, &mut App) -> R) -> Result<R, String> {
            let r = self.cx.update_window(self.window, |_, w, cx| {
                w.simulate_next_frame(cx);
                w.render_frame(cx);
                f(w, cx)
            });
            self.cx.run_until_parked();
            r.map_err(|e| e.to_string())
        }

        fn run(&mut self, line: &str) -> Result<Value, String> {
            let (cmd, arg) = line.split_once(' ').unwrap_or((line, ""));
            match cmd {
                "shot" => {
                    let path = self.dir.join(format!("{arg}.png"));
                    let img = self.with(|w, _| w.render_to_image())?;
                    img.map_err(|e| e.to_string())?
                        .save(&path)
                        .map_err(|e| e.to_string())?;
                    Ok(json!(path))
                }
                "tree" => self.with(|w, _| {
                    w.elements()
                        .iter()
                        .filter(|e| e.visible())
                        .map(node)
                        .collect()
                }),
                "click" => {
                    let at = self.with(|w, _| find(w, arg))??.bounds().center();
                    self.with(|w, cx| {
                        w.pointer_move(at, None, cx);
                        w.pointer_down(at, MouseButton::Left, cx);
                        w.pointer_up(at, MouseButton::Left, cx);
                    })?;
                    Ok(Value::Null)
                }
                "drag" => {
                    let n: Vec<f32> = arg.split(' ').filter_map(|n| n.parse().ok()).collect();
                    let [x, y, to_x, to_y] = n[..] else {
                        return Err("drag <x> <y> <to x> <to y>".into());
                    };
                    let (from, to) = (point(px(x), px(y)), point(px(to_x), px(to_y)));
                    self.with(|w, cx| w.drag(from, to, cx))?;
                    Ok(Value::Null)
                }
                "type" => self.with(|w, cx| w.input(arg, cx)).map(|_| Value::Null),
                "key" => self.with(|w, cx| {
                    let keys: Vec<&str> = arg.split_whitespace().collect();
                    let os = cx.platform_info().os;
                    if let Some(k) = keys
                        .iter()
                        .find(|k| Keystroke::parse_with_os(k, os).is_err())
                    {
                        return Err(format!("not a key: {k}"));
                    }
                    keys.iter().for_each(|k| w.press(k, cx));
                    Ok(Value::Null)
                })?,
                "scroll" => {
                    let (id, dy) = arg.rsplit_once(' ').ok_or("scroll <id> <dy>")?;
                    let dy: f32 = dy.parse().map_err(|_| "dy is a number")?;
                    let at = self.with(|w, _| find(w, id))??.bounds().center();
                    self.with(|w, cx| {
                        w.pointer_move(at, None, cx);
                        let delta = ScrollDelta::Pixels(point(px(0.), px(-dy)));
                        let e = ScrollEvent {
                            position: at,
                            delta,
                            ..Default::default()
                        };
                        w.dispatch_event(e.to_platform_input(), cx);
                    })?;
                    Ok(Value::Null)
                }
                "pinch" => {
                    let (id, delta) = arg.rsplit_once(' ').ok_or("pinch <id> <delta>")?;
                    let delta = delta.parse().map_err(|_| "delta is a number")?;
                    let position = self.with(|w, _| find(w, id))??.bounds().center();
                    let e = PinchEvent {
                        position,
                        delta,
                        ..Default::default()
                    };
                    self.with(|w, cx| w.dispatch_event(e.to_platform_input(), cx))?;
                    Ok(Value::Null)
                }
                "wait" => {
                    let start = self.cx.background_executor().now();
                    while !self.with(|w, _| shown(w, arg))? {
                        if self.cx.background_executor().now() - start > Duration::from_secs(30) {
                            return Err(format!("{arg} did not show in 30 s"));
                        }
                        common::tick(&mut self.cx);
                    }
                    Ok(Value::Null)
                }
                "resize" => {
                    let n: Vec<f32> = arg
                        .split_whitespace()
                        .filter_map(|n| n.parse().ok())
                        .collect();
                    let [width, height] = n[..] else {
                        return Err("resize <w> <h>".into());
                    };
                    self.with(|w, cx| {
                        w.resize(size(px(width), px(height)));
                        w.bounds_changed(cx);
                    })?;
                    Ok(Value::Null)
                }
                "act" => self
                    .with(|w, cx| detached_app::actions::dispatch(w, cx, arg))
                    .map(|_| Value::Null),
                "hover" => {
                    let at = self.with(|w, _| find(w, arg))??.bounds().center();
                    self.with(|w, cx| w.pointer_move(at, None, cx))?;
                    for _ in 0..80 {
                        common::tick(&mut self.cx);
                    }
                    Ok(Value::Null)
                }
                "mode" => {
                    let mode = match arg {
                        "light" => Mode::Light,
                        "dark" => Mode::Dark,
                        _ => return Err("mode light|dark".into()),
                    };
                    self.with(|_, cx| appearance::set_mode(mode, cx))?;
                    Ok(Value::Null)
                }
                "frame" => {
                    let kind = match arg {
                        "macos" => Chrome::Mac,
                        "windows" => Chrome::Controls,
                        "bare" => Chrome::None,
                        _ => return Err("frame macos|windows|bare".into()),
                    };
                    self.with(|_, cx| set_chrome(Some(kind), cx))?;
                    Ok(Value::Null)
                }
                "window" => {
                    let mut all = self.cx.update(|cx| cx.windows()).into_iter();
                    let main = |w: &AnyWindowHandle| w.downcast::<Root>().is_some();
                    self.window = match (arg, arg.parse::<usize>()) {
                        ("main", _) => Some(self.main),
                        ("over", _) => all.find(|w| !main(w)),
                        (_, Ok(n @ 1..)) => all.filter(main).nth(n - 1),
                        _ => return Err("window main|<n>|over".into()),
                    }
                    .ok_or("there is no such window")?;
                    Ok(Value::Null)
                }
                "quit" => Ok(Value::Null),
                _ => Err(format!("unknown command: {cmd}")),
            }
        }
    }

    /// `name:3` for a numbered id.
    fn name(id: &ElementId) -> String {
        match id {
            ElementId::NamedInteger(n, i) => format!("{n}:{i}"),
            id => id.to_string(),
        }
    }

    fn parse(s: &str) -> ElementId {
        let numbered = s
            .rsplit_once(':')
            .and_then(|(n, i)| Some((n, i.parse().ok()?)));
        numbered.map_or_else(
            || ElementId::Name(s.to_string().into()),
            |(n, i)| ElementId::NamedInteger(n.to_string().into(), i),
        )
    }

    fn node(e: &ElementSnapshot) -> Value {
        let b = e.bounds();
        let bounds = [b.origin.x, b.origin.y, b.size.width, b.size.height].map(f32::from);
        json!({
            "id": e.path().last().map(name),
            "role": e.role().map(|r| format!("{r:?}")),
            "label": e.label(),
            "value": e.value(),
            "bounds": bounds,
        })
    }

    /// The one visible element `spec` names: an id, or `scope/…/id` with ids along its path.
    fn find(w: &Window, spec: &str) -> Result<ElementSnapshot, String> {
        let ids: Vec<ElementId> = spec.split('/').map(parse).collect();
        let (id, scope) = ids.split_last().ok_or("an element id")?;
        let mut hits: Vec<_> = (w.elements().into_iter())
            .filter(|e| e.visible() && e.path().last() == Some(id))
            .filter(|e| {
                let mut path = e.path().iter();
                scope.iter().all(|s| path.any(|p| p == s))
            })
            .collect();
        match hits.len() {
            1 => Ok(hits.remove(0)),
            0 => Err(format!("no visible {spec}")),
            n => {
                let named = |e: &ElementSnapshot| {
                    let ids = e.path().iter().filter(|id| {
                        matches!(id, ElementId::Name(_) | ElementId::NamedInteger(..))
                    });
                    ids.map(name).collect::<Vec<_>>().join("/")
                };
                let paths: Vec<_> = hits.iter().map(named).collect();
                Err(format!(
                    "{n} visible {spec}, name a scope: {}",
                    paths.join(", ")
                ))
            }
        }
    }

    /// Whether `arg` names a visible element, or a visible label or value holds it.
    fn shown(w: &Window, arg: &str) -> bool {
        find(w, arg).is_ok()
            || w.elements().iter().any(|e| {
                e.visible()
                    && [e.label(), e.value()]
                        .iter()
                        .flatten()
                        .any(|t| t.contains(arg))
            })
    }

    fn send(sock: &Path, cmd: &str) -> Value {
        let mut stream = UnixStream::connect(sock).unwrap();
        writeln!(stream, "{cmd}").unwrap();
        let mut reply = String::new();
        BufReader::new(stream).read_line(&mut reply).unwrap();
        serde_json::from_str(&reply).unwrap()
    }

    fn selftest() {
        let dir = tempfile::tempdir().unwrap();
        let sock = socket(dir.path());
        let listener = listen(dir.path(), &sock);
        let cmds = [
            "click today.changes",
            "tree",
            "click menu.new",
            "wait today",
            "type pong",
            "key enter",
            "wait said pong",
            "shot chat",
            "resize 800 600",
            "mode light",
            "shot resized",
            "click nothing.here",
            "quit",
        ];
        let client = thread::spawn({
            let sock = sock.clone();
            move || cmds.map(|c| send(&sock, c))
        });
        serve(listener, dir.path(), &sock, 1);
        let [
            enter,
            tree,
            menu,
            click,
            typed,
            key,
            wait,
            shot,
            resize,
            mode,
            resized,
            missing,
            quit,
        ] = client.join().unwrap();
        let ids = tree["ok"].as_array().expect("tree lists elements");
        assert!(ids.iter().any(|e| e["id"] == "pane.new"), "{tree}");
        for ok in [enter, menu, click, typed, key, wait, resize, mode, quit] {
            assert_eq!(ok, json!({ "ok": null }));
        }
        let png_size = |reply: &Value| {
            let bytes = fs::read(reply["ok"].as_str().expect("shot returns its path")).unwrap();
            assert!(bytes.len() >= 24);
            assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
            let w = u32::from_be_bytes(bytes[16..20].try_into().unwrap());
            let h = u32::from_be_bytes(bytes[20..24].try_into().unwrap());
            (w, h)
        };
        let (w, h) = png_size(&shot);
        assert!(w > 0 && h > 0);
        assert_eq!(png_size(&resized), (1600, 1200));
        assert_eq!(missing, json!({ "error": "no visible nothing.here" }));
        blocks_in_a_terminal_have_no_gaps();
    }

    fn blocks_in_a_terminal_have_no_gaps() {
        let (sb, dir) = (Sandbox::new(), tempfile::tempdir().unwrap());
        seed(&sb, 1);
        let (cx, window) = common::headless(&sb, |_| {});
        let mut d = Driver {
            cx,
            window,
            main: window,
            dir: dir.path(),
        };
        let blocks = "█".repeat(16);
        for line in [
            "key secondary-t",
            "wait terminal",
            r"type l=$(printf '\342\226\210%.0s' $(seq 16)); clear; echo $l; echo $l; echo $l; echo end-$((6*7))",
            "key enter",
            "wait end-42",
        ] {
            d.run(line).unwrap();
        }
        // The text system of the unit tests takes any bytes for a font, this one does not.
        let icons = include_bytes!("../fonts/SymbolsNerdFontMono-Regular.ttf").as_slice();
        let add = |cx: &mut App| cx.text_system().add_fonts(vec![icons.into()]);
        d.cx.update(add).unwrap();
        let picture = |w: &mut Window, _: &mut App| {
            let rows = w.elements().into_iter();
            let rows = rows.filter(|e| e.label() == Some(blocks.as_str()));
            let places: Vec<_> = rows.map(|e| e.bounds()).collect();
            (places, w.render_to_image().unwrap())
        };
        let (rows, image) = d.with(picture).unwrap();
        assert_eq!(rows.len(), 3);
        let pixel = |n: Pixels| (f32::from(n) * 2.) as u32;
        let (left, top) = (pixel(rows[0].left()), pixel(rows[0].top()));
        let color = image.get_pixel(left, top);
        for y in top..pixel(rows[2].bottom()) {
            for x in left..left + 200 {
                assert_eq!(image.get_pixel(x, y), color, "a gap at {x} {y}");
            }
        }
    }
}
