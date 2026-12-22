use detached_core::council::marks::{self, Council};
use detached_core::store::{self, Item, ItemPreview, Kind, Scope};
use gpui_kit::base::{ObservedElement, TestSupportExt};
use gpui_kit::component::input::InputState;
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, Context, Div, Entity, FontWeight, InteractiveElement,
    IntoElement, ParentElement, Render, Role, SharedString, Stateful, StatefulInteractiveElement,
    Styled, Subscription, Window, div, prelude::FluentBuilder, px,
};
use kernel::calls::{Machine, ScopeId};
use kernel::resource::Interest;
use kernel::settings::Settings;
use kernel::sharing::{RepoEdit, Sharing, SharingEdit, TrustEdit, TrustTarget};
use kernel::workspace::Workspace;

use ui::page::{
    Tone, button, card, danger, error, item, item_actions, labeled, layout, muted, path, primary,
    refresh, state, tag,
};
use ui::{self, DrawnMenu, text, theme};

pub fn page(window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| {
        let scope = Workspace::get(cx).scope().id().clone();
        let mut page = Page {
            email: cx.new(|cx| InputState::new(window, cx).placeholder("Email address")),
            limits: limits(&council(cx, &scope))
                .map(|value| cx.new(|cx| InputState::new(window, cx).default_value(value))),
            form_machine: scope.machine.clone(),
            target: (scope, None),
            data: None,
            busy: false,
            error: None,
            removing: None,
            preview: None,
            focus: None,
            check: None,
            _workspace: super::observe_repo(cx, |this: &mut Page, cx| this.follow(cx)),
            _settings: cx.observe(&Settings::global(cx), |_, _, cx| cx.notify()),
        };
        page.follow(cx);
        page
    })
    .into()
}

#[derive(Clone)]
pub(super) struct CheckLink {
    pub(super) scope: ScopeId,
    pub(super) repo: String,
}

#[derive(Clone)]
pub(super) struct ItemFocus {
    pub(super) name: String,
    pub(super) scope: Scope,
}

struct Preview {
    item: Item,
    result: Option<Result<ItemPreview, String>>,
}

pub(super) struct Page {
    email: Entity<InputState>,
    limits: [Entity<InputState>; 3],
    form_machine: Machine,
    target: (ScopeId, Option<String>),
    data: Option<Interest<Sharing>>,
    busy: bool,
    error: Option<(&'static str, String)>,
    removing: Option<String>,
    preview: Option<Preview>,
    focus: Option<ItemFocus>,
    check: Option<CheckLink>,
    _workspace: Subscription,
    _settings: Subscription,
}

fn council(cx: &App, scope: &ScopeId) -> Council {
    Settings::in_scope(cx, scope)
        .and_then(|s| s.block(marks::BLOCK))
        .unwrap_or_default()
}

fn limits(p: &Council) -> [String; 3] {
    let cap = p.cap.map_or_else(String::new, |n| n.to_string());
    [cap, p.stall.to_string(), p.tool.to_string()]
}

impl Page {
    fn follow(&mut self, cx: &mut Context<Self>) {
        let work = Workspace::get(cx);
        let scope = work.scope().clone();
        let target = (scope.id().clone(), super::target_repo(cx));
        if self.target != target {
            self.data = target
                .1
                .as_deref()
                .map(|repo| Interest::view(kernel::sharing::get(cx, scope, repo), cx));
            self.target = target;
            (self.error, self.removing) = (None, None);
            self.preview = None;
            self.focus = None;
            self.check = None;
        }
        cx.notify();
    }

    pub(super) fn focus_item(&mut self, focus: ItemFocus, cx: &mut Context<Self>) {
        self.follow(cx);
        if let Some(data) = &self.data {
            data.refresh(cx);
        }
        self.check = None;
        self.focus = Some(focus);
        self.preview = None;
        cx.notify();
    }

    pub(super) fn focus_check(&mut self, check: CheckLink, cx: &mut Context<Self>) {
        self.follow(cx);
        if self.target.0 == check.scope && self.target.1.as_ref() == Some(&check.repo) {
            self.focus = None;
            self.preview = None;
            self.check = Some(check);
            cx.notify();
        }
    }

    pub(super) fn clear_check(&mut self, cx: &mut Context<Self>) {
        if self.check.take().is_some() {
            cx.notify();
        }
    }

    fn review_item(&mut self, item: Item, cx: &mut Context<Self>) {
        let workspace = Workspace::get(cx);
        let scope = workspace.scope();
        let Some(repo) = self.target.1.clone() else {
            return;
        };
        if self.busy
            || scope.id() != &self.target.0
            || Some(repo.as_str()) != super::target_repo(cx).as_deref()
        {
            return;
        }
        let task = scope.preview_sharing(cx, repo, item.clone());
        self.error = None;
        self.preview = Some(Preview {
            item: item.clone(),
            result: None,
        });
        cx.notify();
        let target = self.target.clone();
        kernel::spawn_entity(cx, async move |this, cx| {
            let result = task.await.map_err(|e| e.to_string());
            this.update(cx, |this, cx| {
                if this.target == target
                    && let Some(preview) = &mut this.preview
                    && preview.item.path == item.path
                    && preview.item.hash == item.hash
                {
                    preview.result = Some(result);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn edit_repo(&mut self, at: &'static str, cx: &mut Context<Self>, edit: RepoEdit) {
        let Some(repo) = self.target.1.clone() else {
            return;
        };
        self.write(at, cx, SharingEdit::Repo { repo, edit });
    }

    fn write(&mut self, at: &'static str, cx: &mut Context<Self>, edit: SharingEdit) {
        let work = Workspace::get(cx);
        let scope = work.scope();
        if self.busy
            || scope.id() != &self.target.0
            || super::target_repo(cx).as_deref() != self.target.1.as_deref()
        {
            return;
        }
        let accepted_recipe = matches!(
            &edit,
            SharingEdit::Repo { edit: RepoEdit::Accept(item), .. }
                if item.kind == Kind::Recipes && item.name == detached_core::git::worktree::RECIPE
        );
        let done = scope.edit_sharing(cx, edit);
        let target = self.target.clone();
        let data = self.data.as_ref().map(|i| i.resource().clone());
        self.busy = true;
        self.error = None;
        kernel::spawn_entity(cx, async move |this, cx| {
            let result = done.await;
            if let Some(data) = data {
                data.update(cx, |data, cx| data.refresh(cx));
            }
            this.update(cx, |this, cx| {
                this.busy = false;
                if result.is_ok()
                    && accepted_recipe
                    && let Some(repo) = target.1.as_deref()
                {
                    crate::sessions::provision::recipe_accepted(&target.0, repo, cx);
                }
                if this.target == target {
                    this.error = result.err().map(|e| (at, e.to_string()));
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn fail(&mut self, at: &'static str, why: &str, cx: &mut Context<Self>) {
        self.error = Some((at, why.into()));
        cx.notify();
    }

    fn error(&self, at: &str, cx: &App) -> Option<AnyElement> {
        let (_, e) = self.error.as_ref().filter(|e| e.0 == at)?;
        Some(error(
            SharedString::from(format!("sharing.{at}.error")),
            e.clone(),
            cx,
        ))
    }
}

impl Page {
    fn item_review(&self, id: &str, entry: &Item, cx: &Context<Self>) -> Option<Div> {
        let selected = self
            .preview
            .as_ref()
            .filter(|p| p.item.path == entry.path && p.item.hash == entry.hash)?;
        let t = theme(cx);
        let mut review = div()
            .flex()
            .flex_col()
            .gap(ui::space::SM)
            .p(ui::space::MD)
            .rounded(ui::radius::FIELD)
            .bg(t.header_bg)
            .child(
                div()
                    .text_size(text::small())
                    .child(entry.path.display().to_string()),
            )
            .child(
                div()
                    .text_size(text::small())
                    .child(format!("Version {}", entry.hash)),
            );
        match &selected.result {
            None => review = review.child(muted("Loading the selected version…", cx)),
            Some(Err(why)) => {
                let item = entry.clone();
                review = review
                    .child(error("sharing.preview.error", why.clone(), cx))
                    .child(button(
                        "sharing.preview.retry",
                        "Retry",
                        !self.busy,
                        cx,
                        move |p, _, cx| p.review_item(item.clone(), cx),
                    ));
            }
            Some(Ok(preview)) => {
                let item = entry.clone();
                review = review
                    .when_some(preview.text.clone(), |d, text| {
                        d.child(
                            div()
                                .id("sharing.preview.content")
                                .test_support()
                                .aria_label(text.clone())
                                .max_h(px(240.))
                                .overflow_y_scroll()
                                .font_family(theme::mono(cx))
                                .text_size(text::small())
                                .child(text),
                        )
                    })
                    .children(
                        preview
                            .members
                            .iter()
                            .map(|name| div().text_size(text::small()).child(name.clone())),
                    )
                    .when(preview.text.is_none() && preview.members.is_empty(), |d| {
                        d.child(muted("No text preview is available for this item.", cx))
                    })
                    .child(primary(
                        format!("{id}.confirm"),
                        "Accept this version",
                        !self.busy,
                        cx,
                        move |p, _, cx| p.edit_repo("items", cx, RepoEdit::Accept(item.clone())),
                    ));
            }
        }
        Some(review.child(button(
            "sharing.preview.close",
            "Close preview",
            !self.busy,
            cx,
            |p, _, cx| {
                p.preview = None;
                cx.notify();
            },
        )))
    }

    fn mark(
        &self,
        target: (&str, Option<&str>),
        p: &Council,
        remotes: &[String],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let (key, ws_name) = target;
        let label = match ws_name {
            Some(name) => format!("Workspace {name}"),
            None => "This repo".into(),
        };
        let mark = match ws_name {
            Some(name) => p.workspace_mark(key, name),
            None => p.repos.iter().find(|m| m.name == key),
        };
        let target = if ws_name.is_some() {
            TrustTarget::Workspace(key.into())
        } else {
            TrustTarget::Repo(key.into())
        };
        let id = match ws_name {
            Some(name) => format!("workspace.{name}"),
            None => "repo".into(),
        };
        let id = |suffix: &str| SharedString::from(format!("sharing.marks.{id}{suffix}"));
        let trusted = mark.is_some();
        let row = item(div().min_w_0().truncate().child(label), None, cx)
            .child(if trusted {
                state("trusted", Tone::Good, cx)
            } else {
                state("not trusted", Tone::Muted, cx)
            })
            .child(button(
                id(""),
                if trusted { "Stop trusting" } else { "Trust" },
                !self.busy,
                cx,
                {
                    let target = target.clone();
                    move |this, _, cx| {
                        this.write(
                            "marks",
                            cx,
                            SharingEdit::Trust {
                                target: target.clone(),
                                edit: TrustEdit::Trusted(!trusted),
                            },
                        );
                    }
                },
            ));
        let Some(mark) = mark else {
            return row;
        };
        let forks = mark.forks;
        let forks_target = target.clone();
        let selected = mark.remote.as_deref().unwrap_or("origin");
        let label = format!("Own remote · {selected}");
        let options = std::iter::once(("Default (origin)".to_string(), None))
            .chain(remotes.iter().map(|r| (r.clone(), Some(r.clone()))));
        let me = cx.weak_entity();
        let menu = options.fold(DrawnMenu::default(), |menu, (label, remote)| {
            let on = remote == mark.remote;
            let (me, target) = (me.clone(), target.clone());
            let shown = self.target.clone();
            menu.item(label, move |_, cx| {
                _ = me.update(cx, |this, cx| {
                    if this.target == shown {
                        this.write(
                            "marks",
                            cx,
                            SharingEdit::Trust {
                                target: target.clone(),
                                edit: TrustEdit::Remote(remote.clone()),
                            },
                        );
                    }
                });
            })
            .checked(on)
        });
        let trigger = ui::button_capped(
            id(".remote"),
            label,
            ui::theme::control::action_button_max(),
            cx,
        )
        .test_support();
        let forks = ui::page::toggle_when(
            if ws_name.is_some() {
                id(".forks")
            } else {
                "sharing.marks.forks".into()
            },
            forks,
            !self.busy,
            "Include forks",
            window,
            cx,
            move |this, _, cx| {
                this.write(
                    "marks",
                    cx,
                    SharingEdit::Trust {
                        target: forks_target.clone(),
                        edit: TrustEdit::Forks(!forks),
                    },
                );
            },
        );
        let mut sub: Vec<AnyElement> = Vec::new();
        if !self.busy && !remotes.is_empty() {
            sub.push(
                menu.button(id(".remote.menu"), trigger, window, cx)
                    .into_any_element(),
            );
        }
        sub.push(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(ui::space::MD)
                .text_size(text::small())
                .text_color(theme(cx).muted)
                .child("Include forks")
                .child(forks)
                .into_any_element(),
        );
        item_actions(row, sub)
    }

    fn marks(
        &self,
        p: &Council,
        remotes: &[String],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<ObservedElement<Stateful<Div>>> {
        let repo = self.target.1.as_ref()?;
        let workspaces: Vec<_> = Settings::in_scope(cx, &self.target.0)
            .into_iter()
            .flat_map(|s| &s.workspaces)
            .filter(|w| {
                w.folders
                    .iter()
                    .any(|f| std::path::Path::new(repo).starts_with(f))
                    && !w.excluded_repos.contains(repo)
            })
            .map(|w| (w.id.clone(), w.name.clone()))
            .collect();
        let mut rows = vec![self.mark((repo, None), p, remotes, window, cx)];
        for (id, name) in &workspaces {
            rows.push(self.mark((id, Some(name)), p, remotes, window, cx));
        }
        for b in p.branches.iter().filter(|b| b.repo == *repo) {
            let (repo, branch) = (b.repo.clone(), b.branch.clone());
            let at = format!("Trusted by you at {}", ui::fmt::short_sha(&b.head, 8));
            rows.push(
                item(format!("Branch {}", b.branch), Some(at.into()), cx)
                    .child(state("trusted", Tone::Good, cx))
                    .child(button(
                        SharedString::from(format!("sharing.marks.branch.{}", b.branch)),
                        "Remove",
                        !self.busy,
                        cx,
                        move |this, _, cx| {
                            this.write(
                                "marks",
                                cx,
                                SharingEdit::RemoveBranch {
                                    repo: repo.clone(),
                                    branch: branch.clone(),
                                },
                            );
                        },
                    )),
            );
        }
        let about = "A trusted subject runs councils unsandboxed, anything else a sandboxed \
                     read-only review. These settings apply on the selected machine.";
        let rows = rows.into_iter().map(IntoElement::into_any_element);
        let rows = rows.chain(self.error("marks", cx));
        let trust = card(Some("Council trust"), Some(about.into()), rows, cx);
        Some(trust.id("sharing.marks").test_support())
    }
}

impl Page {
    fn identities(&self, p: &Council, cx: &Context<Self>) -> impl IntoElement {
        let field = div()
            .flex()
            .flex_col()
            .gap(ui::space::XS)
            .child(
                div()
                    .w(ui::TAB_TITLE)
                    .child(ui::input(&self.email, cx).id("sharing.identities.email")),
            )
            .children(
                self.error
                    .as_ref()
                    .filter(|e| e.0 == "identities")
                    .map(|(_, e)| {
                        labeled("sharing.identities.error", e.clone())
                            .role(Role::Alert)
                            .text_size(text::small())
                            .text_color(theme(cx).error)
                    }),
            );
        let add = item(field, None, cx).child(button(
            "sharing.identities.add",
            "Add",
            !self.busy,
            cx,
            |this, _, cx| {
                let email = this.email.read(cx).value().trim().to_string();
                this.write("identities", cx, SharingEdit::AddIdentity(email));
            },
        ));
        let rows = p.identities.iter().enumerate().map(|(i, email)| {
            let row = item(email.clone(), None, cx);
            let email = email.clone();
            if self.removing.as_ref() != Some(&email) {
                return row.child(button(
                    ("sharing.identities.remove", i),
                    "Remove",
                    !self.busy,
                    cx,
                    move |this, _, cx| {
                        this.removing = Some(email.clone());
                        cx.notify();
                    },
                ));
            }
            row.child(button(
                ("sharing.identities.cancel", i),
                "Cancel",
                true,
                cx,
                |this, _, cx| {
                    this.removing = None;
                    cx.notify();
                },
            ))
            .child(danger(
                ("sharing.identities.confirm", i),
                "Remove",
                cx,
                move |this, _, cx| {
                    this.removing = None;
                    this.write("identities", cx, SharingEdit::RemoveIdentity(email.clone()));
                },
            ))
        });
        card(
            Some("Council identities"),
            Some("Commit emails in addition to each repository’s Git email.".into()),
            rows.chain(std::iter::once(add)),
            cx,
        )
    }

    fn limits(&self, cx: &Context<Self>) -> impl IntoElement {
        let fields = [
            ("cap", "Concurrent"),
            ("stall", "Idle (s)"),
            ("tool", "Tool (s)"),
        ];
        let inputs = self.limits.iter().zip(fields).map(|(input, (id, label))| {
            div()
                .flex()
                .items_center()
                .gap(ui::space::SM)
                .child(
                    div()
                        .text_size(text::small())
                        .text_color(theme(cx).muted)
                        .child(label),
                )
                .child(
                    div().w(theme::settings::limit_input()).child(
                        ui::input(input, cx)
                            .font_family(theme::mono(cx))
                            .text_right()
                            .id(SharedString::from(format!("sharing.limits.{id}"))),
                    ),
                )
        });
        let row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(ui::space::MD)
            .min_h(theme::settings::ROW_MIN_H)
            .px(ui::space::LG)
            .py(ui::space::SM)
            .children(inputs)
            .child(div().flex_1())
            .child(button(
                "sharing.limits.save",
                "Save",
                !self.busy,
                cx,
                |this, _, cx| {
                    let [cap, stall, tool] = this.limits.each_ref().map(|i| i.read(cx).value());
                    let cap = cap.trim();
                    let cap = (!cap.is_empty()).then(|| cap.parse::<usize>()).transpose();
                    match (cap, stall.trim().parse::<u64>(), tool.trim().parse::<u64>()) {
                        (Ok(cap), Ok(stall), Ok(tool)) => {
                            this.write("limits", cx, SharingEdit::Limits { cap, stall, tool });
                        }
                        _ => this.fail(
                            "limits",
                            "Enter whole numbers of zero or more for Council limits.",
                            cx,
                        ),
                    }
                },
            ));
        let error = self.error("limits", cx);
        let rows = std::iter::once(row.into_any_element()).chain(error);
        let hint = "Leave Concurrent empty for no limit.";
        card(Some("Council limits"), Some(hint.into()), rows, cx)
    }

    fn accepted(&self, cx: &Context<Self>) -> Option<Div> {
        let items = Settings::in_scope(cx, &self.target.0)
            .map(store::accepted_items)
            .unwrap_or_default();
        let err = self.error("accepted", cx);
        if items.is_empty() && err.is_none() {
            return None;
        }
        let rows = items.into_keys().enumerate().map(|(i, item_path)| {
            item(
                path(("sharing.accepted.path", i), item_path.clone(), cx),
                None,
                cx,
            )
            .child(button(
                ("sharing.accepted.revoke", i),
                "Revoke",
                !self.busy,
                cx,
                move |this, _, cx| {
                    this.write("accepted", cx, SharingEdit::Revoke(item_path.clone()));
                },
            ))
            .into_any_element()
        });
        Some(card(Some("Accepted items"), None, rows.chain(err), cx))
    }
}

impl Render for Page {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let about = "Where this repository's agent setup lives, and what councils may trust.";
        let refresh = self.data.as_ref().map(|_| {
            refresh("sharing.refresh", !self.busy, cx, |this, cx| {
                if let Some(data) = &this.data {
                    data.refresh(cx);
                }
            })
        });
        let p = council(cx, &self.target.0);
        if self.form_machine != self.target.0.machine {
            self.form_machine = self.target.0.machine.clone();
            self.email
                .update(cx, |input, cx| input.set_value("", window, cx));
            for (input, value) in self.limits.iter().zip(limits(&p)) {
                input.update(cx, |input, cx| input.set_value(value, window, cx));
            }
        }
        let title = match &self.target.1 {
            Some(r) => format!(
                "Sharing · {}",
                Workspace::get(cx).name_of_in(&self.target.0, r)
            ),
            None => "Sharing".into(),
        };
        let mut page = layout("settings.sharing", &title, about, refresh, cx);
        let linked = self.check.as_ref().filter(|check| {
            self.target.0 == check.scope && self.target.1.as_ref() == Some(&check.repo)
        });
        if let Some(check) = linked {
            let name = Workspace::get(cx).name_of(&check.repo);
            let back = button(
                "sharing.backToReview",
                "Back to Review",
                true,
                cx,
                |_, _, cx| super::close(cx),
            )
            .tab_index(0);
            page = page.child(item(format!("check.toml · {name}"), None, cx).child(back));
        }
        let resource = self.data.as_ref().map(|d| d.read(cx));
        if let Some(error) = resource.and_then(|r| r.error.clone()) {
            page = page.child(labeled("sharing.error", error).text_color(theme(cx).error));
        }
        let value = resource.and_then(|r| r.value.as_ref());
        let remotes = value.map(|v| v.remotes.clone()).unwrap_or_default();
        let value = value.map(|v| (v.local.clone(), v.defaults.clone(), v.items.clone()));
        if let Some(focus) = &self.focus {
            let entry = value.as_ref().and_then(|(_, _, items)| {
                items.iter().find(|i| {
                    i.kind == Kind::Skills && i.name == focus.name && i.scope == focus.scope
                })
            });
            let back = button(
                "sharing.backToSkills",
                "Back to Skills",
                true,
                cx,
                |p, _, cx| {
                    p.focus = None;
                    p.preview = None;
                    super::switch_page(cx, "skills");
                },
            );
            let row = item(format!("Skill {}", focus.name), None, cx).child(back);
            page = page.child(match entry {
                Some(entry) if !entry.trusted => {
                    let id = format!("sharing.focus.{}.{:?}", entry.name, entry.scope);
                    let item = entry.clone();
                    div()
                        .flex()
                        .flex_col()
                        .child(row.child(button(
                            "sharing.focus.review",
                            "Review version",
                            !self.busy,
                            cx,
                            move |p, _, cx| p.review_item(item.clone(), cx),
                        )))
                        .children(self.item_review(&id, entry, cx))
                }
                Some(_) => div().child(row.child(state("accepted", Tone::Good, cx))),
                None if value.is_none() => div().child(row),
                None => div()
                    .child(row.child(muted("Skill is no longer listed for this repository.", cx))),
            });
        }
        let mut global = vec![
            self.identities(&p, cx).into_any_element(),
            self.limits(cx).into_any_element(),
        ];
        if let Some(accepted) = self.accepted(cx) {
            global.push(accepted.into_any_element());
        }
        let Some((local, defaults, items)) = value else {
            if resource.is_some_and(|r| r.error.is_some()) {
                return page
                    .child(button(
                        "sharing.retry",
                        "Retry",
                        !resource.is_some_and(|r| r.loading()),
                        cx,
                        |this, _, cx| {
                            if let Some(data) = &this.data {
                                data.refresh(cx);
                            }
                        },
                    ))
                    .children(self.marks(&p, &remotes, window, cx))
                    .children(global);
            }
            let (id, message) = if self.data.is_some() {
                ("sharing.loading", "Loading repository sharing…")
            } else {
                (
                    "sharing.empty",
                    "Select a repository to manage its sharing.",
                )
            };
            return page
                .child(muted(message, cx).id(id).test_support())
                .children(self.marks(&p, &remotes, window, cx))
                .children(global);
        };
        let repo_read_only = self
            .target
            .1
            .as_deref()
            .is_some_and(|r| Workspace::get(cx).is_read_only_in(&self.target.0, r));
        let render_item = |entry: &Item, cx: &Context<Self>| {
            let id = format!(
                "sharing.{}.{}.{:?}",
                entry.kind.dir(),
                entry.name,
                entry.scope
            );
            let scope = format!("{:?}", entry.scope).to_lowercase();
            let name = div()
                .flex()
                .min_w_0()
                .items_center()
                .gap(ui::space::SM)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .child(entry.name.clone()),
                )
                .child(tag("scope", scope, cx))
                .children(
                    entry
                        .overridden
                        .then(|| tag("overridden", "overridden", cx)),
                );
            let tip = SharedString::from(entry.path.display().to_string());
            let mut line = item(name, Some(entry.kind.title().into()), cx)
                .id(SharedString::from(id.clone()))
                .tooltip(ui::tooltip::for_text(tip));
            let move_btn = (!repo_read_only && matches!(entry.scope, Scope::Local | Scope::Shared))
                .then(|| {
                    let it = entry.clone();
                    button(
                        SharedString::from(format!("{id}.move")),
                        if it.scope == Scope::Local {
                            "Share"
                        } else {
                            "Make local"
                        },
                        !self.busy && it.trusted,
                        cx,
                        move |this, _, cx| {
                            this.edit_repo("items", cx, RepoEdit::Move(it.clone()));
                        },
                    )
                });
            let row = if !entry.trusted {
                let accept = entry.clone();
                let hash = SharedString::from(format!("Its hash: {}", entry.hash));
                line = line.child(
                    state("needs acceptance", Tone::Warn, cx)
                        .id(SharedString::from(format!("{id}.hash")))
                        .tooltip(ui::tooltip::for_text(hash)),
                );
                let mut actions = vec![
                    primary(
                        SharedString::from(format!("{id}.accept")),
                        "Review version",
                        !self.busy,
                        cx,
                        move |this, _, cx| {
                            this.review_item(accept.clone(), cx);
                        },
                    )
                    .into_any_element(),
                ];
                if let Some(btn) = move_btn {
                    actions.push(btn.into_any_element());
                }
                item_actions(line, actions).into_any_element()
            } else {
                line.children(move_btn).into_any_element()
            };
            let focused = self.focus.as_ref().is_some_and(|focus| {
                entry.kind == Kind::Skills && entry.name == focus.name && entry.scope == focus.scope
            });
            div()
                .flex()
                .flex_col()
                .child(row)
                .when(!focused && !entry.trusted, |d| {
                    d.children(self.item_review(&id, entry, cx))
                })
        };
        let is_linked_check = |entry: &Item| {
            linked.is_some()
                && entry.kind == Kind::Processes
                && entry.name == "check.toml"
                && !entry.overridden
        };
        if linked.is_some() {
            let entry = items.iter().find(|entry| is_linked_check(entry));
            let reason = match entry {
                Some(entry) if entry.trusted => Some("This definition is accepted.".into()),
                Some(_) => None,
                None => Some("The repository check definition is no longer available.".into()),
            };
            page = page.child(card(
                Some("Repository check"),
                reason,
                entry
                    .into_iter()
                    .map(|entry| render_item(entry, cx))
                    .map(IntoElement::into_any_element)
                    .chain(self.error("items", cx)),
                cx,
            ));
        }
        let store = item(
            "Local items",
            Some("Outside git, on the selected machine".into()),
            cx,
        )
        .child(path("sharing.local", local, cx));
        let about = if repo_read_only {
            "Read only knowledge base repository — store moves and default changes are disabled."
        } else {
            "Shared items appear in Changes; commit them when ready. Run records stay local."
        };
        page = page.child(card(Some("Store"), Some(about.into()), [store], cx));
        let defaults = Kind::ALL.map(|kind| {
            let shared = defaults.get(&kind) == Some(&Scope::Shared);
            let label = format!("Share new {}", kind.title().to_lowercase());
            let id = SharedString::from(format!("sharing.default.{}", kind.dir()));
            item(kind.title(), None, cx).child(ui::page::toggle_when(
                id,
                shared,
                !self.busy && !repo_read_only,
                label,
                window,
                cx,
                move |this, _, cx| {
                    let to = if shared { Scope::Local } else { Scope::Shared };
                    this.edit_repo("defaults", cx, RepoEdit::Default(kind, to));
                },
            ))
        });
        let about = "New items of a kind turned on here go to the shared folder, in git.";
        let defaults = defaults.into_iter().map(IntoElement::into_any_element);
        page = page.child(card(
            Some("Share new items"),
            Some(about.into()),
            defaults.chain(self.error("defaults", cx)),
            cx,
        ));
        let items: Vec<_> = items
            .iter()
            .filter(|entry| !is_linked_check(entry))
            .map(|entry| render_item(entry, cx))
            .map(IntoElement::into_any_element)
            .collect();
        if !items.is_empty() {
            let rows = items.into_iter().chain(self.error("items", cx));
            page = page.child(card(Some("Items"), None, rows, cx));
        }
        page.children(self.marks(&p, &remotes, window, cx))
            .children(global)
    }
}
