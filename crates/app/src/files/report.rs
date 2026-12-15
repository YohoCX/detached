//! Saves a host's report locally after the owner chooses a folder.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};

use detached_core::error::{Error, Result};
use detached_core::report::{Manifest, Source};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, AppContext, AsyncWindowContext, Context, InteractiveElement, IntoElement, ParentElement,
    PathPromptOptions, Render, StatefulInteractiveElement, Styled, Task, Window, div,
    prelude::FluentBuilder, px,
};
use kernel::blocking;
use kernel::calls::Scope;
use kernel::workspace::Workspace;
use tempfile::{TempDir, TempPath};

use ui::overlay::{Kind, Layer};
use ui::page::{button, muted, primary};
use ui::{self, space};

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
    let shown = view.clone();
    let layer = Layer::new(
        "report.save",
        "Save report",
        Kind::sheet(px(520.)),
        move |_, _| shown.clone().into_any_element(),
    )
    .fixed()
    .watch(&view);
    if crate::shell::overlay_active(window, cx).is_some() {
        crate::shell::replace_overlay(layer, window, cx);
    } else {
        crate::shell::open_overlay(layer, window, cx);
    }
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
            blocking::run(cx, move || {
                tempfile::Builder::new()
                    .prefix(".detached-report-")
                    .tempdir_in(folder)
            })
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
            blocking::run(cx, move || {
                if let Some(parent) = path.parent() {
                    fs::create_dir_all(parent)?;
                }
                OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(path)
                    .map(drop)
            })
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
                blocking::run(cx, move || {
                    OpenOptions::new()
                        .append(true)
                        .open(path)?
                        .write_all(&chunk)
                })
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
    cx.update(|_, cx| blocking::run(cx, move || publish(stage, &folder, &manifest)))
        .map_err(|_| Error::Cancelled)?
        .await
}

fn publish(stage: TempDir, folder: &Path, manifest: &Manifest) -> Result<PathBuf> {
    let name = Path::new(&manifest.name);
    let stem = name
        .file_stem()
        .and_then(|part| part.to_str())
        .unwrap_or("Report");
    let ext = name
        .extension()
        .and_then(|part| part.to_str())
        .unwrap_or("html");
    let single = manifest.parts.len() == 1;
    let mut file = if single {
        Some(TempPath::try_from_path(stage.path().join(name))?)
    } else {
        None
    };
    for version in 1..=1000 {
        let candidate = if version == 1 {
            stem.to_string()
        } else {
            format!("{stem} ({version})")
        };
        if let Some(staged) = file.take() {
            let target = folder.join(format!("{candidate}.{ext}"));
            match staged.persist_noclobber(&target) {
                Ok(()) => return Ok(target),
                Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => {
                    file = Some(e.path)
                }
                Err(e) => return Err(e.error.into()),
            }
        } else {
            let reservation = folder.join(candidate);
            match fs::create_dir(&reservation) {
                Ok(()) => {
                    let target = reservation.join("Report");
                    if let Err(error) = fs::rename(stage.path(), &target) {
                        let _ = fs::remove_dir(&reservation);
                        return Err(error.into());
                    }
                    return Ok(target.join(name));
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e.into()),
            }
        }
    }
    Err(Error::Other(
        "Too many copies use this name. Pick another folder.".into(),
    ))
}

impl Render for Sheet {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let source = format!("Source · {}", self.host);
        let mut out = div()
            .flex()
            .flex_col()
            .gap(space::MD)
            .p(space::LG)
            .child(div().child(self.name.clone()))
            .child(
                muted(source.clone(), cx)
                    .id("report.save.source")
                    .test_support()
                    .aria_label(source),
            )
            .when_some(self.destination.as_ref(), |d, destination| {
                let caption = format!("Destination · {}", destination.display());
                d.child(
                    muted(caption.clone(), cx)
                        .id("report.save.destination")
                        .test_support()
                        .aria_label(caption),
                )
            });
        let mut actions = vec![];
        match &self.state {
            State::Idle => {}
            State::Choosing => out = out.child(muted("Choose a folder on this computer…", cx)),
            State::Transferring { bytes, total } => {
                let text = total.map_or_else(
                    || "Reading report contents…".into(),
                    |total| {
                        format!(
                            "Transferring · {} of {} KiB",
                            bytes / 1024,
                            total.div_ceil(1024)
                        )
                    },
                );
                out = out.child(
                    div()
                        .id("report.save.progress")
                        .test_support()
                        .flex()
                        .items_center()
                        .gap(space::SM)
                        .child(ui::spinner(ui::theme(cx).accent))
                        .child(text),
                );
            }
            State::Failed(why) => {
                out = out.child(ui::page::error("report.save.error", why.clone(), cx));
                actions.push(
                    button("report.save.retry", "Retry", true, cx, |s, w, cx| {
                        s.start(false, w, cx)
                    })
                    .into_any_element(),
                );
            }
            State::Saved(path) => {
                let local = url::Url::from_file_path(path).ok();
                out = out.child(
                    div()
                        .id("report.save.complete")
                        .test_support()
                        .child(format!("Saved · {}", path.display())),
                );
                actions.push(
                    button(
                        "report.save.open",
                        "Open in browser",
                        local.is_some(),
                        cx,
                        move |_, _, cx| {
                            if let Some(url) = &local {
                                cx.open_url(url.as_str());
                            }
                        },
                    )
                    .into_any_element(),
                );
            }
        }
        if !self.busy() {
            actions.push(
                primary(
                    "report.save.choose",
                    "Save to this computer…",
                    true,
                    cx,
                    |s, w, cx| s.start(true, w, cx),
                )
                .into_any_element(),
            );
        }
        let footer = (!actions.is_empty()).then(|| {
            div()
                .px(space::LG)
                .py(space::MD)
                .flex()
                .flex_wrap()
                .justify_end()
                .gap(space::SM)
                .children(actions)
                .into_any_element()
        });
        ui::pinned(out, footer, cx)
            .id("report.save.sheet")
            .test_support()
    }
}
