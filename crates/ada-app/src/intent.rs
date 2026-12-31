//! The intent box of a new project: `ada.intent.classify`, `ada.starter.refine` and
//! `ada.project.spec` (legacy `src/main/intent.ts`, `src/shared/intent.ts`,
//! `src/main/starter-refine.ts`).
//!
//! Every command runs on its own worker thread (rule 45) and answers with a host event of the
//! same name, correlated by the `requestId` the view posted.
//!
//! `ada.intent.classify` `{ requestId, intent, language?, targetKind?, engines? }` asks TypeSafe/Jev
//! five typed questions in one call (`goal`, `artifact`, `source`, `outcome`, `deliverable`) through
//! [`crate::jev::ask_json`], so the provider order, keys and timeouts are the ones of
//! `integrations.jev.test`. The facets resolve the goal deterministically ([`resolve_intent_goal`]),
//! [`intent_confidence`] says how far the result can be trusted and [`intent_candidates`] ranks the
//! three most likely goals, each with an editable starter request in the app's language. Event:
//!
//! ```json
//! { "requestId": "…", "suggestion": { "resolved": "reimplement", "confident": true,
//!   "facets": { "artifact": "firmware", "source": "unavailable", "outcome": "new-behaviour",
//!               "deliverable": "working-build" },
//!   "candidates": [{ "goal": "reimplement", "confidence": 0.9, "prompt": "Goal: …" }] } }
//! { "requestId": "…", "error": "Describe what you want to do first." }
//! ```
//!
//! `ada.starter.refine` `{ requestId, prompt, language }` rewrites a starter request with the
//! orchestrator model chosen in Settings (`provider`, `model`, `baseUrl`, the provider's keyring
//! slot; a local endpoint needs no key): `POST <base>/chat/completions`, `temperature: 0.3`,
//! `max_tokens: 2400`, 120 s timeout. Event: `{ requestId, text }` (cut at 3900 characters) or
//! `{ requestId, error }`.
//!
//! `ada.project.spec` `{ requestId, projectId, brief?, overwrite?, language? }` asks the same
//! configured model for one strict JSON object
//! `{"specMarkdown","adrTitle","adrDecision","adrMarkdown","tasks":[…]}` and writes
//! `<project>/docs/spec.md` and the next `<project>/docs/adr/NNNN-<slug>.md`. An existing
//! `docs/spec.md` is never replaced unless `overwrite:true`; then the answer is the error
//! `{ code: "exists", specPath }`. Local reasoning models are tolerated: an empty
//! `message.content` accepts a valid five-key answer from `reasoning_content`, `reasoning` or
//! `thinking`, else one retry disables reasoning on local endpoints and doubles the budget when
//! `finish_reason` is `length`. Empty content (with `finish_reason`) and invalid JSON stay distinct
//! errors. Event:
//! `{ requestId, ok: true, specPath, adrPath, specAbsolute, adrAbsolute, tasks, overwritten }`
//! or `{ requestId, error, code?, specPath? }`. Validation or model failures write nothing.
//!
//! The starter text of the 14 interface languages and the goal names live in
//! `intent_starter.json`; every language carries the full key set (a key missing anywhere falls
//! back to English, as the legacy does).
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use ada_domain::{Project, ProjectId};
use ada_store::{Keyring, KeyringError, Store};
use serde_json::{Map, Value, json};

pub const CLASSIFY: &str = "ada.intent.classify";
pub const REFINE: &str = "ada.starter.refine";
pub const SPEC: &str = "ada.project.spec";
/// Every post this module answers.
pub const COMMANDS: [&str; 3] = [CLASSIFY, REFINE, SPEC];

/// How a worker thread hands a host event back to the shell.
pub type Emit = Arc<dyn Fn(&'static str, Value) + Send + Sync>;

/// The resolved goal needs at least this probability from the facet evidence to be preselected.
pub const INTENT_CONFIDENCE: f64 = 0.5;
/// The longest description sent to the model (legacy `INTENT_MAX`).
pub const INTENT_MAX: usize = 2000;
/// The longest refined request returned.
pub const REFINE_MAX: usize = 3900;
/// How long the refinement may take (legacy `AbortSignal.timeout(120_000)`).
pub const REFINE_TIMEOUT: Duration = Duration::from_secs(120);
/// The most characters of a starter request the refinement accepts.
const REFINE_INPUT_MAX: usize = 32_768;
/// How long the Spec/ADR generation may take.
pub const SPEC_TIMEOUT: Duration = Duration::from_secs(180);
/// The initial completion budget for one Spec/ADR answer.
pub const SPEC_MAX_TOKENS: u32 = 6000;
/// The highest completion budget the single retry may send when `finish_reason` is `length`.
pub const SPEC_RETRY_MAX_TOKENS_CAP: u32 = 12_000;
/// Alternate fields local reasoning models may place the answer in.
const SPEC_REASONING_FIELDS: [&str; 3] = ["reasoning_content", "reasoning", "thinking"];
/// The most bytes a generated `docs/spec.md` may have.
pub const SPEC_MAX: usize = 100 * 1024;
/// The most bytes a generated ADR may have.
pub const ADR_MAX: usize = 60 * 1024;
/// The most initial tasks the model may suggest.
pub const TASKS_MAX: usize = 12;
/// The most characters of each suggested task.
pub const TASK_TEXT_MAX: usize = 200;
/// The slug used when a title has no usable ASCII characters.
pub const SLUG_FALLBACK: &str = "arquitectura";
/// The longest combined brief sent for automatic Spec generation (project brief + task request).
pub const AUTO_BRIEF_MAX: usize = 32_768;

pub const GOALS: [&str; 12] = [
    "understand",
    "compare",
    "extract",
    "reimplement",
    "create",
    "recomp",
    "port",
    "integrate",
    "debug",
    "unlock",
    "malware",
    "security",
];
pub const ARTIFACTS: [&str; 7] = [
    "firmware", "binary", "source", "app", "protocol", "document", "unknown",
];
pub const SOURCES: [&str; 3] = ["available", "unavailable", "unknown"];
pub const OUTCOMES: [&str; 11] = [
    "new-behaviour",
    "same-on-other-platform",
    "integrate",
    "document",
    "compare",
    "extract",
    "create",
    "fix",
    "analyze",
    "security",
    "remove-restriction",
];
pub const DELIVERABLES: [&str; 7] = [
    "working-build",
    "source-code",
    "report",
    "patch",
    "adapter",
    "test-vectors",
    "unknown",
];

const GOAL_INSTRUCTIONS: [&str; 15] = [
    "Choose the goal that names the final work, not a preparation step such as extracting a file, dumping firmware or listing symbols. For a complex creation request, identify the concrete outcome, the included scope and the first verifiable deliverable.",
    "understand: only when the deliverable is an explanation or a map of how it works.",
    "reimplement: new code or new firmware that behaves like the target or extends it; for example, extracting a remote control's firmware and making the remote universal.",
    "recomp: the target is a binary or firmware with no source, and it must run on another platform, runtime or instruction set.",
    "port: source code exists and must move to another CPU architecture or operating system.",
    "integrate: the user's own application, script or service must call the target or speak its formats and protocol. Choose this only when the user mentions their own code or app.",
    "compare: two versions or builds must be lined up and their differences explained.",
    "extract: the files, assets, firmware, tables or embedded formats must be pulled out as usable files.",
    "create: the user wants something new from a request, with no existing target to copy; capture its concrete user flow, constraints and verifiable acceptance criteria.",
    "security: the target's attack surface and weaknesses must be reviewed.",
    "debug: a specific failure or wrong behaviour must be explained and fixed.",
    "malware: the target is a malicious sample to analyze statically.",
    "unlock: telemetry, bloatware, remote or anti-tamper restrictions must be removed from a private copy for personal use.",
    "Never choose integrate merely because a device, protocol or file format is mentioned. If the user wants to extract firmware and change what the device does, choose reimplement.",
    "When the text is ambiguous, prefer the goal that matches the stated final result over the goal that matches the artifact; do not turn a creation request into a study of an artifact that does not exist.",
];

const GOAL_OPTIONS: [(&str, &str); 12] = [
    ("understand", "map how the target is built, what it does, and how its parts and the outside world communicate"),
    ("compare", "compare two versions or builds of the target and explain what changed and what it means"),
    ("extract", "extract the files, assets, firmware, tables or formats inside the target and convert them to usable files"),
    ("create", "create a new app, game or website from the user's request, with no existing target to study"),
    ("reimplement", "write new code or firmware that behaves like the target or extends it, from recovered evidence"),
    ("recomp", "rebuild or statically translate a binary or firmware so it runs on another platform, runtime or instruction set"),
    ("port", "move existing source code to another CPU architecture or operating system, resolving ABI, build and syscall differences"),
    ("integrate", "make the user's own application, script or service call the target or speak its formats and protocol"),
    ("debug", "find why the target behaves as it does in a specific failing case, with evidence and a fix"),
    ("malware", "analyze a malicious sample statically: capabilities, persistence, files and TCP/UDP endpoints"),
    ("unlock", "remove telemetry, bloatware, remote or anti-tamper restrictions from a private copy, without distributing it"),
    ("security", "review the target's attack surface and weaknesses and propose concrete fixes"),
];

const ARTIFACT_OPTIONS: [(&str, &str); 7] = [
    ("firmware", "a firmware image extracted from a device or chip"),
    ("binary", "a compiled binary without source code"),
    ("source", "source code or a repository"),
    ("app", "an installed application, mobile app or service"),
    ("protocol", "a protocol, message flow or network interface"),
    ("document", "documentation, specifications or notes"),
    ("unknown", "the artifact is not clear yet"),
];

const SOURCE_OPTIONS: [(&str, &str); 3] = [
    ("available", "source code is available"),
    ("unavailable", "only a binary or firmware image is available; there is no source"),
    ("unknown", "the description does not say whether source code is available"),
];

const OUTCOME_OPTIONS: [(&str, &str); 11] = [
    ("new-behaviour", "build new behaviour, extend the target or make a new version that does more (for example, turn a remote into a universal remote)"),
    ("same-on-other-platform", "run the same target on a different board, console, operating system or instruction set"),
    ("integrate", "make the user's own application, script or service call the target or speak its protocol"),
    ("document", "produce an explanation, map or report of how it works"),
    ("fix", "find and fix a specific failure or wrong behaviour"),
    ("analyze", "analyze a malicious sample"),
    ("compare", "compare two versions or builds of the target and explain what changed"),
    ("extract", "pull the files, assets, firmware, tables or embedded formats out of the target"),
    ("create", "create something new from a request, with no existing target to copy"),
    ("security", "review the target's attack surface and weaknesses"),
    ("remove-restriction", "remove telemetry, bloatware, remote or anti-tamper restrictions for private use"),
];

const DELIVERABLE_OPTIONS: [(&str, &str); 7] = [
    ("working-build", "a build or firmware that runs and can be tested"),
    ("source-code", "new source code with tests"),
    ("report", "a written report or map with evidence"),
    ("patch", "a patch that can be applied and verified"),
    ("adapter", "an adapter, binding or integration with tests"),
    ("test-vectors", "test vectors that prove the behaviour"),
    ("unknown", "the expected deliverable is not clear yet"),
];

/// The interface languages (legacy `LANGUAGES`): the code and the label the refinement names.
const LANGUAGES: [(&str, &str); 14] = [
    ("en", "English"),
    ("es", "Español"),
    ("ca", "Català"),
    ("fr", "Français"),
    ("pt", "Português"),
    ("de", "Deutsch"),
    ("it", "Italiano"),
    ("zh", "中文"),
    ("ja", "日本語"),
    ("ko", "한국어"),
    ("ar", "العربية"),
    ("uk", "Українська"),
    ("ru", "Русский"),
    ("hi", "हिन्दी"),
];

// ---------------------------------------------------------------------------------------------
// The deterministic bridge from the facets to a goal (legacy `src/shared/intent.ts`).
// ---------------------------------------------------------------------------------------------

/// The goal the facets resolved to; Jev's own goal answer is evidence, not the only vote.
pub fn resolve_intent_goal(
    outcome: &str,
    source: &str,
    probabilities: &HashMap<String, f64>,
) -> &'static str {
    let p = |goal: &str| probabilities.get(goal).copied().unwrap_or(0.0);
    match outcome {
        "new-behaviour" => "reimplement",
        "same-on-other-platform" => match source {
            "available" => "port",
            "unavailable" => "recomp",
            _ if p("port") >= p("recomp") => "port",
            _ => "recomp",
        },
        "integrate" => "integrate",
        "document" => "understand",
        "compare" => "compare",
        "extract" => "extract",
        "create" => "create",
        "security" => "security",
        "fix" => "debug",
        "analyze" => "malware",
        _ => "unlock",
    }
}

/// What [`intent_confidence`] weighs.
pub struct ConfidenceInput<'a> {
    pub resolved: &'a str,
    pub goal_choice: &'a str,
    pub goal_probabilities: &'a HashMap<String, f64>,
    pub outcome: &'a str,
    pub outcome_probabilities: &'a HashMap<String, f64>,
    pub source: &'a str,
    pub source_probabilities: &'a HashMap<String, f64>,
}

/// How much the resolved goal can be trusted. When Jev's own goal agrees, the stronger of the two
/// probabilities is used; when the facets disagree with it, the facet answer keeps most of its
/// weight. A change of platform also needs the source question to be clear.
pub fn intent_confidence(input: &ConfidenceInput<'_>) -> f64 {
    let facet = input.outcome_probabilities.get(input.outcome).copied().unwrap_or(0.0);
    let goal = input.goal_probabilities.get(input.resolved).copied().unwrap_or(0.0);
    let mut confidence = if input.goal_choice == input.resolved {
        facet.max(goal)
    } else {
        (facet * 0.8).max(goal)
    };
    if input.outcome == "same-on-other-platform" {
        confidence = confidence.min(input.source_probabilities.get(input.source).copied().unwrap_or(0.0));
    }
    confidence.clamp(0.0, 1.0)
}

/// The four facets Jev extracts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facets {
    pub artifact: String,
    pub source: String,
    pub outcome: String,
    pub deliverable: String,
}

impl Facets {
    fn to_json(&self) -> Value {
        json!({
            "artifact": self.artifact,
            "source": self.source,
            "outcome": self.outcome,
            "deliverable": self.deliverable,
        })
    }
}

/// One suggested goal with its starter request.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub goal: &'static str,
    pub confidence: f64,
    pub prompt: String,
}

/// What [`intent_candidates`] ranks.
pub struct CandidatesInput<'a> {
    pub intent: &'a str,
    pub resolved: &'a str,
    pub resolved_confidence: f64,
    pub probabilities: &'a HashMap<String, f64>,
    pub facets: &'a Facets,
    pub language: &'a str,
    pub tools: &'a [String],
    pub env: &'a crate::prompt_env::PromptEnvironment,
}

/// The three most likely goals, the resolved one first, each with a starter request.
pub fn intent_candidates(input: &CandidatesInput<'_>) -> Vec<Candidate> {
    let mut candidates: Vec<Candidate> = GOALS
        .iter()
        .map(|&goal| Candidate {
            goal,
            confidence: if goal == input.resolved {
                input.resolved_confidence
            } else {
                input.probabilities.get(goal).copied().unwrap_or(0.0)
            },
            prompt: starter_prompt_from_env(goal, input.intent, input.language, input.facets, input.env),
        })
        .collect();
    let Some(at) = candidates.iter().position(|c| c.goal == input.resolved) else {
        candidates.truncate(3);
        return candidates;
    };
    let first = candidates.remove(at);
    // The sort is stable and `GOALS` order is the tie break, as the legacy's index lookup is.
    candidates.sort_by(|a, b| b.confidence.total_cmp(&a.confidence));
    candidates.insert(0, first);
    candidates.truncate(3);
    candidates
}

fn dictionaries() -> &'static Value {
    static DICTS: OnceLock<Value> = OnceLock::new();
    DICTS.get_or_init(|| {
        serde_json::from_str(include_str!("intent_starter.json")).unwrap_or(Value::Null)
    })
}

fn language_code(language: &str) -> &'static str {
    LANGUAGES
        .iter()
        .find(|(code, _)| *code == language)
        .map_or("en", |(code, _)| *code)
}

/// A translated line of a starter request, English when the language lacks the key, the key
/// itself when English lacks it too (legacy `starterText`).
fn starter_text(language: &str, key: &str, vars: &[(&str, &str)]) -> String {
    let starter = &dictionaries()["starter"];
    let text = starter[language_code(language)][key]
        .as_str()
        .or_else(|| starter["en"][key].as_str())
        .unwrap_or(key);
    let mut out = text.to_owned();
    for (name, value) in vars {
        out = out.replace(&format!("{{{name}}}"), value);
    }
    out
}

/// The goal's short name in the language (legacy `translate(language, "goal.<goal>")`).
fn goal_name(language: &str, goal: &str) -> String {
    let goals = &dictionaries()["goals"];
    goals[language_code(language)][goal]
        .as_str()
        .or_else(|| goals["en"][goal].as_str())
        .unwrap_or(goal)
        .to_owned()
}

fn lines(text: String) -> Vec<String> {
    text.split('\n')
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

/// A first task request shaped by the goal and the facets, in the app's language, using the
/// detected environment and tools (not engine names passed by the client).
pub fn starter_prompt(
    goal: &str,
    intent: &str,
    language: &str,
    facets: &Facets,
    env: &crate::prompt_env::PromptEnvironment,
) -> String {
    starter_prompt_from_env(goal, intent, language, facets, env)
}

fn starter_prompt_from_env(
    goal: &str,
    intent: &str,
    language: &str,
    facets: &Facets,
    env: &crate::prompt_env::PromptEnvironment,
) -> String {
    let collapsed = intent.split_whitespace().collect::<Vec<_>>().join(" ");
    let subject: String = collapsed.chars().take(800).collect();
    let subject = if subject.is_empty() {
        starter_text(language, "starter.subject.none", &[])
    } else {
        subject
    };
    let goal_label = goal_name(language, goal);
    let artifact = starter_text(language, &format!("starter.artifact.{}", facets.artifact), &[]);
    let source = starter_text(language, &format!("starter.source.{}", facets.source), &[]);
    let plan = lines(starter_text(language, &format!("starter.plan.{goal}"), &[]));
    let firmware = match facets.artifact.as_str() {
        "firmware" => lines(starter_text(language, "starter.firmware.plan", &[])),
        _ => Vec::new(),
    };
    let requirements: Vec<String> = plan
        .into_iter()
        .chain(firmware)
        .enumerate()
        .map(|(index, line)| format!("{}. {line}", index + 1))
        .collect();
    let deliverables = lines(starter_text(language, &format!("starter.deliver.{goal}"), &[]));
    let acceptance = starter_text(language, &format!("starter.accept.{goal}"), &[]);
    let mut constraints = vec![starter_text(language, "starter.constraints.note", &[])];
    if facets.artifact == "binary" {
        constraints.push(starter_text(language, "starter.binary.safety", &[]));
    }
    let detected_tools = crate::prompt_env::detected_tool_names(&env.runtime.tools);
    let tools: Vec<&str> = detected_tools
        .iter()
        .map(|tool| tool.trim())
        .filter(|tool| !tool.is_empty())
        .take(12)
        .collect();
    let tools_line = if tools.is_empty() {
        starter_text(language, "starter.tools.none", &[])
    } else {
        tools.join(", ")
    };
    let environment_line = format!(
        "OS {}; shell {}; sandbox {}; tools: {}",
        env.runtime.os_label,
        env.shell_label(),
        crate::prompt_env::sandbox_text(env),
        if tools.is_empty() {
            starter_text(language, "starter.tools.none", &[])
        } else {
            tools.join(", ")
        }
    );
    let mut out = vec![
        starter_text(language, "starter.goal", &[("goal", &goal_label)]),
        starter_text(language, "starter.request", &[("intent", &subject)]),
        starter_text(language, "starter.context", &[("artifact", &artifact), ("source", &source)]),
        starter_text(language, "starter.environment", &[("environment", &environment_line)]),
        String::new(),
        starter_text(language, "starter.scope", &[]),
        format!("- {}", starter_text(language, "starter.scope.included", &[])),
        format!("- {}", starter_text(language, "starter.scope.excluded", &[])),
        String::new(),
        starter_text(language, "starter.requirements", &[]),
    ];
    out.extend(requirements);
    out.push(String::new());
    out.push(starter_text(language, "starter.acceptance", &[]));
    out.push(format!("- {acceptance}"));
    out.push(format!("- {}", starter_text(language, "starter.acceptance.note", &[])));
    out.push(String::new());
    out.push(starter_text(language, "starter.evidence", &[]));
    out.push(String::new());
    out.push(starter_text(language, "starter.deliverables", &[]));
    out.extend(deliverables.into_iter().map(|line| format!("- {line}")));
    out.push(String::new());
    out.push(starter_text(language, "starter.constraints", &[]));
    out.extend(constraints.into_iter().map(|line| format!("- {line}")));
    out.push(String::new());
    out.push(starter_text(language, "starter.unknowns", &[]));
    out.push(String::new());
    out.push(starter_text(language, "starter.spec_adr", &[]));
    out.push(String::new());
    out.push(starter_text(language, "starter.tools", &[("tools", &tools_line)]));
    out.join("\n")
}

// ---------------------------------------------------------------------------------------------
// `ada.intent.classify`
// ---------------------------------------------------------------------------------------------

fn question(instructions: &str, options: &[(&str, String)]) -> Value {
    let criteria: Map<String, Value> = options
        .iter()
        .map(|(name, text)| ((*name).to_owned(), json!(text)))
        .collect();
    json!({ "type": "choice", "instructions": instructions, "criteria": criteria })
}

fn plain(options: &[(&'static str, &'static str)]) -> Vec<(&'static str, String)> {
    options.iter().map(|(name, text)| (*name, (*text).to_owned())).collect()
}

/// The request body of the five questions (legacy `classifyIntent` through `jevAsk`).
pub fn classify_body(
    intent: &str,
    target_kind: Option<&str>,
    engines: &[String],
    env: &crate::prompt_env::PromptEnvironment,
) -> Value {
    let mut state = Map::new();
    state.insert("intent".into(), json!(intent));
    state.insert("environment".into(), json!(env.environment_block()));
    if let Some(kind) = target_kind.filter(|kind| !kind.is_empty()) {
        state.insert("targetKind".into(), json!(kind));
    }
    if !engines.is_empty() {
        let engines: Vec<&String> = engines.iter().take(10).collect();
        state.insert("engines".into(), json!(engines));
    }
    let goals: Vec<(&str, String)> = GOAL_OPTIONS
        .iter()
        .map(|(goal, text)| (*goal, format!("{goal}: {text}")))
        .collect();
    json!({
        "state": state,
        "questions": {
            "goal": question(&GOAL_INSTRUCTIONS.join("\n"), &goals),
            "artifact": question(
                "What is the target the user will work on? Choose the closest artifact, not the final deliverable; for a new creation with nothing existing to study, choose app or unknown as appropriate.",
                &plain(&ARTIFACT_OPTIONS),
            ),
            "source": question(
                "Does the user have source code for the target, or only a binary or firmware image? For a new creation from a request, there is no existing source: choose unknown unless the text clearly says otherwise. Choose unknown when the text does not say.",
                &plain(&SOURCE_OPTIONS),
            ),
            "outcome": question(
                "What final result does the user want? Choose the outcome, not a preparation step, and read the request as a concrete outcome and first deliverable. Extracting firmware to change what a device does is new behaviour; running the same code on another board is same-on-other-platform; making the user's own app talk to it is integrate; a new app, game or tool from a request is create.",
                &plain(&OUTCOME_OPTIONS),
            ),
            "deliverable": question(
                "What should the first task deliver? Choose the closest concrete, verifiable deliverable and the evidence it should produce.",
                &plain(&DELIVERABLE_OPTIONS),
            ),
        },
    })
}

/// One typed choice with the probability of every option.
#[derive(Debug, Clone, PartialEq)]
struct Choice {
    choice: String,
    probabilities: HashMap<String, f64>,
}

/// Validates one question's answer the way the legacy `jevAsk` does.
fn read_choice(answers: &Map<String, Value>, name: &str, options: &[&str]) -> Result<Choice, String> {
    let answer = answers
        .get(name)
        .and_then(Value::as_object)
        .filter(|answer| answer.get("type").and_then(Value::as_str) == Some("choice"))
        .ok_or_else(|| format!("TypeSafe returned no usable choice for {name}."))?;
    let choice = answer
        .get("choice")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("TypeSafe returned no usable choice for {name}."))?;
    let raw = answer
        .get("probabilities")
        .and_then(Value::as_object)
        .ok_or_else(|| format!("TypeSafe returned no usable choice for {name}."))?;
    let mut probabilities = HashMap::new();
    for option in options {
        let p = raw.get(*option).and_then(Value::as_f64);
        match p {
            Some(p) if p.is_finite() && (0.0..=1.0).contains(&p) => {
                probabilities.insert((*option).to_owned(), p);
            }
            _ => return Err("TypeSafe returned an invalid probability.".into()),
        }
    }
    if !options.contains(&choice) {
        return Err("TypeSafe chose an option it was not given.".into());
    }
    Ok(Choice { choice: choice.to_owned(), probabilities })
}

fn pick(choice: &Choice, allowed: &[&str], name: &str) -> Result<String, String> {
    if allowed.contains(&choice.choice.as_str()) {
        Ok(choice.choice.clone())
    } else {
        // `main.error.jevUnknown`
        Err(format!("Jev chose an unknown {name}."))
    }
}

/// The suggestion the five answers resolve to.
fn suggestion(
    intent: &str,
    language: &str,
    engines: &[String],
    data: &Value,
    env: &crate::prompt_env::PromptEnvironment,
) -> Result<Value, String> {
    let answers = data
        .get("answers")
        .and_then(Value::as_object)
        .ok_or("TypeSafe returned no usable choices.")?;
    let goal = read_choice(answers, "goal", &GOALS)?;
    let artifact = read_choice(answers, "artifact", &ARTIFACTS)?;
    let source = read_choice(answers, "source", &SOURCES)?;
    let outcome = read_choice(answers, "outcome", &OUTCOMES)?;
    let deliverable = read_choice(answers, "deliverable", &DELIVERABLES)?;
    let facets = Facets {
        artifact: pick(&artifact, &ARTIFACTS, "artifact")?,
        source: pick(&source, &SOURCES, "source")?,
        outcome: pick(&outcome, &OUTCOMES, "outcome")?,
        deliverable: pick(&deliverable, &DELIVERABLES, "deliverable")?,
    };
    let resolved = resolve_intent_goal(&facets.outcome, &facets.source, &goal.probabilities);
    let confidence = intent_confidence(&ConfidenceInput {
        resolved,
        goal_choice: &goal.choice,
        goal_probabilities: &goal.probabilities,
        outcome: &facets.outcome,
        outcome_probabilities: &outcome.probabilities,
        source: &facets.source,
        source_probabilities: &source.probabilities,
    });
    let candidates = intent_candidates(&CandidatesInput {
        intent,
        resolved,
        resolved_confidence: confidence,
        probabilities: &goal.probabilities,
        facets: &facets,
        language,
        tools: engines,
        env,
    });
    Ok(json!({
        "resolved": resolved,
        "confident": confidence >= INTENT_CONFIDENCE,
        "facets": facets.to_json(),
        "candidates": candidates
            .iter()
            .map(|c| json!({ "goal": c.goal, "confidence": c.confidence, "prompt": c.prompt }))
            .collect::<Vec<_>>(),
    }))
}

fn with_request_id(data: &Value, mut reply: Value) -> Value {
    reply["requestId"] = data.get("requestId").cloned().unwrap_or(Value::Null);
    reply
}

/// The language a request names, else the one in Settings, else English.
fn request_language(data: &Value, settings: &Value) -> &'static str {
    let named = data.get("language").and_then(Value::as_str);
    let saved = settings.get("language").and_then(Value::as_str);
    language_code(named.or(saved).unwrap_or("en"))
}

fn strings(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(Value::as_str)
                .map(|text| text.trim().to_owned())
                .filter(|text| !text.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// Answers one `ada.intent.classify` post. `ask` sends the question body and returns the JSON
/// object a provider answered with; tests give it one that never touches the network.
pub fn classify_with(
    data: &Value,
    settings: &Value,
    ask: &mut dyn FnMut(&Value) -> Result<Value, String>,
) -> Value {
    let result = (|| {
        let intent = data
            .get("intent")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        // `intent.error.short`
        if intent.chars().count() < 3 {
            return Err("Describe what you want to do first.".to_owned());
        }
        let intent: String = intent.chars().take(INTENT_MAX).collect();
        let engines = strings(data.get("engines"));
        let language = request_language(data, settings);
        let target_kind = data.get("targetKind").and_then(Value::as_str);
        let task_env = crate::prompt_env::PromptEnvironment::from_current(".");
        let answer = ask(&classify_body(
            &intent,
            target_kind,
            &engines,
            &task_env,
        ))?;
        suggestion(&intent, language, &engines, &answer, &task_env)
    })();
    with_request_id(
        data,
        match result {
            Ok(suggestion) => json!({ "suggestion": suggestion }),
            Err(error) => json!({ "error": error }),
        },
    )
}

/// Runs `ada.intent.classify` on its own thread and emits the `ada.intent.classify` event.
pub fn classify(
    data: Value,
    settings: Value,
    keyring: Result<Arc<dyn Keyring>, KeyringError>,
    emit: Emit,
) {
    let fallback = data.clone();
    let worker = emit.clone();
    let spawned = std::thread::Builder::new()
        .name("ada-intent-classify".into())
        .spawn(move || {
            let reply = classify_with(&data, &settings, &mut |body| {
                crate::jev::ask_json(&settings, &keyring, body).map(|answer| answer.data)
            });
            worker(CLASSIFY, reply);
        });
    if let Err(error) = spawned {
        emit(
            CLASSIFY,
            with_request_id(&fallback, json!({ "error": format!("Cannot start the classifier: {error}") })),
        );
    }
}

// ---------------------------------------------------------------------------------------------
// `ada.starter.refine`
// ---------------------------------------------------------------------------------------------

/// What the refinement posts: the endpoint, the key when there is one and the JSON body.
pub struct RefineRequest<'a> {
    pub url: &'a str,
    pub key: Option<&'a str>,
    pub body: &'a Value,
}

/// Answers one `ada.starter.refine` post. `post` returns the HTTP status and body, or the
/// transport's message; tests give it one that never touches the network. This wrapper carries no
/// model catalog; callers with a `ModelCatalog` use [`refine_with_catalog`].
pub fn refine_with(
    data: &Value,
    settings: &Value,
    key_of: &dyn Fn(&str) -> Option<String>,
    post: &mut dyn FnMut(&RefineRequest<'_>) -> Result<(u16, String), String>,
) -> Value {
    refine_with_catalog(data, settings, key_of, None, post)
}

/// [`refine_with`] with the runtime model catalog so the OpenCode free-model classifier sees the
/// catalog `free` flag, not only the id convention.
pub fn refine_with_catalog(
    data: &Value,
    settings: &Value,
    key_of: &dyn Fn(&str) -> Option<String>,
    catalog: Option<&crate::models::ModelCatalog>,
    post: &mut dyn FnMut(&RefineRequest<'_>) -> Result<(u16, String), String>,
) -> Value {
    let result = (|| {
        let prompt = data.get("prompt").and_then(Value::as_str).unwrap_or("");
        if prompt.trim().is_empty() {
            return Err("There is no request to refine.".to_owned());
        }
        if prompt.chars().count() > REFINE_INPUT_MAX {
            return Err("The request is too long to refine.".to_owned());
        }
        let provider = settings.get("provider").and_then(Value::as_str).unwrap_or("");
        let info = crate::providers::resolve(settings, provider)
            .ok_or_else(|| format!("Unknown provider {provider}."))?;
        // `main.error.providerBaseFirst`
        if info.base_url.trim().is_empty() {
            return Err("Set the provider's base URL in Settings first.".into());
        }
        let language = LANGUAGES
            .iter()
            .find(|(code, _)| *code == request_language(data, settings))
            .map_or("English", |(_, label)| *label);
        let model = settings
            .get("model")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|model| !model.is_empty())
            .unwrap_or(info.default_model.as_str());
        if model.trim().is_empty() {
            return Err("Set a model in Settings first.".into());
        }
        let catalog_free = catalog.and_then(|catalog| catalog.free_for("opencode", model));
        if let Some(error) =
            crate::providers::opencode_plain_model_refusal(&info.id, model, catalog_free)
        {
            return Err(error);
        }
        let key = key_of(&info.id);
        // `main.error.providerKeyFirst`: a local endpoint is called without a key.
        if key.is_none() && !crate::assets::is_local_endpoint(&info.base_url) {
            return Err(crate::providers::missing_key_message(&info));
        }
        let task_env = crate::prompt_env::PromptEnvironment::from_current(".");
        let system = format!(
            "You are an editor for a software project brief that will become a Spec and an ADR. Rewrite the request in {language}. Keep every fact, the language, commands and identifiers unchanged. Use only commands, variables ({}) and paths valid for the detected OS and shell described below, and only tools detected there. Do not invent models, file names, paths, addresses, tools or results. Structure the request as: objective; scope (included and out of scope); numbered requirements; verifiable acceptance criteria with expected evidence; evidence; constraints and risks; unknowns. Mark anything unconfirmed under Unknowns and do not claim results that were not observed. Return only the rewritten request.\n\n{}",
            crate::prompt_env::env_example(task_env.shell_kind()),
            task_env.environment_block()
        );
        let body = json!({
            "model": model,
            "temperature": 0.3,
            "max_tokens": 2400,
            "messages": [
                {
                    "role": "system",
                    "content": system,
                },
                { "role": "user", "content": prompt },
            ],
        });
        let url = format!("{}/chat/completions", info.base_url);
        let (status, text) = post(&RefineRequest { url: &url, key: key.as_deref(), body: &body })
            // `main.error.refineUnreachable`
            .map_err(|error| format!("Could not reach {url}: {error}"))?;
        if !(200..300).contains(&status) {
            let detail: String = text.chars().take(240).collect();
            // `main.error.refineStatus`
            return Err(format!("{} answered {status}: {detail}", info.label));
        }
        let parsed: Value = serde_json::from_str(&text)
            .map_err(|_| "The model returned invalid JSON.".to_owned())?;
        let content = parsed["choices"][0]["message"]["content"]
            .as_str()
            .map(str::trim)
            .filter(|content| !content.is_empty())
            .ok_or("The model returned an empty request.")?;
        Ok(content.chars().take(REFINE_MAX).collect::<String>())
    })();
    with_request_id(
        data,
        match result {
            Ok(text) => json!({ "text": text }),
            Err(error) => json!({ "error": error }),
        },
    )
}

/// The real POST: legacy headers, `Authorization` only when there is a key, 120 s timeout.
fn post_chat(request: &RefineRequest<'_>) -> Result<(u16, String), String> {
    post_chat_with(request, REFINE_TIMEOUT)
}

fn post_chat_with(
    request: &RefineRequest<'_>,
    timeout: Duration,
) -> Result<(u16, String), String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_global(Some(timeout))
        .build()
        .into();
    let mut call = agent
        .post(request.url)
        .header("content-type", "application/json")
        .header("accept", "application/json");
    if let Some(key) = request.key {
        call = call.header("authorization", format!("Bearer {key}"));
    }
    let mut response = call
        .send(request.body.to_string().as_str())
        .map_err(|error| match error {
            ureq::Error::Timeout(_) => "the request timed out".to_owned(),
            other => other.to_string(),
        })?;
    let status = response.status().as_u16();
    let text = response
        .body_mut()
        .read_to_string()
        .map_err(|error| error.to_string())?;
    Ok((status, text))
}

/// Runs `ada.starter.refine` on its own thread and emits the `ada.starter.refine` event.
pub fn refine(
    data: Value,
    settings: Value,
    keyring: Result<Arc<dyn Keyring>, KeyringError>,
    catalog: crate::models::ModelCatalog,
    emit: Emit,
) {
    let fallback = data.clone();
    let worker = emit.clone();
    let spawned = std::thread::Builder::new()
        .name("ada-starter-refine".into())
        .spawn(move || {
            let reply = refine_with_catalog(
                &data,
                &settings,
                &|provider| crate::providers::configured_key_for(&settings, &keyring, provider),
                Some(&catalog),
                &mut post_chat,
            );
            worker(REFINE, reply);
        });
    if let Err(error) = spawned {
        emit(
            REFINE,
            with_request_id(&fallback, json!({ "error": format!("Cannot start the refinement: {error}") })),
        );
    }
}

// ---------------------------------------------------------------------------------------------
// `ada.project.spec`
// ---------------------------------------------------------------------------------------------

/// Resolves a project by id from the store (or the shell's loaded list when there is no store).
pub fn resolve_project(
    store: Option<&Store>,
    projects: &[Project],
    project_id: &str,
) -> Result<Project, String> {
    let raw = project_id.trim();
    if raw.is_empty() {
        return Err("projectId is required.".to_owned());
    }
    let id = ProjectId::new(raw).map_err(|_| format!("Unknown project {raw}."))?;
    if let Some(store) = store {
        match store.projects().get(&id) {
            Ok(Some(project)) => return Ok(project),
            Ok(None) => {}
            Err(error) => return Err(format!("Could not read the project {raw}: {error}")),
        }
    }
    projects
        .iter()
        .find(|project| project.id.as_str() == raw)
        .cloned()
        .ok_or_else(|| format!("Unknown project {raw}."))
}

/// ASCII lowercase slug with single hyphens, at most 40 characters, fallback `arquitectura`.
pub fn slugify(text: &str) -> String {
    let mut out = String::new();
    let mut pending_dash = false;
    for ch in text.chars() {
        let lower = ch.to_lowercase().next().unwrap_or(ch);
        let mapped = match lower {
            'a'..='z' | '0'..='9' => Some(lower),
            '\u{e1}' | '\u{e0}' | '\u{e4}' | '\u{e2}' | '\u{e3}' | '\u{e5}' => Some('a'),
            '\u{e9}' | '\u{e8}' | '\u{eb}' | '\u{ea}' => Some('e'),
            '\u{ed}' | '\u{ec}' | '\u{ef}' | '\u{ee}' => Some('i'),
            '\u{f3}' | '\u{f2}' | '\u{f6}' | '\u{f4}' | '\u{f5}' => Some('o'),
            '\u{fa}' | '\u{f9}' | '\u{fc}' | '\u{fb}' => Some('u'),
            '\u{f1}' => Some('n'),
            'ç' => Some('c'),
            'ý' | 'ÿ' => Some('y'),
            'ß' => Some('s'),
            _ => None,
        };
        if let Some(ch) = mapped {
            if pending_dash && !out.is_empty() && out.len() < 40 {
                out.push('-');
            }
            pending_dash = false;
            if out.len() < 40 {
                out.push(ch);
            }
        } else if !out.is_empty() {
            pending_dash = true;
        }
    }
    let slug = out.trim_matches('-');
    if slug.is_empty() {
        SLUG_FALLBACK.to_owned()
    } else {
        slug.to_owned()
    }
}

/// Extracts the first valid JSON object from a model answer, tolerating markdown fences and
/// leading or trailing prose.
pub fn extract_json_object(text: &str) -> Result<Value, String> {
    let trimmed = text.trim();
    if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
        if value.is_object() {
            return Ok(value);
        }
    }
    let bytes = trimmed.as_bytes();
    let mut start = 0;
    while start < bytes.len() {
        if bytes[start] == b'{' {
            let mut depth = 0i32;
            let mut in_string = false;
            let mut escaped = false;
            let mut index = start;
            while index < bytes.len() {
                let byte = bytes[index];
                if in_string {
                    if escaped {
                        escaped = false;
                    } else if byte == b'\\' {
                        escaped = true;
                    } else if byte == b'"' {
                        in_string = false;
                    }
                } else {
                    match byte {
                        b'"' => in_string = true,
                        b'{' => depth += 1,
                        b'}' => {
                            depth -= 1;
                            if depth == 0 {
                                let slice = &trimmed[start..=index];
                                if let Ok(value) = serde_json::from_str::<Value>(slice) {
                                    if value.is_object() {
                                        return Ok(value);
                                    }
                                }
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                index += 1;
            }
        }
        start += 1;
    }
    Err("The model did not return a valid JSON object for the Spec and ADR.".to_owned())
}

struct SpecAnswer {
    spec_markdown: String,
    adr_title: String,
    adr_markdown: String,
    tasks: Vec<String>,
}

fn validate_spec_answer(value: &Value) -> Result<SpecAnswer, String> {
    let object = value
        .as_object()
        .ok_or("The model did not return a valid JSON object for the Spec and ADR.")?;
    let text = |key: &str| -> Result<String, String> {
        object
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| format!("The model returned invalid spec JSON: {key} is missing or empty."))
    };
    let spec_markdown = text("specMarkdown")?;
    if spec_markdown.len() > SPEC_MAX {
        return Err(format!(
            "The generated spec is too long ({} bytes, maximum {SPEC_MAX}).",
            spec_markdown.len()
        ));
    }
    let adr_title = text("adrTitle")?;
    let _adr_decision = text("adrDecision")?;
    let adr_markdown = text("adrMarkdown")?;
    if adr_markdown.len() > ADR_MAX {
        return Err(format!(
            "The generated ADR is too long ({} bytes, maximum {ADR_MAX}).",
            adr_markdown.len()
        ));
    }
    let raw_tasks = object
        .get("tasks")
        .and_then(Value::as_array)
        .ok_or("The model returned invalid spec JSON: tasks must be a list.")?;
    if raw_tasks.len() > TASKS_MAX {
        return Err(format!(
            "The model returned {} tasks; the maximum is {TASKS_MAX}.",
            raw_tasks.len()
        ));
    }
    let mut tasks = Vec::with_capacity(raw_tasks.len());
    for task in raw_tasks {
        let task = task
            .as_str()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .ok_or("The model returned invalid spec JSON: every task must be a non-empty string.")?;
        if task.chars().count() > TASK_TEXT_MAX {
            return Err(format!(
                "The model returned a task longer than {TASK_TEXT_MAX} characters."
            ));
        }
        tasks.push(task.to_owned());
    }
    Ok(SpecAnswer { spec_markdown, adr_title, adr_markdown, tasks })
}

enum SpecAnswerOutcome {
    Answer(SpecAnswer),
    Unusable {
        error: String,
        finish_reason: Option<String>,
    },
}

fn spec_answer_from_text(text: &str) -> Result<SpecAnswer, String> {
    let answer_json = extract_json_object(text)?;
    validate_spec_answer(&answer_json)
}

/// Reads one non-streaming answer: `message.content` first, then the alternate reasoning fields
/// local reasoning models use, accepting an alternate only when it parses and validates as the
/// five-key Spec answer. Empty content reports the received `finish_reason`.
fn evaluate_spec_reply(text: &str) -> Result<SpecAnswerOutcome, String> {
    let parsed: Value = serde_json::from_str(text)
        .map_err(|_| "The model returned invalid JSON.".to_owned())?;
    let choice = &parsed["choices"][0];
    let finish_reason = choice
        .get("finish_reason")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let message = &choice["message"];
    let content = message
        .get("content")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|content| !content.is_empty());
    if let Some(content) = content {
        return Ok(match spec_answer_from_text(content) {
            Ok(answer) => SpecAnswerOutcome::Answer(answer),
            Err(error) => SpecAnswerOutcome::Unusable { error, finish_reason },
        });
    }
    for field in SPEC_REASONING_FIELDS {
        let candidate = message
            .get(field)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|candidate| !candidate.is_empty());
        if let Some(candidate) = candidate
            && let Ok(answer) = spec_answer_from_text(candidate)
        {
            return Ok(SpecAnswerOutcome::Answer(answer));
        }
    }
    let named = finish_reason.as_deref().unwrap_or("unknown");
    Ok(SpecAnswerOutcome::Unusable {
        error: format!("The model returned an empty spec (finish_reason: {named})."),
        finish_reason,
    })
}

/// One Spec/ADR request body. `disable_reasoning` adds only switches documented for local
/// OpenAI-compatible `/chat/completions` servers: `reasoning_effort: "none"` (Ollama and recent
/// llama.cpp/vLLM) and `chat_template_kwargs.enable_thinking: false` (llama.cpp/vLLM/SGLang
/// templates). Ollama's `think` field is not sent because `/v1/chat/completions` ignores it.
fn spec_body(
    model: &str,
    system: &str,
    user: &str,
    max_tokens: u32,
    disable_reasoning: bool,
) -> Value {
    let mut body = json!({
        "model": model,
        "temperature": 0.2,
        "max_tokens": max_tokens,
        "messages": [
            { "role": "system", "content": system },
            { "role": "user", "content": user },
        ],
    });
    if disable_reasoning
        && let Some(object) = body.as_object_mut()
    {
        object.insert("reasoning_effort".into(), json!("none"));
        object.insert(
            "chat_template_kwargs".into(),
            json!({ "enable_thinking": false }),
        );
    }
    body
}

fn post_spec_request(
    url: &str,
    key: Option<&str>,
    body: &Value,
    provider_label: &str,
    post: &mut dyn FnMut(&RefineRequest<'_>) -> Result<(u16, String), String>,
) -> Result<SpecAnswerOutcome, SpecFailure> {
    let (status, text) = post(&RefineRequest { url, key, body })
        .map_err(|error| SpecFailure::new(format!("Could not reach {url}: {error}")))?;
    if !(200..300).contains(&status) {
        let detail: String = text.chars().take(240).collect();
        return Err(SpecFailure::new(format!(
            "{provider_label} answered {status}: {detail}"
        )));
    }
    evaluate_spec_reply(&text).map_err(SpecFailure::new)
}

fn spec_settings(
    settings: &Value,
    project: &Project,
    catalog: Option<&crate::models::ModelCatalog>,
) -> Value {
    let mut effective = settings.clone();
    let empty = crate::models::ModelCatalog::default();
    let pair = crate::pair::effective_project_pair(
        project.provider.as_str(),
        &project.model,
        catalog.unwrap_or(&empty),
    );
    let provider = pair.provider.trim();
    if !provider.is_empty() && crate::providers::resolve(settings, provider).is_some() {
        if let Some(object) = effective.as_object_mut() {
            object.insert("provider".into(), json!(provider));
            object.insert("model".into(), json!(pair.model));
        }
    }
    effective
}

fn next_adr_path(adr_dir: &Path, slug: &str) -> Result<PathBuf, String> {
    let mut next = 1u32;
    match std::fs::read_dir(adr_dir) {
        Ok(entries) => {
            for entry in entries.flatten() {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if !name.ends_with(".md") {
                    continue;
                }
                let prefix = name.split('-').next().unwrap_or("");
                if prefix.len() == 4 && prefix.chars().all(|c| c.is_ascii_digit()) {
                    if let Ok(number) = prefix.parse::<u32>() {
                        next = next.max(number + 1);
                    }
                }
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(format!("Cannot read {}: {error}", adr_dir.display())),
    }
    loop {
        let path = adr_dir.join(format!("{next:04}-{slug}.md"));
        if !path.exists() {
            return Ok(path);
        }
        next += 1;
    }
}

fn write_atomic(path: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("Cannot create {}: {error}", parent.display()))?;
    }
    let tmp = path.with_file_name(format!(
        ".{}.{}.tmp",
        path.file_name().and_then(|name| name.to_str()).unwrap_or("file"),
        uuid::Uuid::new_v4()
    ));
    if let Err(error) = std::fs::write(&tmp, content) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("Cannot write {}: {error}", path.display()));
    }
    match std::fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(_) => match std::fs::write(path, content) {
            Ok(()) => {
                let _ = std::fs::remove_file(&tmp);
                Ok(())
            }
            Err(error) => {
                let _ = std::fs::remove_file(&tmp);
                Err(format!("Cannot write {}: {error}", path.display()))
            }
        },
    }
}

struct SpecFailure {
    message: String,
    code: Option<&'static str>,
    spec_path: Option<String>,
    spec_absolute: Option<String>,
}

impl SpecFailure {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            code: None,
            spec_path: None,
            spec_absolute: None,
        }
    }
}

fn spec_failure_value(failure: SpecFailure) -> Value {
    let mut map = Map::new();
    map.insert("error".into(), json!(failure.message));
    if let Some(code) = failure.code {
        map.insert("code".into(), json!(code));
    }
    if let Some(spec_path) = failure.spec_path {
        map.insert("specPath".into(), json!(spec_path));
    }
    if let Some(spec_absolute) = failure.spec_absolute {
        map.insert("specAbsolute".into(), json!(spec_absolute));
    }
    Value::Object(map)
}

/// Reusable Spec+ADR generation: validates the project/folder/brief/model, calls the model with
/// an explicit brief and language (post injectable for tests), parses the strict JSON answer and
/// writes `docs/spec.md` (never replacing an existing one unless `overwrite`) plus the next
/// `docs/adr/NNNN-<slug>.md` (never overwriting an ADR). Returns either the success object
/// (`ok`, `specPath`, `adrPath`, ...) or a readable error object (`error`, `code?`, `specPath?`).
pub fn generate_spec_with(
    project: &Project,
    brief: &str,
    language: &str,
    overwrite: bool,
    settings: &Value,
    key_of: &dyn Fn(&str) -> Option<String>,
    post: &mut dyn FnMut(&RefineRequest<'_>) -> Result<(u16, String), String>,
) -> Value {
    generate_spec_with_catalog(
        project, brief, language, overwrite, settings, key_of, None, post,
    )
}

/// [`generate_spec_with`] with the runtime model catalog so the OpenCode free-model classifier
/// sees the catalog `free` flag.
pub fn generate_spec_with_catalog(
    project: &Project,
    brief: &str,
    language: &str,
    overwrite: bool,
    settings: &Value,
    key_of: &dyn Fn(&str) -> Option<String>,
    catalog: Option<&crate::models::ModelCatalog>,
    post: &mut dyn FnMut(&RefineRequest<'_>) -> Result<(u16, String), String>,
) -> Value {
    match generate_spec_core(
        project, brief, language, overwrite, settings, key_of, catalog, post,
    ) {
        Ok(success) => success,
        Err(failure) => spec_failure_value(failure),
    }
}

fn generate_spec_core(
    project: &Project,
    brief: &str,
    language: &str,
    overwrite: bool,
    settings: &Value,
    key_of: &dyn Fn(&str) -> Option<String>,
    catalog: Option<&crate::models::ModelCatalog>,
    post: &mut dyn FnMut(&RefineRequest<'_>) -> Result<(u16, String), String>,
) -> Result<Value, SpecFailure> {
    let folder_text = project.folder.trim();
    if folder_text.is_empty() {
        return Err(SpecFailure::new("This project has no folder recorded."));
    }
    let folder = PathBuf::from(folder_text);
    let brief = brief.trim();
    if brief.is_empty() {
        return Err(SpecFailure::new(
            "Write one or two sentences about what the project should do first.",
        ));
    }
    let docs = folder.join("docs");
    let spec_file = docs.join("spec.md");
    let spec_relative = "docs/spec.md".to_owned();
    if spec_file.exists() && !overwrite {
        return Err(SpecFailure {
            message: "docs/spec.md already exists; confirm overwrite to replace it.".to_owned(),
            code: Some("exists"),
            spec_path: Some(spec_relative.clone()),
            spec_absolute: Some(spec_file.display().to_string()),
        });
    }
    let overwritten = spec_file.exists();
    let language_label = LANGUAGES
        .iter()
        .find(|(code, _)| *code == language)
        .map_or("English", |(_, label)| *label);
    let target = spec_settings(settings, project, catalog);
    let provider = target.get("provider").and_then(Value::as_str).unwrap_or("");
    let info = crate::providers::resolve(&target, provider)
        .ok_or_else(|| SpecFailure::new(format!("Unknown provider {provider}.")))?;
    if info.base_url.trim().is_empty() {
        return Err(SpecFailure::new("Set the provider's base URL in Settings first."));
    }
    let model = target
        .get("model")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|model| !model.is_empty())
        .unwrap_or(info.default_model.as_str());
    if model.trim().is_empty() {
        return Err(SpecFailure::new("Set a model in Settings first."));
    }
    let catalog_free = catalog.and_then(|catalog| catalog.free_for("opencode", model));
    if let Some(error) =
        crate::providers::opencode_plain_model_refusal(&info.id, model, catalog_free)
    {
        return Err(SpecFailure::new(error));
    }
    let key = key_of(&info.id);
    if key.is_none() && !crate::assets::is_local_endpoint(&info.base_url) {
        return Err(SpecFailure::new(crate::providers::missing_key_message(&info)));
    }
    let task_env = crate::prompt_env::PromptEnvironment::from_current(".");
    let system = format!(
        "You are a software architect writing a Spec and an ADR from a project brief. Write the Spec and the ADR in {language_label}. Reply with ONLY one JSON object, no prose and no markdown fences, with exactly these keys: {{\"specMarkdown\": string, \"adrTitle\": string, \"adrDecision\": string, \"adrMarkdown\": string, \"tasks\": [string]}}. The Spec Markdown must have these sections (translate their names to {language_label}): Summary, Objectives, Non-objectives, Users and use cases, Numbered functional requirements, Verifiable acceptance criteria (command and expected evidence), Constraints and risks, Unknowns, Initial tasks. The ADR must follow MADR (translate section names to {language_label}): Status, Context, Decision, Alternatives considered, Consequences, Risks and mitigations. Suggest at most {TASKS_MAX} tasks of at most {TASK_TEXT_MAX} characters each, in {language_label}. Acceptance criteria must use commands, variables ({}) and paths valid for the detected OS and shell described below, and only detected tools; never invent a command for an absent tool. Do not invent facts, models, paths, addresses or results; anything unconfirmed goes under Unknowns. Keep every fact from the brief and the user's language.\n\n{}",
        crate::prompt_env::env_example(task_env.shell_kind()),
        task_env.environment_block()
    );
    let url = format!("{}/chat/completions", info.base_url);
    let user = format!("Project: {}\nBrief:\n{brief}", project.name);
    let local_endpoint = crate::assets::is_local_endpoint(&info.base_url);
    let first_body = spec_body(model, &system, &user, SPEC_MAX_TOKENS, false);
    let first = post_spec_request(&url, key.as_deref(), &first_body, &info.label, post)?;
    let answer = match first {
        SpecAnswerOutcome::Answer(answer) => answer,
        SpecAnswerOutcome::Unusable { finish_reason, .. } => {
            let retry_max_tokens = if finish_reason.as_deref() == Some("length") {
                SPEC_MAX_TOKENS
                    .saturating_mul(2)
                    .min(SPEC_RETRY_MAX_TOKENS_CAP)
            } else {
                SPEC_MAX_TOKENS
            };
            let retry_body = spec_body(model, &system, &user, retry_max_tokens, local_endpoint);
            match post_spec_request(&url, key.as_deref(), &retry_body, &info.label, post)? {
                SpecAnswerOutcome::Answer(answer) => answer,
                SpecAnswerOutcome::Unusable { error, .. } => return Err(SpecFailure::new(error)),
            }
        }
    };
    let adr_dir = docs.join("adr");
    std::fs::create_dir_all(&adr_dir)
        .map_err(|error| SpecFailure::new(format!("Cannot create {}: {error}", adr_dir.display())))?;
    let slug = slugify(&answer.adr_title);
    let adr_file = next_adr_path(&adr_dir, &slug).map_err(SpecFailure::new)?;
    let adr_relative = format!(
        "docs/adr/{}",
        adr_file.file_name().and_then(|name| name.to_str()).unwrap_or("0001-arquitectura.md")
    );
    write_atomic(&adr_file, &format!("{}\n", answer.adr_markdown.trim_end()))
        .map_err(SpecFailure::new)?;
    if let Err(error) = write_atomic(&spec_file, &format!("{}\n", answer.spec_markdown.trim_end())) {
        let _ = std::fs::remove_file(&adr_file);
        return Err(SpecFailure::new(error));
    }
    Ok(json!({
        "ok": true,
        "specPath": spec_relative,
        "adrPath": adr_relative,
        "specAbsolute": spec_file.display().to_string(),
        "adrAbsolute": adr_file.display().to_string(),
        "tasks": answer.tasks,
        "overwritten": overwritten,
    }))
}

/// Answers one `ada.project.spec` post. `post` returns the HTTP status and body, or the
/// transport's message; tests give it one that never touches the network. This wrapper carries no
/// model catalog; callers with a `ModelCatalog` use [`spec_with_catalog`].
pub fn spec_with(
    data: &Value,
    settings: &Value,
    project: Option<&Project>,
    key_of: &dyn Fn(&str) -> Option<String>,
    post: &mut dyn FnMut(&RefineRequest<'_>) -> Result<(u16, String), String>,
) -> Value {
    spec_with_catalog(data, settings, project, key_of, None, post)
}

/// [`spec_with`] with the runtime model catalog so the OpenCode free-model classifier sees the
/// catalog `free` flag.
pub fn spec_with_catalog(
    data: &Value,
    settings: &Value,
    project: Option<&Project>,
    key_of: &dyn Fn(&str) -> Option<String>,
    catalog: Option<&crate::models::ModelCatalog>,
    post: &mut dyn FnMut(&RefineRequest<'_>) -> Result<(u16, String), String>,
) -> Value {
    let result = (|| -> Result<Value, SpecFailure> {
        let project = project.ok_or_else(|| SpecFailure::new("Unknown project."))?;
        let brief = match data.get("brief") {
            None | Some(Value::Null) => None,
            Some(Value::String(text)) => {
                let trimmed = text.trim();
                (!trimmed.is_empty()).then(|| trimmed.to_owned())
            }
            Some(_) => return Err(SpecFailure::new("brief must be a string.")),
        };
        let brief = match brief {
            Some(brief) => brief,
            None => {
                let saved = project.brief.trim();
                if saved.is_empty() {
                    return Err(SpecFailure::new(
                        "Write one or two sentences about what the project should do first.",
                    ));
                }
                saved.to_owned()
            }
        };
        let overwrite = match data.get("overwrite") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(value)) => *value,
            Some(_) => return Err(SpecFailure::new("overwrite must be true or false.")),
        };
        let language = request_language(data, settings);
        generate_spec_core(
            project, &brief, language, overwrite, settings, key_of, catalog, post,
        )
    })();
    let reply = match result {
        Ok(success) => success,
        Err(failure) => spec_failure_value(failure),
    };
    with_request_id(data, reply)
}

/// Runs `ada.project.spec` on its own thread and emits the `ada.project.spec` event.
pub fn spec(
    data: Value,
    settings: Value,
    project: Result<Option<Project>, String>,
    keyring: Result<Arc<dyn Keyring>, KeyringError>,
    catalog: crate::models::ModelCatalog,
    emit: Emit,
) {
    let fallback = data.clone();
    let worker = emit.clone();
    let spawned = std::thread::Builder::new()
        .name("ada-project-spec".into())
        .spawn(move || {
            let reply = match project {
                Ok(project) => spec_with_catalog(
                    &data,
                    &settings,
                    project.as_ref(),
                    &|provider| crate::providers::configured_key_for(&settings, &keyring, provider),
                    Some(&catalog),
                    &mut |request| post_chat_with(request, SPEC_TIMEOUT),
                ),
                Err(error) => with_request_id(&data, json!({ "error": error })),
            };
            worker(SPEC, reply);
        });
    if let Err(error) = spawned {
        emit(
            SPEC,
            with_request_id(
                &fallback,
                json!({ "error": format!("Cannot start the spec generator: {error}") }),
            ),
        );
    }
}

// ---------------------------------------------------------------------------------------------
// Automatic Spec+ADR generation (background trigger from project/task creation)
// ---------------------------------------------------------------------------------------------

/// What one automatic Spec generation needs, resolved from a successful create.
#[derive(Debug, Clone)]
pub struct AutoSpecJob {
    pub project: Project,
    pub task_id: Option<String>,
    pub task_request: Option<String>,
}

/// Maps a successful create outcome to `(projectId, taskId?)`; other actions are ignored.
pub(crate) fn auto_spec_target(
    action: &str,
    outcome: &crate::commands::Outcome,
) -> Option<(String, Option<String>)> {
    match action {
        crate::commands::PROJECT_CREATE => Some((outcome.id.clone(), None)),
        crate::commands::TASK_CREATE => outcome
            .project_id
            .as_ref()
            .map(|project_id| (project_id.clone(), Some(outcome.id.clone()))),
        _ => None,
    }
}

/// The automatic brief: the project brief (or its name/goal when empty) plus the task request
/// for `ada.task.create`, trimmed to [`AUTO_BRIEF_MAX`] characters.
pub fn auto_spec_brief(project: &Project, task_request: Option<&str>) -> String {
    let saved = project.brief.trim();
    let mut brief = if saved.is_empty() {
        let name = project.name.trim();
        if name.is_empty() {
            project.goal.as_str().to_owned()
        } else {
            format!("{name}: {}", project.goal.as_str())
        }
    } else {
        saved.to_owned()
    };
    if let Some(request) = task_request.map(str::trim).filter(|text| !text.is_empty()) {
        brief.push_str("\n\n");
        brief.push_str(request);
    }
    if brief.chars().count() > AUTO_BRIEF_MAX {
        brief = brief.chars().take(AUTO_BRIEF_MAX).collect();
    }
    brief
}

fn project_has_spec(project: &Project) -> bool {
    let folder = project.folder.trim();
    if folder.is_empty() {
        return false;
    }
    std::fs::File::open(Path::new(folder).join("docs").join("spec.md")).is_ok()
}

/// Resolves the project (and own task, when given) for an automatic trigger; returns `None` when
/// `docs/spec.md` already exists or a generation for this project is already in progress. When it
/// returns `Some`, the project's generation slot is already reserved in the in-memory state;
/// callers must finish it through [`auto_spec_with`] / [`auto_spec_failure`].
pub fn plan_auto_spec(
    store: Option<&Store>,
    projects: &[Project],
    project_id: &str,
    task_id: Option<&str>,
) -> Option<AutoSpecJob> {
    let project = resolve_project(store, projects, project_id).ok()?;
    if project_has_spec(&project) {
        crate::snapshot::spec_generation_present(store, project.id.as_str());
        return None;
    }
    let task_request = match task_id.map(str::trim).filter(|id| !id.is_empty()) {
        Some(raw) => {
            let id = ada_domain::TaskId::new(raw).ok()?;
            let task = store?.tasks().get(&id).ok().flatten()?;
            if task.project_id.as_str() != project.id.as_str() {
                return None;
            }
            Some(task.request.trim().to_owned())
        }
        None => None,
    };
    if !crate::snapshot::spec_generation_begin(store, project.id.as_str()) {
        return None;
    }
    Some(AutoSpecJob {
        project,
        task_id: task_id.map(str::to_owned),
        task_request,
    })
}

fn auto_spec_event(job: &AutoSpecJob, store: Option<&Store>, reply: &Value) -> Value {
    let project_id = job.project.id.as_str().to_owned();
    let ok = reply.get("ok").and_then(Value::as_bool) == Some(true);
    let code = reply.get("code").and_then(Value::as_str);
    let already_present = !ok && code == Some("exists");
    let success = ok || already_present;
    let mut map = Map::new();
    map.insert("projectId".into(), json!(project_id));
    if let Some(task_id) = &job.task_id {
        map.insert("taskId".into(), json!(task_id));
    }
    map.insert("ok".into(), json!(success));
    if let Some(spec_path) = reply.get("specPath").and_then(Value::as_str) {
        map.insert("specPath".into(), json!(spec_path));
    } else if already_present {
        map.insert("specPath".into(), json!("docs/spec.md"));
    }
    if let Some(adr_path) = reply.get("adrPath").and_then(Value::as_str) {
        map.insert("adrPath".into(), json!(adr_path));
    }
    if success {
        if already_present {
            map.insert("code".into(), json!("exists"));
        }
        crate::snapshot::spec_generation_end(store, &project_id, None);
    } else {
        let error = reply
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("The Spec and ADR could not be generated.")
            .to_owned();
        if let Some(code) = code {
            map.insert("code".into(), json!(code));
        }
        map.insert("error".into(), json!(error.clone()));
        crate::snapshot::spec_generation_end(store, &project_id, Some(error));
    }
    Value::Object(map)
}

/// Runs one automatic generation for a reserved job with an injectable model call (tests pass a
/// fake `post` that never touches the network). Returns the `ada.project.spec` event payload:
/// `{ projectId, taskId?, ok, specPath?, adrPath?, error?, code? }`.
pub fn auto_spec_with(
    job: &AutoSpecJob,
    store: Option<&Store>,
    settings: &Value,
    key_of: &dyn Fn(&str) -> Option<String>,
    post: &mut dyn FnMut(&RefineRequest<'_>) -> Result<(u16, String), String>,
) -> Value {
    let brief = auto_spec_brief(&job.project, job.task_request.as_deref());
    let language = request_language(&Value::Null, settings);
    let catalog = store.map(crate::models::ModelCatalog::for_store);
    let reply = generate_spec_with_catalog(
        &job.project,
        &brief,
        language,
        false,
        settings,
        key_of,
        catalog.as_ref(),
        post,
    );
    let event = auto_spec_event(job, store, &reply);
    let ok = reply.get("ok").and_then(Value::as_bool) == Some(true);
    let already_present = reply.get("code").and_then(Value::as_str) == Some("exists");
    if ok || already_present {
        if let (Some(store), Some(task_id)) = (store, job.task_id.as_deref()) {
            let folder = job.project.folder.trim();
            if !folder.is_empty() {
                let _ =
                    crate::task_plan::seed_after_auto_spec(store, task_id, Path::new(folder));
            }
        }
    }
    event
}

/// Records an automatic generation failure (for example when the worker thread cannot start) and
/// returns its `ada.project.spec` event payload.
pub fn auto_spec_failure(
    store: Option<&Store>,
    project_id: &str,
    task_id: Option<&str>,
    error: &str,
) -> Value {
    crate::snapshot::spec_generation_end(store, project_id, Some(error.to_owned()));
    let mut map = Map::new();
    map.insert("projectId".into(), json!(project_id));
    if let Some(task_id) = task_id {
        map.insert("taskId".into(), json!(task_id));
    }
    map.insert("ok".into(), json!(false));
    map.insert("error".into(), json!(error));
    Value::Object(map)
}

/// Runs a reserved job against the configured model and keyring (used by the shell's worker
/// thread). Opens the store from `database` only to persist the last failure for Detalles.
/// Never writes outside `<project>/docs`.
pub fn run_auto_spec(
    job: &AutoSpecJob,
    settings: &Value,
    keyring: Result<Arc<dyn Keyring>, KeyringError>,
    database: &Path,
) -> Value {
    let store = Store::open(database).ok();
    auto_spec_with(
        job,
        store.as_ref(),
        settings,
        &|provider| crate::providers::configured_key_for(settings, &keyring, provider),
        &mut |request| post_chat_with(request, SPEC_TIMEOUT),
    )
}

/// Plans and runs the automatic generation for a successful create outcome; `None` when the action
/// is not a create, the spec already exists, a generation is in progress or records are missing.
pub fn auto_spec_for_outcome(
    action: &str,
    outcome: &crate::commands::Outcome,
    store: Option<&Store>,
    projects: &[Project],
    settings: &Value,
    key_of: &dyn Fn(&str) -> Option<String>,
    post: &mut dyn FnMut(&RefineRequest<'_>) -> Result<(u16, String), String>,
) -> Option<Value> {
    let (project_id, task_id) = auto_spec_target(action, outcome)?;
    let job = plan_auto_spec(store, projects, &project_id, task_id.as_deref())?;
    Some(auto_spec_with(&job, store, settings, key_of, post))
}

/// The shell's entry point for both legacy commands; any other action is ignored.
pub fn handle(
    action: &str,
    data: Value,
    settings: Value,
    keyring: Result<Arc<dyn Keyring>, KeyringError>,
    emit: Emit,
) {
    handle_resolved(
        action,
        data,
        settings,
        Ok(None),
        keyring,
        crate::models::ModelCatalog::default(),
        emit,
    );
}

/// The shell's entry point with the project resolved for `ada.project.spec` and the runtime model
/// catalog for the OpenCode free-model classifier.
pub fn handle_resolved(
    action: &str,
    data: Value,
    settings: Value,
    project: Result<Option<Project>, String>,
    keyring: Result<Arc<dyn Keyring>, KeyringError>,
    catalog: crate::models::ModelCatalog,
    emit: Emit,
) {
    match action {
        CLASSIFY => classify(data, settings, keyring, emit),
        REFINE => refine(data, settings, keyring, catalog, emit),
        SPEC => spec(data, settings, project, keyring, catalog, emit),
        _ => {}
    }
}

