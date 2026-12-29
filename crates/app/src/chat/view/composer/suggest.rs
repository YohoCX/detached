//! What the word at the caret could become: a command, a file, a repository, a worker.

use std::collections::HashMap;
use std::time::Duration;

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div,
};
use kernel::workspace::Workspace;
use kit::basis::{Icon, On, panel, small};
use kit::fuzzy;
use kit::input::InlineToken;
use kit::patterns::list_row;
use kit::tokens::space;

use super::super::ChatView;
use super::super::transcript::chat_scoped_repos;

const SUGGESTIONS: usize = 8;

#[derive(Clone, PartialEq)]
struct Offer {
    icon: Icon,
    name: SharedString,
    about: SharedString,
    with: With,
}

/// What takes the word's place.
#[derive(Clone, PartialEq)]
enum With {
    Text(String),
    Tag(InlineToken),
}

pub(in crate::chat::view) struct Suggest {
    /// Where the word starts.
    at: usize,
    word: String,
    items: Vec<Offer>,
    pub(super) hi: usize,
}

/// The sign of a tag in the text, by its id.
pub(super) fn sign(id: &str) -> AnyElement {
    match id.split_once(':') {
        Some(("repo", _)) => Icon::Repo,
        Some(("worker", _)) => Icon::Conductor,
        _ => Icon::File,
    }
    .into_any_element()
}

fn mention(kind: &str, icon: Icon, text: &str, about: impl Into<SharedString>) -> Offer {
    let name = match kind {
        "repo" => text,
        _ => text.rsplit('/').next().unwrap_or(text),
    };
    let name = SharedString::from(name.to_owned());
    let token = InlineToken::new(format!("{kind}:{text}"), format!("@{text}"));
    Offer {
        icon,
        about: about.into(),
        with: With::Tag(token.with_label(name.clone())),
        name,
    }
}

impl ChatView {
    pub(in crate::chat::view) fn composer_changed(&mut self, cx: &mut Context<Self>) {
        self.unsent = None;
        let input = self.input.read(cx);
        let has_draft =
            !input.value().is_empty() || !self.pasted.is_empty() || !self.attached.is_empty();
        crate::chat::session::set_has_draft(&self.session, has_draft, cx);
        self.keep(cx);
        self._files = None;
        if self.refresh_slash(cx) {
            cx.notify();
            return;
        }
        self.suggest = None;
        self.unlisted = false;
        let input = self.input.read(cx);
        let value = input.value();
        let caret = input.cursor().min(value.len());
        let before = &value[..caret];
        let at = before
            .char_indices()
            .rfind(|(_, c)| c.is_whitespace())
            .map_or(0, |(i, c)| i + c.len_utf8());
        let tagged = input.tokens().iter().any(|t| t.range().contains(&at));
        let word = before[at..].to_string();
        if let Some(q) = word.strip_prefix('@').filter(|_| !tagged) {
            self.find_mentions(at, word.clone(), q.to_owned(), cx);
        }
        cx.notify();
    }

    fn find_mentions(&mut self, at: usize, word: String, q: String, cx: &mut Context<Self>) {
        let chat = self.session.read(cx);
        let Some(scope) = crate::chat::route(chat.scope(), cx) else {
            return;
        };
        let repos = chat_scoped_repos(chat, cx);
        let names: HashMap<String, String> = if repos.len() >= 2 {
            let w = Workspace::get(cx);
            repos
                .iter()
                .map(|r| (r.clone(), w.name_of(r).to_owned()))
                .collect()
        } else {
            HashMap::new()
        };
        let mut known = self.known_mentions(&names, &q, cx);
        self._files = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(75))
                .await;
            let found = match cx
                .update(|cx| scope.quick_open(cx, repos, None, q, SUGGESTIONS as u32))
                .await
            {
                Ok(found) => found,
                Err(detached_core::error::Error::Cancelled) => return,
                Err(_) => vec![],
            };
            known.extend(found.into_iter().map(|m| {
                let path = match names.get(&m.repo) {
                    Some(name) => format!("{name}/{}", m.path),
                    None => m.path,
                };
                let folder = path.rsplit_once('/').map_or("", |(f, _)| f).to_owned();
                mention("file", Icon::File, &path, folder)
            }));
            known.truncate(SUGGESTIONS);
            this.update(cx, |this, cx| {
                this.suggest = (!known.is_empty()).then_some(Suggest {
                    at,
                    word,
                    items: known,
                    hi: 0,
                });
                cx.notify();
            })
            .ok();
        }));
    }

    /// The mission's repositories and workers whose name has `q`.
    fn known_mentions(&self, repos: &HashMap<String, String>, q: &str, cx: &App) -> Vec<Offer> {
        let chat = self.session.read(cx);
        let mut names: Vec<_> = repos.values().map(|n| (Icon::Repo, n.clone())).collect();
        names.sort_by(|a, b| a.1.cmp(&b.1));
        if let Some((_, set)) = chat.owner() {
            let cards = crate::chat::board::cards(chat.scope(), set, cx);
            let workers = cards
                .into_iter()
                .filter(|c| matches!(c.kind, crate::chat::board::CardKind::Worker));
            names.extend(workers.map(|c| (Icon::Conductor, c.title)));
        }
        fuzzy::filter(&names, q, |(_, name)| name)
            .into_iter()
            .take(SUGGESTIONS / 2)
            .map(|hit| match hit.item {
                (Icon::Repo, name) => mention("repo", Icon::Repo, name, "Repository"),
                (icon, name) => mention("worker", *icon, name, "Worker"),
            })
            .collect()
    }

    pub(in crate::chat::view) fn refresh_slash(&mut self, cx: &App) -> bool {
        let input = self.input.read(cx);
        let value = input.value();
        let word = &value[..input.cursor().min(value.len())];
        let Some(q) = word
            .strip_prefix('/')
            .filter(|q| !q.contains(char::is_whitespace))
        else {
            if self
                .suggest
                .as_ref()
                .is_some_and(|s| s.word.starts_with('/'))
            {
                self.suggest = None;
            }
            self.unlisted = false;
            return false;
        };
        let commands = self.session.read(cx).commands(cx);
        self.unlisted = commands.is_none();
        let commands: Vec<_> = commands.into_iter().flatten().collect();
        let items: Vec<_> = fuzzy::filter(&commands, q, |c| &c.name)
            .into_iter()
            .take(SUGGESTIONS)
            .map(|hit| {
                let c = hit.item;
                let about = c
                    .hint
                    .split_whitespace()
                    .chain(c.description.split_whitespace());
                Offer {
                    icon: Icon::Terminal,
                    name: format!("/{}", c.name).into(),
                    about: about.collect::<Vec<_>>().join(" ").into(),
                    with: With::Text(format!("/{} ", c.name)),
                }
            })
            .collect();
        if self
            .suggest
            .as_ref()
            .is_none_or(|s| s.word != word || s.items != items)
        {
            self.suggest = (!items.is_empty()).then(|| Suggest {
                at: 0,
                word: word.to_string(),
                items,
                hi: 0,
            });
        }
        true
    }

    pub(super) fn accept(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(offer) = self.suggest.take().and_then(|mut s| {
            let range = s.at..s.at + s.word.len();
            (i < s.items.len()).then(|| (range, s.items.swap_remove(i).with))
        }) else {
            return;
        };
        self.input.update(cx, |input, cx| {
            let (range, with) = offer;
            match with {
                With::Text(text) => {
                    input.set_selected_range(range, cx);
                    input.replace(text, window, cx);
                }
                With::Tag(tag) => {
                    if input
                        .replace_range_with_token(range, tag, window, cx)
                        .is_ok()
                    {
                        input.insert(" ", window, cx);
                    }
                }
            }
        });
        self.suggest = None;
        cx.notify();
    }

    /// Moves the highlighted suggestion, if any show.
    pub(super) fn step(&mut self, down: bool, cx: &mut Context<Self>) {
        if let Some(s) = &mut self.suggest {
            let n = s.items.len();
            s.hi = (s.hi + if down { 1 } else { n - 1 }) % n;
            cx.stop_propagation();
            cx.notify();
        }
    }

    pub(super) fn suggestions(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let rows = if self.unlisted {
            let text = "Commands show once the agent has started.";
            vec![
                div()
                    .id("chat.unlisted")
                    .test_support()
                    .aria_label(text)
                    .px(space::SM)
                    .py(space::XS)
                    .child(small(text).dim())
                    .into_any_element(),
            ]
        } else {
            let s = self.suggest.as_ref()?;
            let row = |(i, offer): (usize, &Offer)| {
                list_row(("chat.suggest", i), offer.name.clone())
                    .on(On::Raised)
                    .leading(offer.icon)
                    .beside(offer.about.clone())
                    .picked(i == s.hi)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.accept(i, window, cx);
                        this.focus(window, cx);
                    }))
                    .into_any_element()
            };
            s.items.iter().enumerate().map(row).collect()
        };
        Some(
            panel(cx)
                .w_full()
                .p(space::ICON)
                .children(rows)
                .into_any_element(),
        )
    }
}
