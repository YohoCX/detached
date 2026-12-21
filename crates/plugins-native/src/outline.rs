//! Outline MCP + `[docs]` stdio daemon (`detached-outline`).

use std::time::Duration;

use serde_json::{Value, json};

use crate::{RpcError, parse_rfc3339, post_json, serve_stdio};

const DEFAULT_API_URL: &str = "https://app.getoutline.com/api";
const PROTOCOL_VERSION: &str = "2025-06-18";
const TIMEOUT: Duration = Duration::from_secs(20);

pub struct Outline {
    api_url: String,
    api_key: String,
}

impl Outline {
    pub fn from_env() -> Self {
        let api_url = std::env::var("OUTLINE_API_URL")
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| DEFAULT_API_URL.into());
        let api_key = std::env::var("OUTLINE_API_KEY").unwrap_or_default();
        Self::new(api_url, api_key)
    }

    pub fn new(api_url: impl Into<String>, api_key: impl Into<String>) -> Self {
        Self {
            api_url: api_url.into().trim_end_matches('/').to_owned(),
            api_key: api_key.into(),
        }
    }

    pub fn handle(&self, method: &str, params: &Value) -> Result<Value, RpcError> {
        match method {
            "initialize" => Ok(json!({
                "protocolVersion": params["protocolVersion"].as_str().unwrap_or(PROTOCOL_VERSION),
                "capabilities": {"tools": {}},
                "serverInfo": {
                    "name": "detached-outline",
                    "version": env!("CARGO_PKG_VERSION"),
                },
            })),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({"tools": tools_list()})),
            "tools/call" => Ok(self.call_tool(params)),
            "docs/search" => self.docs_search(params).map_err(RpcError::internal),
            "docs/get" => self.docs_get(params).map_err(RpcError::internal),
            _ => Err(RpcError::method_not_found(method)),
        }
    }

    fn post(&self, endpoint: &str, payload: &Value) -> Result<Value, String> {
        let key = self.api_key.trim();
        if key.is_empty() {
            return Err("OUTLINE_API_KEY is not set".into());
        }
        let url = format!("{}/{endpoint}", self.api_url);
        let auth = format!("Bearer {key}");
        let resp = post_json(&url, Some(&auth), payload, TIMEOUT)
            .map_err(|e| format!("Outline API {endpoint} unreachable: {e}"))?;
        let parsed = serde_json::from_slice::<Value>(&resp.body).ok();
        if !(200..300).contains(&resp.status) {
            return Err(http_error(
                endpoint,
                resp.status,
                parsed.as_ref(),
                &resp.body,
            ));
        }
        let value =
            parsed.ok_or_else(|| format!("Outline API {endpoint} returned invalid JSON"))?;
        if value.get("ok").and_then(Value::as_bool) == Some(false) {
            let status = value["status"].as_u64().unwrap_or(u64::from(resp.status)) as u16;
            return Err(http_error(endpoint, status, Some(&value), &resp.body));
        }
        Ok(value)
    }

    fn origin(&self) -> &str {
        self.api_url.strip_suffix("/api").unwrap_or(&self.api_url)
    }

    fn call_tool(&self, params: &Value) -> Value {
        let name = params["name"].as_str().unwrap_or_default();
        let empty = json!({});
        let args = params
            .get("arguments")
            .filter(|v| v.is_object())
            .unwrap_or(&empty);
        let res = match name {
            "search_documents" => self.tool_search_documents(args),
            "read_document" => self.tool_read_document(args),
            "list_collections" => self.tool_list_collections(args),
            "get_collection_structure" => self.tool_collection_structure(args),
            "list_document_comments" => self.tool_document_comments(args),
            "get_document_backlinks" => self.tool_document_backlinks(args),
            _ => Err(format!("Unknown tool {name}")),
        };
        match res {
            Ok(text) => json!({"content": [{"type": "text", "text": text}], "isError": false}),
            Err(err) => json!({"content": [{"type": "text", "text": err}], "isError": true}),
        }
    }

    fn tool_search_documents(&self, args: &Value) -> Result<String, String> {
        let query = req_str(args, &["query"], "query")?;
        let limit = opt_limit(args, 10, 50);
        let offset = opt_offset(args);
        let mut payload = json!({"query": query, "limit": limit, "offset": offset});
        if let Some(col) = opt_str(args, &["collection_id", "collectionId"]) {
            payload["collectionId"] = json!(col);
        }
        let data = self.post("documents.search", &payload)?;
        let entries = data["data"].as_array().map(Vec::as_slice).unwrap_or(&[]);
        if entries.is_empty() {
            return Ok("No documents found.".into());
        }
        let origin = self.origin();
        let mut out = String::new();
        for entry in entries {
            let doc = &entry["document"];
            let id = doc["id"].as_str().unwrap_or_default();
            let title = doc["title"].as_str().unwrap_or("(untitled)");
            out.push_str(&format!("- {title} (id: {id})"));
            if let Some(col) = doc["collection"]["name"].as_str() {
                out.push_str(&format!(" [{col}]"));
            }
            if let Some(url) = full_url(doc["url"].as_str(), origin) {
                out.push_str(&format!(" {url}"));
            }
            out.push('\n');
            if let Some(snippet) = clean_snippet(entry["context"].as_str()) {
                out.push_str(&format!("  {snippet}\n"));
            }
        }
        Ok(out.trim_end().to_owned())
    }

    fn tool_read_document(&self, args: &Value) -> Result<String, String> {
        let id = req_str(args, &["document_id", "id"], "document_id")?;
        let data = self.post("documents.info", &json!({"id": id}))?;
        let doc = &data["data"];
        let doc_id = doc["id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| format!("Document {id} not found"))?;
        let title = doc["title"].as_str().unwrap_or(doc_id);
        let text = doc["text"].as_str().unwrap_or_default();
        let mut out = format!("# {title}\n\n");
        if let Some(url) = full_url(doc["url"].as_str(), self.origin()) {
            out.push_str(&format!("URL: {url}\n"));
        }
        if let Some(updated) = doc["updatedAt"].as_str() {
            out.push_str(&format!("Updated: {updated}\n"));
        }
        if !text.is_empty() {
            out.push('\n');
            out.push_str(text);
        }
        Ok(out.trim_end().to_owned())
    }

    fn tool_list_collections(&self, args: &Value) -> Result<String, String> {
        let limit = opt_limit(args, 25, 100);
        let offset = opt_offset(args);
        let data = self.post(
            "collections.list",
            &json!({"limit": limit, "offset": offset}),
        )?;
        let items = data["data"].as_array().map(Vec::as_slice).unwrap_or(&[]);
        if items.is_empty() {
            return Ok("No collections found.".into());
        }
        let origin = self.origin();
        let mut out = String::new();
        for col in items {
            let id = col["id"].as_str().unwrap_or_default();
            let name = col["name"].as_str().unwrap_or("(unnamed)");
            out.push_str(&format!("- {name} (id: {id})"));
            if let Some(url) = full_url(col["url"].as_str(), origin) {
                out.push_str(&format!(" {url}"));
            }
            out.push('\n');
            if let Some(desc) = col["description"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                out.push_str(&format!("  {desc}\n"));
            }
        }
        Ok(out.trim_end().to_owned())
    }

    fn tool_collection_structure(&self, args: &Value) -> Result<String, String> {
        let id = req_str(args, &["collection_id", "id"], "collection_id")?;
        let data = self.post("collections.documents", &json!({"id": id}))?;
        let nodes = data["data"].as_array().map(Vec::as_slice).unwrap_or(&[]);
        if nodes.is_empty() {
            return Ok("No documents in collection.".into());
        }
        let mut out = String::new();
        format_tree(nodes, self.origin(), 0, &mut out);
        Ok(out.trim_end().to_owned())
    }

    fn tool_document_comments(&self, args: &Value) -> Result<String, String> {
        let id = req_str(args, &["document_id", "id"], "document_id")?;
        let limit = opt_limit(args, 25, 100);
        let offset = opt_offset(args);
        let payload = json!({"documentId": id, "limit": limit, "offset": offset});
        let data = self.post("comments.list", &payload)?;
        let items = data["data"].as_array().map(Vec::as_slice).unwrap_or(&[]);
        if items.is_empty() {
            return Ok("No comments found.".into());
        }
        let mut out = String::new();
        for c in items {
            let cid = c["id"].as_str().unwrap_or_default();
            let author = c["createdBy"]["name"].as_str().unwrap_or("Unknown");
            let at = c["createdAt"].as_str().unwrap_or_default();
            out.push_str(&format!("- [{cid}] {author}"));
            if !at.is_empty() {
                out.push_str(&format!(" ({at})"));
            }
            if let Some(parent) = c["parentCommentId"].as_str() {
                out.push_str(&format!(" reply to {parent}"));
            }
            out.push('\n');
            let body = comment_text(c);
            if !body.is_empty() {
                for line in body.lines() {
                    out.push_str(&format!("  {line}\n"));
                }
            }
        }
        Ok(out.trim_end().to_owned())
    }

    fn tool_document_backlinks(&self, args: &Value) -> Result<String, String> {
        let id = req_str(args, &["document_id", "id"], "document_id")?;
        let limit = opt_limit(args, 25, 100);
        let offset = opt_offset(args);
        let payload = json!({"backlinkDocumentId": id, "limit": limit, "offset": offset});
        let data = self.post("documents.list", &payload)?;
        let items = data["data"].as_array().map(Vec::as_slice).unwrap_or(&[]);
        if items.is_empty() {
            return Ok("No backlinks found.".into());
        }
        let origin = self.origin();
        let mut out = String::new();
        for doc in items {
            let doc_id = doc["id"].as_str().unwrap_or_default();
            let title = doc["title"].as_str().unwrap_or("(untitled)");
            out.push_str(&format!("- {title} (id: {doc_id})"));
            if let Some(url) = full_url(doc["url"].as_str(), origin) {
                out.push_str(&format!(" {url}"));
            }
            out.push('\n');
        }
        Ok(out.trim_end().to_owned())
    }

    fn docs_search(&self, params: &Value) -> Result<Value, String> {
        let query = params["query"].as_str().unwrap_or_default().trim();
        let limit = opt_limit(params, 10, 50);
        if query.is_empty() {
            return Ok(json!({"hits": []}));
        }
        let data = self.post("documents.search", &json!({"query": query, "limit": limit}))?;
        let origin = self.origin();
        let mut hits = Vec::new();
        for entry in data["data"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
            let doc = &entry["document"];
            let (Some(doc_id), Some(title)) = (
                doc["id"].as_str().filter(|s| !s.is_empty()),
                doc["title"].as_str().filter(|s| !s.is_empty()),
            ) else {
                continue;
            };
            hits.push(json!({
                "id": doc_id,
                "title": title,
                "collection": doc["collection"]["name"].as_str(),
                "url": full_url(doc["url"].as_str(), origin),
                "snippet": clean_snippet(entry["context"].as_str()),
                "updated": doc["updatedAt"].as_str().and_then(parse_rfc3339),
            }));
            if hits.len() >= limit {
                break;
            }
        }
        Ok(json!({"hits": hits}))
    }

    fn docs_get(&self, params: &Value) -> Result<Value, String> {
        let doc_id = params["id"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "Missing document id".to_owned())?;
        let data = self.post("documents.info", &json!({"id": doc_id}))?;
        let doc = &data["data"];
        let id = doc["id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| format!("Document {doc_id} not found"))?;
        Ok(json!({
            "id": id,
            "title": doc["title"].as_str().filter(|s| !s.is_empty()).unwrap_or(doc_id),
            "collection": doc["collection"]["name"].as_str(),
            "url": full_url(doc["url"].as_str(), self.origin()),
            "markdown": doc["text"].as_str().unwrap_or_default(),
            "updated": doc["updatedAt"].as_str().and_then(parse_rfc3339),
        }))
    }
}

pub fn run() {
    let outline = Outline::from_env();
    serve_stdio(|method, params| outline.handle(method, params));
}

fn tools_list() -> Vec<Value> {
    let ro = json!({"readOnlyHint": true});
    vec![
        json!({
            "name": "search_documents",
            "description": "Search Outline documents by query.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {"type": "string", "description": "Search query."},
                    "collection_id": {"type": "string", "description": "Optional collection ID filter."},
                    "limit": {"type": "integer", "description": "Maximum results (1-50, default 10)."},
                    "offset": {"type": "integer", "description": "Pagination offset."},
                },
                "required": ["query"],
            },
            "annotations": ro,
        }),
        json!({
            "name": "read_document",
            "description": "Read an Outline document as Markdown.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "document_id": {"type": "string", "description": "Outline document ID or URL ID."},
                },
                "required": ["document_id"],
            },
            "annotations": ro,
        }),
        json!({
            "name": "list_collections",
            "description": "List Outline collections.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "limit": {"type": "integer", "description": "Maximum results (1-100, default 25)."},
                    "offset": {"type": "integer", "description": "Pagination offset."},
                },
            },
            "annotations": ro,
        }),
        json!({
            "name": "get_collection_structure",
            "description": "Get the hierarchical document tree for an Outline collection.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "collection_id": {"type": "string", "description": "Outline collection ID."},
                },
                "required": ["collection_id"],
            },
            "annotations": ro,
        }),
        json!({
            "name": "list_document_comments",
            "description": "List comments on an Outline document.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "document_id": {"type": "string", "description": "Outline document ID."},
                    "limit": {"type": "integer", "description": "Maximum results (1-100, default 25)."},
                    "offset": {"type": "integer", "description": "Pagination offset."},
                },
                "required": ["document_id"],
            },
            "annotations": ro,
        }),
        json!({
            "name": "get_document_backlinks",
            "description": "List Outline documents that link to a document.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "document_id": {"type": "string", "description": "Outline document ID."},
                    "limit": {"type": "integer", "description": "Maximum results (1-100, default 25)."},
                    "offset": {"type": "integer", "description": "Pagination offset."},
                },
                "required": ["document_id"],
            },
            "annotations": ro,
        }),
    ]
}

fn http_error(endpoint: &str, status: u16, parsed: Option<&Value>, raw: &[u8]) -> String {
    let detail = parsed
        .and_then(|v| v["message"].as_str().or_else(|| v["error"].as_str()))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| String::from_utf8_lossy(raw).trim().to_owned());
    if detail.is_empty() {
        format!("Outline API {endpoint} failed with HTTP {status}")
    } else {
        format!("Outline API {endpoint} failed with HTTP {status}: {detail}")
    }
}

fn opt_str<'a>(args: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|k| args.get(*k).and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn req_str<'a>(args: &'a Value, keys: &[&str], label: &str) -> Result<&'a str, String> {
    opt_str(args, keys).ok_or_else(|| format!("Missing required argument {label}"))
}

fn opt_limit(args: &Value, default: usize, max: usize) -> usize {
    args.get("limit")
        .and_then(Value::as_u64)
        .map(|n| (n as usize).clamp(1, max))
        .unwrap_or(default)
}

fn opt_offset(args: &Value) -> usize {
    args.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize
}

fn full_url(path: Option<&str>, origin: &str) -> Option<String> {
    let path = path?.trim();
    if path.is_empty() {
        return None;
    }
    if path.starts_with("http://") || path.starts_with("https://") {
        return Some(path.to_owned());
    }
    Some(format!("{origin}/{}", path.trim_start_matches('/')))
}

fn clean_snippet(ctx: Option<&str>) -> Option<String> {
    let cleaned = ctx?.replace("<b>", "").replace("</b>", "");
    let trimmed = cleaned.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn format_tree(nodes: &[Value], origin: &str, depth: usize, out: &mut String) {
    let indent = "  ".repeat(depth);
    for node in nodes {
        let id = node["id"].as_str().unwrap_or_default();
        let title = node["title"].as_str().unwrap_or("(untitled)");
        out.push_str(&format!("{indent}- {title} (id: {id})"));
        if let Some(url) = full_url(node["url"].as_str(), origin) {
            out.push_str(&format!(" {url}"));
        }
        out.push('\n');
        if let Some(children) = node["children"].as_array() {
            format_tree(children, origin, depth + 1, out);
        }
    }
}

fn comment_text(comment: &Value) -> String {
    if let Some(data) = comment.get("data").filter(|v| v.is_object()) {
        let mut out = String::new();
        collect_prosemirror(data, &mut out);
        let trimmed = out.trim();
        if !trimmed.is_empty() {
            return trimmed.to_owned();
        }
    }
    comment["text"]
        .as_str()
        .map(str::trim)
        .unwrap_or_default()
        .to_owned()
}

fn collect_prosemirror(node: &Value, out: &mut String) {
    if let Some(text) = node["text"].as_str() {
        out.push_str(text);
    }
    if node["type"].as_str() == Some("hard_break") {
        out.push('\n');
    }
    if let Some(children) = node["content"].as_array() {
        let block = matches!(
            node["type"].as_str(),
            Some("paragraph" | "heading" | "list_item" | "blockquote" | "code_block")
        );
        for child in children {
            collect_prosemirror(child, out);
        }
        if block && !out.ends_with('\n') {
            out.push('\n');
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_http::FakeServer;

    #[test]
    fn outline_mcp_tools_docs_and_401_error() {
        let srv = FakeServer::start(|req| match req.path.as_str() {
            "/api/documents.search" => (
                200,
                json!({
                    "data": [{
                        "context": "Check <b>rate</b> limits here",
                        "document": {
                            "id": "doc-1",
                            "title": "Rate Limits",
                            "url": "/doc/rate-limits-abc",
                            "collection": {"name": "Architecture"},
                            "updatedAt": "2024-02-29T12:30:45.000Z",
                        }
                    }]
                })
                .to_string(),
            ),
            "/api/documents.info" => (
                200,
                json!({
                    "data": {
                        "id": "doc-1",
                        "title": "Rate Limits",
                        "url": "/doc/rate-limits-abc",
                        "collection": {"name": "Architecture"},
                        "text": "Max 100 req/min.",
                        "updatedAt": "2024-02-29T12:30:45.000Z",
                    }
                })
                .to_string(),
            ),
            "/api/collections.list" => (
                200,
                json!({
                    "data": [{
                        "id": "col-1",
                        "name": "Architecture",
                        "description": "System docs",
                        "url": "/collection/arch",
                    }]
                })
                .to_string(),
            ),
            "/api/collections.documents" => (
                200,
                json!({
                    "data": [{
                        "id": "doc-1",
                        "title": "Rate Limits",
                        "url": "/doc/rate-limits-abc",
                        "children": [{
                            "id": "doc-2",
                            "title": "Quotas",
                            "url": "/doc/quotas",
                            "children": [],
                        }]
                    }]
                })
                .to_string(),
            ),
            "/api/comments.list" => (
                200,
                json!({
                    "data": [{
                        "id": "c-1",
                        "createdAt": "2024-03-01T10:00:00Z",
                        "createdBy": {"name": "Ada"},
                        "data": {
                            "type": "doc",
                            "content": [{
                                "type": "paragraph",
                                "content": [{"type": "text", "text": "Looks good!"}]
                            }]
                        }
                    }]
                })
                .to_string(),
            ),
            "/api/documents.list" => (
                200,
                json!({
                    "data": [{
                        "id": "doc-9",
                        "title": "API Overview",
                        "url": "/doc/api-overview",
                    }]
                })
                .to_string(),
            ),
            _ => (404, r#"{"message":"not found"}"#.into()),
        });

        let api_url = format!("{}/api", srv.base_url);
        let client = Outline::new(&api_url, "ol_api_secret");

        let init = client
            .handle("initialize", &json!({"protocolVersion": "2025-06-18"}))
            .unwrap();
        assert_eq!(init["serverInfo"]["name"], "detached-outline");

        let listed = client.handle("tools/list", &json!({})).unwrap();
        let tools = listed["tools"].as_array().unwrap();
        let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(
            names,
            [
                "search_documents",
                "read_document",
                "list_collections",
                "get_collection_structure",
                "list_document_comments",
                "get_document_backlinks",
            ]
        );
        assert!(
            tools
                .iter()
                .all(|t| t["annotations"]["readOnlyHint"] == json!(true))
        );

        let search = client
            .handle(
                "tools/call",
                &json!({"name": "search_documents", "arguments": {"query": "rate", "collection_id": "col-1"}}),
            )
            .unwrap();
        assert_eq!(search["isError"], false);
        let search_txt = search["content"][0]["text"].as_str().unwrap();
        assert!(search_txt.contains("Rate Limits (id: doc-1) [Architecture]"));
        assert!(search_txt.contains("Check rate limits here"));

        let read = client
            .handle(
                "tools/call",
                &json!({"name": "read_document", "arguments": {"document_id": "doc-1"}}),
            )
            .unwrap();
        assert_eq!(read["isError"], false);
        assert!(
            read["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("Max 100 req/min.")
        );

        let cols = client
            .handle(
                "tools/call",
                &json!({"name": "list_collections", "arguments": {}}),
            )
            .unwrap();
        assert_eq!(cols["isError"], false);
        assert!(
            cols["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("Architecture (id: col-1)")
        );

        let tree = client
            .handle(
                "tools/call",
                &json!({"name": "get_collection_structure", "arguments": {"collection_id": "col-1"}}),
            )
            .unwrap();
        assert_eq!(tree["isError"], false);
        let tree_txt = tree["content"][0]["text"].as_str().unwrap();
        assert!(tree_txt.contains("- Rate Limits (id: doc-1)"));
        assert!(tree_txt.contains("  - Quotas (id: doc-2)"));

        let comments = client
            .handle(
                "tools/call",
                &json!({"name": "list_document_comments", "arguments": {"document_id": "doc-1"}}),
            )
            .unwrap();
        assert_eq!(comments["isError"], false);
        let comments_txt = comments["content"][0]["text"].as_str().unwrap();
        assert!(comments_txt.contains("Ada"));
        assert!(comments_txt.contains("Looks good!"));

        let backlinks = client
            .handle(
                "tools/call",
                &json!({"name": "get_document_backlinks", "arguments": {"document_id": "doc-1"}}),
            )
            .unwrap();
        assert_eq!(backlinks["isError"], false);
        assert!(
            backlinks["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("API Overview (id: doc-9)")
        );

        let dsearch = client
            .handle("docs/search", &json!({"query": "rate", "limit": 5}))
            .unwrap();
        let hit = &dsearch["hits"][0];
        assert_eq!(hit["id"], "doc-1");
        assert_eq!(hit["title"], "Rate Limits");
        assert_eq!(hit["collection"], "Architecture");
        assert_eq!(hit["url"], format!("{}/doc/rate-limits-abc", srv.base_url));
        assert_eq!(hit["snippet"], "Check rate limits here");
        assert_eq!(hit["updated"], 1_709_209_845);

        let dget = client.handle("docs/get", &json!({"id": "doc-1"})).unwrap();
        assert_eq!(dget["id"], "doc-1");
        assert_eq!(dget["markdown"], "Max 100 req/min.");
        assert_eq!(dget["updated"], 1_709_209_845);

        let reqs = srv.taken();
        assert!(
            reqs.iter()
                .all(|r| r.method == "POST" && r.auth.as_deref() == Some("Bearer ol_api_secret"))
        );

        // HTTP 401 returns status and Outline's message as an error in both MCP and docs/*.
        let unauth = FakeServer::start(|_| {
            (
                401,
                json!({"ok": false, "status": 401, "error": "authentication_required", "message": "Invalid API key"}).to_string(),
            )
        });
        let bad = Outline::new(format!("{}/api", unauth.base_url), "bad-key");
        let tool_err = bad
            .handle(
                "tools/call",
                &json!({"name": "search_documents", "arguments": {"query": "x"}}),
            )
            .unwrap();
        assert_eq!(tool_err["isError"], true);
        let msg = tool_err["content"][0]["text"].as_str().unwrap();
        assert!(
            msg.contains("401") && msg.contains("Invalid API key"),
            "{msg}"
        );

        let docs_err = bad
            .handle("docs/search", &json!({"query": "x"}))
            .unwrap_err();
        assert!(
            docs_err.message.contains("401") && docs_err.message.contains("Invalid API key"),
            "{}",
            docs_err.message
        );
    }
}
