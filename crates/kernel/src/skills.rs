use std::time::Duration;

use detached_core::error::Result;
use detached_core::skills::Skills;
use gpui::{App, Entity, Task};

use crate::calls::{Call, Reply, Scope, invalid};
use crate::resource::{self, On, Policy, Resource};

impl Scope {
    fn skills(&self, cx: &App, repo: Option<String>) -> Task<Result<Skills>> {
        self.query(cx, Call::Skills { repo }, |reply| match reply {
            Reply::Skills(skills) => Ok(skills),
            _ => Err(invalid()),
        })
    }
}

pub fn get(cx: &mut App, scope: Scope, repo: Option<String>) -> Entity<Resource<Skills>> {
    let on = [On::Skills, On::Plugins]
        .into_iter()
        .chain(repo.clone().map(On::Status))
        .collect();
    resource::named(
        cx,
        scope,
        format!("skills:{}", repo.as_deref().unwrap_or_default()),
        Policy {
            fresh_for: Some(Duration::ZERO),
            poll: None,
        },
        on,
        move |scope, cx| scope.skills(cx, repo.clone()),
    )
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::Arc;

    use detached_core::git::testutil::Sandbox;
    use detached_core::settings::repo_defaults::{DefaultEdit, defaults_of};
    use detached_core::skills::{BLOCK, Config, Source};
    use gpui::TestAppContext;

    use super::*;
    use crate::calls::SettingsEdit;
    use crate::remote::{LinkState, Remote};
    use crate::resource::Interest;
    use crate::workspace::Workspace;

    #[gpui::test]
    fn skills_and_folder_presence_follow_the_host(cx: &mut TestAppContext) {
        let _client = crate::boot(cx);
        let host = cx.new_app();
        let sandbox = Sandbox::new();
        let folder = sandbox.path("home/.agents/skills");
        fs::create_dir_all(folder.join("host-only")).unwrap();
        fs::write(folder.join("host-only/SKILL.md"), "Host skill").unwrap();
        let Sandbox { dir: _dir, state } = sandbox;
        host.update(|cx| crate::init(Arc::new(state), cx));
        let workspace = host.read(|cx| Workspace::get(cx).local_id().workspace.clone());
        let remote = host
            .read(|server| cx.update(|cx| Remote::loopback("home".into(), workspace, server, cx)));
        crate::wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
        let scope = cx.read(|cx| remote.read(cx).scope().clone());
        let held = cx.update(|cx| {
            let skills = get(cx, scope.clone(), None);
            Interest::new(skills, cx)
        });
        crate::wait_until(cx, |cx| held.read(cx).value.is_some());
        cx.read(|cx| {
            let skills = held.read(cx).value.as_ref().unwrap();
            let agents = skills
                .folders
                .iter()
                .find(|f| f.source == Source::Agents)
                .unwrap();
            assert_eq!(agents.path, folder);
            assert!(agents.present);
            assert!(skills.all.iter().any(|s| s.name == "host-only"));
        });
        let edit = SettingsEdit::RepoDefault {
            workspace: scope.id().workspace.clone(),
            edit: DefaultEdit::SkillsAgents(false),
        };
        let save = cx.update(|cx| scope.edit_settings(cx, edit));
        cx.foreground_executor().block_test(save).unwrap();
        crate::wait_until(cx, |cx| {
            held.read(cx)
                .value
                .as_ref()
                .is_some_and(|skills| skills.all.is_empty())
        });
        assert!(!host.read(|cx| {
            let settings = crate::core(cx).get_settings();
            defaults_of(&settings, &scope.id().workspace).skills.agents
        }));
        assert!(cx.read(|cx| {
            crate::core(cx)
                .get_settings()
                .block::<Config>(BLOCK)
                .unwrap_or_default()
                .agents
        }));
    }
}
