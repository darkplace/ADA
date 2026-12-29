//! Native read-only research tools for the orchestrator turn (`legacy-local/beta:src/main/integrations/research.ts`):
//! `web_search` (SearXNG JSON API), `read_url` (HTTP GET + readable HTML + `<title>`),
//! `resolve_library` and `query_docs` (Context7 API with optional keyring key), and
//! `search_code` (grep.app MCP JSON/SSE).
use std::time::Duration;

use ada_llm::chat::{FunctionSpec, ToolSpec};
use ada_store::{KEYRING_SERVICE, Keyring, SecretSlot};
use serde_json::{Value, json};

use crate::tools::{OUTPUT_LIMIT, WEB_OUTPUT_LIMIT, cap_tool_result, middle_out_text};

pub const CONTEXT7_URL: &str = "https://context7.com";
pub const GREP_URL: &str = "https://mcp.grep.app";
pub const CALL_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_READ_BYTES: u64 = 2 * 1024 * 1024;
const DOCS_CAP: usize = WEB_OUTPUT_LIMIT;
const ERROR_LIMIT: usize = 300;
const SNIPPET_CAP: usize = 300;
const SEARCH_RESULT_CAP: usize = 12_000;

pub const TOOLS: [&str; 5] = [
    "web_search",
    "read_url",
    "resolve_library",
    "query_docs",
    "search_code",
];

pub fn is_research_tool(name: &str) -> bool {
    TOOLS.contains(&name)
}

pub fn enabled(settings: &Value) -> bool {
    settings["integrations"]["research"]["enabled"]
        .as_bool()
        .unwrap_or(false)
}

/// Whether `tool` is enabled under `settings.integrations.research.tools.<name>` (absent = `true`).
pub fn tool_enabled(settings: &Value, name: &str) -> bool {
    enabled(settings)
        && settings["integrations"]["research"]["tools"][name]
            .as_bool()
            .unwrap_or(true)
}

/// Tool specs offered to the orchestrator when `research` is enabled.
pub fn turn_tools(settings: &Value) -> Vec<ToolSpec> {
    if !enabled(settings) {
        return Vec::new();
    }
    let defs: [(&str, &str, Value, &[&str]); 5] = [
        (
            "web_search",
            "Search the web through SearXNG. Returns titles, URLs, snippets and engines. Use it for current facts, documentation, releases, error messages and anything the local code cannot answer.",
            json!({
                "query": { "type": "string", "minLength": 1, "maxLength": 500 },
                "num_results": { "type": "integer", "minimum": 1, "maximum": 8, "default": 5 },
                "categories": { "type": "string", "maxLength": 100 },
                "engines": { "type": "string", "maxLength": 200 },
                "time_range": { "enum": ["day", "week", "month", "year"] },
                "language": { "type": "string", "maxLength": 20 },
                "page": { "type": "integer", "minimum": 1, "maximum": 10, "default": 1 }
            }),
            &["query"],
        ),
        (
            "read_url",
            "Fetch one URL and return its readable text (HTML is stripped of scripts, styles and tags) along with the page title.",
            json!({
                "url": { "type": "string", "minLength": 1, "maxLength": 2000 },
                "max_chars": { "type": "integer", "minimum": 1000, "maximum": 16000, "default": 12000 }
            }),
            &["url"],
        ),
        (
            "resolve_library",
            "Find the Context7 library id for a package or framework. Call it before query_docs when you do not already know the id (it looks like /org/project).",
            json!({
                "libraryName": { "type": "string", "minLength": 1, "maxLength": 200 },
                "query": { "type": "string", "minLength": 1, "maxLength": 500 }
            }),
            &["libraryName", "query"],
        ),
        (
            "query_docs",
            "Read up-to-date documentation and code examples from Context7 for one library id (such as /vercel/next.js).",
            json!({
                "libraryId": { "type": "string", "minLength": 2, "maxLength": 200 },
                "query": { "type": "string", "minLength": 1, "maxLength": 500 },
                "tokens": { "type": "integer", "minimum": 1000, "maximum": 20000, "default": 6000 }
            }),
            &["libraryId", "query"],
        ),
        (
            "search_code",
            "Search real code across public GitHub repositories through grep.app. Search for literal code (useRegexp for patterns), not keywords.",
            json!({
                "query": { "type": "string", "minLength": 1, "maxLength": 500 },
                "language": { "type": "array", "items": { "type": "string", "maxLength": 40 }, "maxItems": 6 },
                "repo": { "type": "string", "maxLength": 200 },
                "path": { "type": "string", "maxLength": 300 },
                "useRegexp": { "type": "boolean", "default": false },
                "matchCase": { "type": "boolean", "default": false },
                "matchWholeWords": { "type": "boolean", "default": false }
            }),
            &["query"],
        ),
    ];
    defs.into_iter()
        .filter(|(name, ..)| tool_enabled(settings, name))
        .map(|(name, description, properties, required)| ToolSpec {
            kind: "function".into(),
            function: FunctionSpec {
                name: name.into(),
                description: description.into(),
                parameters: json!({
                    "type": "object",
                    "properties": properties,
                    "required": required,
                    "additionalProperties": false
                }),
            },
        })
        .collect()
}

/// Dispatches one research tool call on the worker thread. Always read-only (`Permission::Allow`).
pub fn invoke(
    settings: &Value,
    keyring: &dyn Keyring,
    name: &str,
    arguments: &str,
) -> Result<Value, String> {
    if !tool_enabled(settings, name) {
        return Err(format!("Research tool `{name}` is disabled in Settings."));
    }
    let args: Value =
        serde_json::from_str(arguments).map_err(|e| format!("Invalid tool arguments: {e}"))?;
    let obj = args
        .as_object()
        .ok_or_else(|| "Invalid tool arguments: expected an object".to_owned())?;
    let value = match name {
        "web_search" => web_search(settings, obj),
        "read_url" => read_url(obj),
        "resolve_library" => resolve_library(settings, keyring, obj),
        "query_docs" => query_docs(settings, keyring, obj),
        "search_code" => search_code(obj),
        _ => Err(format!("There is no research tool `{name}`.")),
    }?;
    Ok(bounded_value(name, value))
}

fn http_agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(3)
        .timeout_global(Some(timeout))
        .build()
        .into()
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Short one-line error (<= 300 characters) with the status and advice to switch source.
fn status_error(source: &str, status: u16, body: &str) -> String {
    let prefix = format!("{source} HTTP {status}");
    let advice = "; try another source.";
    let room = ERROR_LIMIT
        .saturating_sub(prefix.chars().count() + advice.chars().count() + 2);
    let preview = one_line(body);
    let preview: String = preview.chars().take(room).collect();
    let message = if preview.is_empty() {
        format!("{prefix}{advice}")
    } else {
        format!("{prefix}: {preview}{advice}")
    };
    message.chars().take(ERROR_LIMIT).collect()
}

fn transport_error(source: &str, error: &dyn std::fmt::Display) -> String {
    let raw = error.to_string();
    let lower = raw.to_ascii_lowercase();
    if lower.contains("timeout") || lower.contains("timed out") {
        return format!("{source} timed out; try another source.")
            .chars()
            .take(ERROR_LIMIT)
            .collect();
    }
    let prefix = format!("{source} request failed: ");
    let advice = "; try another source.";
    let room = ERROR_LIMIT
        .saturating_sub(prefix.chars().count() + advice.chars().count());
    let detail: String = one_line(&raw).chars().take(room).collect();
    format!("{prefix}{detail}{advice}")
        .chars()
        .take(ERROR_LIMIT)
        .collect()
}

fn bounded_value(name: &str, value: Value) -> Value {
    let serialized = value.to_string();
    let limit = if matches!(name, "read_url" | "query_docs" | "resolve_library") {
        WEB_OUTPUT_LIMIT
    } else {
        OUTPUT_LIMIT
    };
    if serialized.chars().count() <= limit {
        return value;
    }
    serde_json::from_str(&cap_tool_result(name, &serialized)).unwrap_or(value)
}

fn context7_key(settings: &Value, keyring: &dyn Keyring) -> Option<String> {
    let from_ring = keyring
        .get(KEYRING_SERVICE, &SecretSlot::Context7.account())
        .ok()
        .flatten()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    from_ring.or_else(|| {
        super::setting(settings, "research", "context7Key").map(str::to_owned)
    })
}

fn web_search(
    settings: &Value,
    args: &serde_json::Map<String, Value>,
) -> Result<Value, String> {
    let query = args
        .get("query")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|q| !q.is_empty())
        .ok_or("web_search requires a non-empty `query`")?;
    let base = super::setting(settings, "research", "searxngUrl")
        .ok_or("SearXNG URL is not configured in Settings → Integrations")?
        .trim_end_matches('/');
    let mut url = url::Url::parse(&format!("{base}/search"))
        .map_err(|_| "Invalid SearXNG URL in Settings → Integrations".to_owned())?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("SearXNG URL must use http or https".into());
    }
    {
        let mut pairs = url.query_pairs_mut();
        pairs.append_pair("format", "json");
        pairs.append_pair("q", query);
        if let Some(v) = args.get("categories").and_then(Value::as_str).filter(|s| !s.is_empty()) {
            pairs.append_pair("categories", v);
        }
        if let Some(v) = args.get("engines").and_then(Value::as_str).filter(|s| !s.is_empty()) {
            pairs.append_pair("engines", v);
        }
        if let Some(v) = args.get("time_range").and_then(Value::as_str).filter(|s| !s.is_empty()) {
            pairs.append_pair("time_range", v);
        }
        if let Some(v) = args.get("language").and_then(Value::as_str).filter(|s| !s.is_empty()) {
            pairs.append_pair("language", v);
        }
        let page = args
            .get("page")
            .and_then(Value::as_u64)
            .unwrap_or(1)
            .clamp(1, 10);
        pairs.append_pair("pageno", &page.to_string());
    }
    let num_results = args
        .get("num_results")
        .and_then(Value::as_u64)
        .unwrap_or(5)
        .clamp(1, 8) as usize;
    let agent = http_agent(CALL_TIMEOUT);
    let mut response = agent
        .get(url.as_str())
        .header("Accept", "application/json")
        .call()
        .map_err(|e| transport_error("SearXNG", &e))?;
    let status = response.status().as_u16();
    let text = response
        .body_mut()
        .with_config()
        .limit(MAX_READ_BYTES)
        .read_to_string()
        .map_err(|e| transport_error("SearXNG", &e))?;
    if !(200..300).contains(&status) {
        return Err(status_error("SearXNG", status, &text));
    }
    let body: Value = serde_json::from_str(&text)
        .map_err(|_| {
            transport_error(
                "SearXNG",
                &format!(
                    "invalid JSON: {}",
                    text.chars().take(160).collect::<String>()
                ),
            )
        })?;
    let items = body
        .get("results")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .take(num_results)
                .map(|r| {
                    let title = r.get("title").and_then(Value::as_str).unwrap_or("");
                    let url = r.get("url").and_then(Value::as_str).unwrap_or("");
                    let snippet = r.get("content").and_then(Value::as_str).unwrap_or("");
                    let (snippet, _) = middle_out_text(snippet, SNIPPET_CAP);
                    json!({
                        "title": middle_out_text(title, SNIPPET_CAP).0,
                        "url": url.chars().take(2000).collect::<String>(),
                        "snippet": snippet,
                        "engine": r.get("engine").and_then(Value::as_str).unwrap_or(""),
                    })
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    Ok(json!({
        "query": query,
        "results": items,
    }))
}

fn read_url(args: &serde_json::Map<String, Value>) -> Result<Value, String> {
    let raw_url = args
        .get("url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or("read_url requires a non-empty `url`")?;
    let parsed = url::Url::parse(raw_url).map_err(|_| "Invalid URL".to_owned())?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err("read_url only accepts http or https URLs".into());
    }
    let max_chars = args
        .get("max_chars")
        .and_then(Value::as_u64)
        .unwrap_or(12_000)
        .clamp(1_000, WEB_OUTPUT_LIMIT as u64) as usize;
    let agent = http_agent(CALL_TIMEOUT);
    let mut response = agent
        .get(parsed.as_str())
        .header("Accept", "text/html, text/plain, application/json;q=0.9, */*;q=0.5")
        .call()
        .map_err(|e| transport_error("read_url", &e))?;
    let status = response.status().as_u16();
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    let body = response
        .body_mut()
        .with_config()
        .limit(MAX_READ_BYTES)
        .read_to_string()
        .map_err(|e| transport_error("read_url", &e))?;
    if !(200..300).contains(&status) {
        return Err(status_error("read_url", status, &body));
    }
    let is_html = content_type.contains("html") || body.trim_start().starts_with('<');
    let title = if is_html { page_title(&body) } else { String::new() };
    let title = middle_out_text(&title, 300).0;
    let clean = if is_html {
        readable_html(&body)
    } else {
        body.trim().to_owned()
    };
    let total = clean.chars().count();
    let mut cap = max_chars.min(WEB_OUTPUT_LIMIT);
    loop {
        let (text, omitted) = middle_out_text(&clean, cap);
        let truncated = omitted > 0 || total > cap;
        let value = json!({
            "url": parsed.as_str(),
            "title": title,
            "text": text,
            "truncated": truncated,
            "omitted": omitted,
        });
        let len = value.to_string().chars().count();
        if len <= WEB_OUTPUT_LIMIT || cap <= 1_000 {
            return Ok(value);
        }
        cap = cap.saturating_sub((len - WEB_OUTPUT_LIMIT) + 32).max(1_000);
    }
}

fn resolve_library(
    settings: &Value,
    keyring: &dyn Keyring,
    args: &serde_json::Map<String, Value>,
) -> Result<Value, String> {
    let library_name = args
        .get("libraryName")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or("resolve_library requires `libraryName`")?;
    let query = args
        .get("query")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let mut url = url::Url::parse(&format!("{CONTEXT7_URL}/api/v1/search"))
        .map_err(|e| e.to_string())?;
    {
        let mut pairs = url.query_pairs_mut();
        pairs.append_pair("query", library_name);
        if !query.is_empty() {
            pairs.append_pair("topic", query);
        }
    }
    let agent = http_agent(CALL_TIMEOUT);
    let mut req = agent.get(url.as_str()).header("Accept", "application/json");
    if let Some(key) = context7_key(settings, keyring) {
        req = req.header("Authorization", &format!("Bearer {key}"));
    }
    let mut response = req
        .call()
        .map_err(|e| transport_error("Context7 resolve_library", &e))?;
    let status = response.status().as_u16();
    let text = response
        .body_mut()
        .with_config()
        .limit(MAX_READ_BYTES)
        .read_to_string()
        .map_err(|e| transport_error("Context7 resolve_library", &e))?;
    if !(200..300).contains(&status) {
        return Err(status_error("Context7 resolve_library", status, &text));
    }
    let body: Value = serde_json::from_str(&text)
        .map_err(|_| transport_error("Context7 resolve_library", &"invalid JSON".to_owned()))?;
    let libraries = body
        .get("results")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .take(8)
                .map(|r| {
                    if let Some(o) = r.as_object() {
                        json!({
                            "id": o.get("id").and_then(Value::as_str).unwrap_or(""),
                            "title": o.get("title").and_then(Value::as_str).unwrap_or(""),
                            "description": o.get("description").and_then(Value::as_str).unwrap_or(""),
                            "totalSnippets": o.get("totalSnippets").cloned().unwrap_or(Value::Null),
                            "trustScore": o.get("trustScore").cloned().unwrap_or(Value::Null),
                            "benchmarkScore": o.get("benchmarkScore").cloned().unwrap_or(Value::Null),
                        })
                    } else {
                        r.clone()
                    }
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    Ok(json!({ "libraries": libraries }))
}

fn query_docs(
    settings: &Value,
    keyring: &dyn Keyring,
    args: &serde_json::Map<String, Value>,
) -> Result<Value, String> {
    let library_id = args
        .get("libraryId")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if !library_id.starts_with('/')
        || library_id.len() < 2
        || library_id.contains("..")
        || !library_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '_' | '-'))
    {
        return Err(
            "libraryId must be a Context7 id from resolve_library, such as /vercel/next.js."
                .into(),
        );
    }
    let query = args
        .get("query")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let tokens = args
        .get("tokens")
        .and_then(Value::as_u64)
        .unwrap_or(6_000)
        .clamp(1_000, 20_000);
    let mut url = url::Url::parse(&format!("{CONTEXT7_URL}/api/v1{library_id}"))
        .map_err(|e| e.to_string())?;
    {
        let mut pairs = url.query_pairs_mut();
        pairs.append_pair("type", "txt");
        pairs.append_pair("topic", query);
        pairs.append_pair("tokens", &tokens.to_string());
    }
    let agent = http_agent(CALL_TIMEOUT);
    let mut req = agent.get(url.as_str()).header("Accept", "text/plain");
    if let Some(key) = context7_key(settings, keyring) {
        req = req.header("Authorization", &format!("Bearer {key}"));
    }
    let mut response = req
        .call()
        .map_err(|e| transport_error("Context7 query_docs", &e))?;
    let status = response.status().as_u16();
    let text = response
        .body_mut()
        .with_config()
        .limit(MAX_READ_BYTES)
        .read_to_string()
        .map_err(|e| transport_error("Context7 query_docs", &e))?;
    if !(200..300).contains(&status) {
        return Err(status_error("Context7 query_docs", status, &text));
    }
    let (docs, omitted) = middle_out_text(&text, DOCS_CAP);
    Ok(json!({
        "libraryId": library_id,
        "query": query,
        "docs": docs,
        "truncated": omitted > 0,
        "omitted": omitted,
    }))
}

fn search_code(args: &serde_json::Map<String, Value>) -> Result<Value, String> {
    let query = args
        .get("query")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or("search_code requires a non-empty `query`")?;
    let mut mcp_args = serde_json::Map::new();
    mcp_args.insert("query".into(), json!(query));
    for key in [
        "language",
        "repo",
        "path",
        "useRegexp",
        "matchCase",
        "matchWholeWords",
    ] {
        if let Some(v) = args.get(key)
            && !v.is_null()
        {
            mcp_args.insert(key.into(), v.clone());
        }
    }
    let payload = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": "searchGitHub",
            "arguments": Value::Object(mcp_args),
        }
    });
    let agent = http_agent(CALL_TIMEOUT);
    let mut response = agent
        .post(GREP_URL)
        .header("Content-Type", "application/json")
        .header("Accept", "application/json, text/event-stream")
        .send(payload.to_string())
        .map_err(|e| transport_error("grep.app", &e))?;
    let status = response.status().as_u16();
    let text = response
        .body_mut()
        .with_config()
        .limit(MAX_READ_BYTES)
        .read_to_string()
        .map_err(|e| transport_error("grep.app", &e))?;
    if !(200..300).contains(&status) {
        return Err(status_error("grep.app", status, &text));
    }
    let msg = parse_sse_json(&text)?;
    if let Some(err) = msg.get("error").filter(|v| !v.is_null()) {
        let message = err
            .get("message")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| err.to_string());
        return Err(transport_error("grep.app", &message));
    }
    let result = msg
        .get("result")
        .ok_or_else(|| "The grep.app MCP endpoint answered no result".to_owned())?;
    let raw = mcp_text(result);
    let (results, omitted) = middle_out_text(&raw, SEARCH_RESULT_CAP);
    Ok(json!({
        "query": query,
        "results": results,
        "truncated": omitted > 0,
        "omitted": omitted,
    }))
}

/// Extracts `<title>...</title>` from an HTML document.
pub fn page_title(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let Some(start_tag) = lower.find("<title") else {
        return String::new();
    };
    let Some(gt) = lower[start_tag..].find('>') else {
        return String::new();
    };
    let body_start = start_tag + gt + 1;
    let Some(end_rel) = lower[body_start..].find("</title>") else {
        return String::new();
    };
    let raw = &html[body_start..body_start + end_rel];
    collapse_whitespace(&decode_entities(raw))
}

/// Strips `<script>`, `<style>`, `<noscript>` and HTML tags into readable text.
pub fn readable_html(html: &str) -> String {
    let mut cleaned = html.to_owned();
    for tag in ["script", "style", "noscript"] {
        cleaned = strip_tag_block(&cleaned, tag);
    }
    let mut out = String::with_capacity(cleaned.len());
    let mut in_tag = false;
    for ch in cleaned.chars() {
        match ch {
            '<' => {
                in_tag = true;
                out.push(' ');
            }
            '>' => {
                in_tag = false;
            }
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    collapse_whitespace(&decode_entities(&out))
}

fn strip_tag_block(input: &str, tag: &str) -> String {
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut current = input.to_owned();
    loop {
        let lower = current.to_ascii_lowercase();
        let Some(start) = lower.find(&open) else {
            break;
        };
        let end = lower[start..]
            .find(&close)
            .map(|rel| start + rel + close.len())
            .unwrap_or(current.len());
        current.replace_range(start..end, " ");
    }
    current
}

fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'&'
            && let Some(semi_rel) = s[i..].find(';')
            && semi_rel <= 12
        {
            let entity = &s[i + 1..i + semi_rel];
            let replacement = match entity.to_ascii_lowercase().as_str() {
                "nbsp" => Some(" ".to_owned()),
                "amp" => Some("&".to_owned()),
                "lt" => Some("<".to_owned()),
                "gt" => Some(">".to_owned()),
                "quot" => Some("\"".to_owned()),
                "apos" | "#39" => Some("'".to_owned()),
                other if other.starts_with("#x") => u32::from_str_radix(&other[2..], 16)
                    .ok()
                    .and_then(char::from_u32)
                    .map(|c| c.to_string()),
                other if other.starts_with('#') => other[1..]
                    .parse::<u32>()
                    .ok()
                    .and_then(char::from_u32)
                    .map(|c| c.to_string()),
                _ => None,
            };
            if let Some(rep) = replacement {
                out.push_str(&rep);
                i += semi_rel + 1;
                continue;
            }
        }
        let Some(ch) = s[i..].chars().next() else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn collapse_whitespace(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Parses SSE `data: ...` or plain JSON responses from MCP endpoints.
pub fn parse_sse_json(text: &str) -> Result<Value, String> {
    let data: String = text
        .lines()
        .filter_map(|line| line.strip_prefix("data:"))
        .map(|rest| rest.strip_prefix(' ').unwrap_or(rest))
        .collect::<Vec<_>>()
        .join("\n");
    let candidate = if data.trim().is_empty() { text } else { &data };
    serde_json::from_str(candidate).map_err(|_| {
        format!(
            "The MCP endpoint answered something other than JSON: {}",
            text.chars().take(200).collect::<String>()
        )
    })
}

fn mcp_text(result: &Value) -> String {
    if let Some(parts) = result.get("content").and_then(Value::as_array) {
        let joined = parts
            .iter()
            .filter_map(|p| p.get("text").and_then(Value::as_str))
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
        if !joined.is_empty() {
            return joined;
        }
    }
    result.to_string()
}

