//! A theme's file: the colors of its light and of its dark, over those of the theme it extends.

use std::sync::LazyLock;

use gpui_kit::{Hsla, SharedString, rgba};
use serde_json::{Map, Value};

use super::{Colors, pick};

/// What a file that names no other is over.
pub const DEFAULT: &str = "Graphite";

const FILES: [&str; 4] = [
    include_str!("../../themes/graphite.json"),
    include_str!("../../themes/fleet.json"),
    include_str!("../../themes/dracula.json"),
    include_str!("../../themes/catppuccin.json"),
];

/// A theme in the light or in the dark.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub colors: Colors,
    pub ansi: [Hsla; 16],
    pub lanes: [Hsla; 8],
}

#[derive(Clone, Debug, PartialEq)]
pub struct File {
    pub light: Look,
    pub dark: Look,
    /// None is the system's.
    pub font: Option<SharedString>,
    pub mono: Option<SharedString>,
}

impl File {
    pub fn look(&self, dark: bool) -> &Look {
        if dark { &self.dark } else { &self.light }
    }
}

impl Default for File {
    fn default() -> Self {
        BUNDLED[0].file.clone()
    }
}

struct Bundled {
    name: String,
    json: Value,
    file: File,
}

static BUNDLED: LazyLock<Vec<Bundled>> = LazyLock::new(|| {
    let read = |text: &&str| {
        let json: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
        let file = over(&json, &json)?;
        let name = json["name"].as_str().unwrap_or_default().into();
        Ok(Bundled { name, json, file })
    };
    let all: Result<_, String> = FILES.iter().map(read).collect();
    all.unwrap_or_else(|e| panic!("a theme of the kit: {e}"))
});

/// `name`, or the default for a theme that is no longer here.
pub fn current(name: &str) -> &str {
    match name {
        "Stillness" | "Indigo" | "Slate" | "Classic" => DEFAULT,
        name => name,
    }
}

fn find(name: &str) -> Option<&'static Bundled> {
    BUNDLED.iter().find(|t| t.name == current(name))
}

pub fn names() -> impl Iterator<Item = &'static str> {
    BUNDLED.iter().map(|t| t.name.as_str())
}

pub fn bundled(name: &str) -> Option<&'static File> {
    find(name).map(|t| &t.file)
}

/// The file of a theme of one's own to start from.
pub fn starter() -> String {
    FILES[0].replacen(
        &format!("\"name\": \"{DEFAULT}\""),
        &format!("\"name\": \"My theme\",\n  \"extends\": \"{DEFAULT}\""),
        1,
    )
}

/// The theme of a file, or what is wrong with it.
pub fn read(json: &Value) -> Result<File, String> {
    let base = json["extends"].as_str().unwrap_or(DEFAULT);
    let base = find(base).ok_or(format!("extends {base}, which is not a bundled theme"))?;
    over(json, &base.json)
}

/// A newer token and the older one a file that does not name it had in its place.
const FOLLOWS: [(&str, &str); 11] = [
    ("primary", "accent"),
    ("primary_hover", "accent"),
    ("primary_fg", "accent_fg"),
    ("faint", "muted"),
    ("ring", "line"),
    ("lift", "card"),
    ("lift_hover", "card_hover"),
    ("bubble", "card"),
    ("tag", "selected"),
    ("primary_hover", "primary"),
    ("run", "modified"),
];

fn over(json: &Value, base: &Value) -> Result<File, String> {
    let look = |mode: &str| {
        let mut all = base[mode].as_object().cloned().unwrap_or_default();
        for (key, own) in json[mode].as_object().into_iter().flatten() {
            let follow = FOLLOWS.iter().filter(|(_, old)| old == key);
            for (new, _) in follow.filter(|(new, _)| json[mode].get(new).is_none()) {
                all.insert((*new).into(), own.clone());
            }
            match (all.get_mut(key), own) {
                (Some(Value::Object(all)), Value::Object(own)) => all.extend(own.clone()),
                _ => _ = all.insert(key.clone(), own.clone()),
            }
        }
        parse(&all, mode == "dark").map_err(|e| format!("{mode}.{e}"))
    };
    let font = |key: &str| json[key].as_str().map(|f| f.to_owned().into());
    Ok(File {
        light: look("light")?,
        dark: look("dark")?,
        font: font("font"),
        mono: font("mono_font"),
    })
}

fn hex(s: &str) -> Option<Hsla> {
    let digits = s.strip_prefix('#')?;
    let n = u32::from_str_radix(digits, 16).ok()?;
    match digits.len() {
        6 => Some(rgba((n << 8) | 0xff).into()),
        8 => Some(rgba(n).into()),
        _ => None,
    }
}

fn color(all: &Map<String, Value>, key: &str) -> Result<Hsla, String> {
    let at = all.get(key).ok_or(format!("{key} is missing"))?;
    (at.as_str().and_then(hex)).ok_or(format!("{key}: {at} is not #rrggbb or #rrggbbaa"))
}

fn colors<const N: usize>(all: &Map<String, Value>, key: &str) -> Result<[Hsla; N], String> {
    let list = (all.get(key).and_then(Value::as_array)).ok_or(format!("{key} is not a list"))?;
    let list: Option<Vec<_>> = list.iter().map(|c| c.as_str().and_then(hex)).collect();
    let list = list.ok_or(format!("{key}: a color is not #rrggbb or #rrggbbaa"))?;
    let wrong = |_| format!("{key} needs {N} colors");
    list.try_into().map_err(wrong)
}

fn parse(all: &Map<String, Value>, dark: bool) -> Result<Look, String> {
    let of = |key| color(all, key);
    let syntax = (all.get("syntax").and_then(Value::as_object)).ok_or("syntax is not an object")?;
    let code = |key| color(syntax, key).map_err(|e| format!("syntax.{e}"));
    let popup = of("popup")?;
    let primary = of("primary")?;
    let onpri = of("primary_fg")?;
    let colors = Colors {
        bg: of("ground")?,
        pane: of("panel")?,
        // On a light sheet what asks for an answer is white with an edge.
        card: if dark { of("card")? } else { popup },
        code: of("code")?,
        bub: of("bubble")?,
        input: popup,
        popover: popup,
        t1: of("fg")?,
        t2: of("muted")?,
        t3: of("faint")?,
        line: of("line")?,
        ring: of("ring")?,
        lift: of("lift")?,
        lift2: of("lift_hover")?,
        hov: of("hover")?,
        sel: of("selected")?,
        at: of("tag")?,
        pri: primary,
        pri2: of("primary_hover")?,
        onpri,
        good: of("success")?,
        bad: of("error")?,
        wait: of("wait_dot")?,
        run: of("run_dot")?,
        wait_word: of("wait")?,
        run_word: of("run")?,
        kw: code("keyword")?,
        ty: code("type")?,
        func: code("function")?,
        string: code("string")?,
        number: code("number")?,
        tog: primary,
        knob: onpri,
        off: pick(dark, (super::WHITE, 14.), (super::BLACK, 15.)),
        data: self::colors(all, "data")?,
        grounded: false,
    };
    Ok(Look {
        colors,
        ansi: self::colors(all, "ansi")?,
        lanes: self::colors(all, "lanes")?,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_bad_color_says_which_and_why() {
        let e = read(&json!({"dark": {"fg": "red"}})).unwrap_err();
        assert_eq!(e, r#"dark.fg: "red" is not #rrggbb or #rrggbbaa"#);
        let e = read(&json!({"light": {"ansi": ["#000000"]}})).unwrap_err();
        assert_eq!(e, "light.ansi needs 16 colors");
        assert!(read(&json!({"extends": "Nope"})).is_err());
    }

    #[test]
    fn a_theme_extends_any_bundled_one() {
        for name in names() {
            let base = bundled(name).unwrap();
            let own = json!({"extends": name, "dark": {"primary": "#ff0000"}});
            let own = read(&own).unwrap();
            assert_eq!(own.light, base.light, "{name}");
            assert_eq!(own.dark.colors.pri, hex("#ff0000").unwrap(), "{name}");
            assert_eq!(own.dark.colors.t1, base.dark.colors.t1, "{name}");
        }
    }

    #[test]
    fn a_theme_changes_one_color_of_code() {
        let own = read(&json!({"dark": {"syntax": {"keyword": "#ff0000"}}})).unwrap();
        let base = bundled(DEFAULT).unwrap();
        assert_eq!(own.light, base.light);
        assert_eq!(own.dark.colors.kw, hex("#ff0000").unwrap());
        assert_eq!(own.dark.colors.string, base.dark.colors.string);
    }

    #[test]
    fn a_theme_no_longer_bundled_opens_as_the_default() {
        let default = bundled(DEFAULT).unwrap();
        for name in ["Stillness", "Slate", "Indigo", "Classic"] {
            assert_eq!(bundled(name), Some(default), "{name}");
            let own = read(&json!({"extends": name})).unwrap();
            assert_eq!(own.light, default.light, "{name}");
        }
        assert_ne!(bundled("Fleet"), Some(default));
    }

    #[test]
    fn a_file_without_the_newer_tokens_keeps_its_own_colors_in_their_place() {
        let own = json!({"light": {"muted": "#112233", "card": "#445566", "bubble": "#778899"}});
        let own = read(&own).unwrap();
        let (light, base) = (own.light.colors, bundled(DEFAULT).unwrap().dark);
        let want = ["#112233", "#445566", "#778899"].map(|h| hex(h).unwrap());
        assert_eq!([light.t3, light.lift, light.bub], want);
        assert_eq!(own.dark, base);
    }

    #[test]
    fn the_starter_is_a_theme_of_ones_own() {
        let own: Value = serde_json::from_str(&starter()).unwrap();
        assert_eq!(own["name"], "My theme");
        assert_eq!(read(&own).as_ref(), Ok(bundled(DEFAULT).unwrap()));
    }

    #[test]
    fn the_default_has_the_approved_colors() {
        let of = |c: Colors| [c.bg, c.pane, c.bub, c.pri];
        let default = bundled(DEFAULT).unwrap();
        let light = ["#f3f3f4", "#ffffff", "#f1f1f2", "#1b1b1e"].map(|h| hex(h).unwrap());
        assert_eq!(of(default.light.colors), light);
        let dark = ["#0a0a0b", "#121214", "#1d1d20", "#ededef"].map(|h| hex(h).unwrap());
        assert_eq!(of(default.dark.colors), dark);
    }
}
