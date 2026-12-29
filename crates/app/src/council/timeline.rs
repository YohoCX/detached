//! When the agents of a round worked, what they said and when they were quiet.

use std::collections::HashMap;

use detached_core::council::{Event, Run};
use gpui_kit::{AvailableSpace, Hsla, Pixels, TextRun, canvas, font, px, size};
use kit::basis::{small, tiny};
use kit::controls::tip;
use kit::fmt::took_ms;
use kit::patterns::empty;
use kit::tokens::{HAIR, height, text};

use super::*;

const NAME: f32 = 140.;
const TICK: f32 = 64.;

/// A line of the names of the stages.
fn line() -> f32 {
    height::line().into()
}

fn lane_height() -> f32 {
    f32::from(height::row()) * 2.
}

fn mark() -> Pixels {
    text::body()
}

fn ink(strength: f32, cx: &App) -> Hsla {
    Tone::Ink.color(cx).opacity(strength)
}

pub struct Stage {
    pub name: String,
    pub x: f32,
    pub label_x: f32,
    pub width: f32,
    pub line: usize,
    pub start: i64,
    pub duration: i64,
}

pub struct Tick {
    pub x: f32,
    pub label: String,
}

pub struct Diamond {
    pub x: f32,
    pub y: f32,
    pub events: Vec<usize>,
}

pub struct Lane {
    pub name: String,
    pub model: String,
    pub y: f32,
    pub diamonds: Vec<Diamond>,
}

pub struct Layout {
    pub start: i64,
    pub duration: i64,
    pub plot_left: f32,
    pub plot_right: f32,
    pub name_width: f32,
    pub stages: Vec<Stage>,
    pub ticks: Vec<Tick>,
    pub lanes: Vec<Lane>,
}

impl Layout {
    pub fn x(&self, time: i64) -> f32 {
        self.plot_left
            + ((time - self.start) as f32 / self.duration as f32).clamp(0., 1.)
                * (self.plot_right - self.plot_left)
    }
}

pub fn layout(run: &Run, width: f32, measure: impl Fn(&str) -> f32) -> Layout {
    let gap = f32::from(space::SM);
    let start = run
        .timeline
        .iter()
        .filter_map(Event::time)
        .min()
        .unwrap_or(0);
    let end = run
        .timeline
        .iter()
        .filter_map(Event::time)
        .max()
        .unwrap_or(start);
    let mut lanes: Vec<String> = Vec::new();
    for name in run.timeline.iter().map(lane) {
        if !name.is_empty() && !lanes.iter().any(|s| s == name) {
            lanes.push(name.into());
        }
    }
    let name_width = lanes
        .iter()
        .map(|s| measure(s))
        .fold(0., f32::max)
        .min(NAME);
    let mut data = Layout {
        start,
        duration: (end - start).max(1),
        plot_left: name_width + gap * 2.,
        plot_right: width - TICK,
        name_width,
        stages: vec![],
        ticks: vec![],
        lanes: vec![],
    };
    let mut stages: Vec<_> = run
        .timeline
        .iter()
        .filter(|e| e.kind == "stage" && e.time().is_some())
        .collect();
    stages.sort_by_key(|e| e.time());
    let mut ends = [data.plot_left; 2];
    for (i, e) in stages.iter().enumerate() {
        let time = e.time().unwrap_or(start);
        let x = data.x(time);
        let w = measure(&e.stage).min(data.plot_right - data.plot_left);
        let label_x = x.min(data.plot_right - w);
        let line = if label_x >= ends[0] { 0 } else { 1 };
        ends[line] = label_x + w + gap;
        data.stages.push(Stage {
            name: e.stage.clone(),
            x,
            label_x,
            width: w,
            line,
            start: time,
            duration: stages.get(i + 1).and_then(|e| e.time()).unwrap_or(end) - time,
        });
    }
    // Dense headers keep their full text in the tooltip.
    for i in 0..data.stages.len() {
        if let Some(next) = data.stages[i + 1..]
            .iter()
            .find(|s| s.line == data.stages[i].line)
        {
            data.stages[i].width = data.stages[i]
                .width
                .min((next.label_x - data.stages[i].label_x - gap).max(0.));
        }
    }
    let target = data.duration as f64 / ((data.plot_right - data.plot_left) / TICK).max(1.) as f64;
    let base = if data.duration >= 120_000 {
        60_000
    } else {
        1000
    };
    let mut step = base;
    for multiple in [1, 2, 5, 10, 15, 30, 60] {
        step = base * multiple;
        if step as f64 >= target {
            break;
        }
    }
    while (step as f64) < target {
        step *= 2;
    }
    for elapsed in (0..=data.duration).step_by(step as usize) {
        data.ticks.push(Tick {
            x: data.x(start + elapsed),
            label: elapsed_text(elapsed),
        });
    }
    for (i, name) in lanes.into_iter().enumerate() {
        let y = line() * 2. + i as f32 * lane_height();
        let model = run
            .participants
            .iter()
            .find(|p| p.name == name)
            .map(|p| {
                if p.actual_model.is_empty() {
                    &p.requested_model
                } else {
                    &p.actual_model
                }
            })
            .cloned()
            .unwrap_or_default();
        let mut diamonds: Vec<Diamond> = vec![];
        let mut findings: Vec<_> = run
            .timeline
            .iter()
            .enumerate()
            .filter(|(_, e)| e.kind == "findings" && lane(e) == name && e.time().is_some())
            .collect();
        findings.sort_by_key(|(_, e)| e.time());
        for (j, e) in findings {
            let x = data.x(e.time().unwrap_or(start));
            let overlap = f32::from(mark()) * 2.;
            if let Some(last) = diamonds.last_mut().filter(|d| x - d.x < overlap) {
                last.events.push(j);
            } else {
                diamonds.push(Diamond {
                    x,
                    y: y + gap * 2.,
                    events: vec![j],
                });
            }
        }
        data.lanes.push(Lane {
            name,
            model,
            y,
            diamonds,
        });
    }
    data
}

fn elapsed_text(ms: i64) -> String {
    took_ms(ms.max(0) as u64)
}

fn active_end(time: i64, next: i64) -> i64 {
    next.min(time.saturating_add(60_000))
}

/// The times under the lanes, and the stages over them.
fn grid(data: &Layout, cx: &App) -> Vec<AnyElement> {
    let top = line() * 2.;
    let bottom = top + data.lanes.len() as f32 * lane_height();
    let upright = |x: f32, strength: f32| {
        div()
            .absolute()
            .left(px(x))
            .top(px(top))
            .h(px(bottom - top))
            .border_l(HAIR)
            .border_color(ink(strength, cx))
            .into_any_element()
    };
    let ticks = data.ticks.iter().flat_map(|tick| {
        let time = div()
            .absolute()
            .left(px(tick.x))
            .top(px(bottom))
            .pl(space::XS)
            .child(tiny(tick.label.clone()).faint());
        [upright(tick.x, 0.06), time.into_any_element()]
    });
    let stages = data.stages.iter().enumerate().flat_map(|(i, stage)| {
        let words = format!(
            "{}\nStart: {} (+{})\nDuration: {}",
            stage.name,
            crate::util::when(stage.start / 1000),
            elapsed_text(stage.start - data.start),
            elapsed_text(stage.duration)
        );
        let name = div()
            .id(("council.timeline.stage", i))
            .test_support()
            .absolute()
            .left(px(stage.label_x))
            .top(px(stage.line as f32 * line()))
            .w(px(stage.width))
            .tooltip(tip(words))
            .child(small(stage.name.clone()).dim());
        [upright(stage.x, 0.25), name.into_any_element()]
    });
    ticks.chain(stages).collect()
}

/// The events of a lane by time, with when the next one comes.
fn spans<'a>(run: &'a Run, data: &Layout, name: &str) -> Vec<(usize, &'a Event, i64, i64)> {
    let mut events: Vec<_> = (run.timeline.iter().enumerate())
        .filter(|(_, e)| lane(e) == name)
        .filter_map(|(i, e)| Some((i, e, e.time()?)))
        .collect();
    events.sort_by_key(|(_, _, time)| *time);
    let next = |j: usize, e: &Event, time: i64| match events.get(j + 1) {
        Some((_, _, next)) => *next,
        None if matches!(e.kind.as_str(), "agent_done" | "agent_degraded") => time,
        None => data.start + data.duration,
    };
    let spans = events.iter().enumerate();
    spans
        .map(|(j, &(i, e, time))| (i, e, time, next(j, e, time)))
        .collect()
}

fn lane_items(run: &Run, data: &Layout, i: usize, cx: &App) -> Vec<AnyElement> {
    let of = &data.lanes[i];
    let gap = f32::from(space::SM);
    let name = column()
        .id(SharedString::from(format!(
            "council.timeline.lane.{}",
            of.name
        )))
        .test_support()
        .aria_label(of.name.clone())
        .tooltip(tip(format!("{}\n{}", of.name, of.model)))
        .absolute()
        .left_0()
        .top(px(of.y + gap))
        .w(px(data.name_width))
        .gap_0()
        .child(small(of.name.clone()))
        .child(tiny(of.model.clone()).faint());
    let mut items = vec![name.into_any_element()];
    let bar = |x: f32, w: f32| {
        div()
            .absolute()
            .left(px(x))
            .top(px(of.y + gap * 2.))
            .w(px(w.max(1.)))
            .h(height::row())
    };
    for (index, e, time, next) in spans(run, data, &of.name) {
        let until = active_end(time, next);
        let parts = [(time, until, false), (until, next, true)];
        for (part, (from, to, quiet)) in parts.into_iter().enumerate() {
            if to <= from {
                continue;
            }
            let quiet = quiet.then(|| format!("quiet {}", elapsed_text(to - from)));
            let words = format!(
                "{} · {}–{}{} · {}",
                of.name,
                elapsed_text(from - data.start),
                elapsed_text(to - data.start),
                quiet.as_ref().map_or(String::new(), |q| format!(" · {q}")),
                e.text.chars().take(240).collect::<String>()
            );
            let strength = if quiet.is_some() { 0.08 } else { 0.4 };
            let span = bar(data.x(from), data.x(to) - data.x(from))
                .id(SharedString::from(format!(
                    "council.timeline.span.{i}.{index}.{part}"
                )))
                .test_support()
                .aria_label(words.clone())
                .tooltip(tip(words))
                .flex()
                .items_center()
                .overflow_hidden()
                .bg(ink(strength, cx))
                .children(quiet.map(|q| tiny(q).faint()));
            items.push(span.into_any_element());
        }
        if next > time {
            // Where one event ends and the next begins.
            let edge = bar(data.x(time), 1.).bg(kit::colors(cx).pane);
            items.push(edge.into_any_element());
        }
    }
    let marks = of.diamonds.iter().enumerate().map(|(j, d)| {
        let words = d.events.iter().map(|&n| run.timeline[n].text.as_str());
        let words = words.collect::<Vec<_>>().join("\n");
        let shape = match d.events.len() {
            1 => "◆".to_string(),
            n => format!("◆{n}"),
        };
        div()
            .id(SharedString::from(format!(
                "council.timeline.diamond.{i}.{j}"
            )))
            .absolute()
            .left(px(d.x) - mark() / 2.)
            .top(px(d.y) - mark() / 2.)
            .h(mark())
            .line_height(mark())
            .text_size(mark())
            .text_color(ink(1., cx))
            .tooltip(tip(words))
            .child(shape)
            .into_any_element()
    });
    items.extend(marks);
    items
}

fn chart(run: &Run, data: &Layout, cx: &App) -> AnyElement {
    let lanes = (0..data.lanes.len()).flat_map(|i| lane_items(run, data, i, cx));
    div()
        .relative()
        .size_full()
        .children(grid(data, cx))
        .children(lanes)
        .into_any_element()
}

/// Each event with its time, for who does not see the chart.
fn events(run: &Run, start: i64) -> Vec<AnyElement> {
    let mut events: Vec<_> = (run.timeline.iter())
        .filter_map(|e| Some((e.time()?, e)))
        .collect();
    events.sort_by_key(|(time, _)| *time);
    let mut before = HashMap::new();
    let line = |(i, (time, e)): (usize, (i64, &Event))| {
        let agent = lane(e).to_owned();
        let quiet = before.insert(agent.clone(), time).and_then(|before| {
            let after = active_end(before, time);
            (time > after).then(|| format!(" · quiet {}", elapsed_text(time - after)))
        });
        let quiet = quiet.unwrap_or_default();
        let at = elapsed_text(time - start);
        let label = format!("{at} · {agent}{quiet} · {}", e.text);
        div()
            .id(("council.timeline.event", i))
            .test_support()
            .aria_label(label.clone())
            .px(space::SM)
            .child(tiny(label).dim().wraps())
            .into_any_element()
    };
    events.into_iter().enumerate().map(line).collect()
}

fn drawn(run: &Run, high: f32, cx: &Context<round::RunView>) -> impl IntoElement + use<> {
    let view = cx.entity();
    let data = run.clone();
    canvas(
        move |bounds, window, cx| {
            let font = font(kit::theme(cx).font.clone());
            let measure = |s: &str| {
                let words = TextRun {
                    len: s.len(),
                    font: font.clone(),
                    ..Default::default()
                };
                let (s, size) = (s.to_string().into(), text::small());
                let line = window.text_system().shape_line(s, size, &[words], None);
                line.width.into()
            };
            let layout = layout(&data, bounds.size.width.into(), measure);
            let mut content = view.update(cx, |_, cx| chart(&data, &layout, cx));
            let room = size(
                AvailableSpace::Definite(bounds.size.width),
                AvailableSpace::Definite(bounds.size.height),
            );
            content.prepaint_as_root(bounds.origin, room, window, cx);
            content
        },
        |_, mut content, window, cx| content.paint(window, cx),
    )
    .w_full()
    .min_w(px(NAME + TICK * 3.))
    .h(px(high))
}

pub(super) fn render(run: &Run, expanded: bool, cx: &Context<round::RunView>) -> AnyElement {
    if run.timeline.is_empty() {
        return column()
            .id("council.timeline")
            .test_support()
            .child(empty("This round was kept without its times."))
            .into_any_element();
    }
    let whole = layout(run, NAME + TICK * 3., |_| 0.);
    let high = line() * 3. + whole.lanes.len() as f32 * lane_height();
    let timed = run.timeline.iter().any(|e| e.time().is_some());
    let more = timed.then(|| {
        let words = if expanded {
            "Hide event times"
        } else {
            "Show event times"
        };
        let more = button("council.timeline.events", words).quiet();
        row().child(more.on_click(cx.listener(|view, _, _, cx| {
            view.timeline_events = !view.timeline_events;
            cx.notify();
        })))
    });
    let listed = (timed && expanded).then(|| events(run, whole.start));
    let lasted = format!("{} in all", elapsed_text(whole.duration));
    column()
        .id("council.timeline")
        .test_support()
        .gap(space::MD)
        .child(div().px(space::SM).child(small(lasted).dim()))
        .child(
            div()
                .id("council.timeline.scroll")
                .w_full()
                .px(space::SM)
                .overflow_x_scroll()
                .restrict_scroll_to_axis()
                .child(drawn(run, high, cx)),
        )
        .children(more)
        .child(
            column()
                .gap(space::XS)
                .children(listed.into_iter().flatten()),
        )
        .into_any_element()
}

fn lane(e: &Event) -> &str {
    if e.kind == "stage" {
        return "";
    }
    if e.agent.starts_with("synth") {
        "synthesize"
    } else if e.agent.starts_with("verify") {
        "verify"
    } else {
        &e.agent
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use detached_core::council::import;

    use super::*;

    #[test]
    fn timeline_layout_shares_stages_and_keeps_marks_inside_lanes() {
        let of = "../core/tests/fixtures/revmux/agent-host-plan/16-codex";
        let mut run = import(&Path::new(env!("CARGO_MANIFEST_DIR")).join(of)).unwrap();
        let event = |kind: &str, agent: &str, stage: &str, at: &str| Event {
            kind: kind.into(),
            agent: agent.into(),
            stage: stage.into(),
            at: at.into(),
            text: "Finding details".into(),
        };
        let name = run.participants[0].name.clone();
        run.timeline = vec![
            event("stage", "", "find", "2026-11-13T00:00:00Z"),
            event("findings", &name, "", "2026-11-13T00:00:00Z"),
            event("stage", "", "synthesis", "2026-11-13T00:01:58Z"),
            event("stage", "", "verify", "2026-11-13T00:01:59Z"),
            event("findings", &name, "", "2026-11-13T00:01:59Z"),
            event("findings", &name, "", "2026-11-13T00:02:00Z"),
        ];
        for width in [400., 600., 1800.] {
            let data = layout(&run, width, |s| s.chars().count() as f32 * 8.);
            assert_eq!(
                data.stages
                    .iter()
                    .map(|s| s.name.as_str())
                    .collect::<Vec<_>>(),
                ["find", "synthesis", "verify"]
            );
            assert_ne!(data.stages[1].line, data.stages[2].line);
            assert_eq!(data.stages[0].duration, 118_000);
            assert!(data.ticks.len() > 1);
            assert_eq!(data.ticks[0].label, "0s");
            assert!(data.ticks.windows(2).all(|t| t[0].x < t[1].x));
            assert!(
                data.ticks
                    .iter()
                    .all(|t| t.x >= data.plot_left && t.x <= data.plot_right)
            );
            assert!(data.name_width <= 140.);
            let lane = data.lanes.iter().find(|l| l.name == name).unwrap();
            assert_eq!(lane.diamonds.len(), 2);
            assert_eq!(lane.diamonds[1].events.len(), 2);
            let half_mark = f32::from(kit::tokens::text::body()) / 2.;
            for lane in &data.lanes {
                for diamond in &lane.diamonds {
                    assert!(diamond.y - half_mark >= lane.y);
                    assert!(
                        diamond.y + half_mark
                            <= lane.y + f32::from(kit::tokens::height::row()) * 2.
                    );
                    assert!(diamond.x - half_mark >= data.name_width);
                    assert!(diamond.x + half_mark < width);
                }
            }
        }
        run.timeline.truncate(2);
        run.timeline
            .push(event("findings", &name, "", "2026-11-13T00:00:10Z"));
        let short = layout(&run, 600., |s| s.len() as f32 * 8.);
        assert!(short.ticks.iter().any(|t| t.label.ends_with('s')));
    }

    #[test]
    fn lanes_come_only_from_present_events_and_keep_synthesize_separate() {
        let participant = |name: &str, model: &str| detached_core::council::Participant {
            name: name.into(),
            actual_model: model.into(),
            ..Default::default()
        };
        let event = |kind: &str, agent: &str, stage: &str, at: &str| Event {
            kind: kind.into(),
            agent: agent.into(),
            stage: stage.into(),
            at: at.into(),
            text: "step".into(),
        };
        let names = |run: &Run| -> Vec<String> {
            layout(run, 800., |s| s.len() as f32 * 8.)
                .lanes
                .into_iter()
                .map(|l| l.name)
                .collect()
        };

        let dialectic = Run {
            participants: vec![
                participant("thesis", "m-a"),
                participant("antithesis", "m-b"),
                participant("synthesize", "m-judge"),
            ],
            timeline: vec![
                event("stage", "", "argue", "2026-11-13T00:00:00Z"),
                event("agent_done", "thesis", "", "2026-11-13T00:00:10Z"),
                event("agent_done", "antithesis", "", "2026-11-13T00:00:12Z"),
                event("stage", "", "synthesize", "2026-11-13T00:00:12Z"),
                event("agent_done", "synthesize", "", "2026-11-13T00:00:20Z"),
            ],
            ..Default::default()
        };
        let data = layout(&dialectic, 800., |s| s.len() as f32 * 8.);
        assert_eq!(names(&dialectic), ["thesis", "antithesis", "synthesize"]);
        let synth = data.lanes.iter().find(|l| l.name == "synthesize").unwrap();
        assert_eq!(synth.model, "m-judge");
        assert!(!spans(&dialectic, &data, "synthesize").is_empty());

        let review = Run {
            participants: vec![
                participant("bugs", "m-a"),
                participant("merge", "m-b"),
                participant("verify-f1-1", "m-c"),
                participant("verify-f1-2", "m-c"),
            ],
            timeline: vec![
                event("stage", "", "find", "2026-11-13T00:00:00Z"),
                event("agent_done", "bugs", "", "2026-11-13T00:00:10Z"),
                event("stage", "", "merge", "2026-11-13T00:00:10Z"),
                event("agent_done", "merge", "", "2026-11-13T00:00:15Z"),
                event("stage", "", "verify", "2026-11-13T00:00:15Z"),
                event("agent_done", "verify-f1-1", "", "2026-11-13T00:00:20Z"),
                event("agent_done", "verify-f1-2", "", "2026-11-13T00:00:22Z"),
            ],
            ..Default::default()
        };
        assert_eq!(names(&review), ["bugs", "merge", "verify"]);

        let skipped = Run {
            participants: vec![participant("bugs", "m-a")],
            timeline: vec![
                event("stage", "", "find", "2026-11-13T00:00:00Z"),
                event("agent_done", "bugs", "", "2026-11-13T00:00:10Z"),
                event("stage", "", "merge", "2026-11-13T00:00:10Z"),
                event("stage", "", "verify", "2026-11-13T00:00:11Z"),
            ],
            ..Default::default()
        };
        assert_eq!(names(&skipped), ["bugs"]);

        let of = "../core/tests/fixtures/revmux/agent-host-plan/16-codex";
        let imported = import(&Path::new(env!("CARGO_MANIFEST_DIR")).join(of)).unwrap();
        let want = ["fit", "scope", "risk", "synthesize", "verify"];
        assert_eq!(names(&imported), want);
    }
}
