mod bar;
mod provider;

use std::collections::HashMap;
use std::path::PathBuf;

use detached_core::backend::Part;
use gpui_kit::base::{TestSupportExt, TestTextExt};
use gpui_kit::component::input::{Enter, Escape, IndentInline, MoveDown, MoveUp, Textarea};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, AnyView, App, ClipboardEntry, Context, Div, ImageFormat, InteractiveElement,
    IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div,
};
use kernel::activity::Activity;
use kernel::blocking;
use kernel::calls::Attachment;
use kernel::workspace::Workspace;
use ui::key_hints::HintClick;
use ui::menu::ContextMenu;
use ui::theme::{chat as size, control};
use ui::{self, Icon, space, text, theme};

use super::ChatView;
use super::transcript::{chat_scoped_repos, keyed_focus};
use crate::chat::state::{Attached, byte_size};
use crate::files::{self, RevealTarget};

const SUGGESTIONS: u32 = 8;

/// What a pasted image may be: the formats an agent takes.
const IMAGES: [ImageFormat; 4] = [
    ImageFormat::Png,
    ImageFormat::Jpeg,
    ImageFormat::Gif,
    ImageFormat::Webp,
];

/// What the word at the cursor could become.
pub(super) struct Suggest {
    /// Where the word starts.
    at: usize,
    word: String,
    /// Shown, and what replaces the word.
    items: Vec<(String, String)>,
    hi: usize,
}

impl ChatView {
    pub(super) fn clear_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pasted.clear();
        self.attached.clear();
        self.input.update(cx, |s, cx| s.set_value("", window, cx));
        self.composer_changed(cx);
        self.stick = true;
        self.list.scroll_to_end();
    }

    pub(super) fn composer_empty(&self, cx: &App) -> bool {
        self.input.read(cx).value().trim().is_empty()
            && self.pasted.is_empty()
            && self.attached.is_empty()
    }

    fn can_stop_now(&self, cx: &App) -> bool {
        let chat = self.session.read(cx);
        chat.can_stop(cx) && crate::chat::connected(chat, cx)
    }

    /// Whether the open session's agent is known to take no images; before it opens, it is not.
    pub(super) fn takes_no_images(&self, cx: &App) -> bool {
        let session = self.session.read(cx).current();
        session.is_some_and(|s| s.read(cx).version.is_some() && !s.read(cx).images)
    }

    /// Reads the files off the UI thread and holds them beside the composer.
    pub(super) fn attach(&mut self, paths: Vec<PathBuf>, host_paths: bool, cx: &mut Context<Self>) {
        let chat = self.session.read(cx);
        let local_upload = chat.is_mirror() && !host_paths;
        let scope = if chat.is_mirror() && host_paths {
            let Some(scope) = crate::chat::route(chat.scope(), cx) else {
                crate::chat::say("Host workspace is unavailable", cx);
                return;
            };
            Some(scope)
        } else {
            None
        };
        let repos = chat_scoped_repos(chat, cx);
        let chips: Vec<_> = paths.iter().map(|p| Attached::reading(p)).collect();
        let ids: Vec<_> = chips.iter().map(|a| a.id).collect();
        self.attached.extend(chips);
        let job = if let Some(scope) = scope {
            scope.chat_attachments(cx, paths, repos)
        } else {
            blocking::run(cx, move || {
                Ok(paths
                    .iter()
                    .map(|p| Attachment::load(p, &repos).map_err(|e| e.to_string()))
                    .collect())
            })
        };
        kernel::spawn_entity(cx, async move |this, cx| {
            let found = match job.await {
                Ok(found) => found,
                Err(e) => (0..ids.len()).map(|_| Err(e.to_string())).collect(),
            };
            this.update(cx, |this, cx| {
                for (id, found) in ids.into_iter().zip(found) {
                    let loaded = |slot: &mut Attached| match found {
                        Ok(file) => {
                            let mut a = Attached::loaded(file);
                            if local_upload && let Part::File { path, text } = &mut a.part {
                                if text.is_none() {
                                    a.note =
                                        Some("Attach a text file or image from this device".into());
                                }
                                *path = path.file_name().map(PathBuf::from).unwrap_or_default();
                            }
                            *slot = Attached {
                                id,
                                source: slot.source.clone(),
                                ..a
                            };
                        }
                        Err(e) => (slot.reading, slot.note) = (false, Some(e)),
                    };
                    if let Some(slot) = this.attached.iter_mut().find(|a| a.id == id) {
                        loaded(slot);
                    } else if let Some((entry, index)) = this.outgoing.iter().find_map(|entry| {
                        let index = entry
                            .read(cx)
                            .draft
                            .attached
                            .iter()
                            .position(|a| a.id == id)?;
                        Some((entry, index))
                    }) {
                        entry.update(cx, |p, cx| {
                            loaded(&mut p.draft.attached[index]);
                            cx.notify();
                        });
                    }
                }
                this.composer_changed(cx);
            })
            .ok();
        })
        .detach();
    }

    fn unattach(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.attached.remove(i);
        self.focus(window, cx);
        self.composer_changed(cx);
    }

    pub(crate) fn attach_part(&mut self, part: Part, window: &mut Window, cx: &mut Context<Self>) {
        let mut chip = Attached::restored(part);
        chip.source = None;
        self.attached.push(chip);
        self.focus(window, cx);
        self.composer_changed(cx);
    }

    /// A paste of more than 20 lines or 2000 characters.
    fn is_long(text: &str) -> bool {
        text.lines().count() > 20 || text.chars().count() > 2000
    }

    /// Puts pasted text `i` back into the input at the cursor.
    fn expand(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.pasted.remove(i);
        self.input.update(cx, |s, cx| s.replace(text, window, cx));
        self.focus(window, cx);
        self.composer_changed(cx);
    }

    fn unpaste(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.pasted.remove(i);
        self.focus(window, cx);
        self.composer_changed(cx);
    }

    pub(super) fn chips(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<Div> {
        const PREVIEW: usize = 12;
        let chips = self.pasted.iter().enumerate().map(|(i, text)| {
            let (open, remove) = (self.me.clone(), self.me.clone());
            let n = text.lines().count();
            let mut tip = text.lines().take(PREVIEW).collect::<Vec<_>>().join("\n");
            if n > PREVIEW {
                tip.push_str("\n…");
            }
            let label = format!(
                "Pasted text · {n} {}",
                if n == 1 { "line" } else { "lines" }
            );
            ui::chip(
                SharedString::from(format!("chat.paste.{i}")),
                label,
                Some(Icon::File),
                Some(tip.into()),
                move |window, cx| {
                    open.update(cx, |this, cx| this.expand(i, window, cx)).ok();
                },
                move |window, cx| {
                    remove
                        .update(cx, |this, cx| this.unpaste(i, window, cx))
                        .ok();
                },
                cx,
            )
        });
        let chips = chips.collect::<Vec<_>>();
        let no_images = self.takes_no_images(cx);
        let local = self.session.read(cx).scope().is_local();
        let first = self.session.read(cx).attachments(cx) + 1;
        let mut errors = Vec::new();
        let files: Vec<_> = self
            .attached
            .iter()
            .enumerate()
            .map(|(i, a)| {
                let remove = self.me.clone();
                let remove_menu = self.me.clone();
                let source = a.source.clone();
                let reveal = local.then(|| source.clone()).flatten();
                let chip_focus =
                    keyed_focus(format!("chat.attached.focus.{}", a.id), false, window, cx);
                match &reveal {
                    Some(path) => {
                        files::bind_reveal(&chip_focus, RevealTarget::Path(path.clone()), cx)
                    }
                    None => files::unbind_reveal(&chip_focus, cx),
                }
                let name = a.part.chip().numbered(first + i);
                let open_name = name.clone();
                let (label, tip, bad) = match &a.part {
                    _ if a.reading => (format!("{name} · reading…"), "Reading".to_string(), false),
                    _ if a.note.is_some() => (name, a.note.clone().unwrap_or_default(), true),
                    Part::Image { .. } => match no_images {
                        true => (name, "This agent takes no images".to_string(), true),
                        false => (name, format!("Image, {}", byte_size(a.size)), false),
                    },
                    Part::File { text, .. } => {
                        let mut tip = match text {
                            Some(_) => "Sent with its contents".to_string(),
                            None => "Sent as a link".to_string(),
                        };
                        if a.outside {
                            tip.push_str(", outside the repo");
                        }
                        let label = match byte_size(a.size) {
                            s if s.is_empty() => name,
                            s => format!("{name} · {s}"),
                        };
                        (label, tip, false)
                    }
                };
                if bad {
                    errors.push(format!("{open_name}: {tip}"));
                }
                let detail = [
                    a.source.as_ref().map(|path| path.display().to_string()),
                    Some(tip),
                ]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join("\n");
                let chip = ui::chip(
                    SharedString::from(format!("chat.attached.{i}")),
                    label,
                    Some(Icon::File),
                    Some(detail.clone().into()),
                    move |window, cx| {
                        let prompt = window.prompt(
                            gpui_kit::PromptLevel::Info,
                            &open_name,
                            Some(&detail),
                            &["Close"],
                            cx,
                        );
                        cx.spawn(async move |_| {
                            let _ = prompt.await;
                        })
                        .detach();
                    },
                    move |window, cx| {
                        remove
                            .update(cx, |this, cx| this.unattach(i, window, cx))
                            .ok();
                    },
                    cx,
                );
                div()
                    .id(("chat.attached.wrap", i))
                    .relative()
                    .flex_none()
                    .max_w_full()
                    .track_focus(&chip_focus)
                    .on_context_menu(move |_| {
                        let mut menu = ui::Menu::default();
                        if let Some(path) = &reveal {
                            menu = menu
                                .item(files::REVEAL_LABEL, files::reveal_menu_item(path.clone()));
                        }
                        if let Some(path) = &source {
                            let s = path.display().to_string();
                            menu = menu.item("Copy Path", ui::menu::copy_path(&s));
                        }
                        if reveal.is_some() || source.is_some() {
                            menu = menu.separator();
                        }
                        let remove = remove_menu.clone();
                        menu.item("Remove", move |window, cx| {
                            remove
                                .update(cx, |this, cx| this.unattach(i, window, cx))
                                .ok();
                        })
                    })
                    .child(chip)
            })
            .collect();
        let row = div()
            .flex()
            .flex_wrap()
            .min_w_0()
            .gap(size::GAP)
            .children(chips)
            .children(files);
        (!self.pasted.is_empty() || !self.attached.is_empty()).then(|| {
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .max_w_full()
                .gap(space::XXS)
                .child(row)
                .children(errors.into_iter().enumerate().map(|(i, err)| {
                    let tip = SharedString::from(err.clone());
                    div()
                        .id(("chat.attached.error", i))
                        .test_support()
                        .aria_label(tip.clone())
                        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                        .min_w_0()
                        .w_full()
                        .truncate()
                        .text_size(text::label())
                        .text_color(theme(cx).error)
                        .child(err.clone().test_text(err))
                }))
        })
    }

    pub(super) fn composer_changed(&mut self, cx: &mut Context<Self>) {
        let input = self.input.read(cx);
        let has_draft =
            !input.value().is_empty() || !self.pasted.is_empty() || !self.attached.is_empty();
        crate::chat::session::set_has_draft(&self.session, has_draft, cx);
        self._files = None;
        if self.refresh_slash(cx) {
            cx.notify();
            return;
        }
        self.suggest = None;
        self.unlisted = false;
        let input = self.input.read(cx);
        let value = input.value();
        let before = &value[..input.cursor().min(value.len())];
        let at = before
            .char_indices()
            .rfind(|(_, c)| c.is_whitespace())
            .map_or(0, |(i, c)| i + c.len_utf8());
        let word = before[at..].to_string();
        if let Some(q) = word.strip_prefix('@') {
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
            let found = scope.quick_open(cx, repos, None, q.to_string(), SUGGESTIONS);
            self._files = Some(cx.spawn(async move |this, cx| {
                let found = found.await.unwrap_or_default();
                let items = found
                    .into_iter()
                    .map(|m| {
                        let shown = match names.get(&m.repo) {
                            Some(name) => format!("{name}/{}", m.path),
                            None => m.path,
                        };
                        (shown.clone(), format!("@{shown} "))
                    })
                    .collect();
                this.update(cx, |this, cx| this.show(at, word, items, cx))
                    .ok();
            }));
        }
        cx.notify();
    }

    pub(super) fn refresh_slash(&mut self, cx: &App) -> bool {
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
        let q = q.to_lowercase();
        let commands = self.session.read(cx).commands(cx);
        self.unlisted = commands.is_none();
        let mut items: Vec<_> = commands
            .into_iter()
            .flatten()
            .filter(|c| c.name.to_lowercase().contains(&q))
            .map(|c| {
                let hint = format!("{} {}", c.hint, c.description);
                (
                    format!("/{} {}", c.name, hint.trim()),
                    format!("/{} ", c.name),
                )
            })
            .collect();
        items.sort_by_key(|(_, name)| !name[1..].to_lowercase().starts_with(&q));
        items.truncate(SUGGESTIONS as usize);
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

    fn show(
        &mut self,
        at: usize,
        word: String,
        items: Vec<(String, String)>,
        cx: &mut Context<Self>,
    ) {
        self.suggest = (!items.is_empty()).then_some(Suggest {
            at,
            word,
            items,
            hi: 0,
        });
        cx.notify();
    }

    fn accept(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = self.suggest.take() else {
            return;
        };
        let Some((_, with)) = s.items.get(i) else {
            return;
        };
        let range = s.at..s.at + s.word.len();
        self.input.update(cx, |input, cx| {
            input.set_selected_range(range, cx);
            input.replace(with.clone(), window, cx);
        });
        self.suggest = None;
        cx.notify();
    }

    /// Moves the highlighted suggestion, if any show.
    fn step(&mut self, down: bool, cx: &mut Context<Self>) {
        if let Some(s) = &mut self.suggest {
            let n = s.items.len();
            s.hi = if down {
                (s.hi + 1) % n
            } else {
                (s.hi + n - 1) % n
            };
            cx.stop_propagation();
            cx.notify();
        }
    }

    pub(super) fn checkout_label(&self, window: &Window, cx: &App) -> Option<AnyElement> {
        let s = self.session.read(cx);
        let name = crate::chat::label(&s.repo, cx);
        if !crate::shell::is_chat_only(window, cx) {
            let w = Workspace::get(cx);
            let tab = crate::chat::tab_title(&s.repo, s.number, cx);
            if name == w.session_name() || name == tab.as_ref() {
                return None;
            }
        }
        let icon = if s.checkouts.iter().any(|r| r.path == s.repo) {
            Icon::Repo
        } else {
            Icon::Folder
        };
        let path = SharedString::from(s.repo.clone());
        Some(
            div()
                .id("chat.checkout")
                .test_support()
                .aria_label(name.clone())
                .aria_description(path.clone())
                .tooltip(move |window, cx| tooltip(path.clone(), window, cx))
                .flex()
                .flex_none()
                .min_w_0()
                .items_center()
                .gap(space::XS)
                .text_size(text::small())
                .text_color(theme(cx).muted)
                .child(icon.size(control::SMALL_ICON))
                .child(div().min_w_0().truncate().child(name))
                .into_any_element(),
        )
    }

    pub(super) fn textarea(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let me = self.me.clone();
        div()
            .capture_action(cx.listener(|this, e: &Enter, window, cx| {
                if this.suggest.is_some() {
                    cx.stop_propagation();
                    let hi = this.suggest.as_ref().map_or(0, |s| s.hi);
                    this.accept(hi, window, cx);
                } else if !(e.shift || window.modifiers().shift) {
                    cx.stop_propagation();
                    this.send(window, cx);
                }
            }))
            .capture_action(cx.listener(|this, _: &IndentInline, window, cx| {
                if let Some(hi) = this.suggest.as_ref().map(|s| s.hi) {
                    cx.stop_propagation();
                    this.accept(hi, window, cx);
                }
            }))
            .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                if this.suggest.take().is_some() || this.menu.take().is_some() {
                    cx.stop_propagation();
                    cx.notify();
                } else if this.queue_edit.is_none()
                    && !window.has_active_prompt()
                    && this.composer_empty(cx)
                    && this.can_stop_now(cx)
                {
                    cx.stop_propagation();
                    crate::chat::stop(&this.session, window, cx);
                }
            }))
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| this.step(false, cx)))
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| this.step(true, cx)))
            .child(
                Textarea::new(&self.input)
                    .appearance(false)
                    .text_size(theme::doc::body())
                    .on_paste(move |item, _, cx| {
                        let (mut paths, mut images, mut skipped) = (vec![], vec![], false);
                        for entry in &item.entries {
                            match entry {
                                ClipboardEntry::ExternalPaths(p) => {
                                    paths.extend(p.paths().to_vec())
                                }
                                ClipboardEntry::Image(i) if IMAGES.contains(&i.format) => images
                                    .push(Part::Image {
                                        mime: i.format.mime_type().into(),
                                        data: i.bytes.clone(),
                                    }),
                                ClipboardEntry::Image(_) => skipped = true,
                                _ => {}
                            }
                        }
                        if !paths.is_empty() || !images.is_empty() {
                            return me
                                .update(cx, |this, cx| {
                                    this.attached
                                        .extend(images.into_iter().map(Attached::restored));
                                    if !paths.is_empty() {
                                        this.attach(paths, false, cx);
                                    }
                                    this.composer_changed(cx);
                                })
                                .is_ok();
                        }
                        if skipped {
                            let note = "This image format is not supported; paste a PNG";
                            Activity::global(cx).update(cx, |a, cx| a.say(note, false, cx));
                            return true;
                        }
                        let long = |t: &String| Self::is_long(t) && !t.trim().is_empty();
                        let Some(text) = item.text().filter(long) else {
                            return false;
                        };
                        me.update(cx, |this, cx| {
                            this.pasted.push(text);
                            this.composer_changed(cx);
                        })
                        .is_ok()
                    }),
            )
    }

    pub(super) fn suggestions(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.unlisted {
            let text = "Commands show once the session has started.";
            let hint = div()
                .id("chat.unlisted")
                .test_support()
                .aria_label(text)
                .px(space::MD)
                .py(space::XS)
                .text_color(theme(cx).muted)
                .child(text);
            return Some(hint.into_any_element());
        }
        let s = self.suggest.as_ref()?;
        let rows = s.items.iter().enumerate().map(|(i, (label, _))| {
            ui::row(("chat.suggest", i), i == s.hi, cx)
                .test_support()
                .aria_label(SharedString::from(label.clone()))
                .on_hint_click(cx.listener(move |this, _, window, cx| this.accept(i, window, cx)))
                .child(div().min_w_0().truncate().child(label.clone()))
        });
        Some(div().flex().flex_col().children(rows).into_any_element())
    }
}

pub(super) fn placeholder(name: &str) -> String {
    format!("Message {name}…")
}

fn tooltip(tip: SharedString, window: &mut Window, cx: &mut App) -> AnyView {
    Tooltip::element(move |_, _| tip.clone().test_text(tip.clone())).build(window, cx)
}
