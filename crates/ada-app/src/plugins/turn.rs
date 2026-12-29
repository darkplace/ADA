//! Plugin tools in the turn (phase P4): the enabled plugin's `tools/list` is offered to the model
//! as `plugin__<id>__<tool>`, with the server's `inputSchema` untouched, and a call runs on that
//! plugin's MCP server.
//!
//! Naming (legacy `pluginToolName`, `src/shared/plugins.ts:532-539`): each part keeps ASCII letters,
//! digits, `_` and `-`, every other run becomes one `_`, the ends are trimmed, and the part stops
//! at [`NAME_PART`] characters. The `plugin__` prefix is what keeps a plugin from shadowing a native
//! tool, so the two sets can never collide by construction; two plugins that land on the same name
//! keep the first one in the store's order and the other is reported in
//! [`TurnPlugins::problems`], never silently.
//!
//! Listing: `tools/list` is authoritative (the manifest's `tools` are metadata only), and the only
//! way to have it is a live process, so [`TurnPlugins::collect`] starts every enabled MCP plugin the
//! way the legacy `tools()` does (`ensure`). The supervisor then reuses that process for every call
//! and relaunches a dead one; the cost is one handshake per plugin per app session, paid on the
//! worker thread that runs the turn, never on the UI thread. A plugin that fails to start is left
//! out of the list with the reason, and its manifest tool names are kept as refusals so a call to
//! one answers why instead of `unknown tool`.
//!
//! Permission: the manifest model has no risk field today (`ada_domain::PluginTool`), so every
//! plugin call shows the approval card in every task mode and no task grant covers it; the turn
//! ([`crate::chat`]) owns that gate. A result with `isError` is a tool error with the server's text,
//! and `structuredContent` travels as `result`, with the raw blocks beside it.

use std::collections::{BTreeMap, BTreeSet};

use ada_domain::{PluginId, PluginKind, PluginSurface};
use ada_llm::chat::{FunctionSpec, ToolSpec};
use serde_json::{Value, json};

use super::runtime::{Supervisor, TOOL_TIMEOUT};
use super::store::InstalledPlugin;
use crate::mcp_client::{Tool, ToolResult};

/// Every plugin tool name starts with this; no native tool does.
pub const PREFIX: &str = "plugin__";
/// Characters kept from the plugin id and from the tool name (legacy `slice(0, 40)`).
pub const NAME_PART: usize = 40;

/// Risk level of a plugin tool (`"medium"` for read-only lookup tools, `"high"` otherwise),
/// matching `legacy-local/beta:src/main/orchestrator/permission.ts:35-42`.
pub fn tool_risk(tool_name: &str) -> &'static str {
    if matches!(tool_name, "lookup_hash" | "lookup_ip" | "lookup_domain")
        || tool_name.ends_with("__lookup_hash")
        || tool_name.ends_with("__lookup_ip")
        || tool_name.ends_with("__lookup_domain")
    {
        "medium"
    } else {
        "high"
    }
}

/// The name the model calls for one tool of a plugin: `plugin__<id>__<tool>`, each part sanitized
/// and cut to [`NAME_PART`]. `None` when a part has no usable character (the name would be
/// ambiguous), which leaves the tool out of the turn.
pub fn tool_name(id: &str, tool: &str) -> Option<String> {
    let id = clean(id);
    let tool = clean(tool);
    if id.is_empty() || tool.is_empty() {
        return None;
    }
    Some(format!("{PREFIX}{id}__{tool}"))
}

/// One part of a turn name: ASCII letters, digits, `_` and `-` kept, each run of anything else
/// turned into one `_`, the ends trimmed, then cut to [`NAME_PART`]. The cut happens last, as in
/// the legacy, so a 40-character part is what the model sees.
fn clean(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut gap = false;
    for ch in value.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            if gap && !out.is_empty() {
                out.push('_');
            }
            gap = false;
            out.push(ch);
        } else if !out.is_empty() {
            gap = true;
        }
    }
    out.chars().take(NAME_PART).collect()
}

/// One plugin tool as the turn offers it: the call name, what the server calls it, and the schema
/// exactly as `tools/list` sent it.
#[derive(Debug, Clone)]
pub struct Entry {
    /// The name the model calls, `plugin__<id>__<tool>`.
    pub name: String,
    pub id: PluginId,
    /// The plugin's display name, for the approval card and the description.
    pub plugin: String,
    /// The tool's own name on the server.
    pub tool: String,
    pub description: String,
    /// `inputSchema` untouched: the provider receives what the plugin declared.
    pub parameters: Value,
}

/// The plugin tools one turn offers, the names it refuses and the plugins it left out.
#[derive(Debug, Default)]
pub struct TurnPlugins {
    entries: Vec<Entry>,
    by_name: BTreeMap<String, usize>,
    /// A name this turn knows but cannot call, with the reason the model reads.
    refused: BTreeMap<String, String>,
    /// One line per plugin or tool left out (a failed start, a duplicate name, a bad name).
    pub problems: Vec<String>,
}

/// One enabled plugin as the turn found it: its live `tools/list`, or why it could not be reached.
type Listing = (InstalledPlugin, Result<Vec<Tool>, String>);

impl TurnPlugins {
    /// Every enabled MCP plugin that exposes the orchestrator surface, started if needed. Blocks
    /// for a handshake per plugin that is not running: call it from the turn's worker thread.
    pub fn collect(supervisor: &Supervisor) -> Self {
        let plugins = match supervisor.store().list() {
            Ok(plugins) => plugins,
            Err(error) => {
                return Self {
                    problems: vec![format!("The plugin list could not be read: {error}")],
                    ..Self::default()
                };
            }
        };
        let listing: Vec<Listing> = plugins
            .into_iter()
            .map(|plugin| {
                let tools = Self::reach(supervisor, &plugin);
                (plugin, tools)
            })
            .collect();
        Self::from_listing(&listing)
    }

    /// The `tools/list` of one installed plugin, or the reason it is not offered.
    fn reach(supervisor: &Supervisor, plugin: &InstalledPlugin) -> Result<Vec<Tool>, String> {
        let manifest = &plugin.manifest;
        if !plugin.enabled {
            return Err(format!("plugin {} is disabled", manifest.name));
        }
        if manifest.kind != PluginKind::Mcp {
            return Err(format!(
                "plugin {} is not an MCP plugin, so it has no tools",
                manifest.name
            ));
        }
        if !manifest.surfaces.contains(&PluginSurface::Orchestrator) {
            return Err(format!(
                "plugin {} does not offer its tools to the orchestrator",
                manifest.name
            ));
        }
        match supervisor.start(&plugin.id) {
            Ok(status) => Ok(status.tools),
            Err(error) => Err(format!(
                "plugin {} could not start: {error}",
                manifest.name
            )),
        }
    }

    /// Builds the plan from a listing: no process is touched here, which is what the tests use.
    /// The callable tools are taken first and the refusals after, so a live tool always beats the
    /// metadata name of a plugin that is off.
    pub(super) fn from_listing(listing: &[Listing]) -> Self {
        let mut plan = Self::default();
        let mut offered: BTreeSet<String> = BTreeSet::new();
        for (plugin, tools) in listing {
            let Ok(tools) = tools else { continue };
            let manifest = &plugin.manifest;
            for tool in tools {
                let Some(name) = tool_name(manifest.id.as_str(), &tool.name) else {
                    plan.problems.push(format!(
                        "plugin {} has a tool whose name has no usable characters; it is not offered",
                        manifest.name
                    ));
                    continue;
                };
                if !offered.insert(name.clone()) {
                    plan.problems.push(format!(
                        "{} is already offered by another plugin; {} · {} is not offered",
                        name, manifest.name, tool.name
                    ));
                    continue;
                }
                plan.by_name.insert(name.clone(), plan.entries.len());
                plan.entries.push(Entry {
                    name,
                    id: manifest.id.clone(),
                    plugin: manifest.name.clone(),
                    tool: tool.name.clone(),
                    description: format!(
                        "[{} {}] {}",
                        manifest.name,
                        manifest.version,
                        if tool.description.trim().is_empty() {
                            tool.name.as_str()
                        } else {
                            tool.description.as_str()
                        }
                    ),
                    parameters: tool.input_schema.clone(),
                });
            }
        }
        for (plugin, tools) in listing {
            let Err(reason) = tools else { continue };
            let manifest = &plugin.manifest;
            // The manifest's tool names are metadata, but they are the only names a call can use,
            // so a call to one answers why instead of "unknown tool".
            for tool in &manifest.tools {
                if let Some(name) = tool_name(manifest.id.as_str(), &tool.name)
                    && !offered.contains(&name)
                {
                    plan.refused.entry(name).or_insert_with(|| reason.clone());
                }
            }
            plan.problems.push(reason.clone());
        }
        plan
    }

    /// The tools this turn offers, ready for [`ada_llm::chat::ChatRequest::tools`].
    pub fn specs(&self) -> Vec<ToolSpec> {
        self.entries
            .iter()
            .map(|entry| ToolSpec {
                kind: "function".into(),
                function: FunctionSpec {
                    name: entry.name.clone(),
                    description: entry.description.clone(),
                    parameters: entry.parameters.clone(),
                },
            })
            .collect()
    }

    /// The callable tool with this turn name.
    pub fn entry(&self, name: &str) -> Option<&Entry> {
        self.by_name.get(name).map(|index| &self.entries[*index])
    }

    /// Why this turn name is not callable, when it is one the plan knew about.
    pub fn refusal(&self, name: &str) -> Option<&str> {
        self.refused.get(name).map(String::as_str)
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Runs one plugin tool on its MCP server. `arguments` is the model's JSON text: a value that is
/// not an object never reaches the server (the protocol calls tools with an object). Blocks up to
/// [`TOOL_TIMEOUT`], which is the legacy's half hour.
pub fn call(supervisor: &Supervisor, entry: &Entry, arguments: &str) -> Result<Value, String> {
    let arguments = match serde_json::from_str::<Value>(arguments) {
        Ok(Value::Object(fields)) => Value::Object(fields),
        _ => return Err("Invalid tool arguments: expected the tool's JSON object".into()),
    };
    match supervisor.call(&entry.id, &entry.tool, arguments, TOOL_TIMEOUT) {
        Ok(result) => result_body(&result),
        Err(error) => Err(error.to_string()),
    }
}

/// What the model reads for one finished `tools/call`. `isError` is an error carrying the server's
/// text, never a success; `structuredContent` is `result`, the text blocks are `content` and
/// `text`, as the native tools hand their value back under `result`.
pub(super) fn result_body(result: &ToolResult) -> Result<Value, String> {
    let text = result.text();
    if result.is_error {
        return Err(if text.trim().is_empty() {
            "The plugin tool failed without a message".into()
        } else {
            text
        });
    }
    let mut body = json!({
        "ok": true,
        "result": match &result.structured {
            Some(structured) => structured.clone(),
            None => json!(text),
        },
    });
    if !result.content.is_empty() {
        body["content"] = json!(result.content);
    }
    if result.structured.is_some() {
        body["text"] = json!(text);
    }
    Ok(body)
}
