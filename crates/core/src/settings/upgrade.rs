//! What settings of earlier versions mean now.

use crate::adapters::{self, CouncilStart};
use crate::error::Result;
use crate::state::AppState;

/// Agents ask no more before they start work: "Ask" is "No limit".
pub(crate) fn upgrade(core: &AppState) -> Result<()> {
    let agents = core
        .get_settings()
        .block::<adapters::Config>(adapters::BLOCK);
    if agents.is_none_or(|agents| agents.council != CouncilStart::Ask) {
        return Ok(());
    }
    core.change_block(adapters::BLOCK, |agents: &mut adapters::Config| {
        agents.council = CouncilStart::Free;
    })
    .map(drop)
}

/// An action that is gone, and the one that does its work now.
const MOVED: [(&str, &str); 7] = [
    ("panel.panels", "chat.workers"),
    ("room.council", "chat.workers"),
    ("panel.council", "chat.workers"),
    ("session.new", "mission.new"),
    ("panel.overview", "waiting.show"),
    ("pane.splitRight", "pane.splitDown"),
    ("panel.processes", "room.processes"),
];

/// Own chords go on with what their actions became; true when `keymap.json` changed.
pub(crate) fn move_chords(core: &AppState) -> Result<bool> {
    let Ok(keymap) = core.read_keymap() else {
        return Ok(false);
    };
    let mut changes: Vec<(&str, Option<&str>)> = vec![];
    for (old, new) in MOVED {
        let Some(chord) = keymap.overrides.get(old) else {
            continue;
        };
        let taken = keymap.overrides.contains_key(new) || changes.iter().any(|(id, _)| *id == new);
        if !chord.is_empty() && !taken {
            changes.push((new, Some(chord)));
        }
        changes.push((old, None));
    }
    core.write_keymap_overrides(&keymap, &changes)?;
    Ok(!changes.is_empty())
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::adapters::{CLAUDE, CODEX};
    use crate::chat_index;
    use crate::chat_settings::{Preset, Works};
    use crate::git::pull::auto_fetch_period;
    use crate::git::testutil::Sandbox;
    use crate::sessions::{self, tasks::State};
    use crate::settings::{Settings, WorkLimit};

    /// A start of this version on what an earlier one saved.
    fn started(saved: Value) -> (Sandbox, Settings) {
        let sb = Sandbox::new();
        std::fs::create_dir_all(&sb.state.config_dir).unwrap();
        std::fs::write(sb.state.config_dir.join("settings.json"), saved.to_string()).unwrap();
        sb.state.update(|_| Ok(())).unwrap();
        sb.state.run_startup_chores();
        let now = sb.state.get_settings();
        (sb, now)
    }

    #[test]
    fn the_text_size_is_the_same_number() {
        for percent in [80, 120, 200] {
            let (_sb, s) = started(json!({"appearance": {"textSize": percent}}));
            assert_eq!(s.text_size(), percent);
        }
    }

    #[test]
    fn fetch_keeps_its_period_and_the_repositories_that_differ() {
        for (git, period) in [
            (json!({"autoFetchSeconds": 0}), 0),
            (
                json!({"autoFetchSeconds": 0, "autoFetchRepos": {"/a": true}}),
                300,
            ),
            (
                json!({"autoFetchSeconds": 90, "autoFetchRepos": {"/a": false}}),
                90,
            ),
        ] {
            let (_sb, s) = started(json!({"git": git}));
            assert_eq!(auto_fetch_period(&s), period, "{git}");
        }
    }

    #[test]
    fn councils_and_workers_never_stays_none_and_the_rest_is_no_limit() {
        for (council, cap, want) in [
            ("never", None, WorkLimit::None),
            ("never", Some(3), WorkLimit::None),
            ("ask", None, WorkLimit::NoLimit),
            ("free", None, WorkLimit::NoLimit),
            ("ask", Some(3), WorkLimit::Most(3)),
        ] {
            let (_sb, s) = started(json!({
                "agents": {"council": council},
                "council": {"max_live": cap},
            }));
            assert_eq!(WorkLimit::read(&s), want, "{council} {cap:?}");
            let agents: adapters::Config = s.block(adapters::BLOCK).unwrap();
            assert_ne!(agents.council, CouncilStart::Ask);
        }
        assert_eq!(WorkLimit::read(&Settings::default()), WorkLimit::NoLimit);
    }

    #[test]
    fn a_limit_is_kept_as_chosen() {
        let sb = Sandbox::new();
        for limit in [WorkLimit::Most(4), WorkLimit::None, WorkLimit::NoLimit] {
            limit.save(&sb.state).unwrap();
            assert_eq!(WorkLimit::read(&sb.state.get_settings()), limit);
        }
    }

    #[test]
    fn a_mode_is_one_of_two_ways_to_work_and_stays_as_it_was_until_changed() {
        for (mode, works) in [
            ("auto", Works::OnItsOwn),
            ("full", Works::OnItsOwn),
            ("edits", Works::StepByStep),
            ("plan", Works::StepByStep),
            ("ask", Works::StepByStep),
        ] {
            let (_sb, s) = started(json!({"chat": {"providers": {"claude": {"mode": mode}}}}));
            let mut preset = Preset::read(&s);
            assert_eq!(preset.works(CLAUDE.id), works, "{mode}");
            preset.set_works(works);
            assert_eq!(preset.choices(CLAUDE.id).mode.as_deref(), Some(mode));
        }
    }

    #[test]
    fn each_agent_keeps_its_model_and_effort() {
        let (_sb, s) = started(json!({"chat": {"provider": "codex", "providers": {
            "claude": {"model": "opus", "effort": "high"},
            "codex": {"model": "gpt", "effort": "low"},
        }}}));
        let mut preset = Preset::read(&s);
        preset.set_works(Works::StepByStep);
        assert_eq!(preset.provider, CODEX.id);
        for (id, model, effort) in [(CLAUDE.id, "opus", "high"), (CODEX.id, "gpt", "low")] {
            let c = preset.choices(id);
            assert_eq!(c.model.as_deref(), Some(model));
            assert_eq!(c.effort.as_deref(), Some(effort));
        }
    }

    #[test]
    fn chords_prices_profiles_trust_hidden_files_and_the_rest_are_kept() {
        let saved = json!({
            "usage": {"models": {"opus": {"input": 1.0, "output": 2.0}}},
            "env": {"/repo": ["work"]},
            "trust": {"/repo": "hash"},
            "council": {"workspaces": [], "identities": ["me@example.com"], "stall": 90, "tool": 600},
            "files": {"hidden": ["*.log"]},
            "gitPath": "/opt/git",
            "fileNesting": {".ts": [".js"]},
            "laterVersion": {"kept": true},
        });
        let sb = Sandbox::new();
        std::fs::create_dir_all(&sb.state.config_dir).unwrap();
        let keymap = sb.state.config_dir.join("keymap.json");
        std::fs::write(&keymap, r#"{"panel.log": "Cmd+9"}"#).unwrap();
        std::fs::write(sb.state.config_dir.join("settings.json"), saved.to_string()).unwrap();
        sb.state.update(|_| Ok(())).unwrap();
        sb.state.run_startup_chores();
        WorkLimit::Most(2).save(&sb.state).unwrap();
        let file = std::fs::read(sb.state.config_dir.join("settings.json")).unwrap();
        let now: Value = serde_json::from_slice(&file).unwrap();
        for key in [
            "usage",
            "env",
            "trust",
            "files",
            "gitPath",
            "fileNesting",
            "laterVersion",
        ] {
            assert_eq!(now[key], saved[key], "{key}");
        }
        for key in ["identities", "stall", "tool"] {
            assert_eq!(now["council"][key], saved["council"][key], "{key}");
        }
        assert_eq!(
            sb.state
                .read_keymap()
                .unwrap()
                .overrides
                .get("panel.log")
                .map(String::as_str),
            Some("Cmd+9")
        );
    }

    fn put(file: std::path::PathBuf, text: String) {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }

    fn saved(sb: &Sandbox) -> Value {
        let file = std::fs::read(sb.state.config_dir.join("settings.json")).unwrap();
        serde_json::from_slice(&file).unwrap()
    }

    #[test]
    fn everything_0_10_1_saved_opens_and_only_what_changed_its_meaning_is_written() {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("api");
        let tree = sb.path("tree");
        let (repo_path, tree_path) = (repo.to_str().unwrap(), tree.to_str().unwrap());
        sb.git(&repo, &["worktree", "add", "-qb", "ship", tree_path]);
        let mut old: Value =
            serde_json::from_str(include_str!("../../tests/fixtures/settings-0.10.1.json"))
                .unwrap();
        old["workspaces"][0]["folders"] = json!([repo_path]);
        put(sb.state.config_dir.join("settings.json"), old.to_string());
        put(
            sb.state.config_dir.join("keymap.json"),
            json!({"panel.log": "Cmd+9", "session.new": "Cmd+Alt+N", "terminal": {"app": ["Cmd+K"]}})
                .to_string(),
        );
        let data = &sb.state.data_dir;
        let mission = data.join("workspaces/office01/sessions/abc123");
        put(
            mission.join("manifest.json"),
            json!({"id": "abc123", "name": "Ship", "branch": "ship", "archived": null,
                "draft": false, "created": 5, "members": [{
                    "repo": repo_path, "path": tree_path, "branch": "ship",
                    "base_sha": sb.git(&repo, &["rev-parse", "HEAD"]), "state": "ready",
                    "stage": "ready", "error": null, "base": null, "steps": [],
                    "registration": null, "generation": null}]})
            .to_string(),
        );
        put(
            mission.join("tasks.json"),
            json!({"next": 2, "tasks": [
                {"id": 1, "title": "Parse", "done": true},
                {"id": 2, "title": "Test", "done": false}]})
            .to_string(),
        );
        put(data.join(".chat-homes"), String::new());
        let chat = |mode: &str, archived: bool| {
            json!({"archived": archived, "owner": "claude", "cwd": tree_path, "title": "Ship it",
                "home": {"workspace": "office01", "session": "abc123", "provider": "claude",
                    "tab": 0, "mode": mode, "model": "opus", "effort": "high", "at": 7}})
        };
        put(
            data.join("sessions.json"),
            json!({"live": chat("plan", false), "past": chat("full", true)}).to_string(),
        );

        sb.state.update(|_| Ok(())).unwrap();
        assert!(sb.state.run_startup_chores(), "the chords moved");
        assert!(!sb.state.run_startup_chores(), "and once only");

        let mut want = old;
        want["agents"]["council"] = "free".into();
        want["council"].as_object_mut().unwrap().remove("cap");
        want["council"]["workspaces"] = json!([]);
        want["repoDefaults"] = json!({"upgraded": true,
            "workspaces": {"office01": {"defaults": {"trust": {"trusted": true}}}}});
        assert_eq!(saved(&sb), want);
        let s = sb.state.get_settings();
        assert_eq!((s.text_size(), auto_fetch_period(&s)), (120, 0));
        assert_eq!(WorkLimit::read(&s), WorkLimit::NoLimit);
        let preset = Preset::read(&s);
        assert_eq!(preset.works(CLAUDE.id), Works::OnItsOwn);
        assert_eq!(preset.works(CODEX.id), Works::StepByStep);

        let keymap = sb.state.read_keymap().unwrap();
        let chords = [("mission.new", "Cmd+Alt+N"), ("panel.log", "Cmd+9")];
        let chords = chords.map(|(id, chord)| (id.to_owned(), chord.to_owned()));
        assert_eq!(keymap.overrides, chords.into());
        assert_eq!(keymap.terminal.app, ["Cmd+K"]);

        let missions = sessions::list(&sb.state, "office01").unwrap();
        assert!(missions.problems.is_empty(), "{:?}", missions.problems);
        let ship = missions.sets.iter().find(|m| m.id == "abc123").unwrap();
        assert!(ship.listed() && ship.members[0].state.usable());
        let tasks = sessions::tasks::list(&sb.state, "office01", "abc123").unwrap();
        let states: Vec<_> = tasks.tasks.iter().map(|t| t.state).collect();
        assert_eq!(states, [State::Done, State::Later]);

        let chats = chat_index::index(&sb.state);
        for (id, mode, archived) in [("live", "plan", false), ("past", "full", true)] {
            let chat = &chats[id];
            let home = chat.home.as_ref().unwrap();
            assert_eq!(
                (chat.archived, chat.title.as_deref()),
                (archived, Some("Ship it"))
            );
            assert_eq!(
                (home.mode.as_deref(), home.model.as_deref()),
                (Some(mode), Some("opus"))
            );
            assert_eq!(home.session, "abc123");
        }
    }

    #[test]
    fn an_own_chord_goes_to_what_its_action_became_unless_that_has_one() {
        for (old, new) in [
            (
                json!({"panel.panels": "Cmd+7"}),
                json!({"chat.workers": "Cmd+7"}),
            ),
            (
                json!({"panel.council": "Cmd+7", "chat.workers": "Cmd+8"}),
                json!({"chat.workers": "Cmd+8"}),
            ),
            (json!({"pane.splitRight": ""}), json!({})),
        ] {
            let sb = Sandbox::new();
            let file = sb.state.config_dir.join("keymap.json");
            put(file.clone(), old.to_string());
            assert!(move_chords(&sb.state).unwrap());
            let now: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
            assert_eq!(now, new);
        }
    }

    #[test]
    fn a_keymap_that_is_broken_or_needs_nothing_is_left_alone() {
        let sb = Sandbox::new();
        let file = sb.state.config_dir.join("keymap.json");
        for text in [
            r#"{"panel.panels": "Cmd+7", "panel.log": 9}"#,
            r#"{"panel.log": "Cmd+9"}"#,
        ] {
            put(file.clone(), text.into());
            assert!(!move_chords(&sb.state).unwrap());
            assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
        }
    }

    #[test]
    fn startup_chores_assign_workspace_ids_and_upgrade_repo_defaults() {
        let sb = Sandbox::new();
        let a = sb.clone_pair("a").display().to_string();
        let b = sb.clone_pair("b").display().to_string();
        let fetch = std::collections::BTreeMap::from([(a.clone(), false), (b.clone(), false)]);
        let saved = json!({
            "workspaces": [{"name": "Work", "folders": [a, b], "active": true}],
            "git": {"autoFetchRepos": fetch},
        });
        put(sb.state.config_dir.join("settings.json"), saved.to_string());
        sb.state.update(|_| Ok(())).unwrap();
        sb.state.run_startup_chores();
        let now = sb.state.get_settings();
        let ws = &now.workspaces[0];
        assert!(!ws.id.is_empty());
        let block: crate::settings::repo_defaults::Block = now
            .block(crate::settings::repo_defaults::BLOCK)
            .expect("repoDefaults block written");
        assert!(block.upgraded);
        assert_eq!(block.workspaces[&ws.id].defaults.fetch, Some(false));
    }
}
