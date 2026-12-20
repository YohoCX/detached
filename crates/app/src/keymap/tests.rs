use std::cell::RefCell;

use detached_core::settings::TerminalKeys;
use gpui_kit::component::input::{Editor, EditorState};
use gpui_kit::{
    AppContext, Context, Entity, FocusHandle, InteractiveElement, IntoElement, KeybindingKeystroke,
    OperatingSystem, ParentElement, Render, TestAppContext, VisualTestContext, Window, div,
    prelude::FluentBuilder,
};

use super::chord::{format_recorded, matches_chord};
use super::terminal::{reaches_terminal, terminal_key_for, toggle_terminal_keys};
use super::*;

fn keys(s: &str) -> Keys {
    match parse(s, true) {
        Some(Chord::Keys(k)) => k,
        c => panic!("{s}: {c:?}"),
    }
}

#[test]
fn parses_modifiers_and_keys() {
    let o = Keys {
        meta: true,
        shift: true,
        key: "o".into(),
        label: "O".into(),
        ..Keys::default()
    };
    assert_eq!(parse("Cmd+Shift+O", true), Some(Chord::Keys(o)));
    assert_eq!(keys("Ctrl+V").keystroke(), "ctrl-v");
    assert_eq!(keys("F7").keystroke(), "f7");
    assert_eq!(keys("Shift+F7").keystroke(), "shift-f7");
    assert_eq!(keys("Cmd+[").keystroke(), "cmd-[");
    assert_eq!(keys("Cmd+]").keystroke(), "cmd-]");
    assert_eq!(keys("cmd+alt+z").keystroke(), "alt-cmd-z");
    assert_eq!(keys("Cmd+1").keystroke(), "cmd-1");
    assert_eq!(keys("Cmd++").keystroke(), "cmd-+");
    assert_eq!(keys("Cmd+Esc").keystroke(), "cmd-escape");
    assert_eq!(parse("Double Shift", true), Some(Chord::DoubleShift));
    assert_eq!(parse(" double  SHIFT ", true), Some(Chord::DoubleShift));
}

#[test]
fn rejects_invalid_chords() {
    for s in [
        "",
        "Cmd+",
        "Hyper+X",
        "Cmd+Shift",
        "F25",
        "Cmd+Foo",
        "Cmd+é",
    ] {
        assert_eq!(parse(s, true), None, "{s}");
    }
}

#[test]
fn formats_with_macos_symbols() {
    let f = |s| format(&parse(s, true).unwrap(), true);
    assert_eq!(f("Cmd+Shift+O"), "⇧⌘O");
    assert_eq!(f("Ctrl+V"), "⌃V");
    assert_eq!(f("Cmd+["), "⌘[");
    assert_eq!(f("Double Shift"), "⇧⇧");
}

#[test]
fn reads_cmd_as_ctrl_on_windows_and_linux() {
    let c = parse("Cmd+Shift+O", false).unwrap();
    let Chord::Keys(k) = &c else { panic!() };
    assert!(k.ctrl && !k.meta && k.shift);
    assert_eq!(format(&c, false), "Ctrl+Shift+O");
    assert_eq!(
        format(&parse("Meta+Alt+[", false).unwrap(), false),
        "Alt+Super+["
    );
    assert_eq!(
        format(&parse("Super+Alt+[", false).unwrap(), false),
        "Alt+Super+["
    );
    assert_eq!(format(&Chord::DoubleShift, false), "Shift Shift");
}

/// GPUI matches the typed key, which on a non-Latin layout is its Latin equivalent.
fn matches(chord: &str, key: &str, key_char: Option<&str>, m: Modifiers) -> bool {
    let target = Keystroke::parse_with_os(&keys(chord).keystroke(), OperatingSystem::Mac).unwrap();
    let typed = Keystroke {
        modifiers: m,
        key: key.into(),
        key_char: key_char.map(Into::into),
    };
    typed.should_match(&KeybindingKeystroke::from_keystroke(target))
}

fn cmd() -> Modifiers {
    Modifiers::command()
}

#[test]
fn matches_other_layouts_by_their_latin_key() {
    assert!(matches("Cmd+[", "[", None, cmd()));
    assert!(matches("Cmd+[", "[", Some("х"), cmd()));
    assert!(matches(
        "Cmd+Shift+O",
        "o",
        Some("Щ"),
        Modifiers {
            shift: true,
            ..cmd()
        }
    ));
    assert!(!matches("Cmd+E", "r", None, cmd()));
}

#[test]
fn requires_exact_modifiers() {
    let shift = Modifiers::shift();
    assert!(matches("F7", "f7", None, Modifiers::none()));
    assert!(!matches("F7", "f7", None, shift));
    assert!(matches("Shift+F7", "f7", None, shift));
    assert!(!matches("Cmd+Shift+O", "o", None, cmd()));
    assert!(!matches("Ctrl+V", "v", None, cmd()));
}

#[test]
fn binds_every_default_to_an_action_and_keeps_reserved_chords_free() {
    for mac in [true, false] {
        let b = bindings(&BTreeMap::new(), mac);
        for (id, _) in defaults(mac) {
            assert!(actions::find(id).is_some(), "{id}");
            assert!(b.iter().any(|(i, _)| *i == id), "{id}");
        }
        for (id, s) in RESERVED {
            assert!(actions::find(id).is_none(), "{id}");
            assert!(defaults(mac).all(|(_, d)| d != *s), "{s}");
        }
        assert!(
            b.iter().all(|(i, _)| *i != "remote.connect"),
            "remote.connect must be unbound"
        );
    }
    let first = |id: &str, mac: bool| {
        bindings(&BTreeMap::new(), mac)
            .into_iter()
            .find(|(i, _)| *i == id)
            .map(|(_, c)| format(&c, mac))
    };
    assert_eq!(first("vcs.popup", true).as_deref(), Some("⇧⌘G"));
    assert_eq!(first("vcs.popup", false).as_deref(), Some("Ctrl+Shift+G"));
    assert_eq!(first("nav.back", false).as_deref(), Some("Alt+Left"));
    assert_eq!(
        first("pane.focusLeft", false).as_deref(),
        Some("Ctrl+Shift+Left")
    );
    assert_eq!(first("pane.next", false).as_deref(), Some("F6"));
    assert_eq!(first("app.quit", false).as_deref(), Some("Ctrl+Q"));
    assert_eq!(first("app.quit", true), None);
    assert_eq!(first("tabs.prev", false).as_deref(), Some("Ctrl+PgUp"));
    assert_eq!(
        first("tab.moveLeft", false).as_deref(),
        Some("Ctrl+Shift+PgUp")
    );
    assert_eq!(first("tab.moveUp", false), None);
    assert_eq!(
        first("pane.splitRight", false).as_deref(),
        Some("Ctrl+Shift+Space Right")
    );
}

#[test]
fn conflicts_include_normalized_chords_and_prefixes() {
    let parsed = |s| parse(s, false).unwrap();
    assert!(conflict(&parsed("Cmd+G"), &parsed("Ctrl+G")));
    assert!(conflict(&parsed("Ctrl+G"), &parsed("Ctrl+G R")));
    assert!(conflict(&parsed("Ctrl+G R"), &parsed("Ctrl+G")));
    assert!(!conflict(&parsed("Ctrl+G R"), &parsed("Ctrl+G O")));
    assert!(!conflict(&parsed("Double Shift"), &parsed("Shift+F7")));
}

#[test]
fn keymap_md_lists_every_action_with_its_default_chord() {
    let md = include_str!("../../../../docs/KEYMAP.md");
    let mac_defaults: Vec<_> = defaults(true).collect();
    let linux_defaults: Vec<_> = defaults(false).collect();
    for a in actions::ACTIONS {
        let id = format!("`{}`", a.id);
        let row = md
            .lines()
            .find(|l| l.split('|').nth(1).is_some_and(|ids| ids.contains(&id)));
        let row = row.unwrap_or_else(|| panic!("{} is not in docs/KEYMAP.md", a.id));
        let keys = row.split('|').nth(3).unwrap().trim();
        let mac_chords: Vec<_> = mac_defaults
            .iter()
            .filter(|(i, _)| *i == a.id)
            .map(|(_, c)| *c)
            .collect();
        let linux_chords: Vec<_> = linux_defaults
            .iter()
            .filter(|(i, _)| *i == a.id)
            .map(|(_, c)| *c)
            .collect();
        let leader = LEADER_DEFAULTS.iter().find(|(i, _)| *i == a.id);
        if mac_chords.is_empty() && linux_chords.is_empty() && leader.is_none() {
            assert!(matches!(keys, "" | "—"), "{}: {keys}", a.id);
        }
        for chord in &mac_chords {
            assert!(keys.contains(chord), "{}: missing macOS {chord}", a.id);
        }
        for chord in &linux_chords {
            if !mac_chords.contains(chord) {
                assert!(keys.contains(chord), "{}: missing Linux {chord}", a.id);
            }
        }
        if !mac_chords.is_empty() && linux_chords.is_empty() {
            assert!(
                keys.contains("unbound on Linux"),
                "{}: missing Linux unbound note",
                a.id
            );
        }
        if let Some((_, key)) = leader {
            assert!(
                keys.contains(&format!("{LEADER} {key}")),
                "{}: {keys}",
                a.id
            );
        }
    }
    let doc_ids = md
        .lines()
        .filter_map(|l| l.split('|').nth(1).filter(|_| l.starts_with("| `")))
        .flat_map(|ids| ids.split('`').skip(1).step_by(2));
    for id in doc_ids {
        assert!(
            actions::find(id).is_some(),
            "docs/KEYMAP.md lists unknown {id}"
        );
    }
}

#[test]
fn applies_overrides_and_an_empty_or_invalid_one_unbinds() {
    let o: BTreeMap<String, String> = [
        ("file.goto", "Cmd+Shift+Y"),
        ("nav.back", ""),
        ("diff.next", "nonsense"),
        ("vcs.fetch", "Cmd+Alt+T"),
        ("no.such", "Cmd+J"),
    ]
    .map(|(a, b)| (a.into(), b.into()))
    .into();
    let b = bindings(&o, true);
    let get = |id| b.iter().find(|(i, _)| *i == id).map(|(_, c)| c.clone());
    assert_eq!(get("file.goto"), parse("Cmd+Shift+Y", true));
    assert_eq!(get("nav.back"), None);
    assert_eq!(get("diff.next"), None);
    assert_eq!(get("nav.forward"), parse("Cmd+]", true));
    assert_eq!(get("vcs.fetch"), parse("Cmd+Alt+T", true));
    assert_eq!(b.iter().filter(|(id, _)| *id == "vcs.fetch").count(), 1);
    assert_eq!(get("hints.open"), parse("F", true));
    assert!(b.iter().all(|(i, _)| actions::find(i).is_some()));
}

#[test]
fn a_sequence_override_replaces_direct_and_leader_chords() {
    let overrides = [
        ("session.switch".into(), " Ctrl + G   S  K ".into()),
        ("hints.open".into(), String::new()),
    ]
    .into();
    let bound = bindings(&overrides, false);
    let switch: Vec<_> = bound
        .iter()
        .filter(|(id, _)| *id == "session.switch")
        .map(|(_, chord)| format(chord, false))
        .collect();
    assert_eq!(switch, ["Ctrl+G S K"]);
    assert!(bound.iter().all(|(id, _)| *id != "hints.open"));
    assert!(parse("Ctrl+G Bogus K", true).is_none());
}

#[test]
fn zoom_chords_are_unique_and_an_override_replaces_every_alias() {
    for mac in [true, false] {
        let bound = bindings(&BTreeMap::new(), mac);
        for (id, chord) in bound.iter().filter(|(id, _)| id.starts_with("text.")) {
            assert_eq!(bound.iter().filter(|(_, c)| c == chord).count(), 1, "{id}");
        }
        let overrides = [("text.increase".into(), "Cmd+Alt+=".into())].into();
        let increase: Vec<_> = bindings(&overrides, mac)
            .into_iter()
            .filter_map(|(id, chord)| (id == "text.increase").then_some(chord))
            .collect();
        assert_eq!(increase, [parse("Cmd+Alt+=", mac).unwrap()]);
    }
}

fn bound_for(config: Keymap, mac: bool) -> Bound {
    let visible = bindings(&config.overrides, mac);
    let hidden = hidden_defaults(mac)
        .into_iter()
        .filter(|(id, c)| {
            !config.overrides.contains_key(*id) && !visible.iter().any(|(_, v)| conflict(c, v))
        })
        .collect();
    Bound {
        visible,
        hidden,
        config,
    }
}

#[test]
fn terminal_rules_and_shift_display_match_platform_policy() {
    let stroke = |s: &'static str| Keystroke::parse(s).unwrap();

    let mac = bound_for(Keymap::default(), true);
    assert_eq!(
        terminal_key_for(&stroke("cmd-k"), &mac, true),
        TerminalKey::Pass
    );
    assert_eq!(
        terminal_key_for(&stroke("cmd-w"), &mac, true),
        TerminalKey::Pass
    );
    assert_eq!(
        terminal_key_for(&stroke("alt-tab"), &mac, true),
        TerminalKey::Pass
    );
    assert_eq!(
        terminal_key_for(&stroke("alt-shift-tab"), &mac, true),
        TerminalKey::Pass
    );
    assert_eq!(
        terminal_key_for(&stroke("ctrl-tab"), &mac, true),
        TerminalKey::Pass
    );
    assert_eq!(
        terminal_key_for(&stroke("cmd-shift-space"), &mac, true),
        TerminalKey::Pass
    );
    assert_eq!(
        terminal_key_for(&stroke("cmd-shift-a"), &mac, true),
        TerminalKey::Pass
    );
    assert_eq!(
        terminal_key_for(&stroke("cmd-c"), &mac, true),
        TerminalKey::Shell
    );
    assert_eq!(
        terminal_key_for(&stroke("cmd-v"), &mac, true),
        TerminalKey::Shell
    );
    assert_eq!(
        terminal_key_for(&stroke("ctrl-w"), &mac, true),
        TerminalKey::Shell
    );
    assert_eq!(
        terminal_key_for(&stroke("escape"), &mac, true),
        TerminalKey::Shell
    );
    assert_eq!(format_for("session.switch", &mac, true, true), "⌘K");
    assert!(reaches_terminal("pane.next", &mac, true));

    let linux = bound_for(Keymap::default(), false);
    assert_eq!(
        terminal_key_for(&stroke("ctrl-shift-k"), &linux, false),
        TerminalKey::Dispatch("session.switch")
    );
    assert_eq!(
        terminal_key_for(&stroke("ctrl-shift-o"), &linux, false),
        TerminalKey::Dispatch("workspace.switch")
    );
    assert_eq!(
        terminal_key_for(&stroke("ctrl-shift-b"), &linux, false),
        TerminalKey::Dispatch("vcs.checkout")
    );
    assert_eq!(
        terminal_key_for(&stroke("ctrl-shift-w"), &linux, false),
        TerminalKey::Pass
    );
    assert_eq!(
        terminal_key_for(&stroke("ctrl-shift-p"), &linux, false),
        TerminalKey::Pass
    );
    assert_eq!(
        terminal_key_for(&stroke("ctrl-shift-a"), &linux, false),
        TerminalKey::Pass
    );
    assert_eq!(
        terminal_key_for(&stroke("ctrl-1"), &linux, false),
        TerminalKey::Pass
    );
    assert_eq!(
        terminal_key_for(&stroke("ctrl-tab"), &linux, false),
        TerminalKey::Pass
    );
    assert_eq!(
        terminal_key_for(&stroke("ctrl-pageup"), &linux, false),
        TerminalKey::Pass
    );
    assert_eq!(
        terminal_key_for(&stroke("ctrl-shift-pagedown"), &linux, false),
        TerminalKey::Pass
    );
    assert_eq!(
        terminal_key_for(&stroke("ctrl-,"), &linux, false),
        TerminalKey::Pass
    );
    assert_eq!(
        terminal_key_for(&stroke("ctrl-="), &linux, false),
        TerminalKey::Pass
    );
    assert_eq!(
        terminal_key_for(&stroke("ctrl--"), &linux, false),
        TerminalKey::Pass
    );
    assert_eq!(
        terminal_key_for(&stroke("ctrl-0"), &linux, false),
        TerminalKey::Pass
    );
    assert_eq!(
        terminal_key_for(&stroke("ctrl-shift-space"), &linux, false),
        TerminalKey::Pass
    );
    assert_eq!(
        terminal_key_for(&stroke("ctrl-w"), &linux, false),
        TerminalKey::Shell
    );
    assert_eq!(
        terminal_key_for(&stroke("ctrl-b"), &linux, false),
        TerminalKey::Shell
    );
    assert_eq!(
        terminal_key_for(&stroke("ctrl-k"), &linux, false),
        TerminalKey::Shell
    );
    assert_eq!(
        terminal_key_for(&stroke("ctrl-shift-c"), &linux, false),
        TerminalKey::Shell
    );
    assert_eq!(
        terminal_key_for(&stroke("ctrl-shift-v"), &linux, false),
        TerminalKey::Shell
    );
    assert_eq!(
        terminal_key_for(&stroke("ctrl-shift-u"), &linux, false),
        TerminalKey::Shell
    );
    assert_eq!(
        terminal_key_for(&stroke("f6"), &linux, false),
        TerminalKey::Shell
    );
    assert_eq!(format_for("session.switch", &linux, false, false), "Ctrl+K");
    assert_eq!(
        format_for("session.switch", &linux, true, false),
        "Ctrl+Shift+K"
    );
    assert_eq!(
        format_for("workspace.switch", &linux, true, false),
        "Ctrl+Shift+O"
    );
    assert_eq!(format_for("tab.close", &linux, true, false), "Ctrl+W");
    assert!(reaches_terminal("session.switch", &linux, false));
    assert!(!reaches_terminal("tab.close", &linux, false));

    let star = bound_for(
        Keymap {
            terminal: TerminalKeys {
                shell: vec!["*".into()],
                app: vec!["tab.close".into()],
            },
            ..Keymap::default()
        },
        false,
    );
    assert_eq!(
        terminal_key_for(&stroke("ctrl-1"), &star, false),
        TerminalKey::Shell
    );
    assert_eq!(
        terminal_key_for(&stroke("ctrl-shift-k"), &star, false),
        TerminalKey::Shell
    );
    assert_eq!(
        terminal_key_for(&stroke("ctrl-w"), &star, false),
        TerminalKey::Pass
    );
    assert_eq!(
        terminal_key_for(&stroke("ctrl-shift-space"), &star, false),
        TerminalKey::Pass
    );
    assert_eq!(terminal_key_for(&shift(), &mac, true), TerminalKey::Pass);
    assert_eq!(terminal_key_for(&shift(), &linux, false), TerminalKey::Pass);
    assert_eq!(terminal_key_for(&shift(), &star, false), TerminalKey::Shell);

    let seq_pass = bound_for(
        Keymap {
            overrides: [("panel.review".into(), "Ctrl+Shift+Y R".into())].into(),
            ..Keymap::default()
        },
        false,
    );
    assert_eq!(
        terminal_key_for(&stroke("ctrl-shift-y"), &seq_pass, false),
        TerminalKey::Pass
    );
    assert!(reaches_terminal("panel.review", &seq_pass, false));

    let seq_plain = bound_for(
        Keymap {
            overrides: [("panel.review".into(), "Ctrl+G R".into())].into(),
            ..Keymap::default()
        },
        false,
    );
    assert_eq!(
        terminal_key_for(&stroke("ctrl-g"), &seq_plain, false),
        TerminalKey::Shell
    );
    assert!(!reaches_terminal("panel.review", &seq_plain, false));

    let seq_app = bound_for(
        Keymap {
            overrides: [("panel.review".into(), "Ctrl+G R".into())].into(),
            terminal: TerminalKeys {
                app: vec!["panel.review".into()],
                ..TerminalKeys::default()
            },
        },
        false,
    );
    assert_eq!(
        terminal_key_for(&stroke("ctrl-g"), &seq_app, false),
        TerminalKey::Pass
    );
    assert!(reaches_terminal("panel.review", &seq_app, false));

    // Recording formats Cmd on macOS and Super on Linux.
    let rec = Keys {
        shift: true,
        meta: true,
        key: "y".into(),
        label: "y".into(),
        ..Keys::default()
    };
    assert_eq!(format_recorded(&rec, true), "Shift+Cmd+y");
    assert_eq!(format_recorded(&rec, false), "Shift+Super+y");

    // Toggling a default-passing action that is also listed in `app` moves it to `shell`.
    let redundant_app = bound_for(
        Keymap {
            terminal: TerminalKeys {
                app: vec!["panel.project".into()],
                ..TerminalKeys::default()
            },
            ..Keymap::default()
        },
        false,
    );
    let toggled = toggle_terminal_keys("panel.project", &redundant_app, false);
    assert!(toggled.app.is_empty());
    assert_eq!(toggled.shell, ["panel.project"]);

    // Toggling a non-default `app` action removes it without adding it to `shell`.
    let non_default_app = bound_for(
        Keymap {
            terminal: TerminalKeys {
                app: vec!["tab.close".into()],
                ..TerminalKeys::default()
            },
            ..Keymap::default()
        },
        false,
    );
    let toggled = toggle_terminal_keys("tab.close", &non_default_app, false);
    assert!(toggled.app.is_empty());
    assert!(toggled.shell.is_empty());
}

fn shift() -> Keystroke {
    Keystroke {
        key: "shift".into(),
        ..Keystroke::default()
    }
}

fn at(ms: u64, t: Instant) -> Instant {
    t + Duration::from_millis(ms)
}

#[test]
fn double_shift_fires_on_two_lone_shifts_within_300_ms() {
    let (mut d, t) = (DoubleShift::default(), Instant::now());
    assert!(!d.key(&shift(), at(1000, t)));
    assert!(d.key(&shift(), at(1250, t)));
}

#[test]
fn double_shift_does_not_fire_when_too_slow() {
    let (mut d, t) = (DoubleShift::default(), Instant::now());
    d.key(&shift(), at(1000, t));
    assert!(!d.key(&shift(), at(1301, t)));
    assert!(d.key(&shift(), at(1500, t)));
}

#[test]
fn double_shift_is_interrupted_by_another_key_or_a_modifier_chord() {
    let (mut d, t) = (DoubleShift::default(), Instant::now());
    d.key(&shift(), at(1000, t));
    let a = Keystroke::parse("shift-a").unwrap();
    d.key(&a, at(1050, t));
    assert!(!d.key(&shift(), at(1100, t)));
    let chord = Keystroke {
        modifiers: Modifiers::command(),
        ..shift()
    };
    assert!(!d.key(&chord, at(1150, t)));
    assert!(!d.key(&shift(), at(1200, t)));
}

/// A held Shift is reported once, on release, so auto-repeat never reaches it.
#[test]
fn double_shift_needs_a_fresh_pair_after_firing() {
    let (mut d, t) = (DoubleShift::default(), Instant::now());
    d.key(&shift(), at(1000, t));
    assert!(d.key(&shift(), at(1150, t)));
    assert!(!d.key(&shift(), at(1200, t)));
    assert!(d.key(&shift(), at(1250, t)));
}

/// Every handler records its id, as the components that own them would run.
fn record(
    cx: &mut App,
    ids: &[&'static str],
) -> (Rc<RefCell<Vec<&'static str>>>, Vec<actions::Registration>) {
    let ran = Rc::new(RefCell::new(vec![]));
    let regs = ids
        .iter()
        .map(|&id| {
            let ran = ran.clone();
            let push = move |_: &mut _, _: &mut _| ran.borrow_mut().push(id);
            actions::register(cx, id, "Title", actions::Group::View, push)
        })
        .collect();
    (ran, regs)
}

const CMD: &str = if MAC { "cmd" } else { "ctrl" };

/// The shell's key context, focused, around the kit's editor, in the viewer's when `viewer`.
struct Root {
    focus: FocusHandle,
    editor: Entity<EditorState>,
    viewer: bool,
}

impl Render for Root {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let editor = div()
            .when(self.viewer, |d| d.key_context(VIEWER))
            .child(Editor::new(&self.editor));
        div()
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .child(editor)
    }
}

fn root<'a>(
    cx: &'a mut TestAppContext,
    overrides: &BTreeMap<String, String>,
) -> (Entity<Root>, &'a mut VisualTestContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        actions::init(cx);
        bind(overrides, cx);
    });
    let (base, cx) = cx.add_window_view(|window, cx| {
        let root = cx.new(|cx| {
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            let editor = cx.new(|cx| EditorState::new(window, cx));
            Root {
                focus,
                editor,
                viewer: false,
            }
        });
        gpui_kit::base::Root::new(root, window, cx)
    });
    let root = cx.update(|_, cx| base.read(cx).view().clone().downcast().unwrap());
    (root, cx)
}

#[gpui_kit::test]
fn dispatches_chords_and_double_shift(cx: &mut TestAppContext) {
    let (_root, cx) = root(cx, &BTreeMap::new());
    let ids = ["diff.prev", "editor.gotoLine", "search.everywhere"];
    let (ran, _regs) = cx.update(|_, cx| record(cx, &ids));
    cx.simulate_keystrokes(&format!("shift-f7 {CMD}-l x"));
    for _ in 0..2 {
        cx.simulate_modifiers_change(Modifiers::shift());
        cx.simulate_modifiers_change(Modifiers::none());
    }
    cx.run_until_parked();
    assert_eq!(*ran.borrow(), ids);
    cx.update(|_, cx| {
        assert_eq!(
            chord_for("diff.prev", cx),
            format(&parse("Shift+F7", MAC).unwrap(), MAC)
        )
    });
}

#[gpui_kit::test]
fn uses_overrides(cx: &mut TestAppContext) {
    let o = [
        ("file.goto".to_string(), "Cmd+Shift+Y".to_string()),
        ("nav.back".into(), "Cmd+Nope".into()),
    ];
    let (_root, cx) = root(cx, &o.into());
    let (ran, _regs) = cx.update(|_, cx| record(cx, &["file.goto", "nav.back"]));
    let back = if MAC { "cmd-[" } else { "alt-left" };
    cx.simulate_keystrokes(&format!("{CMD}-p {CMD}-shift-o {CMD}-shift-y {back}"));
    cx.run_until_parked();
    assert_eq!(*ran.borrow(), ["file.goto"]);
    cx.update(|_, cx| assert_eq!(chord_for("nav.back", cx), ""));
}

#[gpui_kit::test]
fn bare_override_is_navigation_only_and_leader_works_in_editor(cx: &mut TestAppContext) {
    let o = [("file.goto".to_string(), "K".to_string())];
    let (root, cx) = root(cx, &o.into());
    let (ran, _regs) = cx.update(|_, cx| record(cx, &["file.goto", "panel.overview"]));
    cx.simulate_keystrokes("k");
    cx.run_until_parked();
    assert_eq!(*ran.borrow(), ["file.goto"]);

    cx.update(|window, cx| {
        let editor = root.read(cx).editor.clone();
        editor.update(cx, |e, cx| e.focus(window, cx));
    });
    cx.run_until_parked();
    cx.simulate_keystrokes(&format!("k {CMD}-shift-space o"));
    cx.run_until_parked();
    assert_eq!(*ran.borrow(), ["file.goto", "panel.overview"]);
}

#[gpui_kit::test]
fn hidden_alias_opens_find_action_without_showing_in_chord_for(cx: &mut TestAppContext) {
    let (_root, cx) = root(cx, &BTreeMap::new());
    let (ran, _regs) = cx.update(|_, cx| record(cx, &["action.find"]));
    cx.simulate_keystrokes(&format!("{CMD}-shift-a {CMD}-shift-p"));
    cx.run_until_parked();
    assert_eq!(*ran.borrow(), ["action.find", "action.find"]);
    cx.update(|_, cx| {
        assert_eq!(
            chord_for("action.find", cx),
            if MAC { "⇧⌘P" } else { "Ctrl+Shift+P" }
        );
    });
}

#[gpui_kit::test]
fn the_focused_editor_keeps_its_own_chords_and_the_others_reach_the_app(cx: &mut TestAppContext) {
    let o = [("nav.back".to_string(), "Cmd+[".to_string())];
    let (root, cx) = root(cx, &o.into());
    let (ran, _regs) = cx.update(|_, cx| record(cx, &["nav.back", "editor.gotoLine"]));
    cx.simulate_keystrokes(&format!("{CMD}-["));
    cx.run_until_parked();
    assert_eq!(
        *ran.borrow(),
        ["nav.back"],
        "outside the editor the chord is the app's"
    );

    let editor = cx.update(|window, cx| {
        let editor = root.read(cx).editor.clone();
        editor.update(cx, |e, cx| {
            e.set_value("    a", window, cx);
            e.focus(window, cx);
        });
        editor
    });
    cx.run_until_parked();
    cx.simulate_keystrokes(&format!("{CMD}-[ {CMD}-l"));
    cx.run_until_parked();
    assert_eq!(*ran.borrow(), ["nav.back", "editor.gotoLine"]);
    cx.update(|_, cx| assert_eq!(editor.read(cx).value(), "  a", "the editor outdented"));
}

#[gpui_kit::test]
fn inside_the_viewer_the_apps_chords_beat_the_editors(cx: &mut TestAppContext) {
    let o = [("nav.back".to_string(), "Cmd+[".to_string())];
    let (root, cx) = root(cx, &o.into());
    let (ran, _regs) = cx.update(|_, cx| record(cx, &["nav.back", "find.inFiles"]));
    let editor = cx.update(|window, cx| {
        root.update(cx, |r, cx| {
            r.viewer = true;
            cx.notify();
        });
        let editor = root.read(cx).editor.clone();
        editor.update(cx, |e, cx| {
            e.set_value("    a", window, cx);
            e.focus(window, cx);
        });
        editor
    });
    cx.run_until_parked();
    cx.simulate_keystrokes(&format!("{CMD}-[ {CMD}-shift-f"));
    cx.run_until_parked();
    assert_eq!(*ran.borrow(), ["nav.back", "find.inFiles"]);
    cx.update(|_, cx| assert_eq!(editor.read(cx).value(), "    a"));
}

#[test]
fn matches_chord_handles_mac_names_leaders_and_aliases() {
    let check = |bound: &[(&str, Chord)], id: &str, q: &str, mac: bool| {
        let parsed = parse(q, mac).map(|c| strokes(&c));
        bound
            .iter()
            .filter(|(i, _)| *i == id)
            .any(|(_, c)| matches_chord(c, q, parsed.as_deref(), mac))
    };
    let mac = bindings(&BTreeMap::new(), true);
    assert!(check(&mac, "session.switch", "cmd+k", true));
    assert!(check(&mac, "session.switch", "⌘k", true));
    assert!(check(&mac, "session.switch", "cmd+shift+space s", true));
    assert!(check(&mac, "file.goto", "cmd+p", true));
    assert!(check(&mac, "vcs.popup", "cmd+shift+g", true));
    assert!(check(&mac, "pane.next", "opt+tab", true));
    assert!(check(&mac, "search.everywhere", "double shift", true));
    assert!(check(&mac, "text.increase", "cmd++", true));
    assert!(!check(&mac, "file.goto", "cmd+k", true));

    let linux = bindings(&BTreeMap::new(), false);
    assert!(check(&linux, "session.switch", "ctrl+k", false));
    assert!(check(&linux, "session.switch", "ctrl+shift+space s", false));
    assert!(check(&linux, "vcs.popup", "ctrl+shift+g", false));
    assert!(check(&linux, "pane.next", "f6", false));
    assert!(check(&linux, "search.everywhere", "double shift", false));
}
