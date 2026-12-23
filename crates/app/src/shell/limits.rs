//! At the foot of the menu, the limits of the agents that are near their end.

use detached_core::adapters::{Provider, QUOTA_PROVIDERS};
use detached_core::backend::Limit;
use detached_core::chat_settings::Preset;
use detached_core::limits::covers;
use detached_core::sessions::MAIN;
use gpui_kit::{App, IntoElement, Pixels, SharedString, Window};
use kernel::calls::ScopeId;
use kernel::settings::Settings;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::On;
use kit::fmt::capitalize;
use kit::patterns::{ListRow, list_row, meter};
use kit::tokens::{HAIR, space, text, window as width};

use super::Shell;
use crate::pages;
use crate::util::{now, span};

/// The part of a limit past which the menu shows it, in percent.
const SHOWN: f64 = 70.;
const LOW: f64 = 90.;
/// Seconds after which what was read is called old.
const OLD: i64 = 30 * 60;

fn ended(limit: &Limit, now: i64) -> bool {
    limit.resets.is_some_and(|at| at as i64 / 1000 <= now)
}

fn age(limit: &Limit, now: i64) -> Option<i64> {
    Some(now - limit.read_at as i64 / 1000).filter(|age| *age > OLD)
}

fn covers_any(limit: &Limit, models: &[Option<&str>]) -> bool {
    models.iter().any(|model| covers(limit, *model))
}

/// The most used one that counts any of `models`; another, or one whose reset has passed, only
/// when there is no better.
fn nearest<'a>(limits: &'a [Limit], models: &[Option<&str>], now: i64) -> Option<&'a Limit> {
    let fits = |l: &Limit| (covers_any(l, models), !ended(l, now));
    limits.iter().max_by(|a, b| {
        let by_use = a.used.total_cmp(&b.used);
        fits(a).cmp(&fits(b)).then(by_use)
    })
}

/// Models used by open missions on `provider`, else the provider's default model.
fn models_in_use(
    provider: &str,
    scope: &ScopeId,
    preset: &Preset,
    cx: &App,
) -> Vec<Option<String>> {
    let ws = Workspace::get(cx);
    let open = |id: &str| id == MAIN || ws.sessions().iter().any(|s| s.visible() && s.id == id);
    let mut models = Vec::new();
    for chat in kernel::chat::all(scope, cx) {
        let chat = chat.read(cx);
        if chat.provider.id != provider || !chat.owner().is_none_or(|(_, id)| open(id)) {
            continue;
        }
        let raw = chat
            .current()
            .and_then(|s| s.read(cx).option("model"))
            .or(chat.model.as_deref());
        let resolved = raw
            .and_then(|m| preset.resolve(provider, Some(m)))
            .or_else(|| preset.model(provider))
            .map(str::to_owned);
        if !models.contains(&resolved) {
            models.push(resolved);
        }
    }
    if models.is_empty() {
        models.push(preset.model(provider).map(str::to_owned));
    }
    models
}

/// A limit's name, with its models' when it is not of those in use.
fn label(limit: &Limit, in_use: bool) -> String {
    let name = match limit.name.as_str() {
        "5h" => "5-hour",
        name => name,
    };
    if in_use || !matches!(name, "5-hour" | "Week") {
        return name.into();
    }
    let of: Vec<_> = limit.of.iter().map(|f| capitalize(f)).collect();
    format!("{} {name}", of.join(" and "))
}

/// All that is known of a limit, in a line.
fn told(agent: &str, limit: &Limit, in_use: bool, now: i64) -> String {
    let name = label(limit, in_use);
    let (ended, used) = (ended(limit, now), limit.used.clamp(0., 100.));
    let stale = if ended { ", stale ·" } else { "," };
    let left = 100. - used;
    let mut line = format!("{agent} · {name}{stale} {left:.0}% left · {used:.0}% used");
    match limit.resets {
        Some(_) if ended => line += " · Reset time passed",
        Some(at) => line += &format!(" · Resets in {}", span(at as i64 / 1000 - now)),
        None => {}
    }
    if let Some(age) = age(limit, now) {
        line += &format!(" · Data from {} ago", span(age));
    }
    line
}

fn text_width(words: &str, size: Pixels, window: &Window, cx: &App) -> Pixels {
    let words = SharedString::from(words.to_owned());
    let mut run = window.text_style().to_run(words.len());
    run.font = gpui_kit::font(kit::theme(cx).font.clone());
    window
        .text_system()
        .shape_line(words, size, &[run], None)
        .width()
}

fn row(
    provider: &Provider,
    limits: &[Limit],
    models: &[Option<&str>],
    now: i64,
    window: &Window,
    cx: &App,
) -> Option<ListRow> {
    let limit = nearest(limits, models, now)?;
    let (id, name) = (provider.id, provider.short_name);
    let left = 100. - limit.used.clamp(0., 100.);
    let word = format!("{left:.0}% left");
    let tone = match limit.used >= LOW {
        _ if age(limit, now).is_some() => Tone::Faint,
        true => Tone::Waits,
        false => Tone::Dim,
    };
    let lines: Vec<_> = limits
        .iter()
        .map(|l| told(name, l, covers_any(l, models), now))
        .collect();
    let inner = width::rail() - space::SM * 4.;
    let name_w = text_width(name, text::small(), window, cx);
    let word_w = text_width(&word, text::tiny(), window, cx);
    let available = inner - name_w - word_w - space::ROW - space::SM - HAIR * 2.;
    let bar = meter(
        SharedString::from(format!("rail.meter.{id}")),
        word.clone(),
        left as f32 / 100.,
    )
    .tone(tone)
    .fit(available);
    Some(
        list_row(SharedString::from(format!("rail.limit.{id}")), name)
            .on(On::Ground)
            .says(format!("{name} {word}"))
            .tip(lines.join("\n"))
            .trailing(bar)
            .on_click(|_, window, cx| pages::open(pages::USAGE, window, cx)),
    )
}

impl Shell {
    pub(super) fn limits(&self, window: &Window, cx: &App) -> Vec<impl IntoElement + use<>> {
        let Some(all) = self.quota.read(cx).value.as_ref() else {
            return vec![];
        };
        let (scope, now) = (Workspace::get(cx).scope().id().clone(), now());
        let preset = Settings::in_scope(cx, &scope)
            .map(Preset::read)
            .unwrap_or_default();
        QUOTA_PROVIDERS
            .into_iter()
            .filter(|p| kernel::session::limits::supported(p, &scope, cx))
            .filter_map(|provider| {
                let limits: Vec<Limit> = all
                    .current(provider.id)
                    .iter()
                    .filter(|l| !l.disabled)
                    .cloned()
                    .collect();
                let owned = models_in_use(provider.id, &scope, &preset, cx);
                let models: Vec<Option<&str>> = owned.iter().map(Option::as_deref).collect();
                let near = |l: &Limit| l.used >= SHOWN && !ended(l, now);
                nearest(&limits, &models, now).filter(|l| near(l))?;
                row(provider, &limits, &models, now, window, cx)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limit(name: &str, used: f64, resets: Option<u64>) -> Limit {
        Limit {
            name: name.into(),
            used,
            resets,
            read_at: 1_000_000,
            of: vec![],
            disabled: false,
        }
    }

    #[test]
    fn what_was_read_is_old_after_half_an_hour() {
        let week = limit("Week", 42., None);
        for (minutes, old) in [(29, None), (30, None), (31, Some(31 * 60))] {
            assert_eq!(age(&week, 1000 + minutes * 60), old);
        }
    }

    #[test]
    fn the_limit_that_ends_first_is_shown_and_a_passed_one_only_alone() {
        assert!(nearest(&[], &[None], 0).is_none());
        let (day, week) = (limit("5h", 41., None), limit("Week", 83., Some(50_000)));
        let both = [day, week];
        assert_eq!(nearest(&both, &[None], 10).unwrap().name, "Week");
        assert_eq!(nearest(&both, &[None], 60).unwrap().name, "5h");
        assert_eq!(nearest(&both[1..], &[None], 60).unwrap().name, "Week");
    }

    #[test]
    fn nearest_follows_the_models_in_use_and_tip_names_other_groups() {
        let mut gemini = limit("Week", 69., Some(4_600_000));
        gemini.of = vec!["gemini".into()];
        let mut claude = limit("Claude and GPT models", 100., Some(4_600_000));
        claude.of = vec!["claude".into(), "gpt".into()];
        let both = [gemini, claude];
        assert_eq!(nearest(&both, &[None], 1000).unwrap().name, "Week");
        assert_eq!(
            nearest(&both, &[Some("gemini-4-neon")], 1000).unwrap().name,
            "Week"
        );
        assert_eq!(
            nearest(&both, &[Some("claude-opus-5-6")], 1000)
                .unwrap()
                .name,
            "Claude and GPT models"
        );
        assert_eq!(
            nearest(
                &both,
                &[Some("gemini-4-neon"), Some("claude-opus-5-6")],
                1000
            )
            .unwrap()
            .name,
            "Claude and GPT models"
        );
        assert!(
            told("Antigravity", &both[0], false, 1000).starts_with("Antigravity · Gemini Week,")
        );
        assert!(
            told("Antigravity", &both[1], false, 1000)
                .starts_with("Antigravity · Claude and GPT models,")
        );
    }

    #[test]
    fn a_limit_is_told_in_a_line() {
        let week = limit("Week", 90., Some(4_600_000));
        assert_eq!(
            told("Claude", &week, true, 1000),
            "Claude · Week, 10% left · 90% used · Resets in 1 h 0 min"
        );
        assert_eq!(
            told("Codex", &week, true, 1000 + 14 * 86_400),
            "Codex · Week, stale · 10% left · 90% used · Reset time passed · Data from 14 d 0 h ago"
        );
    }
}
