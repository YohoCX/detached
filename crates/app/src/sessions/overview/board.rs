use std::cmp::Reverse;
use std::collections::HashMap;

use gpui_kit::{App, Context, Entity, EntityId, Subscription};
use kernel::calls::ScopeId;
use kernel::inbox::Messages;
use kernel::session::plan_loop;
use kernel::session::{Item, Session};

use super::Overview;
use crate::chat::board::{self, Card, Lane};
use crate::shell::popups::{NoteOpen, QuickLookItem, ask_sheet, open_quick_look};
use crate::{chat, util};

mod actions;
mod lanes;
mod summary;
mod workers;

pub(super) use actions::handle_key;
pub(super) use lanes::board_view;
pub(super) use summary::{AgentTooltip, conductor_summary, mission_block, render_agent_tooltip};
pub(super) use workers::{RailWorker, partition_rail_workers, workers_section};

#[derive(Default)]
pub(super) struct State {
    pub(super) lane: usize,
    pub(super) selected: Option<String>,
    pub(super) index: usize,
    pub(super) conductor_filter: Option<String>,
    pub(super) done_expanded: bool,
    watches: HashMap<EntityId, Subscription>,
}

pub(super) struct Snapshot {
    pub(super) conductors: Vec<chat::SessionChat>,
    pub(super) multi_conductor: bool,
    pub(super) filter: Option<String>,
    pub(super) lanes: [Vec<Card>; 4],
    pub(super) rail_cards: Vec<Card>,
    pub(super) done_total: usize,
    pub(super) total_cards: usize,
}

impl Snapshot {
    pub(super) fn build(
        scope: &ScopeId,
        workset: &str,
        chats: &[chat::SessionChat],
        state: &State,
        cx: &App,
    ) -> Self {
        let conductors: Vec<_> = chats.iter().filter(|c| c.conductor).cloned().collect();
        let multi_conductor = conductors.len() > 1;
        let filter = state
            .conductor_filter
            .as_ref()
            .filter(|cid| conductors.iter().any(|c| c.key(cx) == **cid))
            .cloned();
        let all = board::cards(scope, workset, cx);
        let total_cards = all.len();
        let mut lanes: [Vec<Card>; 4] = Default::default();
        for card in all {
            if let Some(cid) = &filter
                && card.conductor.as_deref() != Some(cid.as_str())
            {
                continue;
            }
            let idx = match card.lane {
                Lane::Planned => 0,
                Lane::Working => 1,
                Lane::NeedsYou => 2,
                Lane::Done => 3,
            };
            lanes[idx].push(card);
        }
        lanes[3].sort_by(|a, b| {
            Reverse(a.started)
                .cmp(&Reverse(b.started))
                .then(a.key.cmp(&b.key))
        });
        let rail_cards = lanes[1]
            .iter()
            .chain(&lanes[2])
            .chain(&lanes[3])
            .cloned()
            .collect();
        let done_total = lanes[3].len();
        if !state.done_expanded {
            lanes[3].clear();
        }
        Self {
            conductors,
            multi_conductor,
            filter,
            lanes,
            rail_cards,
            done_total,
            total_cards,
        }
    }

    pub(super) fn lane_len(&self, lane: usize) -> usize {
        if lane == 0 {
            self.conductors.len()
        } else {
            self.lanes.get(lane - 1).map_or(0, Vec::len)
        }
    }

    fn item_key(&self, lane: usize, idx: usize, cx: &App) -> Option<String> {
        if lane == 0 {
            self.conductors.get(idx).map(|c| c.key(cx))
        } else {
            self.lanes.get(lane - 1)?.get(idx).map(|c| c.key.clone())
        }
    }

    fn find_key(&self, key: &str, lane_hint: usize, cx: &App) -> Option<(usize, usize)> {
        if lane_hint == 0
            && let Some(i) = self.conductors.iter().position(|c| c.key(cx) == key)
        {
            return Some((0, i));
        }
        if lane_hint > 0
            && let Some(cards) = self.lanes.get(lane_hint - 1)
            && let Some(i) = cards.iter().position(|c| c.key == key)
        {
            return Some((lane_hint, i));
        }
        for (li, cards) in self.lanes.iter().enumerate() {
            if let Some(i) = cards.iter().position(|c| c.key == key) {
                return Some((li + 1, i));
            }
        }
        self.conductors
            .iter()
            .position(|c| c.key(cx) == key)
            .map(|i| (0, i))
    }

    pub(super) fn resolve(&self, state: &State, cx: &App) -> Option<(usize, usize)> {
        if let Some(key) = &state.selected
            && let Some(pos) = self.find_key(key, state.lane, cx)
        {
            return Some(pos);
        }
        let len = self.lane_len(state.lane);
        if state.selected.is_some() && len > 0 {
            return Some((state.lane, state.index.min(len - 1)));
        }
        for lane in [1, 2, 3, 4, 0] {
            if self.lane_len(lane) > 0 {
                return Some((lane, 0));
            }
        }
        None
    }

    fn first_for_conductor(&self, cid: &str) -> Option<(usize, usize)> {
        for lane in [3, 2, 1, 4] {
            if let Some(i) = self.lanes[lane - 1]
                .iter()
                .position(|c| c.conductor.as_deref() == Some(cid))
            {
                return Some((lane, i));
            }
        }
        None
    }
}

impl State {
    pub(super) fn observe(&mut self, snap: &Snapshot, cx: &mut Context<Overview>) {
        let mut live: HashMap<EntityId, &Entity<Session>> = HashMap::new();
        for cards in &snap.lanes {
            for card in cards {
                if let Some(worker) = card.conversation.as_ref().and_then(|c| c.worker.as_ref()) {
                    live.insert(worker.entity_id(), worker);
                }
            }
        }
        self.watches.retain(|id, _| live.contains_key(id));
        for (id, worker) in live {
            self.watches
                .entry(id)
                .or_insert_with(|| cx.observe(worker, |_, _, cx| cx.notify()));
        }
    }

    pub(super) fn select(&mut self, lane: usize, idx: usize, snap: &Snapshot, cx: &App) {
        self.lane = lane;
        self.index = idx;
        self.selected = snap.item_key(lane, idx, cx);
        if lane == 0 && snap.multi_conductor {
            self.conductor_filter = self.selected.clone();
        }
    }

    pub(super) fn focus_from_action(
        &mut self,
        conductor: Option<String>,
        scope: &ScopeId,
        workset: &str,
        chats: &[chat::SessionChat],
        cx: &App,
    ) {
        let multi = chats.iter().filter(|c| c.conductor).count() > 1;
        if let Some(cid) = conductor {
            if multi && chats.iter().any(|c| c.conductor && c.key(cx) == cid) {
                self.conductor_filter = Some(cid.clone());
            }
            let snap = Snapshot::build(scope, workset, chats, self, cx);
            if let Some((lane, idx)) = snap.first_for_conductor(&cid) {
                self.lane = lane;
                self.index = idx;
                self.selected = snap.item_key(lane, idx, cx);
                return;
            }
            if let Some((lane, idx)) = snap.find_key(&cid, 0, cx) {
                self.lane = lane;
                self.index = idx;
                self.selected = snap.item_key(lane, idx, cx);
                return;
            }
        }
        let snap = Snapshot::build(scope, workset, chats, self, cx);
        for lane in [2, 3, 1, 4, 0] {
            if snap.lane_len(lane) > 0 {
                self.lane = lane;
                self.index = 0;
                self.selected = snap.item_key(lane, 0, cx);
                return;
            }
        }
    }
}

fn card_session(card: &Card, cx: &App) -> Option<Entity<Session>> {
    let chat = card.conversation.as_ref()?;
    chat.worker
        .clone()
        .or_else(|| chat.tab.chat.as_ref()?.read(cx).current().cloned())
}

pub(super) fn session_provider_model(session: &Session) -> String {
    let provider = session.spec.provider.name;
    let model = session
        .turn_metrics()
        .and_then(|m| m.model.as_deref())
        .or_else(|| session.option("model"))
        .or(session.spec.model.as_deref())
        .or_else(|| {
            session.items.iter().rev().find_map(|item| match item {
                Item::End { config, record, .. } => record
                    .as_ref()
                    .and_then(|r| r.metrics.model.as_deref())
                    .or(config.model.as_deref()),
                _ => None,
            })
        })
        .filter(|m| !m.is_empty() && *m != "default");
    match model {
        Some(m) => format!("{provider} · {m}"),
        None => provider.to_owned(),
    }
}

pub(super) fn format_tokens_cost(tokens: u64, cost: Option<f64>) -> Option<String> {
    let tk = (tokens > 0).then(|| format!("{} tokens", ui::fmt::tokens(tokens)));
    let usd = cost.filter(|c| *c > 0.0).map(|c| {
        if c < 0.01 {
            format!("${c:.4}")
        } else {
            format!("${c:.2}")
        }
    });
    match (tk, usd) {
        (Some(t), Some(c)) => Some(format!("{t} · {c}")),
        (Some(t), None) => Some(t),
        (None, Some(c)) => Some(c),
        (None, None) => None,
    }
}

pub(super) fn format_elapsed(now_secs: i64, started_ms: i64) -> String {
    let secs = (now_secs - started_ms / 1000).max(0);
    if secs < 60 {
        format!("{secs}s")
    } else {
        util::age(secs)
    }
}

pub(super) fn format_started_at(started_ms: i64) -> String {
    format!("Started {}", util::when(started_ms / 1000))
}

pub(super) fn conductor_for_chat(chat: &chat::Chat, cx: &App) -> Option<String> {
    let conv = chat.conversation(cx)?;
    let scope = chat.scope();
    if let Some(messages) = Messages::in_scope(scope, cx)
        && let Some(dispatch) = messages.saved.dispatches.get(conv)
    {
        return Some(dispatch.conductor.clone());
    }
    if let Some(plan) = plan_loop::plans(scope, cx).find(|p| p.step.worker.as_deref() == Some(conv))
    {
        return Some(plan.conductor.clone());
    }
    Some(conv.to_owned())
}
