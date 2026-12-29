//! Building and merging usage reports across machines with turn-id deduplication.

use std::collections::{BTreeMap, HashMap, HashSet};

use super::{
    DayRow, Pricing, Report, Row, SessionRow, Totals, TurnItem, day_key, provider_label, short_id,
};
use crate::run_record::TurnKind;

/// Combines reports from several machines, counting each turn id at most once.
pub fn merge_reports(reports: &[Report], pricing: &Pricing) -> Report {
    let mut seen = HashSet::new();
    let mut items = Vec::new();
    for report in reports {
        for item in &report.turns {
            if seen.insert(item.id.clone()) {
                items.push(item.clone());
            }
        }
    }
    items.sort_by(|a, b| (a.finished_at_ms, &a.id).cmp(&(b.finished_at_ms, &b.id)));
    let mut merged = build_report(items, pricing);
    // Older hosts send only aggregated rows without per-turn items.
    for report in reports {
        if report.turns.is_empty() && report.totals.turns > 0 {
            merge_legacy(&mut merged, report);
        }
    }
    merged
}

pub(super) fn build_report(items: Vec<TurnItem>, pricing: &Pricing) -> Report {
    let mut report = Report::default();
    let mut providers = BTreeMap::<String, Totals>::new();
    let mut models = BTreeMap::<String, Totals>::new();
    let mut repos = BTreeMap::<String, (String, Totals)>::new();
    let mut kinds = BTreeMap::<TurnKind, Totals>::new();
    let mut chats = HashMap::<String, SessionRow>::new();
    let mut missions = BTreeMap::<Option<String>, (String, Totals)>::new();
    let mut days = BTreeMap::<String, DayRow>::new();

    for item in &items {
        let est = if item.cost_unknown || item.reported_cost.is_some() {
            None
        } else {
            pricing.estimate(&item.metrics)
        };
        let add = |totals: &mut Totals| totals.add_item(item, est);
        add(&mut report.totals);
        add(providers.entry(item.provider.clone()).or_default());
        add(models
            .entry(item.metrics.model.clone().unwrap_or_default())
            .or_default());
        add(&mut repos
            .entry(item.repo_key.clone())
            .or_insert_with(|| (item.repo_label.clone(), Totals::default()))
            .1);
        add(kinds.entry(item.kind).or_default());

        let mission_label = item.mission_id.as_ref().map_or_else(
            || "No mission".into(),
            |id| item.mission_label.clone().unwrap_or_else(|| short_id(id)),
        );
        add(&mut missions
            .entry(item.mission_id.clone())
            .or_insert_with(|| (mission_label, Totals::default()))
            .1);

        let day = day_key(item.finished_at_ms);
        let day_row = days.entry(day.clone()).or_insert_with(|| DayRow {
            day,
            by_provider: BTreeMap::new(),
            totals: Totals::default(),
        });
        add(&mut day_row.totals);
        add(day_row
            .by_provider
            .entry(item.provider.clone())
            .or_default());

        let session = chats
            .entry(item.session.clone())
            .or_insert_with(|| SessionRow {
                id: item.session.clone(),
                title: item.session_title.clone(),
                provider: item.provider.clone(),
                repo: (!item.repo_key.is_empty()).then(|| item.repo_label.clone()),
                cwd: item.cwd.clone(),
                workspace: item.workspace.clone(),
                last_at_ms: item.finished_at_ms,
                totals: Totals::default(),
            });
        if session.workspace.is_none() {
            session.workspace.clone_from(&item.workspace);
        }
        session.last_at_ms = session.last_at_ms.max(item.finished_at_ms);
        add(&mut session.totals);
    }

    report.by_provider = rows(providers.into_iter().map(|(key, totals)| Row {
        label: provider_label(&key),
        key,
        totals,
    }));
    report.by_model = rows(models.into_iter().map(|(key, totals)| Row {
        label: if key.is_empty() {
            "Unknown".into()
        } else {
            key.clone()
        },
        key,
        totals,
    }));
    report.by_repo =
        rows(
            repos
                .into_iter()
                .map(|(key, (label, totals))| Row { key, label, totals }),
        );
    report.by_kind = rows(kinds.into_iter().map(|(kind, totals)| Row {
        key: kind.as_str().into(),
        label: kind.label().into(),
        totals,
    }));
    report.by_mission = rows(missions.into_iter().map(|(id, (label, totals))| Row {
        key: id.unwrap_or_default(),
        label,
        totals,
    }));
    report.by_session = chats.into_values().collect();
    sort_sessions(&mut report.by_session);
    report.by_day = days.into_values().collect();
    report.turns = items;
    report
}

fn merge_legacy(dst: &mut Report, src: &Report) {
    dst.totals.merge_from(&src.totals);
    merge_rows(&mut dst.by_provider, &src.by_provider);
    merge_rows(&mut dst.by_model, &src.by_model);
    merge_rows(&mut dst.by_repo, &src.by_repo);
    merge_rows(&mut dst.by_kind, &src.by_kind);
    merge_rows(&mut dst.by_mission, &src.by_mission);
    for row in &src.by_session {
        if let Some(existing) = dst.by_session.iter_mut().find(|s| s.id == row.id) {
            if existing.workspace.is_none() {
                existing.workspace.clone_from(&row.workspace);
            }
            existing.last_at_ms = existing.last_at_ms.max(row.last_at_ms);
            existing.totals.merge_from(&row.totals);
        } else {
            dst.by_session.push(row.clone());
        }
    }
    sort_sessions(&mut dst.by_session);
    let mut days: BTreeMap<String, DayRow> =
        dst.by_day.drain(..).map(|d| (d.day.clone(), d)).collect();
    for day in &src.by_day {
        let entry = days.entry(day.day.clone()).or_insert_with(|| DayRow {
            day: day.day.clone(),
            by_provider: BTreeMap::new(),
            totals: Totals::default(),
        });
        entry.totals.merge_from(&day.totals);
        for (provider, totals) in &day.by_provider {
            entry
                .by_provider
                .entry(provider.clone())
                .or_default()
                .merge_from(totals);
        }
    }
    dst.by_day = days.into_values().collect();
}

fn merge_rows(dst: &mut Vec<Row>, src: &[Row]) {
    for row in src {
        if let Some(existing) = dst.iter_mut().find(|r| r.key == row.key) {
            existing.totals.merge_from(&row.totals);
        } else {
            dst.push(row.clone());
        }
    }
    dst.sort_by_key(|r| std::cmp::Reverse(r.totals.total_tokens()));
}

fn sort_sessions(sessions: &mut [SessionRow]) {
    sessions.sort_by(|a, b| {
        b.totals
            .total_tokens()
            .cmp(&a.totals.total_tokens())
            .then_with(|| b.last_at_ms.cmp(&a.last_at_ms))
    });
}

/// The largest first.
fn rows(rows: impl Iterator<Item = Row>) -> Vec<Row> {
    let mut rows: Vec<_> = rows.collect();
    rows.sort_by_key(|r| std::cmp::Reverse(r.totals.total_tokens()));
    rows
}
