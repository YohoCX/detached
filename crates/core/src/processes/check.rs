use std::fs;
use std::io::{BufReader, BufWriter, Seek, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, TryLockError, mpsc};

use tempfile::NamedTempFile;

use super::gate::{
    self, Checked, ID_LEN, clean_head, fingerprint, log_dir, remove_if_present, summarize,
    unconfigured,
};
use super::{Agents, Definition, Output, Run, entry, get, start_run};
use crate::error::{Error, Result};
use crate::git::worktree::cancelled;
use crate::settings::repo_defaults::At;
use crate::state::{AppState, Cancel};
use crate::store;

type Writer = Arc<Mutex<Option<std::io::Result<BufWriter<NamedTempFile>>>>>;

struct Capture {
    dir: PathBuf,
    def: Definition,
    start: Option<(String, String)>,
    writer: Writer,
}

type Ready = (
    Run,
    Capture,
    mpsc::Receiver<Option<i32>>,
    mpsc::SyncSender<()>,
);

/// Runs `check` on its PTY like `start`, while recording its gate log and `latest.json` verdict.
pub fn start(
    state: Arc<AppState>,
    at: (Option<String>, PathBuf),
    (agent, local_git): (bool, bool),
    cancel: Cancel,
    out: impl Fn(Output) + Send + Sync + 'static,
) -> Result<Run> {
    cancelled(&cancel)?;
    let (started_tx, started_rx) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("gate check".into())
        .spawn(move || {
            let at_ref = At {
                workspace: at.0.as_deref(),
                path: &at.1,
            };
            let dir = match log_dir(&state, at_ref.path) {
                Ok(dir) => dir,
                Err(e) => {
                    let _ = started_tx.send(Err(e));
                    return;
                }
            };
            let lock = state.locks.get(&dir);
            let _guard = match lock.try_lock() {
                Ok(guard) => guard,
                Err(TryLockError::Poisoned(e)) => e.into_inner(),
                Err(TryLockError::WouldBlock) => {
                    let _ = started_tx.send(Err(Error::Other(
                        "A check is already running in this checkout.".into(),
                    )));
                    return;
                }
            };
            let out: Arc<dyn Fn(Output) + Send + Sync> = Arc::new(out);
            let (run, cap, exit_rx, done_tx) = match prepare(
                &state,
                at_ref,
                dir,
                (agent, local_git),
                &cancel,
                out.clone(),
            ) {
                Ok(ready) => ready,
                Err(e) => {
                    let _ = started_tx.send(Err(e));
                    return;
                }
            };
            if started_tx.send(Ok(run)).is_err() {
                return;
            }
            let Ok(exit_code) = exit_rx.recv() else {
                return;
            };
            let _ = record(&state, at_ref, cap, exit_code, &cancel);
            drop(_guard);
            out(Output::Exit(exit_code));
            drop(done_tx);
        })?;
    started_rx
        .recv()
        .unwrap_or_else(|_| Err(Error::Other("The check did not start.".into())))
}

fn prepare(
    state: &AppState,
    at: At<'_>,
    dir: PathBuf,
    (agent, local_git): (bool, bool),
    cancel: &Cancel,
    out: Arc<dyn Fn(Output) + Send + Sync>,
) -> Result<Ready> {
    cancelled(cancel)?;
    let def = entry(state, at, gate::NAME)?
        .ok_or_else(|| unconfigured(at.path))?
        .def
        .map_err(|e| Error::Other(format!("{}: {e}", gate::NAME)))?;
    if agent {
        def.allows(Agents::Start)?;
    }
    fs::create_dir_all(&dir)?;
    let start = clean_head(state, at.path);
    let file = tempfile::Builder::new()
        .prefix(".gate-")
        .rand_bytes(ID_LEN)
        .tempfile_in(&dir)?;
    let writer: Writer = Arc::new(Mutex::new(Some(Ok(BufWriter::new(file)))));
    let sink = writer.clone();
    let (exit_tx, exit_rx) = mpsc::sync_channel(1);
    let (done_tx, done_rx) = mpsc::sync_channel::<()>(0);
    let done_rx = Mutex::new(done_rx);
    let run = start_run(
        state,
        at,
        &def,
        Some(cancel),
        local_git,
        move |item| match item {
            Output::Line(line) => {
                let mut capture = sink.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(Ok(writer)) = capture.as_mut()
                    && let Err(e) = writeln!(writer, "{line}")
                {
                    *capture = Some(Err(e));
                }
                out(Output::Line(line));
            }
            Output::Exit(code) => {
                // hold the wait thread until latest.json is written and the gate lock is dropped
                if exit_tx.send(code).is_ok() {
                    let _ = done_rx.lock().unwrap_or_else(|e| e.into_inner()).recv();
                } else {
                    out(Output::Exit(code));
                }
            }
            other => out(other),
        },
    )?;
    let cap = Capture {
        dir,
        def,
        start,
        writer,
    };
    Ok((run, cap, exit_rx, done_tx))
}

fn record(
    state: &AppState,
    at: At<'_>,
    cap: Capture,
    exit_code: Option<i32>,
    cancel: &Cancel,
) -> Result<()> {
    cancelled(cancel)?;
    let writer = cap
        .writer
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
        .ok_or_else(|| Error::Other("Missing check writer.".into()))??;
    let mut file = writer.into_inner().map_err(|e| e.into_error())?;
    let (summary, failing_set) = if exit_code == Some(0) {
        (String::new(), None)
    } else {
        file.as_file_mut().rewind()?;
        summarize(BufReader::new(file.as_file_mut()), cancel)?
    };
    let log_id = file
        .path()
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .trim_start_matches('.')
        .to_string();
    let log_path = cap.dir.join(&log_id);
    cancelled(cancel)?;
    file.persist_noclobber(&log_path).map_err(|e| e.error)?;
    let latest = cap.dir.join("latest.json");
    if let Some((branch, head)) = cap.start
        && clean_head(state, at.path).is_some_and(|end| end.0 == branch && end.1 == head)
        && get(state, at, gate::NAME).is_ok_and(|current| current == cap.def)
    {
        let checked = Checked {
            head,
            branch,
            definition: fingerprint(&cap.def)?,
            exit_code,
            summary,
            dispatch: None,
            log_id,
            failing_set,
        };
        store::atomic(&latest, &serde_json::to_vec(&checked)?)?;
    } else {
        remove_if_present(&latest)?;
    }
    Ok(())
}
