use std::collections::BTreeMap;
use std::sync::Mutex;

use serde::{Deserialize, Serialize, de::value::MapDeserializer};
use serde_json::Value;

use crate::adapters::{self, CLAUDE, PROVIDERS, Provider};
use crate::backend::{Account, Mode, Model, SlashCommand};
use crate::error::{Error, Result};
use crate::settings::{Settings, WorkLimit};
use crate::state::AppState;

pub const BLOCK: &str = "chat";
static SAVE: Mutex<()> = Mutex::new(());

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preset {
    pub provider: String,
    pub providers: BTreeMap<String, Choices>,
    pub second_opinion: SecondOpinion,
    #[serde(flatten)]
    other: BTreeMap<String, Value>,
}

impl Default for Preset {
    fn default() -> Self {
        Self {
            provider: CLAUDE.id.into(),
            providers: BTreeMap::new(),
            second_opinion: SecondOpinion::default(),
            other: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Choices {
    pub model: Option<String>,
    pub effort: Option<String>,
    pub mode: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<Model>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub efforts: Vec<String>,
    /// Commands reported outside any project.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commands: Option<Vec<SlashCommand>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cli: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<Account>,
    #[serde(flatten)]
    other: BTreeMap<String, Value>,
}

/// How a new mission goes about its work, over the modes of every agent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Works {
    OnItsOwn,
    StepByStep,
}

impl Works {
    /// A mission nobody chose a mode for works on its own.
    pub fn of(mode: Option<&str>) -> Self {
        match mode.and_then(Mode::parse) {
            None | Some(Mode::Auto | Mode::Full) => Self::OnItsOwn,
            Some(Mode::Edits | Mode::Plan | Mode::Ask) => Self::StepByStep,
        }
    }

    pub const fn mode(self) -> Mode {
        match self {
            Self::OnItsOwn => Mode::Auto,
            Self::StepByStep => Mode::Ask,
        }
    }
}

/// When a lead has a Council review its work before it calls it ready.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecondOpinion {
    #[default]
    BigChanges,
    Always,
    Off,
}

impl SecondOpinion {
    /// Off where no Council may start.
    pub fn read(settings: &Settings) -> Self {
        match WorkLimit::read(settings) {
            WorkLimit::None => Self::Off,
            _ => Preset::read(settings).second_opinion,
        }
    }

    /// What the lead is told.
    pub const fn brief(self) -> Option<&'static str> {
        match self {
            Self::BigChanges => Some(
                "Before you call big work ready, start a Council `review` of it and deal with the \
                 findings. Work is big when it changes several repositories or more than about 300 \
                 lines, or touches data, access or money.",
            ),
            Self::Always => Some(
                "Before you call any work ready, big or small, start a Council `review` of it and \
                 deal with the findings.",
            ),
            Self::Off => None,
        }
    }
}

/// One choice on the page of new missions.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum PresetEdit {
    Provider(String),
    Works(Works),
    SecondOpinion(SecondOpinion),
    Model {
        provider: String,
        model: Option<String>,
    },
    Effort {
        provider: String,
        effort: Option<String>,
    },
}

impl PresetEdit {
    pub fn save(self, core: &AppState) -> Result<()> {
        let config = core.get_settings().block(adapters::BLOCK);
        let config = config.unwrap_or_default();
        let edit = |preset: &mut Preset| match self {
            Self::Provider(id) => preset.provider = id,
            Self::Works(works) => {
                preset.set_works(works);
                // The one the page speaks of works exactly so.
                if let Some(p) = preset.agent(&config) {
                    preset.choices(p.id).mode = Some(works.mode().as_str().into());
                }
            }
            Self::SecondOpinion(when) => preset.second_opinion = when,
            Self::Model { provider, model } => {
                let effort = preset.usual_effort(&provider, model.as_deref());
                let choices = preset.choices(&provider);
                (choices.model, choices.effort) = (model, effort);
            }
            Self::Effort { provider, effort } => preset.choices(&provider).effort = effort,
        };
        Preset::save(core, edit).map(drop)
    }
}

impl Preset {
    /// The agent of new missions, of those that `config` has on.
    pub fn agent(&self, config: &adapters::Config) -> Option<&'static Provider> {
        let mut on = PROVIDERS.into_iter().filter(|p| config.shows(p));
        (on.clone().find(|p| p.id == self.provider)).or_else(|| on.next())
    }

    pub fn works(&self, provider: &str) -> Works {
        Works::of(self.providers.get(provider).and_then(|c| c.mode.as_deref()))
    }

    /// For every agent; one that already works so keeps its exact mode.
    pub fn set_works(&mut self, works: Works) {
        for p in PROVIDERS {
            if self.works(p.id) != works {
                self.choices(p.id).mode = Some(works.mode().as_str().into());
            }
        }
    }

    pub fn read(settings: &Settings) -> Self {
        let mut preset: Self = settings.block(BLOCK).unwrap_or_default();
        for (id, choices) in &mut preset.providers {
            let provider = PROVIDERS.into_iter().find(|p| p.id == id);
            if let Some(mode) = choices
                .mode
                .as_deref()
                .and_then(|raw| provider.map_or_else(|| Mode::parse(raw), |p| p.parse_mode(raw)))
            {
                choices.mode = Some(mode.as_str().into());
            }
        }
        preset
    }

    pub fn choices(&mut self, provider: &str) -> &mut Choices {
        self.providers.entry(provider.into()).or_default()
    }

    pub fn models(&self, provider: &str) -> &[Model] {
        self.providers.get(provider).map_or(&[], |c| &c.models)
    }

    /// The id behind `model` of `provider`, as its last list of models says; `None` is its default.
    pub fn resolve<'a>(&'a self, provider: &str, model: Option<&'a str>) -> Option<&'a str> {
        let model = model.filter(|m| !m.is_empty()).unwrap_or("default");
        let known = Model::find(self.models(provider), model).and_then(|m| m.resolved.as_deref());
        known.or((model != "default").then_some(model))
    }

    /// The id of the model new chats of `provider` start with.
    pub fn model(&self, provider: &str) -> Option<&str> {
        self.resolve(provider, self.providers.get(provider)?.model.as_deref())
    }

    pub fn efforts(&self, provider: &str) -> &[String] {
        self.providers.get(provider).map_or(&[], |c| &c.efforts)
    }

    /// The efforts of `model`, or the agent's when its models name none; None when it is not known.
    pub fn efforts_of(&self, provider: &str, model: Option<&str>) -> Option<&[String]> {
        let models = self.models(provider);
        let efforts = self.efforts(provider);
        if !efforts.is_empty() && models.iter().all(|m| m.efforts.is_empty()) {
            return Some(efforts);
        }
        Model::find(models, model.unwrap_or("default")).map(|m| &m.efforts[..])
    }

    pub fn takes_effort(&self, provider: &str, model: Option<&str>, effort: &str) -> bool {
        self.efforts_of(provider, model)
            .is_none_or(|all| all.iter().any(|e| e == effort))
    }

    /// The effort a chat on `model` starts with: the one chosen in Settings, where the model has it.
    pub fn usual_effort(&self, provider: &str, model: Option<&str>) -> Option<String> {
        let effort = self.providers.get(provider)?.effort.clone();
        effort.filter(|e| self.takes_effort(provider, model, e))
    }

    /// Nonempty models replace models and efforts. For account-only updates, pass empty models and `None` for efforts.
    pub fn remember(
        core: &AppState,
        provider: &str,
        models: Vec<Model>,
        efforts: Option<Vec<String>>,
        account: Option<Account>,
    ) -> Result<()> {
        let _guard = SAVE.lock().map_err(|e| Error::Other(e.to_string()))?;
        let has_models = !models.is_empty();
        let edit = |cached: &mut Choices| {
            if has_models {
                cached.models.clone_from(&models);
            }
            if has_models || efforts.is_some() {
                cached.efforts = efforts
                    .as_ref()
                    .filter(|_| cached.models.iter().all(|m| m.efforts.is_empty()))
                    .cloned()
                    .unwrap_or_default();
            }
            if account.is_some() {
                cached.account.clone_from(&account);
            }
        };
        let mut preset = Self::read(&core.get_settings());
        let cached = preset.choices(provider);
        let previous = cached.clone();
        edit(cached);
        if *cached != previous {
            Self::edit(core, false, |p| edit(p.choices(provider)))?;
        }
        Ok(())
    }

    pub fn save(core: &AppState, edit: impl FnOnce(&mut Self)) -> Result<Settings> {
        let _guard = SAVE.lock().map_err(|e| Error::Other(e.to_string()))?;
        Self::edit(core, true, edit)
    }

    pub fn save_cache(core: &AppState, edit: impl FnOnce(&mut Self)) -> Result<Settings> {
        let _guard = SAVE.lock().map_err(|e| Error::Other(e.to_string()))?;
        Self::edit(core, false, edit)
    }

    /// The edit on a copy of the settings, before it is saved.
    pub fn show(settings: &mut Settings, edit: impl FnOnce(&mut Self)) {
        let mut preset = Self::read(settings);
        edit(&mut preset);
        if let Ok(block) = serde_json::to_value(preset) {
            settings.other.insert(BLOCK.into(), block);
        }
    }

    fn edit(core: &AppState, recover: bool, edit: impl FnOnce(&mut Self)) -> Result<Settings> {
        core.edit_block(BLOCK, |raw| {
            let mut preset = match raw.map(Self::deserialize).transpose() {
                Ok(preset) => preset.unwrap_or_default(),
                Err(_) if recover => raw.map_or_else(Self::default, Self::recover),
                Err(error) => return Err(error.into()),
            };
            edit(&mut preset);
            Ok(serde_json::to_value(preset)?)
        })
    }

    fn recover(raw: &Value) -> Self {
        let Some(mut fields) = raw.as_object().cloned() else {
            return Self::default();
        };
        if fields.get("provider").is_some_and(|v| !v.is_string()) {
            fields.remove("provider");
        }
        if (fields.get("second_opinion")).is_some_and(|v| SecondOpinion::deserialize(v).is_err()) {
            fields.remove("second_opinion");
        }
        if let Some(providers) = fields.get_mut("providers").and_then(Value::as_object_mut) {
            providers.retain(|_, choices| {
                let Some(choices) = choices.as_object_mut() else {
                    return false;
                };
                choices.retain(|key, value| {
                    Choices::deserialize(MapDeserializer::new(std::iter::once((
                        key.as_str(),
                        &*value,
                    ))))
                    .is_ok()
                });
                true
            });
        } else {
            fields.remove("providers");
        }
        Self::deserialize(Value::Object(fields)).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::testutil::Sandbox;
    use serde_json::json;

    #[test]
    fn a_model_is_resolved_by_the_agents_last_list() {
        let mut preset = Preset::default();
        assert_eq!(preset.model("claude"), None);
        let model = |value: &str, resolved: &str| Model {
            value: value.into(),
            resolved: Some(resolved.into()),
            ..Model::default()
        };
        preset.choices("claude").models = vec![
            model("default", "claude-fable-5-2"),
            model("opus", "claude-opus-5-6"),
        ];
        for (asked, runs) in [
            (None, "claude-fable-5-2"),
            (Some("default"), "claude-fable-5-2"),
            (Some("opus"), "claude-opus-5-6"),
            (Some("claude-sonnet-5-6"), "claude-sonnet-5-6"),
        ] {
            assert_eq!(preset.resolve("claude", asked), Some(runs), "{asked:?}");
            preset.choices("claude").model = asked.map(Into::into);
            assert_eq!(preset.model("claude"), Some(runs), "{asked:?}");
        }
        assert_eq!(preset.resolve("codex", None), None);
    }

    #[test]
    fn the_chat_block_keeps_unknown_settings_and_provider_choices() {
        let sb = Sandbox::new();
        assert_eq!(Preset::read(&sb.state.get_settings()).provider, "claude");
        sb.state
            .set_block(
                BLOCK,
                json!({"future": true, "providers": {
                    "claude": {"model": "sonnet", "future": 7},
                    "codex": {"mode": "agent"}
                }}),
            )
            .unwrap();
        Preset::save(&sb.state, |p| {
            p.choices("claude").effort = Some("high".into())
        })
        .unwrap();
        let saved = Settings::load(&sb.state.config_dir);
        let preset = Preset::read(&saved);
        assert_eq!(preset.providers["claude"].model.as_deref(), Some("sonnet"));
        assert_eq!(preset.providers["claude"].effort.as_deref(), Some("high"));
        assert_eq!(preset.providers["claude"].mode, None);
        assert_eq!(preset.providers["codex"].mode.as_deref(), Some("auto"));
        let claude = &preset.providers["claude"];
        assert!(claude.efforts.is_empty() && claude.commands.is_none());
        assert!(claude.cli.is_none() && claude.account.is_none());
        let raw: Value = saved.block(BLOCK).unwrap();
        assert_eq!(raw["future"], true);
        assert_eq!(raw["providers"]["claude"]["future"], 7);
    }

    #[test]
    fn a_second_opinion_is_for_big_changes_until_chosen_and_off_without_councils() {
        let sb = Sandbox::new();
        let read = || SecondOpinion::read(&sb.state.get_settings());
        assert_eq!(read(), SecondOpinion::BigChanges);
        Preset::save(&sb.state, |p| p.second_opinion = SecondOpinion::Always).unwrap();
        assert_eq!(read(), SecondOpinion::Always);
        WorkLimit::None.save(&sb.state).unwrap();
        assert_eq!(read(), SecondOpinion::Off);
        WorkLimit::NoLimit.save(&sb.state).unwrap();
        assert_eq!(read(), SecondOpinion::Always);
    }

    #[test]
    fn a_reported_model_list_is_written_only_when_it_differs() {
        let sb = Sandbox::new();
        let opus = vec![Model {
            value: "opus".into(),
            label: "Opus".into(),
            efforts: vec!["low".into(), "high".into()],
            ..Model::default()
        }];
        let models = |s: &Settings| Preset::read(s).models("claude").to_vec();
        assert!(models(&sb.state.get_settings()).is_empty());
        Preset::remember(&sb.state, "claude", opus.clone(), None, None).unwrap();
        let revision = sb.state.revision();
        Preset::remember(&sb.state, "claude", opus.clone(), None, None).unwrap();
        Preset::remember(&sb.state, "claude", vec![], None, None).unwrap();
        assert_eq!(sb.state.revision(), revision);
        let saved = Settings::load(&sb.state.config_dir);
        assert_eq!(models(&saved), opus);
        assert!(Preset::read(&saved).models("codex").is_empty());
        let sonnet = vec![Model {
            value: "sonnet".into(),
            ..opus[0].clone()
        }];
        Preset::remember(&sb.state, "claude", sonnet.clone(), None, None).unwrap();
        assert_ne!(sb.state.revision(), revision);
        assert_eq!(models(&sb.state.get_settings()), sonnet);
    }

    #[test]
    fn cache_writes_keep_a_malformed_chat_block_intact() {
        let sb = Sandbox::new();
        let raw = json!({"provider": "codex", "future": true, "providers": {
            "codex": {"mode": "agent"}, "claude": {"model": "sonnet", "effort": 7}
        }});
        sb.state.set_block(BLOCK, &raw).unwrap();
        let revision = sb.state.revision();
        let model = Model {
            value: "opus".into(),
            ..Model::default()
        };
        assert!(
            Preset::save_cache(&sb.state, |p| p
                .choices("claude")
                .models
                .push(model.clone()))
            .is_err()
        );
        assert!(Preset::remember(&sb.state, "claude", vec![model], None, None).is_err());
        assert_eq!(sb.state.revision(), revision);
        assert_eq!(
            Settings::load(&sb.state.config_dir).block::<Value>(BLOCK),
            Some(raw)
        );
    }

    #[test]
    fn saving_chat_preferences_defaults_only_the_malformed_fields() {
        let sb = Sandbox::new();
        sb.state
            .set_block(
                BLOCK,
                json!({"provider": "codex", "second_opinion": "later", "future": true, "providers": {
                    "claude": {"model": "sonnet", "effort": 7, "future": {"number": 42}},
                    "codex": {"mode": "agent"}, "broken": false
                }}),
            )
            .unwrap();
        Preset::save(&sb.state, |p| {
            p.choices("claude").mode = Some("plan".into())
        })
        .unwrap();
        let saved = Settings::load(&sb.state.config_dir);
        let preset = saved.block::<Preset>(BLOCK).unwrap();
        assert_eq!(preset.provider, "codex");
        assert_eq!(preset.second_opinion, SecondOpinion::BigChanges);
        assert_eq!(preset.providers["claude"].model.as_deref(), Some("sonnet"));
        assert_eq!(preset.providers["claude"].effort, None);
        assert_eq!(preset.providers["claude"].mode.as_deref(), Some("plan"));
        assert_eq!(preset.providers["codex"].mode.as_deref(), Some("agent"));
        let raw: Value = saved.block(BLOCK).unwrap();
        assert_eq!(raw["future"], true);
        assert_eq!(raw["providers"]["claude"]["future"], json!({"number": 42}));
    }

    #[test]
    fn session_efforts_are_cached_only_if_every_model_lacks_its_own() {
        let sb = Sandbox::new();
        let plain = Model {
            value: "plain".into(),
            ..Model::default()
        };
        let tuned = Model {
            value: "tuned".into(),
            efforts: vec!["low".into()],
            ..Model::default()
        };
        let efforts = Some(vec!["high".into()]);
        Preset::remember(
            &sb.state,
            "codex",
            vec![plain.clone()],
            efforts.clone(),
            None,
        )
        .unwrap();
        let saved = || Settings::load(&sb.state.config_dir);
        assert_eq!(Preset::read(&saved()).efforts("codex"), ["high"]);
        Preset::remember(&sb.state, "codex", vec![plain, tuned], efforts, None).unwrap();
        let raw: Value = saved().block(BLOCK).unwrap();
        assert!(raw["providers"]["codex"].get("efforts").is_none());
    }

    #[test]
    fn an_account_only_report_keeps_the_cached_models_and_efforts() {
        let sb = Sandbox::new();
        let models = vec![Model {
            value: "plain".into(),
            ..Model::default()
        }];
        Preset::remember(
            &sb.state,
            "codex",
            models.clone(),
            Some(vec!["high".into()]),
            None,
        )
        .unwrap();
        let account = Account {
            plan: "Pro".into(),
            email: None,
        };
        Preset::remember(&sb.state, "codex", vec![], None, Some(account.clone())).unwrap();
        let preset = Preset::read(&Settings::load(&sb.state.config_dir));
        assert_eq!(preset.models("codex"), models);
        assert_eq!(preset.efforts("codex"), ["high"]);
        assert_eq!(preset.providers["codex"].account.as_ref(), Some(&account));

        Preset::remember(&sb.state, "codex", models, None, None).unwrap();
        let preset = Preset::read(&Settings::load(&sb.state.config_dir));
        assert!(preset.efforts("codex").is_empty());
        assert_eq!(preset.providers["codex"].account, Some(account));
    }

    #[test]
    fn reading_chat_preferences_migrates_legacy_provider_wire_modes() {
        let sb = Sandbox::new();
        sb.state
            .set_block(
                BLOCK,
                json!({"providers": {
                    "claude": {"mode": "acceptEdits"},
                    "codex": {"mode": "workspace-write"},
                    "antigravity": {"mode": "accept-edits"}
                }}),
            )
            .unwrap();
        let preset = Preset::read(&Settings::load(&sb.state.config_dir));
        assert_eq!(preset.providers["claude"].mode.as_deref(), Some("edits"));
        assert_eq!(preset.providers["codex"].mode.as_deref(), Some("edits"));
        assert_eq!(
            preset.providers["antigravity"].mode.as_deref(),
            Some("edits")
        );
    }
}
