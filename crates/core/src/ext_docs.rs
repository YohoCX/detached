//! External docs providers backed by plugin JSON-RPC stdio servers (`docs/search`, `docs/get`).
//! Kept separate from git-backed repo docs in `crate::docs`.

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::error::{Error, Result};
use crate::plugins::{self, Plugin, State, mcp::Service};
use crate::state::{AppState, Cancel};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocHit {
    pub provider: String,
    pub provider_name: String,
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub collection: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub snippet: Option<String>,
    #[serde(default)]
    pub updated: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalDoc {
    pub provider: String,
    pub provider_name: String,
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub collection: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    pub markdown: String,
    #[serde(default)]
    pub updated: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderHits {
    pub provider: String,
    pub provider_name: String,
    pub hits: Vec<DocHit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

pub trait DocsProvider {
    fn id(&self) -> &str;
    fn name(&self) -> &str;
    fn search(&self, query: &str, limit: usize, cancel: &Cancel) -> Result<Vec<DocHit>>;
    fn get(&self, id: &str, cancel: &Cancel) -> Result<ExternalDoc>;
}

pub struct PluginDocsProvider<'a> {
    state: &'a AppState,
    plugin: &'a Plugin,
}

impl<'a> PluginDocsProvider<'a> {
    pub fn new(state: &'a AppState, plugin: &'a Plugin) -> Self {
        Self { state, plugin }
    }
}

#[derive(Deserialize)]
struct WireSearch {
    #[serde(default)]
    hits: Vec<WireHit>,
}

#[derive(Deserialize)]
struct WireHit {
    id: String,
    title: String,
    #[serde(default)]
    collection: Option<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    snippet: Option<String>,
    #[serde(default)]
    updated: Option<i64>,
}

#[derive(Deserialize)]
struct WireDoc {
    id: String,
    title: String,
    #[serde(default)]
    collection: Option<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    markdown: String,
    #[serde(default)]
    updated: Option<i64>,
}

fn display_name(plugin: &Plugin) -> &str {
    if plugin.manifest.name.is_empty() {
        &plugin.manifest.id
    } else {
        &plugin.manifest.name
    }
}

impl DocsProvider for PluginDocsProvider<'_> {
    fn id(&self) -> &str {
        &self.plugin.manifest.id
    }

    fn name(&self) -> &str {
        display_name(self.plugin)
    }

    fn search(&self, query: &str, limit: usize, cancel: &Cancel) -> Result<Vec<DocHit>> {
        let params = json!({"query": query, "limit": limit});
        let value = plugins::mcp::request(
            self.state,
            self.plugin,
            Service::Docs,
            "docs/search",
            params,
            cancel,
        )?;
        let parsed: WireSearch = serde_json::from_value(value).map_err(|e| {
            Error::Other(format!(
                "{} returned an invalid docs/search response: {e}",
                self.name()
            ))
        })?;
        let provider = self.id().to_owned();
        let provider_name = self.name().to_owned();
        Ok(parsed
            .hits
            .into_iter()
            .take(limit)
            .map(|h| DocHit {
                provider: provider.clone(),
                provider_name: provider_name.clone(),
                id: h.id,
                title: h.title,
                collection: h.collection,
                url: h.url,
                snippet: h.snippet,
                updated: h.updated,
            })
            .collect())
    }

    fn get(&self, id: &str, cancel: &Cancel) -> Result<ExternalDoc> {
        let params = json!({"id": id});
        let value = plugins::mcp::request(
            self.state,
            self.plugin,
            Service::Docs,
            "docs/get",
            params,
            cancel,
        )?;
        let doc: WireDoc = serde_json::from_value(value).map_err(|e| {
            Error::Other(format!(
                "{} returned an invalid docs/get response: {e}",
                self.name()
            ))
        })?;
        Ok(ExternalDoc {
            provider: self.id().to_owned(),
            provider_name: self.name().to_owned(),
            id: doc.id,
            title: doc.title,
            collection: doc.collection,
            url: doc.url,
            markdown: doc.markdown,
            updated: doc.updated,
        })
    }
}

/// Active unshadowed plugins declaring `[docs]` in this workspace.
pub fn providers(state: &AppState, ws: Option<&str>) -> Result<Vec<Plugin>> {
    let mut active: Vec<_> = plugins::list(state, ws)?
        .into_iter()
        .filter(|p| !p.shadowed && p.state == State::On && p.manifest.docs.is_some())
        .collect();
    active.sort_by(|a, b| a.manifest.id.cmp(&b.manifest.id));
    Ok(active)
}

fn find_provider(state: &AppState, ws: Option<&str>, id: &str) -> Result<Plugin> {
    let plugin = plugins::active(state, ws, id)?;
    plugin.require_on()?;
    if plugin.manifest.docs.is_none() {
        return Err(Error::Other(format!(
            "{} is not a docs provider",
            display_name(&plugin)
        )));
    }
    Ok(plugin)
}

fn search_one(
    state: &AppState,
    plugin: &Plugin,
    query: &str,
    limit: usize,
    cancel: &Cancel,
) -> Result<ProviderHits> {
    let p = PluginDocsProvider::new(state, plugin);
    let provider = p.id().to_owned();
    let provider_name = p.name().to_owned();
    match p.search(query, limit, cancel) {
        Ok(hits) => Ok(ProviderHits {
            provider,
            provider_name,
            hits,
            error: None,
        }),
        Err(Error::Cancelled) => Err(Error::Cancelled),
        Err(e) => Ok(ProviderHits {
            provider,
            provider_name,
            hits: vec![],
            error: Some(e.to_string()),
        }),
    }
}

/// Searches one named docs provider, or every active docs provider in parallel when `provider`
/// is None. Non-cancellation per-provider failures are returned in `ProviderHits::error`.
pub fn search_with_errors(
    state: &AppState,
    ws: Option<&str>,
    query: &str,
    provider: Option<&str>,
    limit: usize,
    cancel: &Cancel,
) -> Result<Vec<ProviderHits>> {
    let limit = limit.clamp(1, 50);
    if let Some(id) = provider {
        let plugin = find_provider(state, ws, id)?;
        return Ok(vec![search_one(state, &plugin, query, limit, cancel)?]);
    }
    let active = providers(state, ws)?;
    if active.is_empty() {
        return Ok(vec![]);
    }
    let results: Vec<Result<ProviderHits>> = if active.len() == 1 {
        vec![search_one(state, &active[0], query, limit, cancel)]
    } else {
        std::thread::scope(|s| {
            let handles: Vec<_> = active
                .iter()
                .map(|plugin| {
                    let id = plugin.manifest.id.clone();
                    let name = display_name(plugin).to_owned();
                    (
                        id,
                        name,
                        s.spawn(move || search_one(state, plugin, query, limit, cancel)),
                    )
                })
                .collect();
            handles
                .into_iter()
                .map(|(provider, provider_name, h)| {
                    h.join().unwrap_or_else(|_| {
                        Ok(ProviderHits {
                            provider,
                            provider_name,
                            hits: vec![],
                            error: Some("Docs provider search panicked".into()),
                        })
                    })
                })
                .collect()
        })
    };
    results.into_iter().collect()
}

/// Searches one named docs provider, or every active docs provider in parallel when `provider`
/// is None. Fails when every searched provider fails.
pub fn search(
    state: &AppState,
    ws: Option<&str>,
    query: &str,
    provider: Option<&str>,
    limit: usize,
    cancel: &Cancel,
) -> Result<Vec<ProviderHits>> {
    let groups = search_with_errors(state, ws, query, provider, limit, cancel)?;
    let mut ok = Vec::with_capacity(groups.len());
    let mut first_err = None;
    for group in groups {
        if let Some(err) = group.error {
            first_err.get_or_insert(err);
        } else {
            ok.push(group);
        }
    }
    if ok.is_empty()
        && let Some(err) = first_err
    {
        return Err(Error::Other(err));
    }
    Ok(ok)
}

/// Reads one external document by `provider` plugin id and document `id`.
pub fn get(
    state: &AppState,
    ws: Option<&str>,
    provider: &str,
    id: &str,
    cancel: &Cancel,
) -> Result<ExternalDoc> {
    let plugin = find_provider(state, ws, provider)?;
    PluginDocsProvider::new(state, &plugin).get(id, cancel)
}

#[cfg(test)]
mod tests {
    use std::env::consts::EXE_SUFFIX;
    use std::fs;
    use std::time::Duration;

    use super::*;
    use crate::git::testutil::Sandbox;
    use crate::plugins::{Scope, accept, install, list, mcp, set_on};
    use crate::secrets;

    fn setup(sb: &Sandbox, scope: &Scope, id: &str, name: &str, toml: &str) -> Plugin {
        let bin = sb.path("bin");
        fs::create_dir_all(&bin).unwrap();
        let fake = bin.join(format!("fake-mcp{EXE_SUFFIX}"));
        if !fake.exists() {
            fs::copy(crate::testutil::fake_mcp(), &fake).unwrap();
        }
        sb.state.env.write().unwrap().path = bin.display().to_string();
        let tag = match scope {
            Scope::Global => format!("global-{id}"),
            Scope::Workspace(ws) => format!("ws-{ws}-{id}"),
        };
        let src = sb.path("src").join(tag);
        fs::create_dir_all(&src).unwrap();
        fs::write(
            src.join("plugin.toml"),
            format!("detached = 2\nid = \"{id}\"\nname = \"{name}\"\n{toml}"),
        )
        .unwrap();
        let p = install(&sb.state, &src, scope).unwrap();
        set_on(&sb.state, &p, true).unwrap();
        accept(&sb.state, &p).unwrap();
        let ws = match scope {
            Scope::Global => None,
            Scope::Workspace(ws) => Some(ws.as_str()),
        };
        list(&sb.state, ws)
            .unwrap()
            .into_iter()
            .find(|p| p.scope == *scope && p.manifest.id == id)
            .unwrap()
    }

    #[test]
    fn standalone_docs_provider_searches_gets_injects_secrets_and_skips_mcp_init() {
        let sb = Sandbox::new();
        setup(
            &sb,
            &Scope::Global,
            "wiki",
            "Team Wiki",
            r#"
[docs]
run = ["fake-mcp", "--reject-init"]

[[secrets]]
name = "WIKI_TOKEN"
required = true
"#,
        );
        let cancel = Cancel::default();
        assert!(search(&sb.state, None, "rate", Some("wiki"), 5, &cancel).is_err());

        secrets::save_plugin(
            &sb.state,
            &Scope::Global,
            "wiki",
            &[("WIKI_TOKEN".into(), Some("top-secret-key".into()))],
        )
        .unwrap();

        let groups = search(&sb.state, None, "rate limit", None, 5, &cancel).unwrap();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].provider, "wiki");
        assert_eq!(groups[0].provider_name, "Team Wiki");
        assert_eq!(groups[0].hits.len(), 1);
        let hit = &groups[0].hits[0];
        assert_eq!(hit.id, "doc_rate_limit");
        assert_eq!(hit.title, "API Rate Limits");
        assert_eq!(hit.collection.as_deref(), Some("Architecture"));

        let doc = get(&sb.state, None, "wiki", "doc_rate_limit", &cancel).unwrap();
        assert_eq!(doc.title, "API Rate Limits");
        assert!(doc.markdown.contains("Max 100 requests per minute."));

        let env_doc = get(&sb.state, None, "wiki", "env:WIKI_TOKEN", &cancel).unwrap();
        assert_eq!(env_doc.markdown, "top-secret-key");
    }

    #[test]
    fn docs_without_run_shares_mcp_process_and_separate_run_uses_its_own() {
        let sb = Sandbox::new();
        let shared = setup(
            &sb,
            &Scope::Global,
            "shared",
            "Shared",
            r#"
[mcp]
run = ["fake-mcp"]

[docs]
"#,
        );
        let split = setup(
            &sb,
            &Scope::Global,
            "split",
            "Split",
            r#"
[mcp]
run = ["fake-mcp"]

[docs]
run = ["fake-mcp", "--docs-tag=Split"]
"#,
        );
        let cancel = Cancel::default();
        let mcp_pid = mcp::call_tool(
            &sb.state,
            &shared,
            "read_item",
            json!({"key": "pid"}),
            &cancel,
        )
        .unwrap()["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_owned();
        let docs_pid = get(&sb.state, None, "shared", "pid", &cancel)
            .unwrap()
            .markdown;
        assert_eq!(
            mcp_pid, docs_pid,
            "[docs] without run must share [mcp]'s server"
        );

        let split_mcp_pid = mcp::call_tool(
            &sb.state,
            &split,
            "read_item",
            json!({"key": "pid"}),
            &cancel,
        )
        .unwrap()["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_owned();
        let split_docs_pid = get(&sb.state, None, "split", "pid", &cancel)
            .unwrap()
            .markdown;
        assert_ne!(
            split_mcp_pid, split_docs_pid,
            "[docs] with distinct run must run its own process"
        );

        let all = search(&sb.state, None, "Rate Limits", None, 5, &cancel).unwrap();
        let names: Vec<&str> = all.iter().map(|g| g.provider.as_str()).collect();
        assert_eq!(names, ["shared", "split"]);
        assert_eq!(all[1].hits[0].title, "Split: API Rate Limits");
    }

    #[test]
    fn manifest_rejects_docs_without_run_or_mcp_and_v1_docs() {
        let sb = Sandbox::new();
        let dir = sb.path("bad-no-run");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("plugin.toml"),
            "detached = 2\nid = \"bad\"\nname = \"Bad\"\n[docs]\n",
        )
        .unwrap();
        assert!(install(&sb.state, &dir, &Scope::Global).is_err());

        let v1 = sb.path("bad-v1");
        fs::create_dir_all(&v1).unwrap();
        fs::write(
            v1.join("plugin.toml"),
            "detached = 1\nid = \"bad\"\nname = \"Bad\"\n[docs]\nrun = [\"fake-mcp\"]\n",
        )
        .unwrap();
        assert!(install(&sb.state, &v1, &Scope::Global).is_err());
    }

    #[test]
    fn docs_provider_restarts_after_crash_and_stops_when_disabled() {
        let sb = Sandbox::new();
        sb.state
            .plugin_mcp
            .set_backoff_base(Duration::from_millis(10));
        let p = setup(
            &sb,
            &Scope::Global,
            "flaky",
            "Flaky",
            r#"
[docs]
run = ["fake-mcp"]
"#,
        );
        let cancel = Cancel::default();
        let first = get(&sb.state, None, "flaky", "pid", &cancel)
            .unwrap()
            .markdown;
        assert!(search(&sb.state, None, "crash", Some("flaky"), 5, &cancel).is_err());
        let second = get(&sb.state, None, "flaky", "pid", &cancel)
            .unwrap()
            .markdown;
        assert_ne!(first, second);

        // Tampering on disk stops the running daemon via ensure_server's slot cleanup.
        let extra = p.dir.join("tamper.txt");
        fs::write(&extra, "changed").unwrap();
        assert!(
            PluginDocsProvider::new(&sb.state, &p)
                .get("pid", &cancel)
                .is_err()
        );
        fs::remove_file(&extra).unwrap();
        let third = get(&sb.state, None, "flaky", "pid", &cancel)
            .unwrap()
            .markdown;
        assert_ne!(second, third);

        set_on(&sb.state, &p, false).unwrap();
        assert!(get(&sb.state, None, "flaky", "pid", &cancel).is_err());
    }

    #[test]
    fn failing_provider_error_reaches_search_result_alongside_healthy_providers() {
        let sb = Sandbox::new();
        setup(
            &sb,
            &Scope::Global,
            "broken",
            "Broken Docs",
            r#"
[docs]
run = ["fake-mcp", "--reject-init"]

[[secrets]]
name = "BROKEN_KEY"
required = true
"#,
        );
        let cancel = Cancel::default();
        let err = search(&sb.state, None, "rate limit", None, 5, &cancel).unwrap_err();
        assert!(err.to_string().contains("BROKEN_KEY"), "{err}");

        let single = search_with_errors(&sb.state, None, "rate limit", None, 5, &cancel).unwrap();
        assert_eq!(single.len(), 1);
        assert_eq!(single[0].provider, "broken");
        assert_eq!(single[0].provider_name, "Broken Docs");
        assert!(single[0].hits.is_empty());
        assert!(
            single[0]
                .error
                .as_deref()
                .is_some_and(|e| e.contains("BROKEN_KEY")),
            "{:?}",
            single[0].error
        );

        setup(
            &sb,
            &Scope::Global,
            "broken2",
            "Broken Two",
            r#"
[docs]
run = ["fake-mcp", "--reject-init"]

[[secrets]]
name = "BROKEN_TWO_KEY"
required = true
"#,
        );
        assert!(search(&sb.state, None, "rate limit", None, 5, &cancel).is_err());

        setup(
            &sb,
            &Scope::Global,
            "good",
            "Good Docs",
            "[docs]\nrun = [\"fake-mcp\", \"--reject-init\"]\n",
        );
        let mixed = search_with_errors(&sb.state, None, "rate limit", None, 5, &cancel).unwrap();
        assert_eq!(mixed.len(), 3);
        assert!(
            mixed[0]
                .error
                .as_deref()
                .is_some_and(|e| e.contains("BROKEN_KEY"))
        );
        assert!(
            mixed[1]
                .error
                .as_deref()
                .is_some_and(|e| e.contains("BROKEN_TWO_KEY"))
        );
        assert_eq!(mixed[2].provider, "good");
        assert_eq!(mixed[2].error, None);
        assert_eq!(mixed[2].hits[0].title, "API Rate Limits");

        let healthy = search(&sb.state, None, "rate limit", None, 5, &cancel).unwrap();
        assert_eq!(healthy.len(), 1);
        assert_eq!(healthy[0].provider, "good");
        assert_eq!(healthy[0].error, None);

        let legacy: ProviderHits =
            serde_json::from_str(r#"{"provider":"good","provider_name":"Good Docs","hits":[]}"#)
                .unwrap();
        assert_eq!(legacy.error, None);

        cancel.store(true, std::sync::atomic::Ordering::SeqCst);
        assert!(matches!(
            search_with_errors(&sb.state, None, "rate limit", None, 5, &cancel),
            Err(Error::Cancelled)
        ));
        assert!(matches!(
            search(&sb.state, None, "rate limit", None, 5, &cancel),
            Err(Error::Cancelled)
        ));
    }
}
