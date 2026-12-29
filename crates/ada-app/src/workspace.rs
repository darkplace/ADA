//! Workspace settings contracts and read-only Docker probe.
use std::io::{self, Read};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use ada_domain::{
    OrchestratorChoice, OrchestratorEffort, SpecialistChoice, SpecialistEffort, SpecialistRuntime,
};
use serde_json::{Value, json};

use crate::commands::CommandError;

/// Bounded timeout for the read-only `docker info` probe.
pub const DOCKER_PROBE_TIMEOUT: Duration = Duration::from_secs(2);
/// Maximum bytes read from a single Docker CLI stdout/stderr stream.
const MAX_DOCKER_OUTPUT_BYTES: u64 = 4 * 1024 * 1024;
/// Maximum length of a trimmed diagnostic reason surfaced in the snapshot.
const MAX_REASON_CHARS: usize = 200;

/// Outcome of the read-only `docker info --format '{{.ServerVersion}}'` probe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DockerStatus {
    Ready { version: String },
    Missing { reason: String },
    Stopped { reason: String },
}

impl DockerStatus {
    pub fn to_json(&self) -> Value {
        match self {
            Self::Ready { version } => json!({ "status": "ready", "version": version }),
            Self::Missing { reason } => json!({ "status": "missing", "reason": reason }),
            Self::Stopped { reason } => json!({ "status": "stopped", "reason": reason }),
        }
    }
}

/// Raw stdout/stderr from a read-only Docker CLI invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockerOutput {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

/// Failure modes for spawning or waiting on the Docker CLI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DockerRunError {
    NotFound,
    Timeout,
    Io(String),
}

struct RunningDocker(Option<Child>);

impl Drop for RunningDocker {
    fn drop(&mut self) {
        if let Some(child) = &mut self.0 {
            crate::platform::process::kill_process_group(child.id());
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Runs a read-only `docker <args...>` command in its own process group with a strict timeout.
/// Blocking: never call on the UI thread (rule 45).
pub(crate) fn run_docker_command(
    args: &[&str],
    timeout: Duration,
) -> Result<DockerOutput, DockerRunError> {
    let mut command = Command::new("docker");
    crate::platform::process::set_new_process_group(&mut command);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Err(DockerRunError::NotFound),
        Err(err) => return Err(DockerRunError::Io(err.to_string())),
    };

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_handle = thread::spawn(move || read_capped_pipe(stdout_pipe));
    let stderr_handle = thread::spawn(move || read_capped_pipe(stderr_pipe));

    let mut running = RunningDocker(Some(child));
    let deadline = Instant::now() + timeout;

    let status = loop {
        let Some(child) = running.0.as_mut() else {
            return Err(DockerRunError::Io("docker child handle missing".into()));
        };
        match child
            .try_wait()
            .map_err(|err| DockerRunError::Io(err.to_string()))?
        {
            Some(status) => {
                running.0 = None;
                break status;
            }
            None => {
                if Instant::now() >= deadline {
                    drop(running);
                    let _ = stdout_handle.join();
                    let _ = stderr_handle.join();
                    return Err(DockerRunError::Timeout);
                }
                thread::sleep(Duration::from_millis(20));
            }
        }
    };

    let stdout = stdout_handle.join().unwrap_or_default();
    let stderr = stderr_handle.join().unwrap_or_default();
    Ok(DockerOutput {
        success: status.success(),
        stdout,
        stderr,
    })
}

fn read_capped_pipe<R: Read>(pipe: Option<R>) -> String {
    let Some(pipe) = pipe else {
        return String::new();
    };
    let mut buf = Vec::new();
    let _ = pipe.take(MAX_DOCKER_OUTPUT_BYTES).read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).into_owned()
}

pub(crate) fn trim_reason(text: &str, fallback: &str) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let source = if collapsed.is_empty() {
        fallback
    } else {
        collapsed.as_str()
    };
    source.chars().take(MAX_REASON_CHARS).collect()
}

/// Probes the local Docker daemon (read-only) with a 2 s timeout. Blocking: call off the UI thread.
pub fn probe_docker() -> DockerStatus {
    probe_docker_with(run_docker_command)
}

/// Testable core of [`probe_docker`] accepting an injectable runner.
pub fn probe_docker_with(
    runner: impl FnOnce(&[&str], Duration) -> Result<DockerOutput, DockerRunError>,
) -> DockerStatus {
    match runner(
        &["info", "--format", "{{.ServerVersion}}"],
        DOCKER_PROBE_TIMEOUT,
    ) {
        Ok(out) if out.success => {
            let version = out.stdout.trim();
            if version.is_empty() {
                DockerStatus::Stopped {
                    reason: "docker daemon returned an empty version".into(),
                }
            } else {
                DockerStatus::Ready {
                    version: version.to_owned(),
                }
            }
        }
        Ok(out) => {
            let detail = if !out.stderr.trim().is_empty() {
                &out.stderr
            } else {
                &out.stdout
            };
            DockerStatus::Stopped {
                reason: trim_reason(detail, "docker daemon is not running"),
            }
        }
        Err(DockerRunError::NotFound) => DockerStatus::Missing {
            reason: "docker CLI not found".into(),
        },
        Err(DockerRunError::Timeout) => DockerStatus::Stopped {
            reason: format!(
                "docker info timed out after {} s",
                DOCKER_PROBE_TIMEOUT.as_secs()
            ),
        },
        Err(DockerRunError::Io(message)) => DockerStatus::Stopped {
            reason: trim_reason(&message, "docker info failed"),
        },
    }
}

fn error(field: &'static str, message: &str) -> CommandError {
    CommandError::Input {
        field,
        message: format!("{field}: {message}"),
    }
}

/// CLI runtime model ids are discovered at runtime (never a static list here).
pub fn models(_runtime: &str) -> Vec<String> {
    Vec::new()
}

/// No concrete default model is hardcoded for a CLI runtime.
pub fn default_model(_runtime: &str) -> &'static str {
    ""
}

fn runtime_label(runtime: &str) -> &str {
    match runtime {
        "claude" => "Claude Code",
        "agy" => "Google Antigravity",
        "codex" => "Codex (ChatGPT)",
        "cursor" => "Grok Build",
        "opencode" => "OpenCode",
        "commandcode" => "Command Code",
        "default" => "Default",
        _ => runtime,
    }
}

pub fn choices() -> Value {
    choices_with_docker(None)
}

pub fn choices_with_docker(docker: Option<&DockerStatus>) -> Value {
    let docker_json = docker.map_or_else(
        || json!({"status": "unknown", "reason": "Docker probe pending"}),
        DockerStatus::to_json,
    );
    json!({
        "runtimes": SpecialistRuntime::ALL.iter().filter(|r| r.as_str() != "default").map(|r| json!({"id": r.as_str(), "label": runtime_label(r.as_str()), "models": models(r.as_str()), "defaultModel": default_model(r.as_str())})).collect::<Vec<_>>(),
        "orchestratorEfforts": OrchestratorEffort::ALL.iter().map(|e| e.as_str()).collect::<Vec<_>>(),
        "specialistEfforts": SpecialistEffort::ALL.iter().map(|e| e.as_str()).collect::<Vec<_>>(),
        "sources": ["chatgpt", "openrouter", "custom"],
        "jevProviders": ["auto", "commandcode", "freellmapi", "openrouter"],
        "codeSandboxes": crate::settings::code_sandboxes(),
        "codeSandbox": {
            "backends": crate::settings::code_sandboxes(),
            "available": !crate::settings::code_sandboxes().is_empty(),
            "reason": crate::settings::code_sandbox_reason(),
        },
        "docker": docker_json,
    })
}

fn runtime_model(field: &'static str, _runtime: &str, model: &str) -> Result<(), CommandError> {
    if model.chars().count() > 200 {
        return Err(error(field, "model is too long"));
    }
    Ok(())
}

pub fn validate_chain(field: &'static str, value: &Value) -> Result<(), CommandError> {
    validate_chain_in(field, value, None, None)
}

pub fn validate_chain_in(
    field: &'static str,
    value: &Value,
    settings: Option<&serde_json::Map<String, Value>>,
    catalog: Option<&crate::models::ModelCatalog>,
) -> Result<(), CommandError> {
    let rows = value
        .as_array()
        .ok_or_else(|| error(field, "expected a list"))?;
    let resolve_provider = |id: &str| {
        if let Some(doc) = settings {
            crate::providers::resolve_doc(doc, id)
        } else {
            ada_llm::find(id).map(|p| crate::providers::ProviderInfo {
                id: p.id.to_owned(),
                label: p.label.to_owned(),
                base_url: p.base_url.to_owned(),
                key_required: p.key_required,
                default_model: String::new(),
                models: Vec::new(),
                efforts: Vec::new(),
                context_tokens: None,
                session_header: p.session_header,
            })
        }
    };
    for (index, row) in rows.iter().enumerate() {
        if field == "orchestratorChain" {
            let c: OrchestratorChoice = serde_json::from_value(row.clone())
                .map_err(|_| error(field, "invalid target fields"))?;
            c.validate()
                .map_err(|_| error(field, "invalid model or account length"))?;
            let info = resolve_provider(c.provider.as_str())
                .ok_or_else(|| error(field, "unknown fallback provider"))?;
            if let Some(runtime) = c.runtime {
                runtime_model(field, runtime.as_str(), &c.model)?;
                if c.source.is_some() && runtime != SpecialistRuntime::Codex {
                    return Err(error(field, "source is Codex only"));
                }
            } else {
                if index > 0
                    && crate::providers::opencode_plain_model_refusal(
                        &info.id,
                        c.model.trim(),
                        catalog.and_then(|catalog| catalog.free_for("opencode", c.model.trim())),
                    )
                    .is_some()
                {
                    return Err(error(
                        field,
                        "OpenCode free models are CLI-routed-only and cannot be HTTP fallback targets; keep one only as the primary CLI model or use a paid OpenCode model with a Console key",
                    ));
                }
                crate::providers::validate_info_model(&info, &c.model)
                    .map_err(|_| error(field, "model is not in the provider catalog"))?;
                if c.source.is_some() {
                    return Err(error(field, "source requires a Codex runtime"));
                }
            }
        } else {
            let c: SpecialistChoice = serde_json::from_value(row.clone())
                .map_err(|_| error(field, "invalid target fields"))?;
            c.validate()
                .map_err(|_| error(field, "invalid model, account or URL length"))?;
            if c.engine == Some(ada_domain::Engine::Api) {
                let info = c
                    .provider
                    .as_ref()
                    .and_then(|id| resolve_provider(id.as_str()))
                    .ok_or_else(|| error(field, "API target requires a known provider"))?;
                if crate::providers::opencode_plain_model_refusal(
                    &info.id,
                    c.model.trim(),
                    catalog.and_then(|catalog| catalog.free_for("opencode", c.model.trim())),
                )
                .is_some()
                {
                    return Err(error(
                        field,
                        "OpenCode free models are CLI-routed-only chat models and cannot be API specialist targets; use a paid OpenCode model with a Console key or another provider",
                    ));
                }
                crate::providers::validate_info_model(&info, &c.model)
                    .map_err(|_| error(field, "model is not in the provider catalog"))?;
            } else {
                // A CLI specialist draft may keep its model empty until the user writes one;
                // readiness and dispatch enforce the model, not settings validation.
                runtime_model(field, c.runtime.as_str(), &c.model)?;
            }
            if c.source.is_some() && c.runtime != SpecialistRuntime::Codex {
                return Err(error(field, "source is Codex only"));
            }
            if let Some(url) = &c.base_url
                && ((c.engine != Some(ada_domain::Engine::Api)
                    && c.source != Some(ada_domain::CodexSource::Custom))
                    || !(url.starts_with("http://") || url.starts_with("https://"))
                    || url.chars().any(char::is_whitespace))
            {
                return Err(error(field, "custom baseUrl must be HTTP(S)"));
            }
            if c.source == Some(ada_domain::CodexSource::Custom)
                && c.base_url.as_deref().is_none_or(str::is_empty)
            {
                return Err(error(field, "custom Codex requires baseUrl"));
            }
        }
    }
    Ok(())
}

/// Validate the edited primary after merging partial runtime/model posts.
pub fn validate_primary(doc: &Value, input: &Value) -> Result<(), CommandError> {
    validate_primary_with_catalog(doc, input, None)
}

/// [`validate_primary`] with the runtime model catalog for OpenCode free-model classification.
pub fn validate_primary_with_catalog(
    doc: &Value,
    input: &Value,
    catalog: Option<&crate::models::ModelCatalog>,
) -> Result<(), CommandError> {
    if input.get("specialistRuntime").is_some()
        || input.get("specialistModel").is_some()
        || input.get("specialistChain").is_some()
    {
        if doc["specialistChain"].as_array().is_none_or(Vec::is_empty) {
            let runtime = doc["specialistRuntime"].as_str().unwrap_or("").trim();
            if runtime != "default" {
                if ada_domain::SpecialistRuntime::parse(runtime).is_err() {
                    return Err(error("specialistRuntime", "unknown specialist runtime"));
                }
                // A CLI specialist keeps a valid draft with an empty model; readiness and
                // dispatch require a model when a turn is actually delegated.
                let model = doc["specialistModel"].as_str().unwrap_or("").trim();
                runtime_model("specialistModel", runtime, model)?;
            }
        } else {
            validate_chain_in("specialistChain", &doc["specialistChain"], None, catalog)?;
        }
    }
    Ok(())
}

/// A nonempty posted chain owns the primary. Empty chains leave the flat fallback unchanged.
/// Flat-only edits move the first target; the rest of the ordered array is preserved.
pub fn sync(doc: &mut Value, input: &Value) {
    for (chain, fields) in [
        (
            "orchestratorChain",
            vec![
                ("provider", "provider"),
                ("model", "model"),
                ("orchestratorEffort", "effort"),
            ],
        ),
        (
            "specialistChain",
            vec![
                ("specialistRuntime", "runtime"),
                ("specialistModel", "model"),
            ],
        ),
    ] {
        let primary = doc[chain].as_array().and_then(|a| a.first()).cloned();
        let Some(mut primary) = primary else {
            continue;
        };
        if input[chain].as_array().is_some_and(|a| !a.is_empty()) {
            for (flat, nested) in &fields {
                if let Some(value) = primary.get(*nested) {
                    doc[*flat] = value.clone();
                }
            }
        } else {
            for (flat, nested) in &fields {
                if input.get(*flat).is_some() {
                    primary[*nested] = doc[*flat].clone();
                }
            }
            if chain == "specialistChain"
                && primary["runtime"] != "codex"
                && let Some(o) = primary.as_object_mut()
            {
                o.remove("source");
                o.remove("baseUrl");
            }
            doc[chain][0] = primary;
        }
    }
}

