//! How the findings of a round came to be: who raised them, what they merged into and the verdicts.

use detached_core::council::{Finding, Run};
use gpui_kit::{AvailableSpace, PathBuilder, canvas, point, px, size};
use kit::basis::{small, tiny};
use kit::controls::dot;
use kit::patterns::list_row;
use kit::tokens::{HAIR, LINE, height, radius};

use super::*;

const COLUMN: f32 = 240.;
const GUTTER: f32 = 64.;

fn head() -> f32 {
    f32::from(height::row()) + f32::from(space::MD)
}

fn card() -> f32 {
    f32::from(height::words()) * 3. + f32::from(space::XS) * 2. + f32::from(HAIR) * 2.
}

fn step() -> f32 {
    card() + f32::from(space::SM)
}

#[derive(Clone, Copy, Debug)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn left(self) -> (f32, f32) {
        (self.x, self.y + self.h / 2.)
    }

    pub fn right(self) -> (f32, f32) {
        (self.x + self.w, self.y + self.h / 2.)
    }
}

pub struct Node {
    pub column: usize,
    pub rect: Rect,
    pub agent: Option<usize>,
    pub finding: Option<Finding>,
    pub status: Option<String>,
}

pub struct Link {
    pub source: usize,
    pub target: usize,
    pub from: (f32, f32),
    pub to: (f32, f32),
}

pub struct Layout {
    pub width: f32,
    pub height: f32,
    pub nodes: Vec<Node>,
    pub edges: Vec<Link>,
}

pub fn layout(run: &Run, width: f32) -> Layout {
    let width = width.max(COLUMN * 4. + GUTTER * 3.);
    let column = (width - GUTTER * 3.) / 4.;
    let mut layout = Layout {
        width,
        height: head(),
        nodes: vec![],
        edges: vec![],
    };
    let agent = |f: &Finding| {
        run.participants
            .iter()
            .position(|p| f.sources.contains(&p.name))
    };
    let mut add = |col, row: f32, finding: Option<&Finding>, agent, status: Option<String>| {
        let rect = Rect {
            x: col as f32 * (column + GUTTER),
            y: head() + row * step(),
            w: column,
            h: card(),
        };
        layout.height = layout.height.max(rect.y + rect.h + f32::from(space::SM));
        layout.nodes.push(Node {
            column: col,
            rect,
            agent,
            finding: finding.cloned(),
            status,
        });
        layout.nodes.len() - 1
    };
    let mut raw_order: Vec<_> = (0..run.stages.raw.len()).collect();
    raw_order.sort_by_key(|&i| agent(&run.stages.raw[i]).unwrap_or(run.participants.len()));
    let mut raw_rows = vec![0.; raw_order.len()];
    for (row, &i) in raw_order.iter().enumerate() {
        raw_rows[i] = row as f32;
    }
    let agents: Vec<_> = run
        .participants
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let rows: Vec<_> = raw_order
                .iter()
                .filter(|&&r| run.stages.raw[r].sources.contains(&p.name))
                .map(|&r| raw_rows[r])
                .collect();
            let row = match (rows.first(), rows.last()) {
                (Some(a), Some(b)) => (a + b) / 2.,
                _ => raw_order.len() as f32 + i as f32,
            };
            add(0, row, None, Some(i), None)
        })
        .collect();
    let mut raws = vec![0; raw_order.len()];
    for &i in &raw_order {
        let f = &run.stages.raw[i];
        raws[i] = add(1, raw_rows[i], Some(f), agent(f), None);
    }
    let mut merged_order: Vec<_> = (0..run.stages.merged.len()).collect();
    let barycenter = |i| {
        let rows: Vec<_> = run
            .stages
            .lineage
            .iter()
            .filter(|l| l.merged == Some(i))
            .filter_map(|l| raw_rows.get(l.raw))
            .collect();
        if rows.is_empty() {
            i as f32
        } else {
            rows.iter().copied().sum::<f32>() / rows.len() as f32
        }
    };
    merged_order.sort_by(|&a, &b| barycenter(a).total_cmp(&barycenter(b)));
    let mut merged = vec![0; merged_order.len()];
    let mut pairs = vec![];
    for (row, &i) in merged_order.iter().enumerate() {
        let f = &run.stages.merged[i];
        merged[i] = add(2, row as f32, Some(f), agent(f), None);
        if let Some(o) = run.stages.outcomes.iter().find(|o| o.merged == i) {
            let verdict = add(
                3,
                row as f32,
                Some(&o.finding),
                agent(f),
                Some(o.verdict.clone()),
            );
            pairs.push((merged[i], verdict));
        }
    }
    let verified: Vec<_> = if run.stages.verified.is_empty() {
        run.findings.iter().chain(&run.set_aside).collect()
    } else {
        run.stages.verified.iter().collect()
    };
    let mut next = merged.len();
    let mut shown: Vec<(String, usize)> = vec![];
    for &i in &raw_order {
        let f = &run.stages.raw[i];
        for (a, p) in run.participants.iter().enumerate() {
            if f.sources.contains(&p.name) {
                pairs.push((agents[a], raws[i]));
            }
        }
        let lineage = run.stages.lineage.iter().find(|l| l.raw == i);
        let target = lineage
            .and_then(|l| l.merged)
            .and_then(|m| merged.get(m))
            .copied();
        let fallback = (!run.stages.merged_available)
            .then(|| {
                lineage
                    .and_then(|l| l.verified)
                    .and_then(|v| verified.get(v))
            })
            .flatten();
        let target = target.or_else(|| {
            fallback.and_then(|v| {
                shown
                    .iter()
                    .find(|(id, _)| id == &v.id)
                    .map(|(_, node)| *node)
            })
        });
        let target = target.unwrap_or_else(|| {
            let row = next as f32;
            next += 1;
            let node = add(
                2,
                row,
                Some(f),
                agent(f),
                Some(
                    if run.stages.merged_available {
                        "dropped"
                    } else {
                        "synthesis unavailable"
                    }
                    .into(),
                ),
            );
            if let Some(v) = fallback {
                let verdict = add(3, row, Some(v), agent(f), v.verdict.clone());
                shown.push((v.id.clone(), node));
                pairs.push((node, verdict));
            }
            node
        });
        pairs.push((raws[i], target));
    }
    if !run.stages.merged_available {
        let judged = run.stages.outcomes.iter().map(|o| &o.finding.id);
        let told: Vec<_> = shown.iter().map(|(id, _)| id).chain(judged).collect();
        for f in verified.iter().filter(|f| !told.contains(&&f.id)) {
            add(3, next as f32, Some(f), agent(f), f.verdict.clone());
            next += 1;
        }
    }
    for (source, target) in pairs {
        layout.edges.push(Link {
            source,
            target,
            from: layout.nodes[source].rect.right(),
            to: layout.nodes[target].rect.left(),
        });
    }
    layout
}

/// The lines between the cards; those of the picked card are stronger.
fn edges(links: Vec<Link>, picked: Option<usize>) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |b, _, window, cx| {
            let at = |(x, y): (f32, f32)| b.origin + point(px(x), px(y));
            let ink = Tone::Ink.color(cx);
            for link in &links {
                let mid = (link.from.0 + link.to.0) / 2.;
                let mut path = PathBuilder::stroke(LINE);
                path.move_to(at(link.from));
                path.cubic_bezier_to(at(link.to), at((mid, link.from.1)), at((mid, link.to.1)));
                let near = picked.is_some_and(|n| n == link.source || n == link.target);
                if let Ok(path) = path.build() {
                    window.paint_path(path, ink.opacity(if near { 0.7 } else { 0.2 }));
                }
            }
        },
    )
    .absolute()
    .inset_0()
}

fn finding_card(
    run: &Run,
    i: usize,
    n: &Node,
    f: &Finding,
    picked: bool,
    cx: &Context<round::RunView>,
) -> AnyElement {
    let status = n.status.as_deref();
    let settled = status.is_some_and(|s| !matches!(s, "confirmed" | "refined" | "unverified"));
    let sort = match status {
        Some(s) => format!("{} · {s}", f.severity),
        None => f.severity.clone(),
    };
    let said = status.filter(|_| !f.said.is_empty());
    let why = said.map(|s| format!("\n{s}: {}", f.said));
    let tip = format!(
        "{}\n{}:{}{}",
        f.title,
        f.file,
        f.line,
        why.unwrap_or_default()
    );
    let mut shown = run.findings.iter().chain(&run.set_aside);
    let shown = shown.find(|v| v.id == f.id).unwrap_or(f).clone();
    let tone = if settled {
        Tone::Dim
    } else {
        finding::tone(&f.severity)
    };
    let id = SharedString::from(format!("council.flow.{}.{}", n.column, f.id));
    list_row(id, f.title.clone())
        .lines(2)
        .under(sort.clone())
        .says(format!("{} · {sort}", f.title))
        .tip(tip)
        .tone(if settled { Tone::Dim } else { Tone::Ink })
        .leading(dot(tone, f.severity.clone()))
        .picked(picked)
        .on_click(cx.listener(move |v, _, _, cx| {
            v.select(&shown, cx);
            v.flow_selection = Some(i);
        }))
        .into_any_element()
}

fn agent_card(run: &Run, i: usize) -> AnyElement {
    let p = &run.participants[i];
    let model = match p.actual_model.as_str() {
        "" => &p.requested_model,
        model => model,
    };
    let tip = format!("{}\n{model}", p.name);
    list_row(("council.flow.agent", i), p.name.clone())
        .under(model.to_owned())
        .says(tip.clone())
        .tip(tip)
        .leading(Icon::Agent.size(kit::tokens::ICON_SMALL))
        .into_any_element()
}

fn cards(
    run: &Run,
    layout: Layout,
    picked: Option<usize>,
    cx: &Context<round::RunView>,
) -> AnyElement {
    let column = (layout.width - GUTTER * 3.) / 4. + GUTTER;
    let heads = ["Agents", "Raised", "Merged", "Verdict"];
    let heads = heads.into_iter().enumerate().map(|(i, name)| {
        div()
            .absolute()
            .left(px(i as f32 * column))
            .pl(space::SM)
            .child(tiny(name).faint())
    });
    let nodes = layout.nodes.iter().enumerate().map(|(i, n)| {
        let inner = match &n.finding {
            Some(f) => finding_card(run, i, n, f, picked == Some(i), cx),
            None => agent_card(run, n.agent.unwrap_or_default()),
        };
        div()
            .absolute()
            .left(px(n.rect.x))
            .top(px(n.rect.y))
            .w(px(n.rect.w))
            .h(px(n.rect.h))
            .flex()
            .flex_col()
            .justify_center()
            .overflow_hidden()
            .rounded(radius::ROW)
            .border(HAIR)
            .border_color(kit::colors(cx).line)
            .bg(kit::colors(cx).pane)
            .child(inner)
    });
    let nodes: Vec<_> = nodes.collect();
    div()
        .relative()
        .w(px(layout.width))
        .h(px(layout.height))
        .child(edges(layout.edges, picked))
        .children(heads)
        .children(nodes)
        .into_any_element()
}

/// "12 found → 8 merged → 5 confirmed · 2 rejected".
fn summary(run: &Run) -> String {
    let verified: Vec<_> = match run.stages.verified.is_empty() {
        true => run.findings.iter().chain(&run.set_aside).collect(),
        false => run.stages.verified.iter().collect(),
    };
    let of = |words: &[&str]| {
        let verdict = |f: &&&Finding| f.verdict.as_deref().is_some_and(|v| words.contains(&v));
        verified.iter().filter(verdict).count()
    };
    let rejected = match of(&["rejected"]) {
        0 => String::new(),
        n => format!(" · {n} rejected"),
    };
    format!(
        "{} found → {} merged → {} confirmed{rejected}",
        run.stages.raw.len(),
        run.stages.merged.len(),
        of(&["confirmed", "refined"]),
    )
}

/// What sits over the chart, and whether there is no raw-finding flow to summarize.
fn note(run: &Run) -> (String, bool) {
    if !run.stages.raw.is_empty() {
        return (summary(run), false);
    }
    let has_findings = !run.findings.is_empty()
        || !run.set_aside.is_empty()
        || !run.stages.merged.is_empty()
        || !run.stages.verified.is_empty();
    let text = match has_findings {
        true => "This round was kept without what each agent found first.",
        false => "Nothing found",
    };
    (text.into(), true)
}

pub(super) fn render(run: &Run, picked: Option<usize>, cx: &Context<round::RunView>) -> AnyElement {
    let least = COLUMN * 4. + GUTTER * 3.;
    // The height is the same at any width.
    let high = layout(run, least).height;
    let view = cx.entity();
    let data = run.clone();
    let chart = canvas(
        move |bounds, window, cx| {
            let layout = layout(&data, bounds.size.width.into());
            let mut content = view.update(cx, |_, cx| cards(&data, layout, picked, cx));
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
    .min_w(px(least))
    .h(px(high));
    let (line, empty) = note(run);
    column()
        .id("council.flow")
        .test_support()
        .gap(space::MD)
        .child(div().px(space::SM).child(match empty {
            true => tiny(line).dim(),
            false => small(line).dim(),
        }))
        .child(
            div()
                .id("council.flow.scroll")
                .test_support()
                .w_full()
                .min_w_0()
                .overflow_x_scroll()
                .restrict_scroll_to_axis()
                .child(chart),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    fn round() -> Run {
        let of = "../core/tests/fixtures/revmux/agent-host-plan/16-codex";
        detached_core::council::import(&Path::new(env!("CARGO_MANIFEST_DIR")).join(of)).unwrap()
    }

    #[test]
    fn a_verdict_stands_once_when_no_stage_has_merged() {
        let mut run = round();
        run.stages.merged_available = false;
        assert!(!run.stages.outcomes.is_empty());
        let nodes = layout(&run, 600.)
            .nodes
            .into_iter()
            .filter(|n| n.column == 3);
        let mut ids: Vec<_> = nodes.map(|n| n.finding.unwrap().id).collect();
        let all = ids.len();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), all);
    }

    #[test]
    fn lines_run_between_neighbors_and_verdicts_stand_level() {
        let run = round();
        for synthesis in [true, false] {
            let mut run = run.clone();
            if !synthesis {
                run.stages.merged_available = false;
                run.stages.merged.clear();
                run.stages.outcomes.clear();
                for lineage in &mut run.stages.lineage {
                    lineage.merged = None;
                }
            }
            for width in [600., 1800.] {
                let graph = layout(&run, width);
                assert!(!graph.edges.is_empty(), "{:?}", run.warnings);
                assert!(graph.width >= width);
                for edge in &graph.edges {
                    let source = &graph.nodes[edge.source];
                    let target = &graph.nodes[edge.target];
                    assert_eq!(edge.from, source.rect.right());
                    assert_eq!(edge.to, target.rect.left());
                    assert_eq!(target.column, source.column + 1);
                    assert!((edge.to.0 - edge.from.0 - 64.).abs() < 0.001);
                    if target.column == 3 {
                        assert_eq!(source.rect.y, target.rect.y);
                        assert_eq!(edge.from.1, edge.to.1);
                    }
                }
                let raw: Vec<_> = graph.nodes.iter().filter(|n| n.column == 1).collect();
                assert!(raw.windows(2).all(|pair| pair[0].agent <= pair[1].agent));
                for node in graph.nodes.iter().filter(|n| n.column == 0) {
                    let name = &run.participants[node.agent.unwrap()].name;
                    let centers: Vec<_> = raw
                        .iter()
                        .filter(|n| n.finding.as_ref().unwrap().sources.contains(name))
                        .map(|n| n.rect.left().1)
                        .collect();
                    if let (Some(first), Some(last)) = (centers.first(), centers.last()) {
                        assert_eq!(node.rect.left().1, (first + last) / 2.);
                    }
                }
                for node in &graph.nodes {
                    assert!(node.rect.w >= 240.);
                    assert!(node.rect.y + node.rect.h <= graph.height);
                }
            }
        }
    }

    #[test]
    fn flow_says_nothing_found_unless_findings_lack_raw_records() {
        assert_eq!(note(&Run::default()), ("Nothing found".into(), true));

        let missing = "This round was kept without what each agent found first.".to_string();
        for mut run in [
            Run {
                findings: vec![Finding::default()],
                ..Run::default()
            },
            Run {
                set_aside: vec![Finding::default()],
                ..Run::default()
            },
            {
                let mut r = Run::default();
                r.stages.merged.push(Finding::default());
                r
            },
            {
                let mut r = Run::default();
                r.stages.verified.push(Finding::default());
                r
            },
        ] {
            assert_eq!(note(&run), (missing.clone(), true));
            run.stages.raw.push(Finding::default());
            assert_eq!(note(&run), (summary(&run), false));
        }

        let imported = round();
        assert_eq!(note(&imported), (summary(&imported), false));
    }
}
