use std::collections::BTreeMap;

use gpui_kit::{BoxShadow, Hsla, px, rgba};
use serde_json::{Map, Value};

use crate::util::Status;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Syntax {
    pub keyword: Hsla,
    pub string: Hsla,
    pub type_: Hsla,
    pub function: Hsla,
    pub number: Hsla,
    pub comment: Hsla,
    pub constant: Hsla,
}

macro_rules! tokens {
    ($($color:ident),* ; $($shadow:ident),* ; $($list:ident: $n:literal),* ; $($derived:ident),*) => {
        #[derive(Clone)]
        pub struct Theme {
            $(pub $color: Hsla,)*
            $(pub $shadow: Vec<BoxShadow>,)*
            $(pub $list: [Hsla; $n],)*
            pub syntax: Syntax,
            $(pub $derived: Hsla,)*
        }

        pub(super) fn parse(m: &Map<String, Value>) -> Result<Theme, String> {
            Ok(Theme {
                $($color: color(m, stringify!($color))?,)*
                $($shadow: shadows(m, stringify!($shadow))?,)*
                $($list: colors(m, stringify!($list))?,)*
                syntax: syntax(m)?,
                $($derived: Hsla::default(),)*
            })
        }
    };
}

tokens!(
    ground, panel, panel_line, code, card, card_hover, card_inset, fg, muted, line, accent,
    accent_fg, primary, primary_fg, hover, selected, selected_ring, selected_inactive, hit, popup,
    scrim, input, error, warning, success, wait, wait_dot, wait_bg, ready, ready_dot, ready_bg,
    fail, fail_dot, fail_bg, added, added_bg, modified, deleted, deleted_bg, conflict, untracked,
    line_highlight, text_selection;
    panel_shadow, shadow;
    ansi: 16, lanes: 8;
    window_bg, panel_bg, header_bg, popover_bg, popover_selected, segment_bg, panel_edge, active_bg,
    tab_active, tab_unfocused, user_bg, code_block_bg
);

pub(super) fn hex(s: &str) -> Option<Hsla> {
    let h = s.strip_prefix('#')?;
    let n = u32::from_str_radix(h, 16).ok()?;
    let n = match h.len() {
        6 => (n << 8) | 0xff,
        8 => n,
        _ => return None,
    };
    Some(rgba(n).into())
}

fn color(m: &Map<String, Value>, key: &str) -> Result<Hsla, String> {
    let v = m.get(key).ok_or(format!("{key} is missing"))?;
    v.as_str()
        .and_then(hex)
        .ok_or(format!("{key}: {v} is not #rrggbb or #rrggbbaa"))
}

fn colors<const N: usize>(m: &Map<String, Value>, key: &str) -> Result<[Hsla; N], String> {
    let v = m
        .get(key)
        .and_then(Value::as_array)
        .ok_or(format!("{key} is not a list"))?;
    let all: Option<Vec<Hsla>> = v.iter().map(|c| c.as_str().and_then(hex)).collect();
    let all = all.ok_or(format!("{key}: a color is not #rrggbb or #rrggbbaa"))?;
    all.try_into()
        .map_err(|_| format!("{key} needs {N} colors"))
}

fn shadows(m: &Map<String, Value>, key: &str) -> Result<Vec<BoxShadow>, String> {
    let v = m
        .get(key)
        .and_then(Value::as_array)
        .ok_or(format!("{key} is not a list"))?;
    v.iter()
        .map(|s| {
            let n = |k: &str| s[k].as_f64().unwrap_or(0.) as f32;
            let color = s["color"].as_str().and_then(hex);
            let color = color.ok_or(format!(
                "{key}: a shadow's color is not #rrggbb or #rrggbbaa"
            ))?;
            let shadow = BoxShadow::new(px(n("x")), px(n("y")), color)
                .blur_radius(px(n("blur")))
                .spread_radius(px(n("spread")));
            Ok(if s["inset"].as_bool() == Some(true) {
                shadow.inset()
            } else {
                shadow
            })
        })
        .collect()
}

fn syntax(m: &Map<String, Value>) -> Result<Syntax, String> {
    let s = m
        .get("syntax")
        .and_then(Value::as_object)
        .ok_or("syntax is not an object")?;
    let c = |k| color(s, k).map_err(|e| format!("syntax.{e}"));
    Ok(Syntax {
        keyword: c("keyword")?,
        string: c("string")?,
        type_: c("type")?,
        function: c("function")?,
        number: c("number")?,
        comment: c("comment")?,
        constant: c("constant")?,
    })
}

/// A theme file's light and dark tokens over those of the theme it extends.
pub(super) fn pair(v: &Value, bases: &BTreeMap<String, Value>) -> Result<(Theme, Theme), String> {
    // Existing custom themes keep Fleet as their base.
    let base = v["extends"].as_str().unwrap_or("Fleet");
    let base = bases
        .get(base)
        .ok_or(format!("extends {base}, which is not a bundled theme"))?;
    let side = |mode: &str| {
        let mut m = base[mode].as_object().cloned().unwrap_or_default();
        if let Some(own) = v[mode].as_object() {
            for (k, val) in own {
                if k == "syntax"
                    && let (Some(base_syn), Some(own_syn)) = (
                        m.get_mut("syntax").and_then(Value::as_object_mut),
                        val.as_object(),
                    )
                {
                    base_syn.extend(own_syn.clone());
                } else {
                    m.insert(k.clone(), val.clone());
                }
            }
        }
        parse(&m)
            .map(|t| t.derive(mode == "dark"))
            .map_err(|e| format!("{mode}.{e}"))
    };
    Ok((side("light")?, side("dark")?))
}

impl Theme {
    /// The surfaces the shell paints: the authored panel, the window and bands stepped away from it.
    fn derive(mut self, dark: bool) -> Self {
        let (black, white) = (gpui_kit::black(), gpui_kit::white());
        // `a` moved `w` of the way to opaque `b`.
        let mix = |a: Hsla, b: Hsla, w: f32| a.blend(b.opacity(w));
        let g = black.blend(self.ground);
        let p = g.blend(self.panel);
        let (f, a, u) = (p.blend(self.fg), p.blend(self.accent), g.blend(self.popup));
        self.panel_bg = p;
        if dark {
            self.window_bg = mix(g, black, 0.8);
            self.header_bg = mix(p, f, 0.10);
            self.popover_bg = mix(mix(self.header_bg, u, 0.25), f, 0.04);
            self.segment_bg = f.opacity(0.12);
        } else {
            self.window_bg = mix(g, f, 0.03);
            self.header_bg = mix(p, self.window_bg, 0.7);
            self.popover_bg = mix(u, white, 0.5);
            self.segment_bg = self.popover_bg;
        }
        let (edge, user, code) = if dark {
            (0.25, 0.15, 0.65)
        } else {
            (0.37, 0.09, 0.68)
        };
        self.panel_edge = mix(self.panel_bg.blend(self.panel_line), f, edge);
        self.active_bg = p.blend(self.selected);
        self.tab_active = self.header_bg.blend(self.selected);
        self.tab_unfocused = self.header_bg.blend(self.selected_inactive);
        // Dark popovers start lighter than panels, leaving less contrast for status inks.
        self.popover_selected = self.popover_bg.blend(Hsla {
            a: self.selected.a.min(if dark { 0.07 } else { 1. }),
            ..self.selected
        });
        self.user_bg = mix(self.panel_bg, a, user);
        self.code_block_bg = mix(self.panel_bg.blend(self.code), self.window_bg, code);
        self
    }

    pub fn status(&self, s: Status) -> Hsla {
        match s {
            Status::Modified | Status::Renamed => self.modified,
            Status::Added => self.added,
            Status::Deleted => self.deleted,
            Status::Untracked => self.untracked,
            Status::Conflict => self.conflict,
        }
    }

    /// A log graph lane's color.
    pub fn lane(&self, color: u32) -> Hsla {
        self.lanes[color as usize % self.lanes.len()]
    }
}
