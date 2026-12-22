//! What provisioning writes to the manifest as it goes.

use super::*;

pub(super) fn find_expected<'a>(
    set: &'a mut Workset,
    repo: &str,
    path: &str,
    stage: Stage,
    generation: Option<&str>,
) -> Result<&'a mut Member> {
    let i = position(set, repo)?;
    let member = &mut set.members[i];
    if member.path != path
        || member.stage != stage
        || generation.is_some_and(|id| member.generation.as_deref() != Some(id))
    {
        return Err(Error::Other(
            "The worktree changed while provisioning. Try again.".into(),
        ));
    }
    Ok(member)
}

pub(super) struct ProvisionJournal<'a> {
    pub(super) core: &'a AppState,
    pub(super) id: &'a str,
    pub(super) repo: &'a str,
    pub(super) path: &'a Path,
    pub(super) member_path: &'a str,
    pub(super) expected: &'a RefCell<(Stage, Option<String>)>,
}

impl ProvisionJournal<'_> {
    pub(super) fn advance(
        &self,
        stage: Stage,
        head: Option<String>,
        registration: Option<PathBuf>,
    ) -> Result<()> {
        let _guard = lock(self.core)?;
        let mut set = load(self.path)?;
        let (cur_stage, cur_gen) = self.expected.borrow().clone();
        if stage == Stage::Adding
            && let Some(owner) = other_owner(self.core, self.id, self.member_path)?
        {
            return Err(Error::Other(format!("Worktree path reserved by {owner}")));
        }
        let m = find_expected(
            &mut set,
            self.repo,
            self.member_path,
            cur_stage,
            cur_gen.as_deref(),
        )?;
        m.stage = stage;
        if let Some(head) = head {
            m.base_sha = head;
        }
        if stage == Stage::Adding {
            m.registration = None;
            m.generation = None;
        }
        if let Some(registration) = registration {
            m.bind(registration)?;
        }
        let next_gen = m.generation.clone();
        if stage == Stage::Copy {
            set.draft = false;
        }
        save(self.path, &set)?;
        *self.expected.borrow_mut() = (stage, next_gen);
        Ok(())
    }

    pub(super) fn record(&self, line: &str) -> Result<()> {
        let _guard = lock(self.core)?;
        let mut set = load(self.path)?;
        let (cur_stage, cur_gen) = self.expected.borrow().clone();
        let m = find_expected(
            &mut set,
            self.repo,
            self.member_path,
            cur_stage,
            cur_gen.as_deref(),
        )?;
        if m.steps.last().is_none_or(|last| last != line) {
            if m.steps.len() == 20 {
                m.steps.remove(0);
            }
            m.steps.push(line.to_owned());
            save(self.path, &set)?;
        }
        Ok(())
    }
}
