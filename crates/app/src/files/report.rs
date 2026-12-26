//! Saves a host's report locally after the owner chooses a folder.

use std::path::{Component, Path, PathBuf};

use detached_core::error::{Error, Result};
use detached_core::report::{self, Source};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, AppContext, AsyncWindowContext, Context, InteractiveElement, IntoElement, ParentElement,
    PathPromptOptions, Render, StatefulInteractiveElement, Task, Window, div,
};
use kernel::blocking;
use kernel::calls::Scope;
use kernel::workspace::Workspace;
use kit::basis::{body, row, small, spinner};
use kit::controls::button;
use kit::fmt::human_bytes;
use kit::patterns::sheet;
use kit::{Tone, colors};

use crate::window;

pub fn open(scope: Scope, path: PathBuf, window: &mut Window, cx: &mut App) {
    let session = Workspace::get(cx).session_id_in(scope.id()).into();
    let host = crate::remote::host_for(scope.id(), cx)
        .map(|host| host.name)
        .unwrap_or_else(|| "the connected host".into());
    let name = path
        .file_name()
        .map_or_else(String::new, |file| file.to_string_lossy().into_owned());
    let source = Source {
        session,
        path: path.to_string_lossy().into_owned(),
    };
    let view = cx.new(|_| Sheet {
        scope,
        source,
        name,
        host,
        destination: None,
        state: State::Idle,
        transfer: None,
    });
    window::float("report.save", view, window, cx);
}

enum State {
    Idle,
    Choosing,
    Transferring { bytes: u64, total: Option<u64> },
    Failed(String),
    Saved(PathBuf),
}

struct Sheet {
    scope: Scope,
    source: Source,
    name: String,
    host: String,
    destination: Option<PathBuf>,
    state: State,
    transfer: Option<Task<()>>,
}

impl Sheet {
    fn busy(&self) -> bool {
        matches!(&self.state, State::Choosing | State::Transferring { .. })
    }

    fn start(&mut self, choose: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        let mut destination = self.destination.clone();
        let picked = (choose || destination.is_none()).then(|| {
            cx.prompt_for_paths(PathPromptOptions {
                files: false,
                directories: true,
                multiple: false,
                prompt: Some("Choose where to save the report".into()),
            })
        });
        if picked.is_some() {
            self.state = State::Choosing;
        } else {
            self.state = State::Transferring {
                bytes: 0,
                total: None,
            };
        }
        let (scope, source) = (self.scope.clone(), self.source.clone());
        self.transfer = Some(cx.spawn_in(window, async move |this, cx| {
            let result: Result<Option<PathBuf>> = async {
                if let Some(picked) = picked {
                    destination = picked
                        .await
                        .map_err(|_| Error::Cancelled)?
                        .map_err(|e| Error::Other(e.to_string()))?
                        .and_then(|folders| folders.into_iter().next());
                }
                let Some(folder) = destination else {
                    return Ok(None);
                };
                this.update(cx, |sheet, cx| {
                    sheet.destination = Some(folder.clone());
                    sheet.state = State::Transferring {
                        bytes: 0,
                        total: None,
                    };
                    cx.notify();
                })
                .map_err(|_| Error::Cancelled)?;
                transfer(&scope, source, folder, cx, |bytes, total, cx| {
                    let _ = this.update(cx, |sheet, cx| {
                        sheet.state = State::Transferring {
                            bytes,
                            total: Some(total),
                        };
                        cx.notify();
                    });
                })
                .await
                .map(Some)
            }
            .await;
            let _ = this.update(cx, |sheet, cx| {
                sheet.state = match result {
                    Ok(Some(path)) => State::Saved(path),
                    Ok(None) | Err(Error::Cancelled) => State::Idle,
                    Err(error) => State::Failed(error.to_string()),
                };
                cx.notify();
            });
        }));
        cx.notify();
    }
}

fn safe_path(path: &str) -> bool {
    !path.contains([':', '\\', '\0']) && !path.is_empty()
        && Path::new(path).components().all(|part| {
            matches!(part, Component::Normal(name) if !name.to_string_lossy().eq_ignore_ascii_case(".git"))
        })
}

async fn transfer(
    scope: &Scope,
    source: Source,
    folder: PathBuf,
    cx: &mut AsyncWindowContext,
    progress: impl Fn(u64, u64, &mut AsyncWindowContext),
) -> Result<PathBuf> {
    let manifest = cx
        .update(|_, cx| scope.report_manifest(cx, source.clone()))
        .map_err(|_| Error::Cancelled)?
        .await?;
    if manifest
        .parts
        .first()
        .is_none_or(|part| part.path != manifest.name)
        || manifest.name.contains(['/', '\\'])
        || !detached_core::report::is_html(Path::new(&manifest.name))
        || manifest.parts.iter().any(|part| !safe_path(&part.path))
    {
        return Err(Error::Other(
            "The host returned an invalid report bundle.".into(),
        ));
    }
    let stage = cx
        .update(|_, cx| {
            let folder = folder.clone();
            blocking::run(cx, move || report::stage_in(&folder))
        })
        .map_err(|_| Error::Cancelled)?
        .await?;
    let total = manifest.parts.iter().map(|part| part.length).sum();
    let mut written = 0;
    progress(written, total, cx);
    for part in &manifest.parts {
        let path = stage.path().join(&part.path);
        cx.update(|_, cx| {
            let path = path.clone();
            blocking::run(cx, move || report::create_staged_part(&path))
        })
        .map_err(|_| Error::Cancelled)?
        .await?;
        let mut offset = 0;
        while offset < part.length {
            let chunk = cx
                .update(|_, cx| scope.report_chunk(cx, source.clone(), part.clone(), offset))
                .map_err(|_| Error::Cancelled)?
                .await?;
            let length = chunk.len() as u64;
            let expected = (part.length - offset).min(detached_core::report::CHUNK_SIZE as u64);
            if length != expected {
                return Err(Error::Other(
                    "The host returned an incomplete report part.".into(),
                ));
            }
            cx.update(|_, cx| {
                let path = path.clone();
                blocking::run(cx, move || report::append_staged_part(&path, &chunk))
            })
            .map_err(|_| Error::Cancelled)?
            .await?;
            offset += length;
            written += length;
            progress(written, total, cx);
        }
    }
    let final_manifest = cx
        .update(|_, cx| scope.report_manifest(cx, source))
        .map_err(|_| Error::Cancelled)?
        .await?;
    if final_manifest.parts != manifest.parts || final_manifest.name != manifest.name {
        return Err(Error::Other(
            "The report changed during transfer. Try again to save the current version.".into(),
        ));
    }
    cx.update(|_, cx| blocking::run(cx, move || report::publish(stage, &folder, &manifest)))
        .map_err(|_| Error::Cancelled)?
        .await
}

/// Words that a screen reader finds by `id`.
fn said(id: &'static str, words: String) -> impl IntoElement {
    div()
        .id(id)
        .test_support()
        .aria_label(words.clone())
        .child(small(words).dim().wraps())
}

impl Render for Sheet {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let to = (self.destination.as_ref())
            .map(|to| said("report.save.destination", format!("To {}", to.display())));
        let mut sheet = sheet("report.save", "Save report", |w, cx| window::sink(w, cx))
            .child(body(self.name.clone()).wraps())
            .child(said("report.save.source", format!("From {}", self.host)))
            .children(to);
        match &self.state {
            State::Idle => {}
            State::Choosing => {
                sheet = sheet.child(small("Choose a folder on this computer…").dim());
            }
            State::Transferring { bytes, total } => {
                let words = total.map_or_else(
                    || "Reading the report…".into(),
                    |total| format!("Saved {} of {}", human_bytes(*bytes), human_bytes(total)),
                );
                let line = row().child(spinner(colors(cx).t2));
                sheet = sheet.child(line.child(said("report.save.progress", words)));
            }
            State::Failed(why) => {
                let again = button("report.save.retry", "Try again")
                    .on_click(cx.listener(|s, _, w, cx| s.start(false, w, cx)));
                let error = div().id("report.save.error").test_support();
                let error = error.child(small(why.clone()).tone(Tone::Bad).wraps());
                sheet = sheet.child(error).act(again);
            }
            State::Saved(path) => {
                let saved = format!("Saved to {}", path.display());
                let local = url::Url::from_file_path(path).ok();
                let open = button("report.save.open", "Open in browser")
                    .disabled(local.is_none())
                    .on_click(move |_, _, cx| {
                        if let Some(url) = &local {
                            crate::util::open_link(url.as_str(), cx);
                        }
                    });
                sheet = sheet.child(said("report.save.complete", saved)).act(open);
            }
        }
        let choose = button("report.save.choose", "Save to this computer…")
            .main()
            .disabled(self.busy())
            .on_click(cx.listener(|s, _, w, cx| s.start(true, w, cx)));
        sheet.act(choose)
    }
}
