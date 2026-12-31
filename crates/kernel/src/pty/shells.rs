//! The shells a machine keeps, as one list for all its windows and all who look at it from afar.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use detached_core::error::Result;
use detached_core::os;
use futures::StreamExt;
use futures::channel::mpsc;
use gpui::{App, Global};
use serde::{Deserialize, Serialize};

use super::{Id, Ptys, State, missing};
use crate::blocking;
use crate::calls::{HostedPty, ScopeId};

const LOOK_EVERY: Duration = Duration::from_secs(2);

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

/// What runs in a shell, as its machine sees it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Work {
    Idle,
    /// The program in front, by name where the system tells it.
    Front(Option<String>),
    /// A job in the background or paused.
    Behind(String),
}

impl Work {
    pub fn of(shell: &os::Session) -> Self {
        match shell.busy() {
            true => Self::Front(shell.in_front()),
            false => shell.job().map_or(Self::Idle, Self::Behind),
        }
    }

    /// What runs, or the folder `cwd` of a program without a name.
    fn name(self, cwd: &Path) -> Option<String> {
        match self {
            Self::Idle => None,
            Self::Front(Some(name)) | Self::Behind(name) => Some(name),
            Self::Front(None) => Some(format!("a command in {}", cwd.display())),
        }
    }
}

/// What was seen to run in the shells, and whether someone looks.
#[derive(Default)]
pub(super) struct Seen {
    work: HashMap<Id, Work>,
    watched: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shell {
    pub id: Id,
    #[serde(flatten)]
    pub place: Place,
    /// None from a machine that does not tell, or did not look yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work: Option<Work>,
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

pub(crate) fn clear_scope(scope: &ScopeId, cx: &mut App) {
    if cx.has_global::<Shells>() {
        cx.global_mut::<Shells>().0.remove(scope);
    }
}

/// Ends the shells that are `gone` with their mission or their folder, side by side: each may take
/// its time.
pub(crate) fn close_where(cx: &App, gone: impl Fn(&Place) -> bool) {
    let ptys = Ptys::get(cx);
    for shell in ptys.shells().into_iter().filter(|s| gone(&s.place)) {
        let ptys = ptys.clone();
        blocking::run(cx, move || ptys.close(&shell.place.workspace, shell.id)).detach();
    }
}

/// What `scope` tells of its `shell`.
pub fn told(scope: &ScopeId, shell: &HostedPty, cx: &App) -> Option<Work> {
    let shells = shells(scope, cx)?.into_iter();
    let mut shells = shells.filter(|(pty, _)| pty.same(shell));
    shells.next()?.1.work
}

/// `Ptys::at_work_in`, as another machine tells it.
pub(crate) fn told_in(
    scope: &ScopeId,
    paths: &[&str],
    mission: Option<&str>,
    cx: &App,
) -> Option<String> {
    let hit = |p: &Place| {
        let of = mission.is_some() && p.session.as_deref() == mission;
        of || paths.iter().any(|path| p.cwd.starts_with(path))
    };
    let shells = shells(scope, cx)?.into_iter().map(|(_, shell)| shell);
    let mut hits = shells.filter(|s| hit(&s.place));
    hits.find_map(|s| s.work?.name(&s.place.cwd))
}

/// Makes `ptys` those of the app; every change of its shells rings `Shells`.
pub fn install(ptys: Ptys, cx: &mut App) {
    let (news, mut changed) = mpsc::channel(0);
    let has_shells = {
        let mut state = ptys.0.lock().unwrap();
        state.news = Some(news);
        !state.shells().is_empty()
    };
    if let Some(core) = crate::try_core(cx) {
        let ptys = ptys.clone();
        core.on_leaving(move |folder| ptys.close_under(folder));
    }
    cx.set_global(ptys);
    if has_shells {
        watch(cx);
    }
    crate::spawn(cx, async move |cx| {
        while changed.next().await.is_some() {
            cx.update(|cx| {
                cx.default_global::<Shells>();
                watch(cx);
            });
        }
    })
    .detach();
}

/// Looks what runs in the shells for as long as there are any.
fn watch(cx: &App) {
    let ptys = Ptys::get(cx);
    if std::mem::replace(&mut ptys.0.lock().unwrap().seen.watched, true) {
        return;
    }
    let state = Arc::downgrade(&ptys.0);
    crate::spawn(cx, async move |cx| {
        while let Some(ptys) = state.upgrade().map(Ptys) {
            let looked = cx.update(|cx| blocking::run(cx, move || ptys.look()));
            if !looked.await {
                return;
            }
            cx.background_executor().timer(LOOK_EVERY).await;
        }
    })
    .detach();
}

impl State {
    fn shells(&self) -> Vec<Shell> {
        let runs = self.runs.iter();
        let kept = runs.filter(|(_, r)| r.journal.is_some() && !r.ended.load(Ordering::Acquire));
        let places = kept.map(|(id, r)| (id, &r.place));
        #[cfg(unix)]
        let places = places.chain(self.durable.iter().map(|(id, r)| (id, &r.place)));
        let shell = |(id, place): (&Id, &Place)| Shell {
            id: *id,
            place: place.clone(),
            work: self.seen.work.get(id).cloned(),
        };
        let mut shells: Vec<_> = places.map(shell).collect();
        shells.sort_by_key(|s| (s.place.opened, s.id.0));
        shells
    }
}

impl Ptys {
    /// Learns what runs in each shell; whether there are any.
    pub(super) fn look(&self) -> bool {
        let shells = self.shells().into_iter();
        let work = shells.filter_map(|s| Some((s.id, Work::of(&*self.processes(s.id)?))));
        let work = work.collect();
        let mut state = self.0.lock().unwrap();
        if state.seen.work != work {
            state.seen.work = work;
            state.tell();
        }
        state.seen.watched = !state.shells().is_empty();
        state.seen.watched
    }

    pub(super) fn shells(&self) -> Vec<Shell> {
        self.0.lock().unwrap().shells()
    }

    #[cfg(unix)]
    pub(crate) fn tab_place(&self, id: u64) -> Option<Place> {
        let state = self.0.lock().unwrap();
        if let Some(run) = state.durable.get(&Id(id)) {
            return Some(run.place.clone());
        }
        state.runs.get(&Id(id)).map(|run| run.place.clone())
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

    /// The program in a shell that is in the folders `paths` now, or that ends with them or with
    /// `mission` wherever it went since; its folder where it has no name.
    pub(crate) fn at_work_in(&self, paths: &[&str], mission: Option<&str>) -> Option<String> {
        let paths: Vec<_> = paths.iter().map(|p| os::real(Path::new(p))).collect();
        let inside = |cwd: &Path| paths.iter().any(|path| os::real(cwd).starts_with(path));
        self.shells()
            .into_iter()
            .find_map(|Shell { id, place, .. }| {
                let shell = self.processes(id)?;
                let cwd = shell.cwd().unwrap_or_else(|| place.cwd.clone());
                let of = mission.is_some() && place.session.as_deref() == mission;
                if !of && !inside(&place.cwd) && !inside(&cwd) {
                    return None;
                }
                Work::of(&shell).name(&cwd)
            })
    }

    pub(crate) fn rename(&self, workspace: &str, id: Id, name: Option<String>) -> Result<()> {
        #[cfg(unix)]
        if id.durable() {
            self.broker_for(workspace, id)?.rename(id, name.clone())?;
        }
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
        place.name = name;
        state.tell();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;
    use crate::calls::Machine;
    use crate::remote::Remote;

    #[gpui::test]
    fn remote_forget_clears_projected_shells_for_the_scope(cx: &mut TestAppContext) {
        let _dir = crate::boot(cx);
        let far = ScopeId {
            machine: Machine::Host("home".into()),
            workspace: "ws".into(),
        };
        let keep = ScopeId {
            machine: Machine::Host("other".into()),
            workspace: "ws".into(),
        };
        let sample = Shell {
            id: Id(1),
            place: Place::new("ws".into(), PathBuf::from("/repo")),
            work: Some(Work::Idle),
        };
        cx.update(|cx| {
            project(&far, "b1".into(), vec![sample.clone()], cx);
            project(&keep, "b2".into(), vec![sample], cx);
            assert!(shells(&far, cx).is_some());
            Remote::forget(&far, cx);
            assert!(shells(&far, cx).is_none());
            assert!(shells(&keep, cx).is_some());
        });
    }
}
