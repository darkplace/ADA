//! Local Reversing Boost (`r2`, `r2pm`, `r2ai`, `decai`), chunking, ledger, verification and
//! the 6 `local_*` turn tools (wave 4, slice 1.2).
//!
//! Ported from `legacy-local/beta:src/main/local/{r2,tools,chunk,ledger,verify}.ts`.
//! All endpoints must satisfy `crate::assets::is_local_endpoint` so target binaries never leave
//! the machine.
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ada_llm::chat::{FunctionSpec, ToolSpec};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::assets::is_local_endpoint;
use crate::wave4::{cap, first_line, http, now_ms, run_capture};

const R2_TIMEOUT: Duration = Duration::from_secs(120);
const BOOST_TIMEOUT: Duration = Duration::from_secs(180);
const MODEL_TIMEOUT: Duration = Duration::from_secs(240);
const OUTPUT_CAP: usize = 32 * 1024;
const BOOST_OUTPUT_CAP: usize = 256 * 1024;
const MAX_BLOCKS: usize = 80;
const PLAN_FILE: &str = "plans.json";

pub const LOCAL_BOOST: &str = "local_boost";
pub const LOCAL_CHUNK: &str = "local_chunk";
pub const LOCAL_PLAN: &str = "local_plan";
pub const LOCAL_LEDGER: &str = "local_ledger";
pub const LOCAL_RUN: &str = "local_run";
pub const LOCAL_MERGE: &str = "local_merge";

pub const TOOL_NAMES: [&str; 6] = [
    LOCAL_BOOST,
    LOCAL_PLAN,
    LOCAL_LEDGER,
    LOCAL_CHUNK,
    LOCAL_RUN,
    LOCAL_MERGE,
];

/// The endpoint `decai` expects: no trailing slash and no `/v1` suffix.
pub fn decai_base_url(value: &str) -> String {
    let trimmed = value.trim().trim_end_matches('/');
    if trimmed.to_ascii_lowercase().ends_with("/v1") {
        trimmed[..trimmed.len() - 3].to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// The endpoint an OpenAI-compatible client expects: exactly one `/v1` suffix, with pasted
/// `/chat/completions`, `/completions`, `/models` suffixes and repeated `/v1` segments collapsed.
pub fn openai_base_url(value: &str) -> String {
    let mut trimmed = value.trim().trim_end_matches('/').to_owned();
    if trimmed.is_empty() {
        return String::new();
    }
    loop {
        let lower = trimmed.to_ascii_lowercase();
        let Some(suffix) = ["/chat/completions", "/completions", "/models"]
            .into_iter()
            .find(|suffix| lower.ends_with(suffix))
        else {
            break;
        };
        trimmed.truncate(trimmed.len() - suffix.len());
        while trimmed.ends_with('/') {
            trimmed.pop();
        }
    }
    while trimmed.to_ascii_lowercase().ends_with("/v1/v1") {
        trimmed.truncate(trimmed.len() - 3);
        while trimmed.ends_with('/') {
            trimmed.pop();
        }
    }
    if trimmed.to_ascii_lowercase().ends_with("/v1") {
        trimmed
    } else {
        format!("{trimmed}/v1")
    }
}

/// Lists the models of an OpenAI-compatible endpoint (`GET <base>/models`) as
/// `{ "id": ..., "name": ... }` rows through the unified detector in `models.rs`. No placeholder
/// `Authorization` header is invented.
pub fn list_local_model_rows(base_url: &str) -> Result<Vec<Value>, String> {
    let data = crate::models::fetch_provider_endpoint_models("local", base_url, None)?;
    let mut rows: Vec<Value> = data
        .models
        .into_iter()
        .map(|id| json!({ "id": id, "name": id }))
        .collect();
    rows.truncate(200);
    Ok(rows)
}

/// Lists model ids from a local OpenAI-compatible server (`GET <base>/models`).
pub fn list_local_models(base_url: &str) -> Result<Vec<String>, String> {
    list_local_model_rows(base_url).map(|rows| {
        rows.into_iter()
            .filter_map(|row| row["id"].as_str().map(str::to_owned))
            .collect()
    })
}

// ---------------------------------------------------------------------------------------------
// `ada.local.toolStatus` (`r2`, `r2pm`, `r2ai`, `decai`)
// ---------------------------------------------------------------------------------------------

fn which(cmd: &str) -> Option<String> {
    let (ok, text) = run_capture("which", &[cmd], Duration::from_secs(5)).ok()?;
    if !ok {
        return None;
    }
    let found = first_line(&text);
    (!found.is_empty()).then_some(found)
}

pub(crate) fn installed_r2pm_packages(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| {
            !line.is_empty()
                && !line.eq_ignore_ascii_case("r2pm")
                && line.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
                && line.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
        })
        .map(str::to_owned)
        .collect()
}

/// Checks `r2`, `r2pm`, `r2ai` and `decai` without installing anything.
pub fn tool_status(settings: &Value) -> Value {
    let requested_r2 = settings["localR2Path"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("r2");
    let resolved_r2 = if Path::new(requested_r2).is_absolute() {
        requested_r2.to_owned()
    } else {
        which(requested_r2).unwrap_or_else(|| requested_r2.to_owned())
    };
    let r2_probe = run_capture(requested_r2, &["-v"], Duration::from_secs(10));
    let (r2_ok, r2_ver, r2_detail) = match r2_probe {
        Ok((true, out)) => (true, Some(first_line(&out)), None),
        Ok((false, out)) => (false, None, Some(cap(&first_line(&out), 200))),
        Err(err) => (false, None, Some(cap(&err, 200))),
    };

    let alongside = Path::new(&resolved_r2)
        .parent()
        .map(|p| p.join("r2pm"))
        .filter(|p| p.exists())
        .map(|p| p.to_string_lossy().into_owned());
    let r2pm_path = which("r2pm").or(alongside);
    let (r2pm_ok, r2pm_ver, r2pm_detail, packages) = match r2pm_path.as_deref() {
        Some(path) => {
            let ver = run_capture(path, &["-v"], Duration::from_secs(10));
            let list = run_capture(path, &["-l"], Duration::from_secs(10))
                .ok()
                .map(|(_, text)| installed_r2pm_packages(&text))
                .unwrap_or_default();
            match ver {
                Ok((true, out)) => (true, Some(first_line(&out)), None, list),
                Ok((false, out)) => (false, None, Some(cap(&first_line(&out), 200)), list),
                Err(err) => (false, None, Some(cap(&err, 200)), list),
            }
        }
        None => (false, None, Some("r2pm not found on PATH".into()), Vec::new()),
    };

    let has_r2ai = packages.iter().any(|p| p.eq_ignore_ascii_case("r2ai"));
    let has_decai = packages.iter().any(|p| p.eq_ignore_ascii_case("decai"));

    let entry = |installed: bool, path: Option<String>, version: Option<String>, detail: Option<String>| {
        let mut obj = json!({ "installed": installed });
        if let Some(p) = path.filter(|s| !s.is_empty()) {
            obj["path"] = json!(p);
        }
        if let Some(v) = version.filter(|s| !s.is_empty()) {
            obj["version"] = json!(v);
        }
        if let Some(d) = detail.filter(|s| !s.is_empty()) {
            obj["detail"] = json!(d);
        }
        obj
    };

    json!({
        "tools": {
            "r2": entry(r2_ok, r2_ok.then_some(resolved_r2), r2_ver, r2_detail),
            "r2pm": entry(r2pm_ok, r2pm_ok.then(|| r2pm_path.clone()).flatten(), r2pm_ver, r2pm_detail),
            "r2ai": entry(
                has_r2ai,
                None,
                None,
                (!has_r2ai).then(|| "Install with: r2pm -ci r2ai".to_owned()),
            ),
            "decai": entry(
                has_decai,
                None,
                None,
                (!has_decai).then(|| "Install with: r2pm -ci decai".to_owned()),
            ),
        },
        "commands": {
            "r2": "sudo pacman -S radare2",
            "r2ai": "r2pm -ci r2ai",
            "decai": "r2pm -ci decai",
        }
    })
}

// ---------------------------------------------------------------------------------------------
// Safe position / target validation & r2 invocation
// ---------------------------------------------------------------------------------------------

fn valid_address(s: &str) -> bool {
    let Some(hex) = s.strip_prefix("0x") else { return false };
    !hex.is_empty() && hex.len() <= 16 && hex.chars().all(|c| c.is_ascii_hexdigit())
}

fn valid_symbol(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 200
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '$' | '@' | ':' | '+' | '-'))
}

fn resolve_position(address: Option<&str>, function: Option<&str>) -> Result<String, String> {
    if let Some(addr) = address.filter(|s| !s.is_empty()) {
        if !valid_address(addr) {
            return Err("Address must be a hex value like 0x401000.".into());
        }
        return Ok(addr.to_owned());
    }
    if let Some(sym) = function.filter(|s| !s.is_empty()) {
        if !valid_symbol(sym) {
            return Err("Function name contains invalid characters.".into());
        }
        return Ok(sym.to_owned());
    }
    Ok("entry0".into())
}

fn resolve_target(root: &Path, target: &str) -> Result<(PathBuf, String), String> {
    let rel = target.trim();
    if rel.is_empty() || rel.len() > 1024 {
        return Err("target path is required".into());
    }
    let root_canon = root
        .canonicalize()
        .map_err(|_| "Project folder is unavailable".to_owned())?;
    let candidate = if Path::new(rel).is_absolute() {
        PathBuf::from(rel)
    } else {
        root_canon.join(rel)
    };
    let canon = candidate
        .canonicalize()
        .map_err(|_| format!("Target file does not exist: {rel}"))?;
    if !canon.starts_with(&root_canon) {
        return Err("Target file must be inside the project folder.".into());
    }
    if !canon.is_file() {
        return Err(format!("Target is not a file: {rel}"));
    }
    let display = canon
        .strip_prefix(&root_canon)
        .unwrap_or(&canon)
        .to_string_lossy()
        .into_owned();
    Ok((canon, display))
}

fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for next in chars.by_ref() {
                if next == 'm' {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn clean_decai_output(raw: &str) -> String {
    strip_ansi(raw)
        .lines()
        .filter(|line| {
            let trimmed = line.trim();
            trimmed != "ERROR: You need to install the plugin with r2pm -ci r2ai"
                && !trimmed.starts_with("INFO:")
                && !trimmed.starts_with("WARN:")
        })
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_owned()
}

/// Builds the radare2/decai argument vector for one `local_boost` invocation.
pub fn boost_args(
    base_url: &str,
    model: &str,
    target: &Path,
    address: Option<&str>,
    function: Option<&str>,
    mode: &str,
    query: Option<&str>,
) -> Result<Vec<String>, String> {
    let base = decai_base_url(base_url);
    let model = model.trim();
    if base.is_empty() {
        return Err("Set the local endpoint in Settings first.".into());
    }
    if model.is_empty() {
        return Err("Set the local model in Settings first.".into());
    }
    if !is_local_endpoint(base_url) {
        return Err("The local model endpoint must be localhost or a private address.".into());
    }
    let pos = resolve_position(address, function)?;
    let mut args = vec![
        "-q".into(),
        "-e".into(),
        "scr.color=0".into(),
        "-e".into(),
        "bin.relocs.apply=true".into(),
        "-e".into(),
        "bin.cache=true".into(),
        "-c".into(),
        "aaa".into(),
        "-c".into(),
        format!("s {pos}"),
        "-c".into(),
        "decai -e api=openai".into(),
        "-c".into(),
        format!("decai -e baseurl={base}"),
        "-c".into(),
        format!("decai -e model={model}"),
    ];
    match mode {
        "vulnerabilities" => {
            args.push("-c".into());
            args.push("decai -V".into());
        }
        "ask" => {
            let cleaned: String = query
                .unwrap_or("")
                .chars()
                .map(|c| if matches!(c, '`' | '"' | ';' | '\r' | '\n') { ' ' } else { c })
                .collect();
            let q = cap(cleaned.trim(), 500);
            if q.is_empty() {
                return Err("Provide a question when mode is ask.".into());
            }
            args.push("-c".into());
            args.push(format!("decai -q {q}"));
        }
        _ => {
            args.push("-c".into());
            args.push("decai -d".into());
        }
    }
    args.push(target.to_string_lossy().into_owned());
    Ok(args)
}

// ---------------------------------------------------------------------------------------------
// Chunk, Ledger & Verify
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChunkFinding {
    pub claim: String,
    pub evidence: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChunkResult {
    pub function: String,
    pub address: String,
    pub summary: String,
    pub findings: Vec<ChunkFinding>,
    pub open_questions: Vec<String>,
    pub confidence: f64,
    pub model: String,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LedgerBlock {
    pub id: String,
    pub function: String,
    pub address: String,
    pub size: u64,
    pub callers: Vec<String>,
    pub callees: Vec<String>,
    pub state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<ChunkResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LedgerPlan {
    pub id: String,
    pub target: String,
    pub rel: String,
    pub entry: String,
    pub created_at: i64,
    pub truncated: bool,
    pub blocks: Vec<LedgerBlock>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Ledger {
    pub plans: Vec<LedgerPlan>,
}

fn read_ledger(dir: &Path) -> Ledger {
    std::fs::read_to_string(dir.join(PLAN_FILE))
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

fn write_ledger(dir: &Path, ledger: &Ledger) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create ledger dir: {e}"))?;
    let json = serde_json::to_string_pretty(ledger).map_err(|e| e.to_string())?;
    std::fs::write(dir.join(PLAN_FILE), json).map_err(|e| format!("cannot write ledger: {e}"))
}

fn parse_afl(afl: &str) -> BTreeMap<String, (String, u64)> {
    let mut rows = BTreeMap::new();
    for line in afl.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 4 || !parts[0].starts_with("0x") {
            continue;
        }
        let Ok(size) = parts[1].parse::<u64>() else { continue };
        let name = parts[3..].join(" ");
        let name = name.trim();
        if name.is_empty()
            || name.starts_with("sym.imp.")
            || name.starts_with("reloc.")
            || name.starts_with("entry.fini")
            || name.starts_with("entry.init")
        {
            continue;
        }
        rows.insert(name.to_owned(), (parts[0].to_owned(), size));
    }
    rows
}

fn parse_calls(json_text: &str, known: &BTreeSet<String>) -> HashMap<String, Vec<String>> {
    let mut calls = HashMap::new();
    let Ok(Value::Array(rows)) = serde_json::from_str::<Value>(json_text) else {
        return calls;
    };
    for row in rows {
        let Some(name) = row["name"].as_str() else { continue };
        let mut imports = Vec::new();
        let mut seen = HashSet::new();
        if let Some(list) = row["imports"].as_array() {
            for item in list {
                if let Some(callee) = item.as_str() {
                    if known.contains(callee) && seen.insert(callee.to_owned()) {
                        imports.push(callee.to_owned());
                    }
                }
            }
        }
        calls.insert(name.to_owned(), imports);
    }
    calls
}

fn order_callees_first(
    selected: &BTreeSet<String>,
    calls: &HashMap<String, Vec<String>>,
) -> Vec<String> {
    fn visit(
        name: &str,
        selected: &BTreeSet<String>,
        calls: &HashMap<String, Vec<String>>,
        visited: &mut HashSet<String>,
        order: &mut Vec<String>,
    ) {
        if !selected.contains(name) || !visited.insert(name.to_owned()) {
            return;
        }
        if let Some(callees) = calls.get(name) {
            for callee in callees {
                visit(callee, selected, calls, visited, order);
            }
        }
        order.push(name.to_owned());
    }
    let mut visited = HashSet::new();
    let mut order = Vec::new();
    for name in selected {
        visit(name, selected, calls, &mut visited, &mut order);
    }
    order
}

fn plan_target(
    dir: &Path,
    target: &Path,
    rel: &str,
    entry_req: Option<&str>,
    limit: usize,
    r2_path: &str,
) -> Result<LedgerPlan, String> {
    let r2 = if r2_path.trim().is_empty() { "r2" } else { r2_path.trim() };
    let target_s = target.to_string_lossy().into_owned();
    let (_, afl) = run_capture(
        r2,
        &["-q", "-e", "scr.color=0", "-c", "aaa", "-c", "afl", &target_s],
        R2_TIMEOUT,
    )?;
    let (_, agcj) = run_capture(
        r2,
        &["-q", "-e", "scr.color=0", "-c", "aaa", "-c", "agCj", &target_s],
        R2_TIMEOUT,
    )
    .unwrap_or((false, "[]".into()));

    let functions = parse_afl(&afl);
    if functions.is_empty() {
        return Err("radare2 found no functions to plan in this target.".into());
    }
    let known: BTreeSet<String> = functions.keys().cloned().collect();
    let calls = parse_calls(&agcj, &known);
    let mut callers: HashMap<String, Vec<String>> = HashMap::new();
    for (caller, callees) in &calls {
        for callee in callees {
            callers.entry(callee.clone()).or_default().push(caller.clone());
        }
    }

    let entry = entry_req
        .filter(|e| !e.trim().is_empty() && known.contains(e.trim()))
        .map(|e| e.trim().to_owned())
        .or_else(|| known.contains("main").then(|| "main".to_owned()))
        .or_else(|| known.contains("entry0").then(|| "entry0".to_owned()))
        .unwrap_or_else(|| known.iter().next().cloned().unwrap_or_default());

    let max = limit.clamp(1, MAX_BLOCKS);
    let mut selected = BTreeSet::new();
    let mut queue = std::collections::VecDeque::new();
    queue.push_back(entry.clone());
    while let Some(cur) = queue.pop_front() {
        if selected.len() >= max {
            break;
        }
        if !known.contains(&cur) || !selected.insert(cur.clone()) {
            continue;
        }
        if let Some(callees) = calls.get(&cur) {
            for callee in callees {
                if !selected.contains(callee) {
                    queue.push_back(callee.clone());
                }
            }
        }
    }
    for name in &known {
        if selected.len() >= max {
            break;
        }
        selected.insert(name.clone());
    }

    let ordered = order_callees_first(&selected, &calls);
    let blocks: Vec<LedgerBlock> = ordered
        .into_iter()
        .enumerate()
        .map(|(idx, func)| {
            let (address, size) = functions.get(&func).cloned().unwrap_or_default();
            LedgerBlock {
                id: format!("b{}", idx + 1),
                callers: callers.get(&func).cloned().unwrap_or_default(),
                callees: calls.get(&func).cloned().unwrap_or_default(),
                function: func,
                address,
                size,
                state: "pending".into(),
                result: None,
                error: None,
            }
        })
        .collect();

    let plan = LedgerPlan {
        id: uuid::Uuid::new_v4().to_string(),
        target: target_s.clone(),
        rel: rel.to_owned(),
        entry,
        created_at: now_ms(),
        truncated: functions.len() > blocks.len(),
        blocks,
    };
    let mut ledger = read_ledger(dir);
    ledger.plans.retain(|p| p.target != target_s);
    ledger.plans.insert(0, plan.clone());
    ledger.plans.truncate(8);
    write_ledger(dir, &ledger)?;
    Ok(plan)
}

fn summarize_plan(plan: &LedgerPlan) -> Value {
    let done = plan.blocks.iter().filter(|b| b.state == "done").count();
    let pending = plan.blocks.iter().filter(|b| b.state == "pending").count();
    let failed = plan.blocks.iter().filter(|b| b.state == "failed").count();
    let next: Vec<Value> = plan
        .blocks
        .iter()
        .filter(|b| b.state == "pending")
        .take(6)
        .map(|b| {
            json!({
                "id": b.id,
                "function": b.function,
                "address": b.address,
                "callers": b.callers.len(),
                "callees": b.callees.len(),
            })
        })
        .collect();
    let mut findings = Vec::new();
    let mut open = BTreeSet::new();
    for block in &plan.blocks {
        if let Some(res) = &block.result {
            for f in res.findings.iter().take(20) {
                if findings.len() < 40 {
                    findings.push(json!({
                        "block": block.id,
                        "function": block.function,
                        "claim": cap(&f.claim, 500),
                        "evidence": cap(&f.evidence, 500),
                    }));
                }
            }
            for q in &res.open_questions {
                open.insert(cap(q, 300));
            }
        }
    }
    json!({
        "id": plan.id,
        "target": plan.rel,
        "entry": plan.entry,
        "total": plan.blocks.len(),
        "done": done,
        "pending": pending,
        "failed": failed,
        "truncated": plan.truncated,
        "next": next,
        "findings": findings,
        "openQuestions": open.into_iter().take(20).collect::<Vec<_>>(),
    })
}

fn parse_chunk_reply(text: &str, function: &str, model: &str, elapsed_ms: u64) -> ChunkResult {
    let extracted = text
        .find('{')
        .and_then(|start| text.rfind('}').filter(|&end| end >= start).map(|end| &text[start..=end]));
    if let Some(slice) = extracted {
        if let Ok(raw) = serde_json::from_str::<Value>(slice) {
            let findings = raw["findings"]
                .as_array()
                .map(|rows| {
                    rows.iter()
                        .filter_map(|row| {
                            let claim = row["claim"].as_str()?.trim();
                            if claim.is_empty() {
                                return None;
                            }
                            let evidence = row["evidence"].as_str().unwrap_or("").trim();
                            Some(ChunkFinding {
                                claim: cap(claim, 1000),
                                evidence: cap(evidence, 1000),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            let open_questions = raw["openQuestions"]
                .as_array()
                .map(|rows| {
                    rows.iter()
                        .filter_map(|q| q.as_str().map(str::trim).filter(|s| !s.is_empty()))
                        .map(|s| cap(s, 500))
                        .collect()
                })
                .unwrap_or_default();
            return ChunkResult {
                function: cap(raw["function"].as_str().unwrap_or(function), 200),
                address: cap(raw["address"].as_str().unwrap_or(""), 32),
                summary: cap(raw["summary"].as_str().unwrap_or(""), 4000),
                findings,
                open_questions,
                confidence: raw["confidence"].as_f64().unwrap_or(0.0).clamp(0.0, 1.0),
                model: model.to_owned(),
                elapsed_ms,
            };
        }
    }
    ChunkResult {
        function: function.to_owned(),
        address: String::new(),
        summary: cap(text, 4000),
        findings: Vec::new(),
        open_questions: Vec::new(),
        confidence: 0.0,
        model: model.to_owned(),
        elapsed_ms,
    }
}

fn analyze_chunk(
    base_url: &str,
    api_key: Option<&str>,
    model: &str,
    r2_path: &str,
    context_tokens: u64,
    target: &Path,
    address: Option<&str>,
    function: Option<&str>,
    question: Option<&str>,
) -> Result<ChunkResult, String> {
    if !is_local_endpoint(base_url) {
        return Err("The local model endpoint must be localhost or a private address.".into());
    }
    let base = openai_base_url(base_url);
    if base.is_empty() {
        return Err("Set the local endpoint in Settings first.".into());
    }
    if model.trim().is_empty() {
        return Err("Set the local model in Settings first.".into());
    }
    let pos = resolve_position(address, function)?;
    let r2 = if r2_path.trim().is_empty() { "r2" } else { r2_path.trim() };
    let target_s = target.to_string_lossy().into_owned();
    let (_, raw_pdc) = run_capture(
        r2,
        &[
            "-q",
            "-e",
            "scr.color=0",
            "-e",
            "bin.relocs.apply=true",
            "-e",
            "bin.cache=true",
            "-c",
            "aaa",
            "-c",
            &format!("s {pos}"),
            "-c",
            "pdc",
            &target_s,
        ],
        R2_TIMEOUT,
    )?;
    let raw = cap(&raw_pdc, OUTPUT_CAP);
    let label = function.or(address).unwrap_or("entry0");
    let ctx = context_tokens.max(4096) as usize;
    let max_output = (ctx * 8 / 100).clamp(256, 900);
    let budget = ((ctx.saturating_sub(max_output + 300)) as f64 * 1.7) as usize;
    let source = cap(&raw, budget.clamp(2048, OUTPUT_CAP));
    let mut prompt = vec![
        "You are a local reverse-engineering worker. Read one function from the supplied radare2 pseudo-decompilation.".to_owned(),
        "Return JSON only, with this shape:".to_owned(),
        r#"{"function":"name","address":"0x...","summary":"what it does in one paragraph","findings":[{"claim":"...","evidence":"instruction or address"}],"openQuestions":["..."],"confidence":0.0}"#.to_owned(),
        "Cite the instruction or address behind every claim. Do not invent symbols, strings or behaviour.".to_owned(),
        format!("Function: {label}"),
    ];
    if let Some(q) = question.filter(|s| !s.trim().is_empty()) {
        prompt.push(format!("Question: {}", cap(q.trim(), 500)));
    }
    if source.len() < raw.len() {
        prompt.push("The listing was truncated to fit the model context; say so in openQuestions.".into());
    }
    prompt.push(String::new());
    prompt.push(source);
    let body = json!({
        "model": model.trim(),
        "messages": [
            { "role": "system", "content": "Answer only from the listing. JSON only." },
            { "role": "user", "content": prompt.join("\n") },
        ],
        "max_tokens": max_output,
        "temperature": 0,
        "stream": false,
    });
    let started = Instant::now();
    let url = format!("{base}/chat/completions");
    let mut headers: Vec<(&str, String)> = Vec::new();
    if let Some(key) = api_key.map(str::trim).filter(|key| !key.is_empty()) {
        headers.push(("Authorization", format!("Bearer {key}")));
    }
    let (status, text) = http("POST", &url, &headers, Some(&body), MODEL_TIMEOUT, 4 * 1024 * 1024)?;
    if status == 401 || status == 403 {
        return Err(crate::models::auth_error_message("local", status));
    }
    if !(200..300).contains(&status) {
        return Err(format!("The local server answered HTTP {status}: {}", cap(&text, 300)));
    }
    let parsed: Value = serde_json::from_str(&text)
        .map_err(|_| "The local model did not return valid JSON.".to_owned())?;
    let msg = &parsed["choices"][0]["message"];
    let content = msg["content"]
        .as_str()
        .or_else(|| msg["reasoning_content"].as_str())
        .unwrap_or("")
        .trim();
    if content.is_empty() {
        return Err("The local model returned an empty answer.".into());
    }
    Ok(parse_chunk_reply(content, label, model.trim(), started.elapsed().as_millis() as u64))
}

fn record_chunk(
    dir: &Path,
    target: &str,
    function: Option<&str>,
    address: Option<&str>,
    outcome: Result<&ChunkResult, &str>,
) -> Option<Value> {
    let mut ledger = read_ledger(dir);
    let plan = ledger.plans.iter_mut().find(|p| p.target == target)?;
    let block = plan.blocks.iter_mut().find(|b| {
        function.is_some_and(|f| b.function == f)
            || address.is_some_and(|a| b.address.eq_ignore_ascii_case(a))
    })?;
    match outcome {
        Ok(res) => {
            block.state = "done".into();
            block.result = Some(res.clone());
            block.error = None;
        }
        Err(err) => {
            block.state = "failed".into();
            block.error = Some(cap(err, 1000));
        }
    }
    let block_id = block.id.clone();
    let state = block.state.clone();
    let plan_id = plan.id.clone();
    let remaining = plan.blocks.iter().filter(|b| b.state == "pending").count();
    let _ = write_ledger(dir, &ledger);
    Some(json!({ "planId": plan_id, "blockId": block_id, "state": state, "remaining": remaining }))
}

fn extract_hex_addresses(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    let bytes = text.as_bytes();
    while i + 2 < bytes.len() {
        if bytes[i] == b'0' && (bytes[i + 1] == b'x' || bytes[i + 1] == b'X') {
            let start = i;
            i += 2;
            while i < bytes.len() && bytes[i].is_ascii_hexdigit() && i - start <= 18 {
                i += 1;
            }
            if i > start + 2 {
                out.push(text[start..i].to_ascii_lowercase());
            }
        } else {
            i += 1;
        }
    }
    out
}

fn merge_and_verify(plan: &LedgerPlan, r2_path: &str) -> Value {
    let mut findings = Vec::new();
    let mut unverified = Vec::new();
    let mut low_confidence = Vec::new();
    let mut seen = HashSet::new();
    let mut open = BTreeSet::new();

    for block in &plan.blocks {
        if let Some(res) = &block.result {
            for f in &res.findings {
                let claim = cap(f.claim.trim(), 1000);
                let evidence = cap(f.evidence.trim(), 1000);
                if claim.is_empty() {
                    continue;
                }
                let key = format!("{}::{}", block.function, claim.to_ascii_lowercase());
                if !seen.insert(key) {
                    continue;
                }
                let row = json!({
                    "block": block.id,
                    "function": block.function,
                    "claim": claim,
                    "evidence": evidence,
                    "confidence": res.confidence,
                });
                if evidence.len() < 4 {
                    unverified.push(row.clone());
                }
                if res.confidence < 0.6 {
                    low_confidence.push(row.clone());
                }
                findings.push(row);
            }
            for q in &res.open_questions {
                if !q.trim().is_empty() {
                    open.insert(cap(q.trim(), 300));
                }
            }
        }
    }

    // Best-effort section/function address verification via r2 (never fails merge if r2 is absent).
    let r2 = if r2_path.trim().is_empty() { "r2" } else { r2_path.trim() };
    let sections: Vec<(u64, u64)> = run_capture(
        r2,
        &["-q", "-e", "scr.color=0", "-c", "iSj", &plan.target],
        Duration::from_secs(30),
    )
    .ok()
    .and_then(|(ok, out)| ok.then(|| serde_json::from_str::<Value>(&out).ok()).flatten())
    .and_then(|v| v.as_array().cloned())
    .map(|rows| {
        rows.iter()
            .filter_map(|row| {
                let vaddr = row["vaddr"].as_u64()?;
                let vsize = row["vsize"].as_u64().or_else(|| row["size"].as_u64())?;
                (vsize > 0).then_some((vaddr, vaddr.saturating_add(vsize)))
            })
            .collect()
    })
    .unwrap_or_default();

    let mut valid_count = 0usize;
    let mut invalid_count = 0usize;
    let mut unaddressed_count = 0usize;
    if !sections.is_empty() {
        for f in &findings {
            let addrs = extract_hex_addresses(f["evidence"].as_str().unwrap_or(""));
            if addrs.is_empty() {
                unaddressed_count += 1;
            } else if addrs.iter().all(|a| {
                u64::from_str_radix(a.trim_start_matches("0x"), 16)
                    .ok()
                    .is_some_and(|v| sections.iter().any(|(s, e)| v >= *s && v < *e))
            }) {
                valid_count += 1;
            } else {
                invalid_count += 1;
            }
        }
    }

    let pending = plan.blocks.iter().filter(|b| b.state == "pending").count();
    let failed = plan.blocks.iter().filter(|b| b.state == "failed").count();
    let done = plan.blocks.iter().filter(|b| b.state == "done").count();
    let next: Vec<Value> = plan
        .blocks
        .iter()
        .filter(|b| b.state == "pending")
        .take(8)
        .map(|b| json!({ "id": b.id, "function": b.function }))
        .collect();

    json!({
        "id": plan.id,
        "target": plan.rel,
        "entry": plan.entry,
        "complete": pending == 0 && failed == 0,
        "total": plan.blocks.len(),
        "done": done,
        "pending": pending,
        "failed": failed,
        "findings": findings.into_iter().take(100).collect::<Vec<_>>(),
        "unverified": unverified.into_iter().take(40).collect::<Vec<_>>(),
        "lowConfidence": low_confidence.into_iter().take(40).collect::<Vec<_>>(),
        "openQuestions": open.into_iter().take(30).collect::<Vec<_>>(),
        "next": next,
        "verification": {
            "checked": valid_count + invalid_count + unaddressed_count,
            "valid": valid_count,
            "invalid": invalid_count,
            "unaddressed": unaddressed_count,
        },
    })
}

// ---------------------------------------------------------------------------------------------
// Turn tool registration & dispatch (6 `local_*` tools)
// ---------------------------------------------------------------------------------------------

/// Whether a tool name belongs to the Local Reversing Boost toolset.
pub fn is_local_tool(name: &str) -> bool {
    TOOL_NAMES.contains(&name)
}

/// The 6 `local_*` tool specs, returned only when `settings.localBoostEnabled == true`.
pub fn turn_tools(settings: &Value) -> Vec<ToolSpec> {
    if settings["localBoostEnabled"].as_bool() != Some(true) {
        return Vec::new();
    }
    let spec = |name: &str, description: &str, parameters: Value| ToolSpec {
        kind: "function".into(),
        function: FunctionSpec {
            name: name.into(),
            description: description.into(),
            parameters,
        },
    };
    vec![
        spec(
            LOCAL_BOOST,
            "Run the host's radare2 and decai with the selected local model on one function and return its C decompilation, vulnerability notes or answer. The endpoint stays local.",
            json!({
                "type": "object",
                "properties": {
                    "target": { "type": "string", "minLength": 1, "maxLength": 1024 },
                    "address": { "type": "string", "maxLength": 32 },
                    "function": { "type": "string", "maxLength": 200 },
                    "mode": { "type": "string", "enum": ["decompile", "vulnerabilities", "ask", "auto"] },
                    "query": { "type": "string", "maxLength": 500 }
                },
                "required": ["target"],
                "additionalProperties": false
            }),
        ),
        spec(
            LOCAL_PLAN,
            "Plan a multi-function reversing target as ordered blocks around the chosen entry (callees first) and store the plan in this task's local ledger.",
            json!({
                "type": "object",
                "properties": {
                    "target": { "type": "string", "minLength": 1, "maxLength": 1024 },
                    "entry": { "type": "string", "maxLength": 200 },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 80 }
                },
                "required": ["target"],
                "additionalProperties": false
            }),
        ),
        spec(
            LOCAL_LEDGER,
            "Read the local chunk ledger for this task: block states, the next pending functions, findings with evidence and open questions.",
            json!({
                "type": "object",
                "properties": {
                    "target": { "type": "string", "maxLength": 1024 }
                },
                "additionalProperties": false
            }),
        ),
        spec(
            LOCAL_CHUNK,
            "Analyze one function with the local model as a bounded chunk via radare2 pseudo-decompilation and return a compact JSON finding.",
            json!({
                "type": "object",
                "properties": {
                    "target": { "type": "string", "minLength": 1, "maxLength": 1024 },
                    "address": { "type": "string", "maxLength": 32 },
                    "function": { "type": "string", "maxLength": 200 },
                    "question": { "type": "string", "maxLength": 500 }
                },
                "required": ["target"],
                "additionalProperties": false
            }),
        ),
        spec(
            LOCAL_RUN,
            "Process the next pending blocks of a local plan with the local model, one function per call, and record each result in the ledger.",
            json!({
                "type": "object",
                "properties": {
                    "target": { "type": "string", "minLength": 1, "maxLength": 1024 },
                    "maxBlocks": { "type": "integer", "minimum": 1, "maximum": 4 }
                },
                "required": ["target"],
                "additionalProperties": false
            }),
        ),
        spec(
            LOCAL_MERGE,
            "Merge the local ledger into a compact report with coverage, deduplicated findings, address verification and pending blocks.",
            json!({
                "type": "object",
                "properties": {
                    "target": { "type": "string", "minLength": 1, "maxLength": 1024 }
                },
                "required": ["target"],
                "additionalProperties": false
            }),
        ),
    ]
}

fn local_endpoint(settings: &Value) -> String {
    settings["localEndpoint"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("")
        .to_owned()
}

fn local_r2_path(settings: &Value) -> String {
    settings["localR2Path"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("r2")
        .to_owned()
}

fn local_model(settings: &Value) -> String {
    settings["localModel"].as_str().unwrap_or("").trim().to_owned()
}

/// The local model context used to bound the chunk prompt when no explicit size is configured.
const DEFAULT_CONTEXT_TOKENS: u64 = 4096;

/// Dispatches one of the 6 `local_*` tools during a chat turn. Returns `None` if `name` is not
/// a `local_*` tool.
pub fn invoke_tool(
    settings: &Value,
    project_root: &Path,
    ledger_dir: &Path,
    name: &str,
    arguments: &str,
) -> Option<Result<Value, String>> {
    if !is_local_tool(name) {
        return None;
    }
    if settings["localBoostEnabled"].as_bool() != Some(true) {
        return Some(Err("local boosting is off; enable it in Settings first.".into()));
    }
    let args: Value = if arguments.trim().is_empty() {
        json!({})
    } else {
        match serde_json::from_str(arguments) {
            Ok(v) => v,
            Err(e) => return Some(Err(format!("Invalid tool arguments: {e}"))),
        }
    };
    let endpoint = local_endpoint(settings);
    let api_key = crate::providers::env_configured_key(settings, "local");
    let model = local_model(settings);
    let r2_path = local_r2_path(settings);
    let ctx_tokens = DEFAULT_CONTEXT_TOKENS;

    Some(match name {
        LOCAL_BOOST => {
            let target_arg = args["target"].as_str().unwrap_or("");
            let (abs, rel) = match resolve_target(project_root, target_arg) {
                Ok(v) => v,
                Err(e) => return Some(Err(e)),
            };
            let mode = match args["mode"].as_str().unwrap_or("auto") {
                "vulnerabilities" => "vulnerabilities",
                "ask" => "ask",
                _ => "decompile",
            };
            let cmd_args = match boost_args(
                &endpoint,
                &model,
                &abs,
                args["address"].as_str(),
                args["function"].as_str(),
                mode,
                args["query"].as_str(),
            ) {
                Ok(a) => a,
                Err(e) => return Some(Err(e)),
            };
            let refs: Vec<&str> = cmd_args.iter().map(String::as_str).collect();
            let (ok, raw) = match run_capture(&r2_path, &refs, BOOST_TIMEOUT) {
                Ok(v) => v,
                Err(e) => return Some(Err(e)),
            };
            let cleaned = cap(&clean_decai_output(&raw), BOOST_OUTPUT_CAP);
            Ok(json!({
                "ok": ok,
                "target": rel,
                "mode": mode,
                "model": model,
                "output": cap(&cleaned, 32 * 1024),
            }))
        }
        LOCAL_PLAN => {
            let target_arg = args["target"].as_str().unwrap_or("");
            let (abs, rel) = match resolve_target(project_root, target_arg) {
                Ok(v) => v,
                Err(e) => return Some(Err(e)),
            };
            let limit = args["limit"].as_u64().unwrap_or(24) as usize;
            plan_target(ledger_dir, &abs, &rel, args["entry"].as_str(), limit, &r2_path)
                .map(|plan| summarize_plan(&plan))
        }
        LOCAL_LEDGER => {
            let filter = match args["target"].as_str().filter(|s| !s.trim().is_empty()) {
                Some(t) => match resolve_target(project_root, t) {
                    Ok((abs, _)) => Some(abs.to_string_lossy().into_owned()),
                    Err(e) => return Some(Err(e)),
                },
                None => None,
            };
            let ledger = read_ledger(ledger_dir);
            let plans: Vec<Value> = ledger
                .plans
                .iter()
                .filter(|p| filter.as_deref().is_none_or(|t| p.target == t))
                .map(summarize_plan)
                .collect();
            Ok(json!({ "plans": plans }))
        }
        LOCAL_CHUNK => {
            let target_arg = args["target"].as_str().unwrap_or("");
            let (abs, rel) = match resolve_target(project_root, target_arg) {
                Ok(v) => v,
                Err(e) => return Some(Err(e)),
            };
            let abs_s = abs.to_string_lossy().into_owned();
            let address = args["address"].as_str();
            let function = args["function"].as_str();
            let question = args["question"].as_str();
            match analyze_chunk(
                &endpoint,
                api_key.as_deref(),
                &model,
                &r2_path,
                ctx_tokens,
                &abs,
                address,
                function,
                question,
            ) {
                Ok(result) => {
                    let tracked = record_chunk(
                        ledger_dir,
                        &abs_s,
                        function.or(Some(result.function.as_str())),
                        address.or(Some(result.address.as_str())),
                        Ok(&result),
                    );
                    Ok(json!({
                        "target": rel,
                        "result": result,
                        "ledger": tracked,
                    }))
                }
                Err(err) => {
                    record_chunk(ledger_dir, &abs_s, function, address, Err(&err));
                    Err(err)
                }
            }
        }
        LOCAL_RUN => {
            let target_arg = args["target"].as_str().unwrap_or("");
            let (abs, _) = match resolve_target(project_root, target_arg) {
                Ok(v) => v,
                Err(e) => return Some(Err(e)),
            };
            let abs_s = abs.to_string_lossy().into_owned();
            let max_blocks = args["maxBlocks"].as_u64().unwrap_or(2).clamp(1, 4) as usize;
            let ledger = read_ledger(ledger_dir);
            let Some(plan) = ledger.plans.iter().find(|p| p.target == abs_s).cloned() else {
                return Some(Err("Call local_plan first so there is a plan to work.".into()));
            };
            let pending: Vec<LedgerBlock> = plan
                .blocks
                .iter()
                .filter(|b| b.state == "pending")
                .take(max_blocks)
                .cloned()
                .collect();
            let mut processed = Vec::new();
            for block in &pending {
                match analyze_chunk(
                    &endpoint,
                    api_key.as_deref(),
                    &model,
                    &r2_path,
                    ctx_tokens,
                    &abs,
                    Some(&block.address),
                    Some(&block.function),
                    None,
                ) {
                    Ok(res) => {
                        let tracked = record_chunk(
                            ledger_dir,
                            &abs_s,
                            Some(&block.function),
                            Some(&block.address),
                            Ok(&res),
                        );
                        processed.push(json!({
                            "block": block.id,
                            "function": block.function,
                            "summary": cap(&res.summary, 500),
                            "ledger": tracked,
                        }));
                    }
                    Err(err) => {
                        let tracked = record_chunk(
                            ledger_dir,
                            &abs_s,
                            Some(&block.function),
                            Some(&block.address),
                            Err(&err),
                        );
                        processed.push(json!({
                            "block": block.id,
                            "function": block.function,
                            "error": err,
                            "ledger": tracked,
                        }));
                    }
                }
            }
            let updated = read_ledger(ledger_dir);
            let summary = updated.plans.iter().find(|p| p.target == abs_s).map(summarize_plan);
            Ok(json!({ "processed": processed, "ledger": summary }))
        }
        LOCAL_MERGE => {
            let target_arg = args["target"].as_str().unwrap_or("");
            let (abs, _) = match resolve_target(project_root, target_arg) {
                Ok(v) => v,
                Err(e) => return Some(Err(e)),
            };
            let abs_s = abs.to_string_lossy().into_owned();
            let ledger = read_ledger(ledger_dir);
            let Some(plan) = ledger.plans.iter().find(|p| p.target == abs_s) else {
                return Some(Err("There is no local plan for this target; call local_plan first.".into()));
            };
            Ok(merge_and_verify(plan, &r2_path))
        }
        _ => Err(format!("Unknown local tool {name}")),
    })
}

