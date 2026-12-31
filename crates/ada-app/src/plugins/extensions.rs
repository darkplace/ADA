//! Advanced plugin surfaces: `promptPacks` (`.md` + addenda + `custom_prompt`), `beforeHook` /
//! `afterHook` with bounded timeouts, `PluginKind::Provider` (`providerAdapters`) and
//! `PluginSurface::Specialist` (`specialistMounts`) (wave 4, slice 1.4).
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use ada_domain::{
    Goal, GoalFilter, HookEntry, HookEvent, PluginKind, PluginSurface, TargetFilter, TargetKind,
};
use ada_store::Store;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::config::read_config;
use super::store::{InstalledPlugin, PluginStore};
use crate::wave4::cap;

const MAX_PROMPT_BYTES: usize = 20_000;
const MAX_PROMPT_BLOCK_CHARS: usize = 6_000;
const MAX_PROMPT_BLOCKS: usize = 20;
const MAX_HOOK_STDOUT: u64 = 128 * 1024;
const HOOK_POLL: Duration = Duration::from_millis(15);

/// One readable Markdown prompt-pack entry from an enabled plugin.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptPackContent {
    pub plugin_id: String,
    pub plugin_name: String,
    pub file: String,
    pub kind: String,
    pub name: String,
    pub goal: String,
    pub target_kind: String,
    pub text: String,
}

/// One OpenAI-compatible provider contributed by an enabled `PluginKind::Provider` plugin.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderAdapterRow {
    pub plugin_id: String,
    pub plugin_name: String,
    pub id: String,
    pub label: String,
    pub base_url: String,
    pub models: Vec<String>,
}

/// One specialist mount contributed by an enabled MCP plugin with `PluginSurface::Specialist`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpecialistMount {
    pub id: String,
    pub name: String,
    pub dir: PathBuf,
}

/// Reads `rel_path` strictly inside `plugin_dir`, refusing path traversal or symlinks escaping
/// the plugin folder.
fn read_contained_md(plugin_dir: &Path, rel_path: &str) -> Option<String> {
    if rel_path.trim().is_empty() || Path::new(rel_path).is_absolute() {
        return None;
    }
    let root = plugin_dir.canonicalize().ok()?;
    let target = root.join(rel_path).canonicalize().ok()?;
    if !target.starts_with(&root) || !target.is_file() {
        return None;
    }
    let bytes = std::fs::read(&target).ok()?;
    let bounded = &bytes[..bytes.len().min(MAX_PROMPT_BYTES)];
    let text = String::from_utf8_lossy(bounded).trim().to_owned();
    (!text.is_empty()).then_some(text)
}

fn goal_filter_str(filter: GoalFilter) -> &'static str {
    match filter {
        GoalFilter::Any => "any",
        GoalFilter::Goal(g) => g.as_str(),
    }
}

fn target_filter_str(filter: TargetFilter) -> &'static str {
    match filter {
        TargetFilter::Any => "any",
        TargetFilter::Kind(k) => k.as_str(),
    }
}

fn goal_matches(filter: GoalFilter, goal: Goal) -> bool {
    match filter {
        GoalFilter::Any => true,
        GoalFilter::Goal(g) => g == goal,
    }
}

fn target_matches(filter: TargetFilter, target: TargetKind) -> bool {
    match filter {
        TargetFilter::Any => true,
        TargetFilter::Kind(k) => k == target,
    }
}

/// Loads every readable `.md` prompt-pack entry from all enabled plugins.
pub fn load_prompt_packs(store: &PluginStore) -> Vec<PromptPackContent> {
    let Ok(installed) = store.list() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for plugin in installed.into_iter().filter(|p| p.enabled) {
        for entry in &plugin.manifest.prompts {
            let Some(text) = read_contained_md(&plugin.dir, &entry.file) else {
                continue;
            };
            let name = entry
                .name
                .clone()
                .unwrap_or_else(|| entry.file.trim_end_matches(".md").to_owned());
            out.push(PromptPackContent {
                plugin_id: plugin.manifest.id.as_str().to_owned(),
                plugin_name: plugin.manifest.name.clone(),
                file: entry.file.clone(),
                kind: entry.kind.as_str().to_owned(),
                name,
                goal: goal_filter_str(entry.goal).to_owned(),
                target_kind: target_filter_str(entry.target).to_owned(),
                text,
            });
        }
    }
    out
}

/// Whether a prompt-pack entry is one of the optional `sculta-mcp` game-assets packs. Those packs
/// are injected only when the plugin is installed and enabled AND both Sculta and Blender were
/// detected; every other plugin pack keeps its existing behaviour.
fn is_sculta_game_assets_pack(plugin_id: &str, entry: &ada_domain::PromptEntry) -> bool {
    if !plugin_id.eq_ignore_ascii_case("sculta-mcp") {
        return false;
    }
    let haystack = format!(
        "{} {} {}",
        entry.file,
        entry.name.as_deref().unwrap_or(""),
        entry.description.as_deref().unwrap_or("")
    )
    .to_ascii_lowercase();
    ["game", "asset", "sculta", "blender", ".blend"]
        .iter()
        .any(|needle| haystack.contains(needle))
}

/// Builds the orchestrator prompt addenda contributed by enabled plugins:
/// 1. `.md` files from `promptPacks` (respecting `config.disabled_prompts` `"<pluginId>:<file>"`)
/// 2. `manifest.addendum` `.md` matching `target_kind` (`file` / `folder` / `url`)
/// 3. `config.custom_prompt`
/// 4. matching `manifest.prompt_policy` rules
pub fn prompt_blocks(
    plugin_store: &PluginStore,
    db: &Store,
    goal: Goal,
    target_kind: TargetKind,
    env: &crate::prompt_env::PromptEnvironment,
) -> Vec<String> {
    let Ok(installed) = plugin_store.list() else {
        return Vec::new();
    };
    let local_ready = env.runtime.game_assets.local_ready();
    let mut blocks = Vec::new();
    for plugin in installed.into_iter().filter(|p| p.enabled) {
        if !plugin.manifest.surfaces.contains(&PluginSurface::Orchestrator) {
            continue;
        }
        let cfg = read_config(db, &plugin.id).unwrap_or_default();
        let pid = plugin.manifest.id.as_str();
        let pname = &plugin.manifest.name;

        for entry in &plugin.manifest.prompts {
            if !local_ready && is_sculta_game_assets_pack(pid, entry) {
                continue;
            }
            if !goal_matches(entry.goal, goal) || !target_matches(entry.target, target_kind) {
                continue;
            }
            let key = format!("{pid}:{}", entry.file);
            if cfg.disabled_prompts.iter().any(|d| d == &key) {
                continue;
            }
            if let Some(text) = read_contained_md(&plugin.dir, &entry.file) {
                let label = entry
                    .name
                    .as_deref()
                    .unwrap_or_else(|| entry.file.trim_end_matches(".md"));
                blocks.push(format!(
                    "[Plugin {pname} · {label}]\n{}",
                    cap(&text, MAX_PROMPT_BLOCK_CHARS)
                ));
            }
        }

        if let Some(addendum) = &plugin.manifest.addendum {
            let rel = match target_kind {
                TargetKind::Url => addendum.url.as_deref(),
                TargetKind::Folder => addendum.folder.as_deref(),
                _ => addendum.file.as_deref(),
            };
            if let Some(rel) = rel {
                if let Some(text) = read_contained_md(&plugin.dir, rel) {
                    blocks.push(format!(
                        "[Plugin {pname} · addendum]\n{}",
                        cap(&text, MAX_PROMPT_BLOCK_CHARS)
                    ));
                }
            }
        }

        let custom = cfg.custom_prompt.trim();
        if !custom.is_empty() {
            blocks.push(format!(
                "[Plugin {pname} · custom instructions]\n{}",
                cap(custom, MAX_PROMPT_BLOCK_CHARS)
            ));
        }

        if !plugin.manifest.prompt_policy.is_empty() {
            let mut rules = Vec::new();
            for rule in &plugin.manifest.prompt_policy {
                let current = cfg.values.get(&rule.setting).cloned().or_else(|| {
                    plugin
                        .manifest
                        .settings
                        .iter()
                        .find(|s| s.id == rule.setting)
                        .and_then(|s| s.default.as_ref())
                        .and_then(|d| serde_json::to_value(d).ok())
                });
                let expected = serde_json::to_value(&rule.when).ok();
                if current.is_some() && current == expected {
                    rules.push(format!("- {}", rule.text));
                }
            }
            if !rules.is_empty() {
                blocks.push(format!(
                    "[Plugin {pname} · prompt policy]\n{}",
                    rules.join("\n")
                ));
            }
        }
    }
    blocks.truncate(MAX_PROMPT_BLOCKS.saturating_sub(1));
    if !blocks.is_empty() {
        // The host prepends the detected environment block; plugin texts stay byte-for-byte intact.
        let environment = format!(
            "Runtime environment (detected) for plugin prompts:\n{}",
            env.environment_block()
        );
        blocks.insert(0, environment);
    }
    blocks
}

// ---------------------------------------------------------------------------------------------
// Lifecycle hooks (`beforeHook` / `afterHook`) with bounded timeouts
// ---------------------------------------------------------------------------------------------

struct HookOutcome {
    ok: bool,
    json: Option<Value>,
}

/// Resolves a hook command with the shared portable rules: commands with a path separator must
/// canonicalize inside the plugin folder and be a regular command/script file; a bare command
/// name is resolved through the OS PATH (separator, `PATHEXT` on Windows, per-OS executability).
fn resolve_hook_command(plugin_dir: &Path, command: &str) -> Option<PathBuf> {
    let path = std::env::var("PATH").ok();
    super::command::resolve_command_current(command, plugin_dir, path.as_deref())
}

const MAX_OBSERVER_HOOKS: usize = 8;
static OBSERVER_HOOKS: AtomicUsize = AtomicUsize::new(0);

struct ObserverGuard;

impl ObserverGuard {
    fn acquire() -> Option<Self> {
        OBSERVER_HOOKS
            .try_update(Ordering::AcqRel, Ordering::Acquire, |running| {
                (running < MAX_OBSERVER_HOOKS).then_some(running + 1)
            })
            .ok()
            .map(|_| Self)
    }
}

impl Drop for ObserverGuard {
    fn drop(&mut self) {
        OBSERVER_HOOKS.fetch_sub(1, Ordering::AcqRel);
    }
}

fn run_one_hook(plugin: &InstalledPlugin, entry: &HookEntry, payload: &Value) -> HookOutcome {
    let fail = || HookOutcome {
        ok: false,
        json: None,
    };
    let Some(cmd_path) = resolve_hook_command(&plugin.dir, &entry.command) else {
        return fail();
    };
    // The hook script runs with the shell/interpreter its extension needs on this OS and the
    // arguments are quoted per shell (argv for `sh`/native, quoted for `cmd`/PowerShell). No shell
    // or an unsupported script extension fails honestly instead of guessing another interpreter.
    let Some(invocation) = super::command::plan_for_current(&cmd_path, &entry.args) else {
        return fail();
    };
    let data_home = plugin.dir.join("data");
    let tmp = data_home.join("tmp");
    let prepared = std::fs::create_dir_all(&data_home)
        .and_then(|()| std::fs::create_dir_all(&tmp))
        .and_then(|()| crate::platform::fs::set_private_dir_mode(&data_home))
        .and_then(|()| crate::platform::fs::set_private_dir_mode(&tmp));
    if prepared.is_err() {
        return fail();
    }
    let host_path = std::env::var("PATH").unwrap_or_default();
    let mut cmd = super::command::to_command(&invocation);
    cmd.current_dir(&plugin.dir)
        .env_clear()
        .env("PATH", host_path)
        .env("HOME", &data_home)
        .env("TMPDIR", &tmp)
        .env("TEMP", &tmp)
        .env("TMP", &tmp)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    crate::platform::process::set_new_process_group(&mut cmd);
    let Ok(mut child) = cmd.spawn() else {
        return fail();
    };
    let pid = child.id();
    // Writing stdin happens off the timeout loop: a hook that never reads cannot block us past
    // its deadline. Once the group is killed the pipe closes and the writer finishes on its own.
    let payload_bytes = payload.to_string().into_bytes();
    let _writer = child.stdin.take().map(|mut stdin| {
        std::thread::spawn(move || {
            let _ = stdin.write_all(&payload_bytes);
        })
    });
    let (stdout_tx, stdout_rx) = std::sync::mpsc::channel();
    let reader = child.stdout.take().map(|pipe| {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = pipe.take(MAX_HOOK_STDOUT).read_to_end(&mut bytes);
            let _ = stdout_tx.send(String::from_utf8_lossy(&bytes).into_owned());
        })
    });
    let timeout = Duration::from_millis(u64::from(entry.timeout_ms.clamp(100, 60_000)));
    let started = Instant::now();
    let ok = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) if started.elapsed() >= timeout => {
                crate::platform::process::kill_process_group(pid);
                let _ = child.wait();
                break false;
            }
            Ok(None) => std::thread::sleep(HOOK_POLL),
            Err(_) => {
                crate::platform::process::kill_process_group(pid);
                let _ = child.wait();
                break false;
            }
        }
    };
    // Reap any descendant left in the hook's process group.
    crate::platform::process::kill_process_group(pid);
    let _ = child.wait();
    let text = stdout_rx
        .recv_timeout(Duration::from_millis(500))
        .unwrap_or_default();
    drop(reader);
    let parsed = serde_json::from_str::<Value>(text.trim()).ok();
    HookOutcome { ok, json: parsed }
}

fn matching_hooks(store: &PluginStore, event: HookEvent) -> Vec<(InstalledPlugin, HookEntry)> {
    let Ok(installed) = store.list() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for plugin in installed
        .into_iter()
        .filter(|p| p.enabled && p.manifest.kind == PluginKind::Hooks)
    {
        for entry in &plugin.manifest.hooks {
            if entry.event == event {
                out.push((plugin.clone(), entry.clone()));
            }
        }
    }
    out
}

/// Runs all enabled `beforeHook` entries for `event`. Returns `Some(reason)` when a blocking hook
/// fails or vetoes (`{ "allow": false, "reason": "..." }`); observer hooks run asynchronously and
/// never block.
pub fn before_hook(store: &PluginStore, event: HookEvent, payload: &Value) -> Option<String> {
    let mut body = payload.clone();
    if let Some(obj) = body.as_object_mut() {
        obj.insert("event".into(), json!(event.as_str()));
    }
    for (plugin, entry) in matching_hooks(store, event) {
        if !entry.blocking {
            let Some(guard) = ObserverGuard::acquire() else {
                continue;
            };
            let b = body.clone();
            let _ = std::thread::Builder::new()
                .name("plugin-hook-obs".into())
                .spawn(move || {
                    let _guard = guard;
                    let _ = run_one_hook(&plugin, &entry, &b);
                });
            continue;
        }
        let outcome = run_one_hook(&plugin, &entry, &body);
        if !outcome.ok {
            return Some(format!(
                "A {} hook from {} failed or timed out.",
                event.as_str(),
                plugin.manifest.name
            ));
        }
        if let Some(answer) = outcome.json {
            if answer["allow"].as_bool() == Some(false) {
                let reason = answer["reason"]
                    .as_str()
                    .or_else(|| answer["message"].as_str())
                    .map(|s| cap(s.trim(), 2_000))
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| {
                        format!("A {} hook from {} vetoed the step.", event.as_str(), plugin.manifest.name)
                    });
                return Some(reason);
            }
        }
    }
    None
}

/// Runs all enabled `afterHook` entries for `event` with bounded timeouts. Never vetoes.
pub fn after_hook(store: &PluginStore, event: HookEvent, payload: &Value) {
    let hooks = matching_hooks(store, event);
    if hooks.is_empty() {
        return;
    }
    let mut body = payload.clone();
    if let Some(obj) = body.as_object_mut() {
        obj.insert("event".into(), json!(event.as_str()));
    }
    std::thread::scope(|scope| {
        for (plugin, entry) in hooks {
            let Some(guard) = ObserverGuard::acquire() else {
                continue;
            };
            let b = &body;
            scope.spawn(move || {
                let _guard = guard;
                let _ = run_one_hook(&plugin, &entry, b);
            });
        }
    });
}

// ---------------------------------------------------------------------------------------------
// `PluginKind::Provider` (`providerAdapters`) & `PluginSurface::Specialist` (`specialistMounts`)
// ---------------------------------------------------------------------------------------------

/// Collects enabled `PluginKind::Provider` adapters from the plugin store.
pub fn provider_adapters(store: &PluginStore) -> Vec<ProviderAdapterRow> {
    let Ok(installed) = store.list() else {
        return Vec::new();
    };
    installed
        .into_iter()
        .filter(|p| p.enabled && p.manifest.kind == PluginKind::Provider)
        .filter_map(|p| {
            let adapter = p.manifest.provider?;
            let pid = p.manifest.id.as_str().to_owned();
            Some(ProviderAdapterRow {
                id: format!("plugin:{pid}"),
                plugin_id: pid,
                plugin_name: p.manifest.name,
                label: adapter.label,
                base_url: adapter.base_url,
                models: adapter.models,
            })
        })
        .collect()
}

/// Collects enabled MCP plugins that expose `PluginSurface::Specialist`.
pub fn specialist_mounts(store: &PluginStore) -> Vec<SpecialistMount> {
    let Ok(installed) = store.list() else {
        return Vec::new();
    };
    installed
        .into_iter()
        .filter(|p| {
            p.enabled
                && p.manifest.kind == PluginKind::Mcp
                && p.manifest.surfaces.contains(&PluginSurface::Specialist)
        })
        .map(|p| SpecialistMount {
            id: p.manifest.id.as_str().to_owned(),
            name: p.manifest.name,
            dir: p.dir,
        })
        .collect()
}

