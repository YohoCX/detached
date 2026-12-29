use std::path::Path;

use crate::council::marks::{self, Council, Mark};
use crate::error::Result;
use crate::git::pull;
use crate::processes::{self, Definition, gate};
use crate::secrets::{self, Profiles};
use crate::sessions::tasks::Goes;
use crate::settings::Settings;
use crate::skills;
use crate::state::AppState;
use crate::store::{Kind, RepoStore, Scope};

use super::{
    At, BLOCK, Block, CheckException, CheckSpec, DefaultEdit, ExceptionEdit, RepoException,
    SkillsSetting, TrustSetting, defaults_of, effective, norm, place, put, require_workspace,
    stored_checks,
};

impl DefaultEdit {
    /// A part of the trust as the whole of it, the rest as `s` has it.
    pub fn whole(self, s: &Settings, workspace: &str) -> Self {
        match self {
            Self::TrustPart(part) => Self::Trust(defaults_of(s, workspace).trust.with(part)),
            edit => edit,
        }
    }
}

impl ExceptionEdit {
    /// As that of `DefaultEdit`.
    pub fn whole(self, s: &Settings, workspace: &str, repo: &str) -> Self {
        match self {
            Self::TrustPart(part) => {
                let trust = effective(s, workspace, repo).trust.value;
                Self::Trust(Some(trust.with(part)))
            }
            edit => edit,
        }
    }
}

impl SkillsSetting {
    fn toggled(mut self, key: String, on: bool) -> Self {
        if on {
            self.disabled.retain(|k| !skills::same_skill(k, &key));
        } else {
            self.disabled.insert(key);
        }
        self
    }
}

/// Drops the marks `of` says yes to among the trusted workspaces or repositories of earlier versions.
fn forget_marks(
    s: &mut Settings,
    list: fn(&mut Council) -> &mut Vec<Mark>,
    of: impl Fn(&Mark) -> bool,
) -> Result<()> {
    if let Some(mut council) = s.block::<Council>(marks::BLOCK)
        && list(&mut council).iter().any(&of)
    {
        list(&mut council).retain(|m| !of(m));
        let council = serde_json::to_value(council)?;
        s.other.insert(marks::BLOCK.into(), council);
    }
    Ok(())
}

pub(super) fn forget_repo_trust(s: &mut Settings, repo: &str) -> Result<()> {
    let path = norm(Path::new(repo));
    let of = |m: &Mark| m.name == repo || norm(Path::new(&m.name)) == path;
    forget_marks(s, |c| &mut c.repos, of)
}

pub(super) fn forget_workspace_trust(s: &mut Settings, id: &str) -> Result<()> {
    let name = s.workspaces.iter().find(|w| w.id == id);
    let name = name.map_or(id, |w| &w.name).to_owned();
    forget_marks(s, |c| &mut c.workspaces, |m| m.name == id || m.name == name)
}

pub fn edit_default(core: &AppState, workspace: &str, edit: DefaultEdit) -> Result<Settings> {
    if let DefaultEdit::Check(Some(spec)) = &edit {
        processes::check(&spec.to_def())?;
    }
    core.update(|s| {
        if s.workspaces.is_empty()
            && let DefaultEdit::SkillsAgents(_) | DefaultEdit::SkillsToggle { .. } = &edit
        {
            return edit_machine_skills(s, edit);
        }
        require_workspace(s, workspace)?;
        let edit = edit.whole(s, workspace);
        if matches!(edit, DefaultEdit::Trust(_)) {
            forget_workspace_trust(s, workspace)?;
        }
        let skills = defaults_of(s, workspace).skills;
        let mut block: Block = s.block(BLOCK).unwrap_or_default();
        let ws = block.workspaces.entry(workspace.to_owned()).or_default();
        let d = &mut ws.defaults;
        match edit {
            DefaultEdit::Fetch(on) => d.fetch = Some(on),
            DefaultEdit::WorkGoes(goes) => d.work_goes = Some(goes),
            DefaultEdit::Check(spec) => d.check = spec,
            DefaultEdit::Trust(trust) => d.trust = Some(trust.normalized()),
            DefaultEdit::TrustPart(_) => unreachable!("whole() made it Trust"),
            DefaultEdit::SkillsAgents(agents) => {
                d.skills = Some(SkillsSetting { agents, ..skills });
            }
            DefaultEdit::SkillsToggle { key, on } => d.skills = Some(skills.toggled(key, on)),
        }
        put(s, &block);
        Ok(())
    })
}

/// Before the first workspace the skills of the whole machine are the shared ones.
fn edit_machine_skills(s: &mut Settings, edit: DefaultEdit) -> Result<()> {
    let skills = SkillsSetting::from(s.block::<skills::Config>(skills::BLOCK).unwrap_or_default());
    let skills = match edit {
        DefaultEdit::SkillsAgents(agents) => SkillsSetting { agents, ..skills },
        DefaultEdit::SkillsToggle { key, on } => skills.toggled(key, on),
        _ => return Ok(()),
    };
    let config = serde_json::to_value(skills::Config::from(skills))?;
    s.other.insert(skills::BLOCK.into(), config);
    Ok(())
}

/// Gives `repo` a value of its own or takes it back, with what its store and the env store have.
pub fn edit_exception(
    core: &AppState,
    workspace: &str,
    repo: &str,
    edit: ExceptionEdit,
) -> Result<Settings> {
    use ExceptionEdit::{Check, EnvironmentsDefault, EnvironmentsOff, ResetAll};
    let path = Path::new(repo);
    let stored = match edit {
        Check(_) | ResetAll => stored_checks(core, path)?,
        _ => vec![],
    };
    let local = (stored.first()).is_some_and(|i| i.scope == Scope::Local && i.trusted);
    if let Check(Some(CheckException::Set(spec))) = &edit
        && local
        && stored.len() > 1
    {
        // Only a file of this machine goes before the committed one.
        processes::save(core, (workspace, path), &spec.to_def())?;
        return Ok(core.get_settings());
    }
    let values = matches!(edit, EnvironmentsOff | EnvironmentsDefault | ResetAll);
    edit_own(core, workspace, repo, edit)?;
    if local {
        processes::remove(core, (workspace, path), gate::NAME)?;
    }
    if values {
        secrets::prune(core, workspace)?;
    }
    Ok(core.get_settings())
}

fn edit_own(core: &AppState, workspace: &str, repo: &str, edit: ExceptionEdit) -> Result<Settings> {
    if let ExceptionEdit::Check(Some(CheckException::Set(spec))) = &edit {
        processes::check(&spec.to_def())?;
    }
    core.update(|s| {
        require_workspace(s, workspace)?;
        let edit = edit.whole(s, workspace, repo);
        let all = matches!(edit, ExceptionEdit::ResetAll);
        if all || matches!(edit, ExceptionEdit::Fetch(_)) {
            pull::forget(s, repo)?;
        }
        if all || matches!(edit, ExceptionEdit::WorkGoes(_)) {
            Goes::forget(s, repo)?;
        }
        if all || matches!(edit, ExceptionEdit::Trust(_)) {
            forget_repo_trust(s, repo)?;
        }
        let base = defaults_of(s, workspace);
        let mut block: Block = s.block(BLOCK).unwrap_or_default();
        let ws = block.workspaces.entry(workspace.to_owned()).or_default();
        let own = ws.exceptions.entry(repo.to_owned()).or_default();
        let skills = || own.skills.clone().unwrap_or_else(|| base.skills.clone());
        match edit {
            ExceptionEdit::Fetch(on) => own.fetch = on.filter(|v| *v != base.fetch),
            ExceptionEdit::WorkGoes(goes) => own.work_goes = goes.filter(|v| *v != base.work_goes),
            ExceptionEdit::Check(check) => {
                own.check = check.filter(|c| Option::from(c.clone()) != base.check);
            }
            ExceptionEdit::Trust(trust) => {
                let trust = trust.map(TrustSetting::normalized);
                // Two that are off are the same, whatever else they keep.
                let same = |v: &TrustSetting| *v == base.trust || !v.trusted && !base.trust.trusted;
                own.trust = trust.filter(|v| !same(v));
            }
            ExceptionEdit::TrustPart(_) => unreachable!("whole() made it Trust"),
            ExceptionEdit::SkillsDefault => own.skills = None,
            ExceptionEdit::SkillsAgents(agents) => {
                let skills = SkillsSetting { agents, ..skills() };
                own.skills = Some(skills).filter(|v| *v != base.skills);
            }
            ExceptionEdit::SkillsToggle { key, on } => {
                own.skills = Some(skills().toggled(key, on)).filter(|v| *v != base.skills);
            }
            ExceptionEdit::EnvironmentsOff => {
                own.alone = !base.environments.is_empty();
                own.environments = own.alone.then(Profiles::new);
            }
            ExceptionEdit::EnvironmentsDefault => (own.alone, own.environments) = (false, None),
            ExceptionEdit::ResetAll => *own = RepoException::default(),
        }
        if own.is_empty() {
            ws.exceptions.remove(repo);
        }
        put(s, &block);
        Ok(())
    })
}

/// Keeps a new check in the settings of a repository that a workspace has. False leaves it to the
/// store: elsewhere, with a readiness pattern, or where new processes are committed.
pub(crate) fn own_check(
    core: &AppState,
    at: At,
    store: &RepoStore,
    def: &Definition,
) -> Result<bool> {
    let shared = store.defaults()?.get(&Kind::Processes) == Some(&Scope::Shared);
    if def.name != gate::NAME || def.ready.is_some() || shared {
        return Ok(false);
    }
    let Some((workspace, repo)) = place(&core.get_settings(), at) else {
        return Ok(false);
    };
    let check = CheckException::Set(CheckSpec::from_def(def));
    let edit = ExceptionEdit::Check(Some(check));
    edit_own(core, &workspace, &repo, edit).map(|_| true)
}

/// Turns off the check that the settings give `repo`; false when they give none.
pub(crate) fn no_check(core: &AppState, at: At) -> Result<bool> {
    let settings = core.get_settings();
    let place = place(&settings, at);
    let Some((workspace, repo)) =
        place.filter(|(ws, repo)| effective(&settings, ws, repo).check.value.is_some())
    else {
        return Ok(false);
    };
    let edit = ExceptionEdit::Check(Some(CheckException::None));
    edit_own(core, &workspace, &repo, edit).map(|_| true)
}
