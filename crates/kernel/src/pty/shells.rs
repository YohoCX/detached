//! The shells a machine keeps, as one list for all its windows and all who look at it from afar.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use detached_core::error::Result;
use detached_core::os;
use futures::StreamExt;
use futures::channel::mpsc;
use gpui::{App, Global};
use serde::{Deserialize, Serialize};

use super::{Id, Ptys, missing};
use crate::blocking;
use crate::calls::{HostedPty, ScopeId};

/// Where a shell was opened.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Place {
    pub workspace: String,
    pub cwd: PathBuf,
    /// The mission whose strip it stands in; none for one that belongs to a page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// As a person named it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// When, so that every strip has the same order.
    #[serde(default)]
    pub opened: u64,
}

impl Place {
    pub fn new(workspace: String, cwd: PathBuf) -> Self {
        Self {
            workspace,
            cwd,
            session: None,
            name: None,
            opened: os::now_ms(),
        }
    }

    pub fn of_session(self, session: Option<String>) -> Self {
        Self { session, ..self }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shell {
    pub id: Id,
    #[serde(flatten)]
    pub place: Place,
}

/// The shells of other machines, with the run of the app there. Rings for those of this one too.
#[derive(Default)]
pub struct Shells(HashMap<ScopeId, (String, Vec<Shell>)>);

impl Global for Shells {}

/// The shells of `scope`; none from a machine that does not tell.
pub fn shells(scope: &ScopeId, cx: &App) -> Option<Vec<(HostedPty, Shell)>> {
    if scope.is_local() {
        let shells = capture(scope, cx).into_iter();
        return Some(shells.map(|s| (HostedPty::local(s.id), s)).collect());
    }
    let (boot, shells) = cx.try_global::<Shells>()?.0.get(scope)?;
    let away = |s: &Shell| (HostedPty::away(s.id, boot.clone()), s.clone());
    Some(shells.iter().map(away).collect())
}

pub(crate) fn capture(scope: &ScopeId, cx: &App) -> Vec<Shell> {
    let shells = Ptys::get(cx).shells().into_iter();
    shells
        .filter(|s| s.place.workspace == scope.workspace)
        .collect()
}

pub(crate) fn project(scope: &ScopeId, boot: String, shells: Vec<Shell>, cx: &mut App) {
    let all = &mut cx.default_global::<Shells>().0;
    all.insert(scope.clone(), (boot, shells));
}

/// Ends the shells that are `gone` with their mission or their folder.
pub(crate) fn close_where(cx: &App, gone: impl Fn(&Place) -> bool + Send + 'static) {
    let ptys = Ptys::get(cx);
    blocking::run(cx, move || {
        for shell in ptys.shells().iter().filter(|s| gone(&s.place)) {
            _ = ptys.close(&shell.place.workspace, shell.id);
        }
    })
    .detach();
}

/// Makes `ptys` those of the app; every change of its shells rings `Shells`.
pub fn install(ptys: Ptys, cx: &mut App) {
    let (news, mut changed) = mpsc::channel(0);
    ptys.0.lock().unwrap().news = Some(news);
    if let Some(core) = crate::try_core(cx) {
        let ptys = ptys.clone();
        core.on_leaving(move |folder| ptys.close_under(folder));
    }
    cx.set_global(ptys);
    crate::spawn(cx, async move |cx| {
        while changed.next().await.is_some() {
            cx.update(|cx| _ = cx.default_global::<Shells>());
        }
    })
    .detach();
}

impl Ptys {
    fn shells(&self) -> Vec<Shell> {
        let state = self.0.lock().unwrap();
        let runs = state.runs.iter();
        let kept = runs.filter(|(_, r)| r.journal.is_some() && !r.ended.load(Ordering::Acquire));
        let places = kept.map(|(id, r)| (id, &r.place));
        #[cfg(unix)]
        let places = places.chain(state.durable.iter().map(|(id, r)| (id, &r.place)));
        let shell = |(id, place): (&Id, &Place)| Shell {
            id: *id,
            place: place.clone(),
        };
        let mut shells: Vec<_> = places.map(shell).collect();
        shells.sort_by_key(|s| (s.place.opened, s.id.0));
        shells
    }

    /// Ends every shell in `folder`: an open one keeps Windows from removing it.
    fn close_under(&self, folder: &Path) {
        let real = os::real(folder);
        let inside = |p: &Place| p.cwd.starts_with(folder) || os::real(&p.cwd).starts_with(&real);
        let (mut shells, mut ends) = (vec![], vec![]);
        {
            let state = self.0.lock().unwrap();
            for (id, run) in state.runs.iter().filter(|(_, run)| inside(&run.place)) {
                shells.push((run.place.workspace.clone(), *id));
                ends.push(run.ended.clone());
            }
            #[cfg(unix)]
            for (id, run) in state.durable.iter().filter(|(_, run)| inside(&run.place)) {
                shells.push((run.place.workspace.clone(), *id));
            }
        }
        for (workspace, id) in shells {
            _ = self.close(&workspace, id);
        }
        let until = Instant::now() + Duration::from_secs(2);
        while ends.iter().any(|end| !end.load(Ordering::Acquire)) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Whether the machine still has the shell `id` for whoever attaches to it.
    pub fn keeps(&self, workspace: &str, id: Id) -> bool {
        let mut shells = self.shells().into_iter();
        shells.any(|s| s.id == id && s.place.workspace == workspace)
    }

    /// The program in front of a shell in the folders `paths` or of the `mission` of a workspace, or
    /// its folder without its name.
    pub(crate) fn at_work_in(
        &self,
        paths: &[&str],
        mission: Option<(&str, &str)>,
    ) -> Option<String> {
        let inside = |cwd: &Path| paths.iter().any(|path| cwd.starts_with(path));
        let of = |p: &Place| {
            mission.is_some_and(|(ws, id)| p.workspace == ws && p.session.as_deref() == Some(id))
        };
        let shells = self.shells().into_iter();
        let mut shells = shells.filter(|s| inside(&s.place.cwd) || of(&s.place));
        shells.find_map(|s| {
            let running = self.processes(s.id).filter(|p| p.busy())?;
            let name = running.in_front();
            Some(name.unwrap_or_else(|| format!("a command in {}", s.place.cwd.display())))
        })
    }

    pub(crate) fn rename(&self, workspace: &str, id: Id, name: Option<String>) -> Result<()> {
        let mut state = self.0.lock().unwrap();
        let place = match state.runs.get_mut(&id) {
            Some(run) => &mut run.place,
            #[cfg(unix)]
            None => &mut state.durable.get_mut(&id).ok_or_else(missing)?.place,
            #[cfg(not(unix))]
            None => return Err(missing()),
        };
        if place.workspace != workspace {
            return Err(missing());
        }
        place.name.clone_from(&name);
        #[cfg(unix)]
        if id.durable()
            && let Some(broker) = &state.broker
        {
            broker.rename(id, name)?;
        }
        state.tell();
        Ok(())
    }
}
