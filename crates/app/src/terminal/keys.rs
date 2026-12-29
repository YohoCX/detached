//! Keystrokes to the bytes an xterm or Kitty keyboard protocol consumer expects.

use std::fmt::Write as _;

use gpui_kit::Keystroke;

use super::ghostty::Mode;
use crate::keymap::Platform;

pub const KITTY_DISAMBIGUATE: u8 = 1 << 0;
pub const KITTY_REPORT_EVENTS: u8 = 1 << 1;
pub const KITTY_REPORT_ALTERNATES: u8 = 1 << 2;
pub const KITTY_REPORT_ALL: u8 = 1 << 3;
pub const KITTY_REPORT_ASSOCIATED: u8 = 1 << 4;

#[derive(Clone, Copy, PartialEq, Eq)]
enum EventKind {
    Press,
    Release,
}

/// None for keys a terminal has no bytes for (Cmd chords, lone modifiers).
pub fn bytes(k: &Keystroke, mode: Mode) -> Option<Vec<u8>> {
    encode(k, mode, EventKind::Press, Platform::CURRENT)
}

/// Key-release bytes when the program asked for Kitty event reporting.
pub(super) fn release_bytes(k: &Keystroke, mode: Mode) -> Option<Vec<u8>> {
    if mode.kitty_flags & KITTY_REPORT_EVENTS == 0 {
        return None;
    }
    encode(k, mode, EventKind::Release, Platform::CURRENT)
}

fn encode(k: &Keystroke, mode: Mode, ev: EventKind, platform: Platform) -> Option<Vec<u8>> {
    if k.modifiers.platform {
        return None;
    }
    if mode.kitty_flags != 0 {
        return encode_kitty(k, mode, ev, platform);
    }
    if ev == EventKind::Release {
        return None;
    }
    encode_legacy(k, mode, platform)
}

/// On Windows AltGr arrives as Ctrl+Alt with printable text; emit it directly.
fn windows_altgr(k: &Keystroke, platform: Platform) -> Option<&str> {
    let m = &k.modifiers;
    (platform == Platform::Windows && m.control && m.alt)
        .then_some(k.key_char.as_deref())
        .flatten()
        .filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
}

fn alt_text(k: &Keystroke) -> Option<&str> {
    k.key_char
        .as_deref()
        .filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
        .or_else(|| single_char(&k.key).map(|_| k.key.as_str()))
}

fn encode_legacy(k: &Keystroke, mode: Mode, platform: Platform) -> Option<Vec<u8>> {
    let m = &k.modifiers;
    // xterm's modifier parameter: 1 + Shift 1, Alt 2, Ctrl 4.
    let p = 1 + m.shift as u8 + 2 * m.alt as u8 + 4 * m.control as u8;
    let app = mode.app_cursor;
    let csi = |s: &str| format!("\x1b[{s}").into_bytes();
    let tilde = |n: u8| match p {
        1 => csi(&format!("{n}~")),
        _ => csi(&format!("{n};{p}~")),
    };
    // Arrows, Home, End and F1-F4: SS3 in application mode, CSI 1;p with modifiers.
    let letter = |c: char, ss3: bool| match p {
        1 if ss3 => format!("\x1bO{c}").into_bytes(),
        1 => csi(&c.to_string()),
        _ => csi(&format!("1;{p}{c}")),
    };
    let alt = |b: &[u8]| [&b"\x1b"[..m.alt as usize], b].concat();
    Some(match k.key.as_str() {
        "enter" => alt(b"\r"),
        "tab" if m.shift => csi("Z"),
        "tab" => b"\t".to_vec(),
        "escape" => b"\x1b".to_vec(),
        "backspace" if m.control => alt(b"\x08"),
        "backspace" => alt(b"\x7f"),
        "space" if m.control => b"\0".to_vec(),
        "space" if m.alt && !platform.is_mac() => b"\x1b ".to_vec(),
        "up" => letter('A', app),
        "down" => letter('B', app),
        "right" => letter('C', app),
        "left" => letter('D', app),
        "home" => letter('H', app),
        "end" => letter('F', app),
        "f1" => letter('P', true),
        "f2" => letter('Q', true),
        "f3" => letter('R', true),
        "f4" => letter('S', true),
        "insert" => tilde(2),
        "delete" => tilde(3),
        "pageup" => tilde(5),
        "pagedown" => tilde(6),
        f if f.len() > 1 && f.starts_with('f') => tilde(fkey_tilde(f)?),
        key if m.control => match windows_altgr(k, platform) {
            Some(text) => text.as_bytes().to_vec(),
            None => alt(&[ctrl_byte(physical_ctrl(key)?)?]),
        },
        // Option composes characters on macOS, as in Terminal.app; Alt is Meta elsewhere.
        _ if m.alt && !platform.is_mac() => alt(alt_text(k)?.as_bytes()),
        _ => k.key_char.as_ref()?.as_bytes().to_vec(),
    })
}

fn encode_kitty(k: &Keystroke, mode: Mode, ev: EventKind, platform: Platform) -> Option<Vec<u8>> {
    let m = &k.modifiers;
    let flags = mode.kitty_flags;
    let disambiguate = flags & KITTY_DISAMBIGUATE != 0;
    let report_events = flags & KITTY_REPORT_EVENTS != 0;
    let report_all = flags & KITTY_REPORT_ALL != 0;
    let mods = 1 + m.shift as u8 + 2 * m.alt as u8 + 4 * m.control as u8;
    let has_mods = mods > 1;
    let release = ev == EventKind::Release;
    let mod_param = || {
        if release && report_events {
            format!("{mods}:3")
        } else {
            mods.to_string()
        }
    };
    let letter = |c: char, ss3: bool| -> Option<Vec<u8>> {
        if !has_mods && !(release && report_events) {
            if release {
                return None;
            }
            return Some(if ss3 && !report_all {
                format!("\x1bO{c}").into_bytes()
            } else {
                format!("\x1b[{c}").into_bytes()
            });
        }
        Some(format!("\x1b[1;{}{c}", mod_param()).into_bytes())
    };
    let tilde = |n: u8| -> Option<Vec<u8>> {
        if !has_mods && !(release && report_events) {
            if release {
                return None;
            }
            return Some(format!("\x1b[{n}~").into_bytes());
        }
        Some(format!("\x1b[{n};{}~", mod_param()).into_bytes())
    };
    match k.key.as_str() {
        "escape" if disambiguate || report_all => Some(csi_u(27, None, mods, release, flags, None)),
        "escape" => (!release).then(|| b"\x1b".to_vec()),
        "enter" | "tab" | "backspace" => {
            let (code, legacy): (u32, &[u8]) = match k.key.as_str() {
                "enter" => (13, b"\r"),
                "tab" => (9, b"\t"),
                _ => (127, b"\x7f"),
            };
            if report_all || (disambiguate && has_mods) {
                Some(csi_u(code, None, mods, release, flags, None))
            } else if release {
                None
            } else if k.key == "tab" && m.shift {
                Some(b"\x1b[Z".to_vec())
            } else {
                Some(legacy.to_vec())
            }
        }
        "up" => letter('A', mode.app_cursor),
        "down" => letter('B', mode.app_cursor),
        "right" => letter('C', mode.app_cursor),
        "left" => letter('D', mode.app_cursor),
        "home" => letter('H', mode.app_cursor),
        "end" => letter('F', mode.app_cursor),
        "f1" => letter('P', !disambiguate && !report_all),
        "f2" => letter('Q', !disambiguate && !report_all),
        // F3 uses CSI 13~ in Kitty disambiguate mode to avoid colliding with CPR (CSI row;col R).
        "f3" if disambiguate || report_all || has_mods || release => tilde(13),
        "f3" => letter('R', true),
        "f4" => letter('S', !disambiguate && !report_all),
        "insert" => tilde(2),
        "delete" => tilde(3),
        "pageup" => tilde(5),
        "pagedown" => tilde(6),
        f if f.len() > 1 && f.starts_with('f') => tilde(fkey_tilde(f)?),
        "space" => encode_kitty_space(m, mods, release, flags, platform),
        "shift" | "control" | "alt" => {
            if !report_all {
                return None;
            }
            let code = match k.key.as_str() {
                "shift" => 57441,
                "control" => 57442,
                _ => 57443,
            };
            Some(csi_u(code, None, mods, release, flags, None))
        }
        _ => encode_kitty_char(k, mods, release, flags, platform),
    }
}

fn encode_kitty_space(
    m: &gpui_kit::Modifiers,
    mods: u8,
    release: bool,
    flags: u8,
    platform: Platform,
) -> Option<Vec<u8>> {
    let disambiguate = flags & KITTY_DISAMBIGUATE != 0;
    let report_all = flags & KITTY_REPORT_ALL != 0;
    if report_all || (disambiguate && (m.control || m.alt)) {
        let assoc = (!m.control && !m.alt).then_some(" ");
        Some(csi_u(32, None, mods, release, flags, assoc))
    } else if release {
        None
    } else if m.control {
        Some(b"\0".to_vec())
    } else if m.alt && !platform.is_mac() {
        Some(b"\x1b ".to_vec())
    } else {
        Some(b" ".to_vec())
    }
}

fn encode_kitty_char(
    k: &Keystroke,
    mods: u8,
    release: bool,
    flags: u8,
    platform: Platform,
) -> Option<Vec<u8>> {
    let m = &k.modifiers;
    let disambiguate = flags & KITTY_DISAMBIGUATE != 0;
    let report_all = flags & KITTY_REPORT_ALL != 0;
    if let Some(text) = windows_altgr(k, platform) {
        return (!release).then(|| text.as_bytes().to_vec());
    }
    if m.control {
        let base = physical_ctrl(&k.key)?;
        if disambiguate || report_all {
            let shifted = m.shift.then(|| us_shifted(base)).flatten().map(u32::from);
            return Some(csi_u(base as u32, shifted, mods, release, flags, None));
        }
        if release {
            return None;
        }
        let b = ctrl_byte(base)?;
        return Some([&b"\x1b"[..m.alt as usize], &[b]].concat());
    }
    if m.alt {
        let base = single_char(&k.key)
            .map(|c| c.to_lowercase().next().unwrap_or(c))
            .or_else(|| {
                k.key_char
                    .as_deref()
                    .and_then(single_char)
                    .map(|c| c.to_lowercase().next().unwrap_or(c))
            })?;
        if disambiguate || report_all {
            let shifted = m.shift.then(|| us_shifted(base)).flatten().map(u32::from);
            return Some(csi_u(base as u32, shifted, mods, release, flags, None));
        }
        if release {
            return None;
        }
        if !platform.is_mac() {
            return Some([&b"\x1b"[..], alt_text(k)?.as_bytes()].concat());
        }
        return Some(k.key_char.as_ref()?.as_bytes().to_vec());
    }
    if report_all {
        let text = k
            .key_char
            .as_deref()
            .or_else(|| single_char(&k.key).map(|_| k.key.as_str()));
        let (base, shifted) = printable_codepoints(k, text)?;
        return Some(csi_u(base, shifted, mods, release, flags, text));
    }
    if release {
        return None;
    }
    Some(k.key_char.as_ref()?.as_bytes().to_vec())
}

fn printable_codepoints(k: &Keystroke, text: Option<&str>) -> Option<(u32, Option<u32>)> {
    if let Some(ch) = text.and_then(single_char) {
        if k.modifiers.shift
            && let Some(key_ch) = single_char(&k.key)
            && key_ch.is_ascii()
            && us_shifted(key_ch) == Some(ch)
        {
            return Some((key_ch as u32, Some(ch as u32)));
        }
        let base = ch.to_lowercase().next().unwrap_or(ch);
        let shifted = (ch != base).then_some(ch as u32);
        return Some((base as u32, shifted));
    }
    let key_ch = single_char(&k.key)?;
    let base = key_ch.to_lowercase().next().unwrap_or(key_ch);
    let shifted = k
        .modifiers
        .shift
        .then(|| us_shifted(base))
        .flatten()
        .map(u32::from);
    Some((base as u32, shifted))
}

fn csi_u(
    code: u32,
    shifted: Option<u32>,
    mods: u8,
    release: bool,
    flags: u8,
    assoc: Option<&str>,
) -> Vec<u8> {
    let mut out = format!("\x1b[{code}");
    if flags & KITTY_REPORT_ALTERNATES != 0
        && let Some(s) = shifted.filter(|&s| s != code)
    {
        let _ = write!(out, ":{s}");
    }
    let show_event = release && flags & KITTY_REPORT_EVENTS != 0;
    let assoc = (flags & KITTY_REPORT_ASSOCIATED != 0 && !release)
        .then_some(assoc)
        .flatten()
        .filter(|s| !s.is_empty());
    if mods > 1 || show_event || assoc.is_some() {
        out.push(';');
        if mods > 1 || show_event {
            let _ = write!(out, "{mods}");
            if show_event {
                out.push_str(":3");
            }
        }
        if let Some(text) = assoc {
            out.push(';');
            for (i, ch) in text.chars().enumerate() {
                if i > 0 {
                    out.push(':');
                }
                let _ = write!(out, "{}", ch as u32);
            }
        }
    }
    out.push('u');
    out.into_bytes()
}

fn fkey_tilde(f: &str) -> Option<u8> {
    let n: u8 = f[1..].parse().ok()?;
    const CODES: [u8; 8] = [15, 17, 18, 19, 20, 21, 23, 24];
    CODES.get(usize::from(n.checked_sub(5)?)).copied()
}

fn single_char(s: &str) -> Option<char> {
    let mut chars = s.chars();
    let ch = chars.next()?;
    chars.next().is_none().then_some(ch)
}

fn ctrl_byte(c: char) -> Option<u8> {
    Some(match c.to_ascii_lowercase() {
        c @ 'a'..='z' => c as u8 & 0x1f,
        '@' | '2' => 0,
        '[' | '3' => 0x1b,
        '\\' | '4' => 0x1c,
        ']' | '5' => 0x1d,
        '^' | '6' => 0x1e,
        '_' | '-' | '/' | '7' => 0x1f,
        '8' => 0x7f,
        _ => return None,
    })
}

/// Maps a Ctrl key to its physical US ANSI character so non-Latin layouts (e.g. Ctrl-т) send Ctrl-n.
fn physical_ctrl(key: &str) -> Option<char> {
    let c = single_char(key)?;
    if c.is_ascii() {
        return Some(c.to_ascii_lowercase());
    }
    non_latin_to_us(c)
}

fn non_latin_to_us(c: char) -> Option<char> {
    let c = c.to_lowercase().next()?;
    Some(match c {
        'ё' | 'ґ' => '`',
        'й' => 'q',
        'ц' | 'ς' => 'w',
        'у' | 'ε' | 'ק' => 'e',
        'к' | 'ρ' | 'ר' => 'r',
        'е' | 'τ' | 'א' => 't',
        'н' | 'υ' | 'ט' => 'y',
        'г' | 'θ' | 'ו' => 'u',
        'ш' | 'ι' | 'ן' => 'i',
        'щ' | 'ў' | 'ο' | 'ם' => 'o',
        'з' | 'π' | 'פ' => 'p',
        'х' => '[',
        'ъ' | 'ї' => ']',
        'ф' | 'α' | 'ש' => 'a',
        'ы' | 'і' | 'σ' | 'ד' => 's',
        'в' | 'δ' | 'ג' => 'd',
        'а' | 'φ' | 'כ' => 'f',
        'п' | 'γ' | 'ע' => 'g',
        'р' | 'η' | 'י' => 'h',
        'о' | 'ξ' | 'ח' => 'j',
        'л' | 'κ' | 'ל' => 'k',
        'д' | 'λ' | 'ך' => 'l',
        'ж' | 'ף' => ';',
        'э' | 'є' => '\'',
        'я' | 'ζ' | 'ז' => 'z',
        'ч' | 'χ' | 'ס' => 'x',
        'с' | 'ψ' | 'ב' => 'c',
        'м' | 'ω' | 'ה' => 'v',
        'и' | 'β' | 'נ' => 'b',
        'т' | 'ν' | 'מ' => 'n',
        'ь' | 'μ' | 'צ' => 'm',
        'б' | 'ת' => ',',
        'ю' | 'ץ' => '.',
        _ => return None,
    })
}

fn us_shifted(c: char) -> Option<char> {
    Some(match c {
        'a'..='z' => c.to_ascii_uppercase(),
        '`' => '~',
        '1' => '!',
        '2' => '@',
        '3' => '#',
        '4' => '$',
        '5' => '%',
        '6' => '^',
        '7' => '&',
        '8' => '*',
        '9' => '(',
        '0' => ')',
        '-' => '_',
        '=' => '+',
        '[' => '{',
        ']' => '}',
        '\\' => '|',
        ';' => ':',
        '\'' => '"',
        ',' => '<',
        '.' => '>',
        '/' => '?',
        _ => return None,
    })
}

/// What a paste writes: bracketed when the app asked for it, newlines as Enter.
pub fn paste(text: &str, mode: Mode) -> Vec<u8> {
    let text = text.replace("\r\n", "\r").replace('\n', "\r");
    if !mode.bracketed_paste {
        return text.into_bytes();
    }
    const START: &[u8] = b"\x1b[200~";
    const END: &[u8] = b"\x1b[201~";
    // Strip end markers iteratively on a stack so crafted pieces cannot rebuild one.
    let mut out = Vec::with_capacity(text.len() + START.len() + END.len());
    out.extend_from_slice(START);
    for &b in text.as_bytes() {
        out.push(b);
        if out[START.len()..].ends_with(END) {
            out.truncate(out.len() - END.len());
        }
    }
    out.extend_from_slice(END);
    out
}

#[cfg(test)]
mod tests {
    use gpui_kit::Modifiers;

    use super::*;

    fn key(s: &'static str) -> Vec<u8> {
        key_in(s, Mode::default())
    }

    fn key_in(s: &'static str, mode: Mode) -> Vec<u8> {
        let mut k = Keystroke::parse(s).unwrap();
        if k.key_char.is_none() && k.key.chars().count() == 1 && !k.modifiers.control {
            k.key_char = Some(if k.modifiers.shift {
                k.key.to_uppercase()
            } else {
                k.key.clone()
            });
        }
        bytes(&k, mode).unwrap_or_default()
    }

    fn kitty(flags: u8) -> Mode {
        Mode {
            kitty_flags: flags,
            ..Mode::default()
        }
    }

    #[test]
    fn plain_keys_send_their_characters() {
        assert_eq!(key("a"), b"a");
        assert_eq!(key("shift-a"), b"A");
        assert_eq!(key("enter"), b"\r");
        assert_eq!(key("backspace"), b"\x7f");
        assert_eq!(key("tab"), b"\t");
        assert_eq!(key("shift-tab"), b"\x1b[Z");
        assert_eq!(key("escape"), b"\x1b");
    }

    #[test]
    fn ctrl_letters_are_control_codes() {
        assert_eq!(key("ctrl-c"), [3]);
        assert_eq!(key("ctrl-d"), [4]);
        assert_eq!(key("ctrl-["), [0x1b]);
        assert_eq!(key("ctrl-space"), [0]);
        assert_eq!(key("ctrl-alt-c"), b"\x1b\x03");
    }

    #[test]
    fn cyrillic_ctrl_sends_physical_us_key_in_legacy_and_kitty() {
        let ctrl = Modifiers::control();
        let ctrl_t = Keystroke {
            modifiers: ctrl,
            key: "т".into(),
            key_char: Some("т".into()),
        };
        assert_eq!(bytes(&ctrl_t, Mode::default()), Some(vec![0x0e]));
        assert_eq!(
            bytes(&ctrl_t, kitty(KITTY_DISAMBIGUATE)),
            Some(b"\x1b[110;5u".to_vec())
        );

        // GPUI's non-Latin mapping may put Latin in `key` and Cyrillic in `key_char`.
        let mapped = Keystroke {
            modifiers: ctrl,
            key: "n".into(),
            key_char: Some("т".into()),
        };
        assert_eq!(bytes(&mapped, Mode::default()), Some(vec![0x0e]));
        assert_eq!(
            bytes(&mapped, kitty(KITTY_DISAMBIGUATE)),
            Some(b"\x1b[110;5u".to_vec())
        );

        let ctrl_c = Keystroke {
            modifiers: ctrl,
            key: "с".into(),
            key_char: None,
        };
        assert_eq!(bytes(&ctrl_c, Mode::default()), Some(vec![0x03]));

        let ctrl_bracket = Keystroke {
            modifiers: ctrl,
            key: "х".into(),
            key_char: None,
        };
        assert_eq!(bytes(&ctrl_bracket, Mode::default()), Some(vec![0x1b]));
        assert_eq!(
            bytes(&ctrl_bracket, kitty(KITTY_DISAMBIGUATE)),
            Some(b"\x1b[91;5u".to_vec())
        );

        let ctrl_shift_t = Keystroke {
            modifiers: Modifiers {
                control: true,
                shift: true,
                ..Modifiers::none()
            },
            key: "Т".into(),
            key_char: Some("Т".into()),
        };
        assert_eq!(
            bytes(
                &ctrl_shift_t,
                kitty(KITTY_DISAMBIGUATE | KITTY_REPORT_ALTERNATES)
            ),
            Some(b"\x1b[110:78;6u".to_vec())
        );
    }

    #[test]
    fn kitty_keyboard_protocol_encodes_flags_when_requested() {
        let dis = kitty(KITTY_DISAMBIGUATE);
        assert_eq!(key_in("a", dis), b"a");
        assert_eq!(key_in("shift-a", dis), b"A");
        assert_eq!(key_in("enter", dis), b"\r");
        assert_eq!(key_in("shift-enter", dis), b"\x1b[13;2u");
        assert_eq!(key_in("ctrl-enter", dis), b"\x1b[13;5u");
        assert_eq!(key_in("shift-tab", dis), b"\x1b[9;2u");
        assert_eq!(key_in("escape", dis), b"\x1b[27u");
        assert_eq!(key_in("ctrl-i", dis), b"\x1b[105;5u");
        assert_eq!(key_in("ctrl-[", dis), b"\x1b[91;5u");
        assert_eq!(key_in("alt-a", dis), b"\x1b[97;3u");
        assert_eq!(key_in("ctrl-space", dis), b"\x1b[32;5u");
        assert_eq!(key_in("f3", dis), b"\x1b[13~");

        let all_assoc = kitty(KITTY_DISAMBIGUATE | KITTY_REPORT_ALL | KITTY_REPORT_ASSOCIATED);
        assert_eq!(key_in("a", all_assoc), b"\x1b[97;;97u");
        assert_eq!(key_in("shift-a", all_assoc), b"\x1b[97;2;65u");
        assert_eq!(key_in("enter", all_assoc), b"\x1b[13u");

        let events = kitty(KITTY_DISAMBIGUATE | KITTY_REPORT_EVENTS | KITTY_REPORT_ALL);
        let a = Keystroke::parse("a").unwrap();
        assert_eq!(release_bytes(&a, dis), None);
        assert_eq!(release_bytes(&a, events), Some(b"\x1b[97;1:3u".to_vec()));
        let ctrl_a = Keystroke::parse("ctrl-a").unwrap();
        assert_eq!(
            release_bytes(&ctrl_a, kitty(KITTY_DISAMBIGUATE | KITTY_REPORT_EVENTS)),
            Some(b"\x1b[97;5:3u".to_vec())
        );
    }

    #[test]
    fn kitty_release_events_skip_legacy_encoded_keys() {
        let dis_ev = kitty(KITTY_DISAMBIGUATE | KITTY_REPORT_EVENTS);
        for name in ["enter", "tab", "backspace", "space"] {
            let k = Keystroke::parse(name).unwrap();
            assert_eq!(release_bytes(&k, dis_ev), None, "{name}");
        }
        let shift_enter = Keystroke::parse("shift-enter").unwrap();
        assert_eq!(
            release_bytes(&shift_enter, dis_ev),
            Some(b"\x1b[13;2:3u".to_vec())
        );

        let ev_only = kitty(KITTY_REPORT_EVENTS);
        let ctrl_space = Keystroke::parse("ctrl-space").unwrap();
        assert_eq!(release_bytes(&ctrl_space, ev_only), None);
        assert_eq!(
            release_bytes(&ctrl_space, dis_ev),
            Some(b"\x1b[32;5:3u".to_vec())
        );
    }

    #[test]
    fn arrows_follow_the_cursor_mode_and_modifiers() {
        assert_eq!(key("up"), b"\x1b[A");
        let app = Mode {
            app_cursor: true,
            ..Mode::default()
        };
        assert_eq!(key_in("up", app), b"\x1bOA");
        assert_eq!(key("ctrl-left"), b"\x1b[1;5D");
        assert_eq!(key("shift-end"), b"\x1b[1;2F");
    }

    #[test]
    fn function_and_editing_keys() {
        assert_eq!(key("f1"), b"\x1bOP");
        assert_eq!(key("f5"), b"\x1b[15~");
        assert_eq!(key("f12"), b"\x1b[24~");
        assert_eq!(key("shift-f5"), b"\x1b[15;2~");
        assert_eq!(key("delete"), b"\x1b[3~");
        assert_eq!(key("pageup"), b"\x1b[5~");
    }

    #[test]
    fn cmd_chords_have_no_bytes() {
        assert_eq!(key("cmd-c"), b"");
        assert_eq!(key_in("cmd-c", kitty(KITTY_DISAMBIGUATE)), b"");
    }

    #[test]
    fn alt_and_windows_altgr_encode_across_platforms() {
        let press = |k: &Keystroke, mode: Mode, p: Platform| encode(k, mode, EventKind::Press, p);
        let rel = |k: &Keystroke, mode: Mode, p: Platform| encode(k, mode, EventKind::Release, p);
        let stroke = |modifiers, key: &str, key_char: Option<&str>| Keystroke {
            modifiers,
            key: key.into(),
            key_char: key_char.map(Into::into),
        };
        let (ev, dis) = (kitty(KITTY_REPORT_EVENTS), kitty(KITTY_DISAMBIGUATE));
        let alt = Modifiers::alt();
        let alt_shift = Modifiers {
            alt: true,
            shift: true,
            ..Modifiers::none()
        };
        let ctrl_alt = Modifiers {
            control: true,
            alt: true,
            ..Modifiers::none()
        };
        let alt_space = stroke(alt, "space", Some(" "));
        let alt_shift_key = stroke(alt_shift, "shift", None);
        let alt_shift_a = stroke(alt_shift, "a", Some("A"));
        let alt_gt = stroke(alt_shift, ".", Some(">"));
        let alt_a = stroke(alt, "a", None);
        for p in [Platform::Linux, Platform::Windows] {
            for mode in [Mode::default(), ev] {
                assert_eq!(press(&alt_space, mode, p), Some(b"\x1b ".to_vec()));
                assert_eq!(press(&alt_shift_key, mode, p), None);
                assert_eq!(press(&alt_shift_a, mode, p), Some(b"\x1bA".to_vec()));
                assert_eq!(press(&alt_gt, mode, p), Some(b"\x1b>".to_vec()));
                assert_eq!(press(&alt_a, mode, p), Some(b"\x1ba".to_vec()));
            }
            assert_eq!(press(&alt_space, dis, p), Some(b"\x1b[32;3u".to_vec()));
            assert_eq!(rel(&alt_space, ev, p), None);
        }
        assert_eq!(
            press(
                &stroke(alt, "space", Some("\u{00a0}")),
                Mode::default(),
                Platform::Mac
            ),
            Some("\u{00a0}".as_bytes().to_vec())
        );
        assert_eq!(
            press(&stroke(alt, "a", Some("å")), ev, Platform::Mac),
            Some("å".as_bytes().to_vec())
        );
        for (key, ch) in [
            ("q", "@"),
            ("7", "{"),
            ("8", "["),
            ("9", "]"),
            ("0", "}"),
            ("ß", "\\"),
            ("<", "|"),
            ("+", "~"),
        ] {
            let k = stroke(ctrl_alt, key, Some(ch));
            for mode in [Mode::default(), dis, kitty(KITTY_REPORT_ALL)] {
                assert_eq!(
                    press(&k, mode, Platform::Windows),
                    Some(ch.as_bytes().to_vec())
                );
            }
            assert_eq!(rel(&k, ev, Platform::Windows), None);
        }
        let ctrl_alt_c = stroke(ctrl_alt, "c", Some("\x03"));
        assert_eq!(
            press(&ctrl_alt_c, Mode::default(), Platform::Windows),
            Some(b"\x1b\x03".to_vec())
        );
        assert_eq!(
            press(&ctrl_alt_c, dis, Platform::Windows),
            Some(b"\x1b[99;7u".to_vec())
        );
    }

    #[test]
    fn paste_brackets_when_asked_and_sends_newlines_as_enter() {
        assert_eq!(paste("a\nb", Mode::default()), b"a\rb");
        let bracketed = Mode {
            bracketed_paste: true,
            ..Mode::default()
        };
        assert_eq!(paste("a\x1b[201~b", bracketed), b"\x1b[200~ab\x1b[201~");
        assert_eq!(
            paste("\x1b[\x1b[201~201~", bracketed),
            b"\x1b[200~\x1b[201~"
        );
        assert_eq!(
            paste("x\x1b[20\x1b[201~1~y", bracketed),
            b"\x1b[200~xy\x1b[201~"
        );
        assert_eq!(
            paste("a\x1b[\x1b[\x1b[201~201~201~b", bracketed),
            b"\x1b[200~ab\x1b[201~"
        );
    }
}
