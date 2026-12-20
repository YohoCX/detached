//! Modes and roles: a file each, TOML front matter between `+++` lines and instructions after it.
//! Built-in ones ship in the binary; a repo's or the owner's of the same name overrides them.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::adapters::{CLAUDE, CODEX, Config as AdapterConfig, PROVIDERS, Provider};
use crate::error::{Error, Result};
use crate::state::AppState;
use crate::store::{Files, Kind, RepoStore};

const BUILTIN: &[(&str, &str)] = &[
    ("review", include_str!("builtin/review.md")),
    ("gate", include_str!("builtin/gate.md")),
    ("recheck", include_str!("builtin/recheck.md")),
    ("triage", include_str!("builtin/triage.md")),
    ("plan-review", include_str!("builtin/plan-review.md")),
    ("dialectic", include_str!("builtin/dialectic.md")),
    ("brainstorm", include_str!("builtin/brainstorm.md")),
    ("self-check", include_str!("builtin/self-check.md")),
    ("bugs", include_str!("builtin/bugs.md")),
    ("architecture", include_str!("builtin/architecture.md")),
    ("docs", include_str!("builtin/docs.md")),
    ("adversarial", include_str!("builtin/adversarial.md")),
    ("verifier", include_str!("builtin/verifier.md")),
    ("merge", include_str!("builtin/merge.md")),
    ("facts", include_str!("builtin/facts.md")),
    ("thesis", include_str!("builtin/thesis.md")),
    ("antithesis", include_str!("builtin/antithesis.md")),
    ("challenger", include_str!("builtin/challenger.md")),
    ("scout", include_str!("builtin/scout.md")),
    ("cost", include_str!("builtin/cost.md")),
    ("synthesizer", include_str!("builtin/synthesizer.md")),
    ("consistency", include_str!("builtin/consistency.md")),
    ("gaps", include_str!("builtin/gaps.md")),
    ("risks", include_str!("builtin/risks.md")),
    ("feasibility", include_str!("builtin/feasibility.md")),
    ("rebuttal", include_str!("builtin/rebuttal.md")),
    ("judge", include_str!("builtin/judge.md")),
    ("cluster", include_str!("builtin/cluster.md")),
    ("ranker", include_str!("builtin/ranker.md")),
    ("smallest", include_str!("builtin/smallest.md")),
    ("user", include_str!("builtin/user.md")),
    ("bold", include_str!("builtin/bold.md")),
    ("prior-art", include_str!("builtin/prior-art.md")),
];

const MODES: &[&str] = &[
    "review",
    "gate",
    "recheck",
    "triage",
    "plan-review",
    "dialectic",
    "brainstorm",
    "self-check",
];
/// Roles of the stages after find, which no finder sits as.
const STAGES: &[&str] = &[
    "verifier",
    "merge",
    "synthesizer",
    "rebuttal",
    "judge",
    "cluster",
    "ranker",
    "scout",
];

/// How much of a mode sits: an agent's call is standard unless it says otherwise, the owner's deep.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Depth {
    Quick,
    Standard,
    #[default]
    Deep,
}

impl Depth {
    pub fn effort(self) -> &'static str {
        match self {
            Depth::Deep => "high",
            _ => "medium",
        }
    }
}

/// `m`'s seats at `depth`: `lenses` replaces the roster when given (ignored on argument modes);
/// without lenses, quick seats one and standard two. Quick switches Claude seats to Sonnet and
/// keeps a cross-model verifier when one exists; argument modes change only effort and verifiers.
pub fn sit(m: &mut Mode, depth: Depth, lenses: &[String]) {
    let sides = m.sides();
    if !sides && !lenses.is_empty() {
        let seat = |r: &String| match m.roster.iter().find(|s| &s.role == r) {
            Some(s) => s.clone(),
            None => Seat {
                role: r.clone(),
                ..m.roster[0].clone()
            },
        };
        m.roster = lenses.iter().map(seat).collect();
    }
    if !sides && lenses.is_empty() {
        let keep = match depth {
            Depth::Quick => 1,
            Depth::Standard => 2,
            Depth::Deep => m.roster.len(),
        };
        m.roster.truncate(keep);
    }
    if depth == Depth::Deep {
        return;
    }
    for s in &mut m.roster {
        s.effort = depth.effort().into();
        if depth == Depth::Quick && !sides && s.provider == CLAUDE.id {
            s.model = "sonnet".into();
        }
    }
    let used: Vec<String> = (m.roster.iter())
        .map(|s| super::record::family(&s.model()))
        .collect();
    if let Some(v) = m
        .verifiers
        .iter()
        .find(|v| !used.contains(&super::record::family(v)))
        .cloned()
    {
        m.verifiers = vec![v];
    }
}

/// Whether `name` can sit as a finder of `m`; Err lists the names that can.
pub fn lens(core: &AppState, repo: &Path, m: &Mode, name: &str) -> Result<()> {
    let seated = m.roster.iter().any(|s| s.role == name);
    let plain = (name.chars()).all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    let other = plain && !MODES.contains(&name) && !STAGES.contains(&name);
    if seated || (other && role(core, repo, name).is_ok()) {
        return Ok(());
    }
    let mut valid: Vec<&str> = m.roster.iter().map(|s| s.role.as_str()).collect();
    let builtin = BUILTIN.iter().map(|(n, _)| *n);
    for n in builtin.filter(|n| !MODES.contains(n) && !STAGES.contains(n)) {
        if !valid.contains(&n) {
            valid.push(n);
        }
    }
    Err(Error::Other(format!(
        "No lens {name}: use {}",
        valid.join(", ")
    )))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Find,
    Merge,
    Verify,
    Rebut,
    Synthesize,
    Cluster,
    Rank,
    Gate,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Seat {
    pub role: String,
    pub model: String,
    #[serde(default = "claude")]
    pub provider: String,
    #[serde(default = "high")]
    pub effort: String,
}

fn claude() -> String {
    "claude".into()
}

impl Seat {
    /// Its model as the run names it: `codex:<model>`, or `codex` for Codex's own default.
    pub fn model(&self) -> String {
        match (self.provider.as_str(), self.model.as_str()) {
            ("claude", m) => m.into(),
            (p, "") => p.into(),
            (p, m) => format!("{p}:{m}"),
        }
    }
}

/// The provider and model a run's model names; a bare model is Claude's.
pub fn provider(model: &str) -> (&'static Provider, Option<&str>) {
    for p in PROVIDERS {
        if model == p.id {
            return (p, None);
        }
        if let Some(m) = model.strip_prefix(p.id).and_then(|m| m.strip_prefix(':')) {
            return (p, Some(m));
        }
    }
    (&CLAUDE, Some(model))
}

fn high() -> String {
    "high".into()
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Head {
    graph: Vec<Stage>,
    #[serde(default)]
    seat: Vec<Seat>,
    merge: Option<String>,
    synthesizer: Option<String>,
    cluster: Option<String>,
    rank: Option<String>,
    #[serde(default)]
    verifiers: Vec<String>,
    #[serde(default)]
    block: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Mode {
    pub name: String,
    pub graph: Vec<Stage>,
    pub roster: Vec<Seat>,
    /// The merge participant's model.
    pub merge: Option<String>,
    /// The synthesize participant's model.
    pub synthesizer: Option<String>,
    /// The cluster and rank participants' models.
    pub cluster: Option<String>,
    pub rank: Option<String>,
    /// Verifier models, in order of preference.
    pub verifiers: Vec<String>,
    /// The severities a verified finding blocks the gate with.
    pub block: Vec<String>,
    pub text: String,
}

impl Mode {
    /// Its sides rebut each other, so its synthesis recommends rather than answers a request.
    pub fn debate(&self) -> bool {
        self.graph.contains(&Stage::Rebut)
    }

    /// Its seats are sides of an argument (rebut or synthesize), not interchangeable lenses.
    pub fn sides(&self) -> bool {
        (self.graph.iter()).any(|s| matches!(s, Stage::Rebut | Stage::Synthesize))
    }

    /// Its finders report ideas, not findings.
    pub fn ideas(&self) -> bool {
        (self.graph.iter()).any(|s| matches!(s, Stage::Cluster | Stage::Rank))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Role {
    pub name: String,
    pub lenses: Vec<String>,
    pub text: String,
}

#[derive(Deserialize)]
struct RoleHead {
    #[serde(default)]
    lenses: Vec<String>,
}

/// `text`'s front matter and the rest.
fn split(text: &str) -> Result<(&str, &str)> {
    let bad =
        || Error::Other("A mode or role file starts with front matter between +++ lines".into());
    let rest = text.strip_prefix("+++").ok_or_else(bad)?;
    let end = rest.find("\n+++\n").ok_or_else(bad)?;
    Ok((&rest[..end], rest[end + 5..].trim()))
}

pub fn parse_mode(name: &str, text: &str) -> Result<Mode> {
    let (head, text) = split(text)?;
    let h: Head = toml::from_str(head).map_err(|e| Error::Other(format!("{name}: {e}")))?;
    if h.graph.first() != Some(&Stage::Find) || h.seat.is_empty() {
        return Err(Error::Other(format!(
            "{name}: a mode starts with find and has seats"
        )));
    }
    Ok(Mode {
        name: name.into(),
        graph: h.graph,
        roster: h.seat,
        merge: h.merge,
        synthesizer: h.synthesizer,
        cluster: h.cluster,
        rank: h.rank,
        verifiers: h.verifiers,
        block: h.block,
        text: text.into(),
    })
}

pub fn parse_role(name: &str, text: &str) -> Result<Role> {
    let (head, text) = split(text)?;
    let h: RoleHead = toml::from_str(head).map_err(|e| Error::Other(format!("{name}: {e}")))?;
    Ok(Role {
        name: name.into(),
        lenses: h.lenses,
        text: text.into(),
    })
}

/// The file `name` of `kind` as the repo's store resolves it, the built-in one last; a repo item not
/// accepted yet is an error.
fn file(core: &AppState, repo: &Path, kind: Kind, name: &str) -> Result<String> {
    let builtin = BUILTIN.iter().find(|(n, _)| *n == name);
    let builtin: Option<Files> =
        builtin.map(|(_, t)| [(Default::default(), t.as_bytes().to_vec())].into());
    let store = RepoStore::open(core, repo)?;
    let files = store.load(core, kind, &format!("{name}.md"), builtin)?;
    let files = files.ok_or_else(|| {
        Error::Other(format!(
            "{name} waits for you to accept it on the Sharing page"
        ))
    })?;
    let bytes = files.into_values().next().unwrap_or_default();
    String::from_utf8(bytes).map_err(|_| Error::Other(format!("{name} is not UTF-8")))
}

pub fn mode(core: &AppState, repo: &Path, name: &str) -> Result<Mode> {
    parse_mode(name, &file(core, repo, Kind::Modes, name)?)
}

pub fn role(core: &AppState, repo: &Path, name: &str) -> Result<Role> {
    parse_role(name, &file(core, repo, Kind::Roles, name)?)
}

pub const UNACCEPTED_STANDIN: &str =
    "Its agent settings are not accepted: Claude stands in where Codex would load them.";

pub const VERIFIER_OPTIONS: [(bool, &str); 2] =
    [(false, "Claude verifies"), (true, "Codex verifies")];

pub fn default_secondary(providers: &AdapterConfig) -> bool {
    providers.shows(&CODEX) && !providers.shows(&CLAUDE)
}

pub fn use_secondary(providers: &AdapterConfig, secondary: bool, verifies: bool) -> bool {
    providers.shows(&CODEX) && (secondary && verifies || !providers.shows(&CLAUDE))
}

pub fn can_switch_verifier(providers: &AdapterConfig) -> bool {
    providers.shows(&CLAUDE) && providers.shows(&CODEX)
}

pub fn who_summary(providers: &AdapterConfig, secondary: bool, verifies: bool) -> &'static str {
    match (providers.shows(&CLAUDE), providers.shows(&CODEX), verifies) {
        (true, true, true) if secondary => "Claude finds, Codex verifies",
        (false, true, true) => "Codex finds and verifies",
        (_, _, true) => "Claude finds and verifies",
        (false, true, false) => "Codex takes part",
        _ => "Claude takes part",
    }
}

pub fn who_for(
    providers: &AdapterConfig,
    mode_name: &str,
    secondary: bool,
    verifies: bool,
) -> String {
    if mode_name == "dialectic" {
        super::debate::who_summary(providers)
    } else {
        who_summary(providers, secondary, verifies).into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_built_in_modes_and_roles_parse() {
        for (name, text) in BUILTIN {
            match MODES.contains(name) {
                true => _ = parse_mode(name, text).unwrap(),
                false => _ = parse_role(name, text).unwrap(),
            }
        }
        let gate = parse_mode("gate", BUILTIN[1].1).unwrap();
        let recheck = parse_mode("recheck", BUILTIN[2].1).unwrap();
        assert_eq!(
            recheck.roster[0].role, "bugs",
            "impl is the bugs role's lens"
        );
        assert_eq!(gate.graph.last(), Some(&Stage::Gate));
        assert_eq!(gate.roster.len(), 2);
        assert_eq!(gate.block, ["critical", "major"]);
        assert!(parse_mode("x", "no front matter").is_err());
        let dialectic = parse_mode("dialectic", BUILTIN[5].1).unwrap();
        assert!(dialectic.debate() && !dialectic.ideas());
        let sides: Vec<&str> = dialectic.roster.iter().map(|s| s.model.as_str()).collect();
        let judge = dialectic.synthesizer.as_deref().unwrap();
        assert!(
            !sides.contains(&judge),
            "the synthesizer runs on another model"
        );
        let brainstorm = parse_mode("brainstorm", BUILTIN[6].1).unwrap();
        assert!(brainstorm.ideas() && !brainstorm.debate());
        assert_eq!(brainstorm.graph.last(), Some(&Stage::Rank));
    }

    #[test]
    fn a_depth_seats_its_finders_models_efforts_and_verifiers() {
        let review = || parse_mode("review", BUILTIN[0].1).unwrap();
        let seats = |m: &Mode| -> Vec<(String, String, String)> {
            (m.roster.iter())
                .map(|s| (s.role.clone(), s.model(), s.effort.clone()))
                .collect()
        };
        let one = |r: &str, m: &str, e: &str| (r.to_string(), m.to_string(), e.to_string());
        let mut quick = review();
        sit(&mut quick, Depth::Quick, &[]);
        assert_eq!(seats(&quick), [one("bugs", "sonnet", "medium")]);
        assert_eq!(quick.verifiers, ["opus"]);
        let mut standard = review();
        sit(&mut standard, Depth::Standard, &[]);
        let both = [
            one("bugs", "opus", "medium"),
            one("architecture", "opus", "medium"),
        ];
        assert_eq!(seats(&standard), both);
        assert_eq!(standard.verifiers, ["sonnet"]);
        let mut deep = review();
        sit(&mut deep, Depth::Deep, &[]);
        assert_eq!(deep, review());
        let lenses = ["docs".to_string(), "risks".into(), "bugs".into()];
        let mut picked = review();
        sit(&mut picked, Depth::Standard, &lenses);
        let roles: Vec<&str> = picked.roster.iter().map(|s| s.role.as_str()).collect();
        assert_eq!(roles, ["docs", "risks", "bugs"]);
        let mut one_lens = review();
        sit(&mut one_lens, Depth::Quick, &["docs".into()]);
        assert_eq!(seats(&one_lens), [one("docs", "sonnet", "medium")]);
        assert_eq!(one_lens.verifiers, ["opus"]);
        let mut codex = review();
        codex.roster[0].provider = "codex".into();
        codex.roster[0].model = "o3".into();
        sit(&mut codex, Depth::Quick, &[]);
        assert_eq!(seats(&codex), [one("bugs", "codex:o3", "medium")]);
        assert_eq!(codex.verifiers, ["sonnet"]);
        let mut dialectic = parse_mode("dialectic", BUILTIN[5].1).unwrap();
        dialectic.verifiers = vec!["sonnet".into(), "opus".into()];
        sit(&mut dialectic, Depth::Quick, &["bugs".into()]);
        assert_eq!(
            seats(&dialectic),
            [
                one("thesis", "opus", "medium"),
                one("antithesis", "codex", "medium"),
                one("challenger", "antigravity", "medium"),
            ]
        );
        assert_eq!(dialectic.verifiers, ["sonnet"]);
        let mut triage = parse_mode("triage", BUILTIN[3].1).unwrap();
        sit(&mut triage, Depth::Standard, &[]);
        assert_eq!(
            seats(&triage),
            [
                one("facts", "opus", "medium"),
                one("thesis", "opus", "medium"),
                one("antithesis", "opus", "medium"),
                one("cost", "opus", "medium"),
            ]
        );
        assert_eq!(
            (Depth::default(), Depth::Quick.effort()),
            (Depth::Deep, "medium")
        );
    }

    #[test]
    fn a_repo_mode_of_the_same_name_overrides_once_accepted() {
        let sb = crate::git::testutil::Sandbox::new();
        let repo = sb.path("r");
        std::fs::create_dir(&repo).unwrap();
        sb.git(&repo, &["init", "-q"]);
        sb.commit(&repo, "a", "a", "init");
        let text =
            "+++\ngraph = [\"find\"]\n[[seat]]\nrole = \"bugs\"\nmodel = \"haiku\"\n+++\nMine.";
        let store = RepoStore::open(&sb.state, &repo).unwrap();
        let files: Files = [(Default::default(), text.as_bytes().to_vec())].into();
        store
            .write(&sb.state, Kind::Modes, "review.md", &files)
            .unwrap();
        let m = mode(&sb.state, &repo, "review").unwrap();
        assert_eq!(
            (m.roster[0].model.as_str(), m.text.as_str()),
            ("haiku", "Mine.")
        );
        assert_eq!(
            role(&sb.state, &repo, "bugs").unwrap().lenses,
            ["bugs", "impl"]
        );
    }
}
