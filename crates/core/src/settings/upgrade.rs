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

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::adapters::{CLAUDE, CODEX};
    use crate::chat_settings::{Preset, Works};
    use crate::git::pull::{auto_fetch_period, auto_fetches, set_auto_fetches};
    use crate::git::testutil::Sandbox;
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
    fn fetch_that_was_off_is_off_for_every_repository_until_one_turns_it_on() {
        let (sb, s) = started(json!({"git": {"autoFetchSeconds": 0}}));
        assert_eq!(auto_fetch_period(&s), 0);
        assert!(!auto_fetches(&s, "/a"));
        let s = set_auto_fetches(&sb.state, "/a".into(), true).unwrap();
        assert!(auto_fetches(&s, "/a") && !auto_fetches(&s, "/b"));
        assert_eq!(auto_fetch_period(&s), 300);
    }

    #[test]
    fn fetch_with_a_period_is_on_with_the_same_period() {
        let (sb, s) = started(json!({"git": {"autoFetchSeconds": 90}}));
        assert_eq!(auto_fetch_period(&s), 90);
        assert!(auto_fetches(&s, "/a"));
        let s = set_auto_fetches(&sb.state, "/a".into(), false).unwrap();
        assert!(!auto_fetches(&s, "/a") && auto_fetches(&s, "/b"));
        assert_eq!(auto_fetch_period(&s), 90);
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
}
