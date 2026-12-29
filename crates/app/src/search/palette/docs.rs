//! What the plugins find in their docs, among the rows.

use std::time::Duration;

use gpui_kit::{Context, Window};
use kernel::workspace::Workspace;

use super::{Item, Mode, Palette, Row, close};

impl Palette {
    pub(super) fn clear_ext_docs(&mut self) {
        self.ext_docs.clear();
        self.ext_docs_asked = None;
        self.ext_docs_seq += 1;
        self.ext_docs_load = None;
    }

    pub(super) fn ext_docs_active(&self) -> bool {
        matches!(self.mode, Some(Mode::Everywhere | Mode::Action))
    }

    pub(super) fn search_ext_docs(&mut self, cx: &mut Context<Self>) {
        if !self.ext_docs_active() {
            self.clear_ext_docs();
            return;
        }
        let query = self.input.read(cx).value().trim().to_owned();
        if query.is_empty() {
            self.clear_ext_docs();
            return;
        }
        if let Some(all) = kernel::plugins::loaded(cx, &self.scope)
            && !all.iter().any(|p| {
                !p.shadowed
                    && p.state == detached_core::plugins::State::On
                    && p.manifest.docs.is_some()
            })
        {
            self.clear_ext_docs();
            return;
        }
        if self.ext_docs_asked.as_deref() == Some(query.as_str()) {
            return;
        }
        self.ext_docs.clear();
        self.ext_docs_asked = Some(query.clone());
        self.ext_docs_seq += 1;
        let seq = self.ext_docs_seq;
        let scope = Workspace::get(cx).scope().clone();
        let scope_id = self.scope.clone();
        self.ext_docs_load = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(150))
                .await;
            let task = cx.update(|cx| scope.search_ext_docs(cx, query, None, 5));
            let found = match task.await {
                Ok(groups) => groups
                    .into_iter()
                    .filter(|g| !g.hits.is_empty() || g.error.is_some())
                    .collect(),
                Err(detached_core::error::Error::Cancelled) => vec![],
                Err(e) => vec![detached_core::ext_docs::ProviderHits {
                    provider: String::new(),
                    provider_name: "External docs".into(),
                    hits: vec![],
                    error: Some(e.to_string()),
                }],
            };
            _ = this.update(cx, |this, cx| {
                if this.ext_docs_seq == seq && this.scope == scope_id {
                    for group in &found {
                        if let Some(error) = &group.error
                            && this.ext_docs_notified.insert(group.provider.clone())
                        {
                            kernel::activity::notify(
                                kernel::activity::Notice {
                                    level: kernel::activity::Level::Warn,
                                    title: format!("{} search failed", group.provider_name),
                                    body: Some(error.clone()),
                                    ..kernel::activity::Notice::default()
                                },
                                cx,
                            );
                        }
                    }
                    this.ext_docs = found;
                    this.ext_docs_load = None;
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn append_ext_docs(&self, rows: &mut Vec<Row>) {
        for group in &self.ext_docs {
            if group.hits.is_empty() && group.error.is_none() {
                continue;
            }
            rows.push(Row::group(&group.provider_name));
            if let Some(error) = &group.error {
                let line = error.split_whitespace().collect::<Vec<_>>().join(" ");
                let detail = if line.is_empty() {
                    "Search failed"
                } else {
                    line.as_str()
                };
                rows.push(Row {
                    item: Item::Notice {
                        text: format!("{}: {detail}", group.provider_name),
                        error: true,
                    },
                    indices: vec![],
                });
                continue;
            }
            for hit in &group.hits {
                rows.push(Row {
                    item: Item::ExternalDoc(hit.clone()),
                    indices: vec![],
                });
            }
        }
    }

    pub(super) fn attach_doc(
        &mut self,
        hit: detached_core::ext_docs::DocHit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if Workspace::get(cx).scope().id() != &self.scope {
            return;
        }
        self.restore_focus(window, cx);
        let scope = Workspace::get(cx).scope().clone();
        close(cx);
        crate::plugins::attach_ext_doc_hit(scope, hit, window, cx);
    }

    pub(super) fn attach_selected_doc(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.rows(window, cx);
        let sel = self.lit(&rows, cx);
        if let Some(Row {
            item: Item::ExternalDoc(hit),
            ..
        }) = rows.into_iter().nth(sel)
        {
            self.attach_doc(hit, window, cx);
        }
    }
}
