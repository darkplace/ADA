//! Deterministic Builder checks, per-round reports and structured refinement feedback.
//!
//! The evidence/claims/unknowns model and the bounded check/refinement loop are adapted from
//! Craft Anything v0.6.1 (`crates/ai/src/rebuild/self_check.rs`, `kinds/mod.rs`, dual licensed
//! MIT OR Apache-2.0). No code was copied:
//! this module implements ADA's own workspace checks, sandboxed command runner and artifact
//! layout under `<workspace>/.ada-runs/<run>/round-N.json`. It reuses the pipeline acceptance
//! types (`AcceptanceContract`, `AcceptanceReport`, `Claim`, `Unknown`, structured output
//! parsing) without coupling to the UI or the pipeline state.
use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use ada_store::redact::redact_text;
use serde_json::{Value, json};

use crate::pipeline::{
    AcceptanceConfig, AcceptanceContract, AcceptanceReport, BuiltinCheck, CheckKind, CheckResult,
    CheckSpec, Claim, Criterion, Unknown, analyze_web_accessibility, parse_skipped_output,
    parse_structured_output, skipped_line,
};
use crate::platform::process::kill_process_group;
use crate::platform::sandbox::{self, ProfileKind, SandboxBackend, SandboxSpec};

use super::recipe::Recipe;

// Script names follow the detected shell plan; POSIX hosts keep the `.ada-verify.sh` /
// `.ada-tests.sh` names through the plan.
/// Per-run Builder check artifacts, relative to the Builder workspace.
pub const RUNTIME_DIR: &str = ".ada-runs";

pub enum RoundOutcome {
    Report(AcceptanceReport),
    Cancelled,
}

fn sanitize_segment(value: &str) -> String {
    let sanitized: String = value
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    if sanitized.is_empty() {
        "run".into()
    } else {
        sanitized
    }
}

/// Relative path (inside the Builder workspace) of one round's report artifact.
pub fn round_artifact_relative(run_id: &str, round: u8) -> String {
    format!(
        "{RUNTIME_DIR}/{}/round-{round}.json",
        sanitize_segment(run_id)
    )
}

fn workspace_file_exists(workspace: &Path, output: &str) -> bool {
    let Ok(root) = workspace.canonicalize() else {
        return false;
    };
    let path = Path::new(output);
    if path
        .components()
        .any(|part| !matches!(part, std::path::Component::Normal(_)))
    {
        return false;
    }
    let is_file = |path: &Path| {
        path.canonicalize()
            .is_ok_and(|path| path.starts_with(&root) && path.is_file())
    };
    if !output.contains(['*', '?']) {
        return is_file(&root.join(path));
    }
    let prefix: std::path::PathBuf = output
        .split('/')
        .take_while(|part| !part.contains(['*', '?']))
        .collect();
    let start = root.join(prefix);
    if !start
        .canonicalize()
        .is_ok_and(|path| path.starts_with(&root))
    {
        return false;
    }
    walkdir::WalkDir::new(start)
        .follow_root_links(false)
        .into_iter()
        .filter_map(Result::ok)
        .any(|entry| {
            entry.file_type().is_file()
                && entry.path().strip_prefix(&root).is_ok_and(|relative| {
                    crate::tools::glob_match(output, &relative.to_string_lossy())
                })
                && is_file(entry.path())
        })
}

fn build_contract(
    workspace: &Path,
    recipe: Recipe,
    max_rounds: u8,
    config: &AcceptanceConfig,
) -> AcceptanceContract {
    let env = crate::prompt_env::PromptEnvironment::from_current(workspace);
    let plan = env.script_plan();
    let verify_script = plan.verify_name().to_owned();
    let tests_script = plan.tests_name().to_owned();
    let verify_command = plan.verify.command.clone();
    let tests_command = plan.tests.command.clone();
    let mut criteria = Vec::new();
    let mut checks = Vec::new();
    let mut unknowns = Vec::new();

    let outputs: Vec<String> = recipe
        .outputs()
        .iter()
        .map(|output| (*output).to_owned())
        .collect();
    for output in &outputs {
        criteria.push(Criterion {
            id: format!("output:{output}"),
            text: format!("Workspace output exists: `{output}`"),
            source: format!("recipe:{}", recipe.token()),
        });
    }
    if !outputs.is_empty() {
        checks.push(CheckSpec {
            id: "outputs".into(),
            kind: CheckKind::Outputs,
            title: format!("Expected outputs present: {}", outputs.join(", ")),
            command: None,
            builtin: Some(BuiltinCheck::Outputs {
                outputs: outputs.clone(),
            }),
            required: true,
            weight: 2,
        });
    }

    let extensions: Vec<String> = recipe
        .source_extensions()
        .iter()
        .map(|extension| (*extension).to_owned())
        .collect();
    criteria.push(Criterion {
        id: "check:project-files".into(),
        text: format!(
            "Workspace contains source files for a {} implementation",
            recipe.token()
        ),
        source: format!("recipe:{}", recipe.token()),
    });
    checks.push(CheckSpec {
        id: "project-files".into(),
        kind: CheckKind::Build,
        title: format!("Source files exist in the workspace for {}", recipe.token()),
        command: None,
        builtin: Some(BuiltinCheck::ProjectFiles {
            extensions: extensions.clone(),
        }),
        required: true,
        weight: 2,
    });

    criteria.push(Criterion {
        id: "check:verify-script".into(),
        text: format!("Workspace script `{verify_script}` builds and smoke-checks the result"),
        source: "builder".into(),
    });
    checks.push(CheckSpec {
        id: "verify-script".into(),
        kind: recipe.verify_kind(),
        title: if plan.available {
            format!("Run {verify_script}")
        } else {
            "Run verification script (no executable shell detected)".to_owned()
        },
        command: plan.available.then_some(verify_command.clone()),
        builtin: None,
        required: true,
        weight: 3,
    });

    if workspace.join(&tests_script).is_file() {
        criteria.push(Criterion {
            id: "check:tests".into(),
            text: format!("Workspace test script `{tests_script}` passes"),
            source: "builder".into(),
        });
        checks.push(CheckSpec {
            id: "tests".into(),
            kind: CheckKind::Tests,
            title: format!("Run {tests_script}"),
            command: plan.available.then_some(tests_command.clone()),
            builtin: None,
            required: false,
            weight: 1,
        });
    } else {
        unknowns.push(Unknown {
            id: "tests".into(),
            criterion: None,
            kind: Some(CheckKind::Tests),
            text: format!("No `{tests_script}` in the workspace; automated tests were not run."),
            value: Some(format!("{tests_script} missing")),
        });
    }

    if recipe.supports_web_accessibility() && config.web_accessibility.enabled {
        criteria.push(Criterion {
            id: "check:web-accessibility".into(),
            text: "Optional web accessibility claims pass: controls named, image alt, document lang"
                .into(),
            source: "builder".into(),
        });
    }

    AcceptanceContract {
        phase: "builder".into(),
        criteria,
        checks,
        unknowns,
        threshold: 1.0,
        max_rounds,
    }
}

fn execute_outputs(workspace: &Path, spec: &CheckSpec, outputs: &[String]) -> CheckResult {
    let mut claims = Vec::new();
    let mut first_error = None;
    for output in outputs {
        let present = workspace_file_exists(workspace, output);
        let missing = format!("missing output: {output}");
        if !present && first_error.is_none() {
            first_error = Some(missing.clone());
        }
        claims.push(Claim {
            id: format!("output:{output}"),
            criterion: Some(format!("output:{output}")),
            kind: CheckKind::Outputs,
            text: format!("Workspace output exists: {output}"),
            passed: present,
            expected: Some("file exists inside the workspace".into()),
            actual: Some(if present { "present".into() } else { missing }),
            artifact: None,
        });
    }
    let passed = claims.iter().all(|claim| claim.passed);
    CheckResult {
        id: spec.id.clone(),
        kind: spec.kind,
        title: spec.title.clone(),
        required: spec.required,
        weight: spec.weight,
        passed,
        exit_code: None,
        output: String::new(),
        error: first_error,
        claims,
        unknowns: Vec::new(),
    }
}

fn execute_project_files(
    workspace: &Path,
    recipe: Recipe,
    spec: &CheckSpec,
    extensions: &[String],
) -> CheckResult {
    let excluded = ["node_modules", "dist", "target", ".git", ".ada", RUNTIME_DIR];
    let mut found = None;
    for entry in walkdir::WalkDir::new(workspace)
        .follow_root_links(false)
        .into_iter()
        .filter_map(Result::ok)
    {
        if !entry.file_type().is_file() {
            continue;
        }
        let Ok(relative) = entry.path().strip_prefix(workspace) else {
            continue;
        };
        let skipped = relative.components().any(|component| match component {
            std::path::Component::Normal(name) => {
                let name = name.to_string_lossy();
                name.starts_with('.') || excluded.contains(&name.as_ref())
            }
            _ => false,
        });
        if skipped {
            continue;
        }
        let extension = entry
            .path()
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if extensions
            .iter()
            .any(|wanted| wanted.eq_ignore_ascii_case(&extension))
        {
            found = Some(relative.to_string_lossy().into_owned());
            break;
        }
    }
    let passed = found.is_some();
    let claim = Claim {
        id: "project-files".into(),
        criterion: Some("check:project-files".into()),
        kind: CheckKind::Build,
        text: format!(
            "Workspace contains at least one source file for {}",
            recipe.token()
        ),
        passed,
        expected: Some(format!(
            "at least one non-hidden file with extension: {}",
            extensions.join(", ")
        )),
        actual: Some(found.unwrap_or_else(|| "none found".into())),
        artifact: None,
    };
    CheckResult {
        id: spec.id.clone(),
        kind: spec.kind,
        title: spec.title.clone(),
        required: spec.required,
        weight: spec.weight,
        passed,
        exit_code: None,
        output: String::new(),
        error: (!passed).then(|| format!("no workspace source files found for {}", recipe.token())),
        claims: vec![claim],
        unknowns: Vec::new(),
    }
}

struct CheckSandbox {
    command: sandbox::SandboxCommand,
    _home: Option<tempfile::TempDir>,
    _profile: Option<tempfile::NamedTempFile>,
}

fn sandbox_command(root: &Path, script: &str) -> io::Result<CheckSandbox> {
    let os = crate::platform::dirs::TargetOs::current();
    let env = crate::runtime_env::current();
    let invocation = env.default_invocation().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::Unsupported,
            "no shell was detected in the runtime environment; Builder check refused",
        )
    })?;
    let resolved = sandbox::resolve_backend()
        .map_err(|message| io::Error::new(io::ErrorKind::Unsupported, message))?;
    match resolved.backend {
        SandboxBackend::Bwrap => {
            let mut command = sandbox::SandboxCommand::new(&resolved.program);
            command
                .env_clear()
                .env("PATH", "/usr/local/bin:/usr/bin:/bin")
                .env("HOME", "/tmp")
                .env("LC_ALL", "C.UTF-8")
                .args([
                    "--unshare-all",
                    "--die-with-parent",
                    "--new-session",
                    "--dev",
                    "/dev",
                    "--proc",
                    "/proc",
                    "--tmpfs",
                    "/tmp",
                    "--tmpfs",
                    "/home",
                ]);
            for path in [
                "/usr",
                "/bin",
                "/sbin",
                "/lib",
                "/lib64",
                "/etc/ld.so.cache",
            ] {
                if Path::new(path).exists() {
                    command.args(["--ro-bind", path, path]);
                }
            }
            command
                .arg("--bind")
                .arg(root)
                .arg(root)
                .arg("--chdir")
                .arg(root);
            command.arg("--").arg(&invocation.program);
            command.args(&invocation.args_prefix);
            command.arg(script);
            Ok(CheckSandbox {
                command,
                _home: None,
                _profile: None,
            })
        }
        SandboxBackend::SandboxExec => {
            let home = tempfile::Builder::new()
                .prefix("ada-check-home-")
                .tempdir()?;
            let _ = crate::platform::fs::set_private_dir_mode(home.path());
            let mut args = invocation.args_prefix.clone();
            args.push(script.to_owned());
            let spec = SandboxSpec {
                kind: ProfileKind::BuilderCheck,
                root: root.to_path_buf(),
                root_writable: true,
                run_home: home.path().to_path_buf(),
                readonly_source: None,
                network: false,
                extra_read_only: Vec::new(),
                extra_write: Vec::new(),
                executable: invocation.program.clone(),
                args,
                host_home: crate::platform::dirs::home_dir(),
            };
            let plan = sandbox::sandbox_exec_plan(&spec, &resolved.program).map_err(|_| {
                io::Error::new(io::ErrorKind::Other, "cannot create the sandbox profile")
            })?;
            let mut command = plan.command;
            command
                .env_clear()
                .env("PATH", sandbox::default_path(os))
                .env("HOME", home.path())
                .env("TMPDIR", home.path())
                .env("LC_ALL", "C.UTF-8");
            Ok(CheckSandbox {
                command,
                _home: Some(home),
                _profile: plan.profile,
            })
        }
        SandboxBackend::Windows => {
            let home = tempfile::Builder::new()
                .prefix("ada-check-home-")
                .tempdir()?;
            let _ = crate::platform::fs::set_private_dir_mode(home.path());
            let mut args = invocation.args_prefix.clone();
            args.push(script.to_owned());
            let spec = SandboxSpec {
                kind: ProfileKind::BuilderCheck,
                root: root.to_path_buf(),
                root_writable: true,
                run_home: home.path().to_path_buf(),
                readonly_source: None,
                network: false,
                extra_read_only: Vec::new(),
                extra_write: Vec::new(),
                executable: invocation.program.clone(),
                args,
                host_home: crate::platform::dirs::home_dir(),
            };
            let mut command = sandbox::SandboxCommand::new(&invocation.program);
            command.args(&invocation.args_prefix);
            command.arg(script);
            command
                .confine_windows(&spec, &resolved)
                .map_err(|message| io::Error::new(io::ErrorKind::Unsupported, message))?;
            command
                .env_clear()
                .env("PATH", sandbox::default_path(os))
                .env("HOME", home.path())
                .env("LC_ALL", "C.UTF-8");
            for (key, value) in sandbox::windows_runtime_env(home.path(), home.path()) {
                command.env(key, value);
            }
            Ok(CheckSandbox {
                command,
                _home: Some(home),
                _profile: None,
            })
        }
        SandboxBackend::Unsupported => Err(io::Error::new(
            io::ErrorKind::Unsupported,
            sandbox::unavailable_message(os, "Builder check"),
        )),
    }
}

struct ShellRun {
    ok: bool,
    exit_code: Option<i32>,
    output: String,
    error: Option<String>,
    raw: String,
}

fn push_check_output(
    last: &mut VecDeque<u8>,
    raw_buffer: &mut VecDeque<u8>,
    chunk: &[u8],
    cap: usize,
    raw_cap: usize,
) {
    let excess = (last.len() + chunk.len()).saturating_sub(cap);
    last.drain(..excess);
    last.extend(chunk);
    let raw_excess = (raw_buffer.len() + chunk.len()).saturating_sub(raw_cap);
    raw_buffer.drain(..raw_excess);
    raw_buffer.extend(chunk);
}

/// Runs a workspace script inside the portable offline OS sandbox the pipeline gates use:
/// no host root, no host HOME, no network, only the Builder workspace writable. Polls
/// `cancel` every few milliseconds and always kills the whole process group/job.
fn run_shell(
    workspace: &Path,
    script: &str,
    timeout: Duration,
    cancel: &AtomicBool,
) -> Result<Option<ShellRun>, String> {
    const CAP: usize = 8192;
    const RAW_CAP: usize = 65536;
    let root = workspace
        .canonicalize()
        .map_err(|error| format!("cannot access the Builder workspace: {error}"))?;
    let CheckSandbox {
        mut command,
        _home,
        _profile,
    } = sandbox_command(&root, script).map_err(|error| error.to_string())?;
    command.new_process_group();
    let mut child = command
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .current_dir(&root)
        .stdin(sandbox::SandboxStdio::Null)
        .stdout(sandbox::SandboxStdio::Piped)
        .stderr(sandbox::SandboxStdio::Piped)
        .spawn()
        .map_err(|error| format!("cannot start the check command: {error}"))?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| "cannot capture check output".to_owned())?;
    let mut stderr = child
        .stderr
        .take()
        .ok_or_else(|| "cannot capture check output".to_owned())?;
    let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
    let tx_out = tx.clone();
    let stdout_reader = std::thread::spawn(move || {
        let mut buffer = [0u8; 4096];
        loop {
            match stdout.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => {
                    if tx_out.send(buffer[..count].to_vec()).is_err() {
                        break;
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
    });
    let stderr_reader = std::thread::spawn(move || {
        let mut buffer = [0u8; 4096];
        loop {
            match stderr.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => {
                    if tx.send(buffer[..count].to_vec()).is_err() {
                        break;
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
    });

    let deadline = Instant::now() + timeout;
    let mut last: VecDeque<u8> = VecDeque::with_capacity(CAP);
    let mut raw_buffer: VecDeque<u8> = VecDeque::with_capacity(RAW_CAP);
    let mut status = None;
    let mut cancelled = false;
    loop {
        match child.try_wait() {
            Ok(Some(finished)) => status = Some(finished),
            Ok(None) => {}
            Err(error) => {
                kill_process_group(child.id());
                let _ = child.wait();
                return Err(format!("cannot wait for the check command: {error}"));
            }
        }
        while let Ok(chunk) = rx.try_recv() {
            push_check_output(&mut last, &mut raw_buffer, &chunk, CAP, RAW_CAP);
        }
        if cancel.load(Ordering::SeqCst) {
            cancelled = true;
            break;
        }
        if status.is_some() || Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    kill_process_group(child.id());
    let _ = child.wait();
    let _ = stdout_reader.join();
    let _ = stderr_reader.join();
    while let Ok(chunk) = rx.try_recv() {
        push_check_output(&mut last, &mut raw_buffer, &chunk, CAP, RAW_CAP);
    }
    if cancelled {
        return Ok(None);
    }
    let raw = String::from_utf8_lossy(raw_buffer.make_contiguous()).into_owned();
    let output = String::from_utf8_lossy(last.make_contiguous());
    let lines: Vec<&str> = output.lines().rev().take(20).collect();
    let output = redact_text(&lines.into_iter().rev().collect::<Vec<_>>().join("\n"));
    let ok = status.is_some_and(|finished| finished.success());
    let exit_code = status.and_then(|finished| finished.code());
    let error = match status {
        None => Some(format!(
            "The check timed out after {} seconds.",
            timeout.as_secs()
        )),
        Some(finished) if !ok => Some(format!("Check failed ({finished}).")),
        _ => None,
    };
    Ok(Some(ShellRun {
        ok,
        exit_code,
        output,
        error,
        raw,
    }))
}

fn execute_command(
    workspace: &Path,
    spec: &CheckSpec,
    command: &str,
    timeout: Duration,
    cancel: &AtomicBool,
) -> Result<Option<CheckResult>, String> {
    let criterion = format!("check:{}", spec.id);
    let script = command.split_whitespace().last().unwrap_or(command);
    let script_path = Path::new(script);
    if script_path.components().count() == 1 && !workspace.join(script_path).is_file() {
        let missing = format!("missing output: {script}");
        let claim = Claim {
            id: format!("{}:exists", spec.id),
            criterion: Some(criterion),
            kind: spec.kind,
            text: format!("Workspace script {script} exists and runs"),
            passed: false,
            expected: Some(format!("{script} present in the workspace")),
            actual: Some(missing.clone()),
            artifact: None,
        };
        return Ok(Some(CheckResult {
            id: spec.id.clone(),
            kind: spec.kind,
            title: spec.title.clone(),
            required: spec.required,
            weight: spec.weight,
            passed: false,
            exit_code: None,
            output: String::new(),
            error: Some(missing),
            claims: vec![claim],
            unknowns: Vec::new(),
        }));
    }
    let run = match run_shell(workspace, command, timeout, cancel) {
        Ok(Some(run)) => run,
        Ok(None) => return Ok(None),
        Err(error) => {
            let claim = Claim {
                id: format!("{}:exit", spec.id),
                criterion: Some(criterion),
                kind: spec.kind,
                text: format!("Command exits 0: {command}"),
                passed: false,
                expected: Some("exit code 0".into()),
                actual: Some(error.clone()),
                artifact: None,
            };
            return Ok(Some(CheckResult {
                id: spec.id.clone(),
                kind: spec.kind,
                title: spec.title.clone(),
                required: spec.required,
                weight: spec.weight,
                passed: false,
                exit_code: None,
                output: String::new(),
                error: Some(error),
                claims: vec![claim],
                unknowns: Vec::new(),
            }));
        }
    };
    let skip_markers = parse_skipped_output(&run.raw);
    if let Some(marker) = skip_markers.iter().find(|marker| marker.id == spec.id) {
        let mut skipped = CheckResult::skipped(
            &spec.id,
            spec.kind,
            &spec.title,
            spec.required,
            spec.weight,
            marker.reason.clone(),
            marker.no_tests_ran,
        );
        skipped.output = run.output.clone();
        return Ok(Some(skipped));
    }
    let (parsed_claims, unknowns) = parse_structured_output(&run.raw, spec.kind);
    let mut claims = Vec::with_capacity(1 + parsed_claims.len());
    claims.push(Claim {
        id: format!("{}:exit", spec.id),
        criterion: Some(criterion),
        kind: spec.kind,
        text: format!("Command exits 0: {command}"),
        passed: run.ok,
        expected: Some("exit code 0".into()),
        actual: Some(match run.exit_code {
            Some(code) => format!("exit code {code}"),
            None => run
                .error
                .clone()
                .unwrap_or_else(|| "no exit code".into()),
        }),
        artifact: None,
    });
    claims.extend(parsed_claims);
    let claims_ok = claims.iter().all(|claim| claim.passed);
    let passed = run.ok && claims_ok;
    let error = if run.ok && !claims_ok {
        let failed = claims
            .iter()
            .filter(|claim| !claim.passed)
            .map(|claim| format!("[{}] {}", claim.id, claim.text))
            .collect::<Vec<_>>()
            .join("; ");
        Some(format!("Failed claims: {failed}"))
    } else {
        run.error.clone()
    };
    let mut output = run.output;
    for marker in skip_markers
        .iter()
        .filter(|marker| marker.id != spec.id)
    {
        let line = skipped_line(marker);
        if !output.lines().any(|existing| existing.trim() == line) {
            if !output.is_empty() {
                output.push('\n');
            }
            output.push_str(&line);
        }
    }
    Ok(Some(CheckResult {
        id: spec.id.clone(),
        kind: spec.kind,
        title: spec.title.clone(),
        required: spec.required,
        weight: spec.weight,
        passed,
        exit_code: run.exit_code,
        output,
        error,
        claims,
        unknowns,
    }))
}

fn priorities(report: &AcceptanceReport) -> Vec<Value> {
    let mut failed: Vec<&CheckResult> = report
        .checks
        .iter()
        .filter(|check| !check.passed && !check.is_skipped())
        .collect();
    failed.sort_by_key(|check| {
        (
            if check.required { 0 } else { 1 },
            std::cmp::Reverse(check.weight),
        )
    });
    failed
        .iter()
        .enumerate()
        .map(|(index, check)| {
            let claims: Vec<Value> = check
                .claims
                .iter()
                .filter(|claim| !claim.passed)
                .map(|claim| {
                    json!({
                        "id": claim.id,
                        "text": claim.text,
                        "expected": claim.expected,
                        "actual": claim.actual,
                        "artifact": claim.artifact,
                    })
                })
                .collect();
            json!({
                "priority": format!("P{}", index + 1),
                "checkId": check.id,
                "kind": check.kind.label(),
                "title": check.title,
                "required": check.required,
                "weight": check.weight,
                "exitCode": check.exit_code,
                "error": check.error,
                "claims": claims,
            })
        })
        .collect()
}

/// Writes one round's report under `<workspace>/.ada-runs/<run>/round-N.json` with the
/// prioritized failures added to the serialized report. Never writes into the ADA repository.
fn write_round_artifact(workspace: &Path, report: &AcceptanceReport) -> io::Result<()> {
    let relative = report
        .artifacts
        .first()
        .ok_or_else(|| io::Error::other("Builder check artifact has no path"))?;
    let path = workspace.join(relative);
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("Builder check artifact has no parent directory"))?;
    std::fs::create_dir_all(parent)?;
    let mut value = serde_json::to_value(report).map_err(io::Error::other)?;
    if let Some(object) = value.as_object_mut() {
        object.insert("priorities".into(), json!(priorities(report)));
    }
    let bytes = serde_json::to_vec_pretty(&value).map_err(io::Error::other)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(&bytes)?;
    file.flush()?;
    file.persist(&path).map_err(|error| error.error)?;
    Ok(())
}

/// Evaluates the deterministic workspace checks for one Builder round and writes the report
/// artifact inside the workspace. `Err` is an unexpected writer/setup failure; failed checks
/// are a normal report with `passed = false` and `refinable`/`stop_reason`.
pub fn evaluate(
    workspace: &Path,
    recipe: Recipe,
    run_id: &str,
    round: u8,
    total_attempts: u8,
    timeout: Duration,
    cancel: &AtomicBool,
) -> Result<RoundOutcome, String> {
    let config = AcceptanceConfig::load(workspace);
    let contract = build_contract(workspace, recipe, total_attempts.max(1), &config);
    let mut results = Vec::with_capacity(contract.checks.len() + 1);
    for spec in &contract.checks {
        if cancel.load(Ordering::SeqCst) {
            return Ok(RoundOutcome::Cancelled);
        }
        let result = match &spec.builtin {
            Some(BuiltinCheck::Outputs { outputs }) => {
                execute_outputs(workspace, spec, outputs)
            }
            Some(BuiltinCheck::ProjectFiles { extensions }) => {
                execute_project_files(workspace, recipe, spec, extensions)
            }
            Some(BuiltinCheck::RenderAssets { .. }) => CheckResult {
                id: spec.id.clone(),
                kind: spec.kind,
                title: spec.title.clone(),
                required: spec.required,
                weight: spec.weight,
                passed: false,
                exit_code: None,
                output: String::new(),
                error: Some("render asset checks are not part of Builder checks".into()),
                claims: Vec::new(),
                unknowns: Vec::new(),
            },
            None => match spec.command.as_deref() {
                Some(command) => match execute_command(workspace, spec, command, timeout, cancel)? {
                    Some(result) => result,
                    None => return Ok(RoundOutcome::Cancelled),
                },
                None => {
                    let error = "No executable shell was detected in the runtime environment; this check could not run.".to_owned();
                    CheckResult {
                        id: spec.id.clone(),
                        kind: spec.kind,
                        title: spec.title.clone(),
                        required: spec.required,
                        weight: spec.weight,
                        passed: false,
                        exit_code: None,
                        output: String::new(),
                        error: Some(error.clone()),
                        claims: vec![Claim {
                            id: format!("{}:not-run", spec.id),
                            criterion: Some(format!("check:{}", spec.id)),
                            kind: spec.kind,
                            text: format!("Check {} ran with a detected shell", spec.id),
                            passed: false,
                            expected: Some("executable shell detected".into()),
                            actual: Some("no shell detected".into()),
                            artifact: None,
                        }],
                        unknowns: vec![Unknown {
                            id: spec.id.clone(),
                            criterion: Some(format!("check:{}", spec.id)),
                            kind: Some(spec.kind),
                            text: error,
                            value: None,
                        }],
                    }
                },
            },
        };
        results.push(result);
    }
    if recipe.supports_web_accessibility() && config.web_accessibility.enabled {
        let mut claims = analyze_web_accessibility(workspace, &config.web_accessibility);
        for claim in &mut claims {
            claim.criterion = Some("check:web-accessibility".into());
        }
        let passed = !claims.is_empty() && claims.iter().all(|claim| claim.passed);
        let error = if passed {
            None
        } else {
            let failed = claims
                .iter()
                .filter(|claim| !claim.passed)
                .map(|claim| format!("[{}] {}", claim.id, claim.text))
                .collect::<Vec<_>>()
                .join("; ");
            Some(if failed.is_empty() {
                "No optional web accessibility claim was enabled.".into()
            } else {
                format!("Failed claims: {failed}")
            })
        };
        results.push(CheckResult {
            id: "web-accessibility".into(),
            kind: CheckKind::Accessibility,
            title: "Optional web accessibility claims".into(),
            required: false,
            weight: 1,
            passed,
            exit_code: None,
            output: String::new(),
            error,
            claims,
            unknowns: Vec::new(),
        });
    }

    let mut report = AcceptanceReport::assemble(run_id, &contract, round, results, Vec::new());
    let artifact = round_artifact_relative(run_id, round);
    report.artifacts = vec![artifact.clone()];
    for check in &mut report.checks {
        for claim in &mut check.claims {
            claim.artifact = Some(artifact.clone());
        }
    }
    for claim in &mut report.claims {
        claim.artifact = Some(artifact.clone());
    }
    write_round_artifact(workspace, &report).map_err(|error| {
        format!("cannot write the Builder check artifact {artifact}: {error}")
    })?;
    Ok(RoundOutcome::Report(report))
}

/// Resumable JSON summary of one real `AcceptanceReport` for the run contract (`rounds` in
/// `run_json`/snapshot/events): round, verdict, score/threshold, refinable, optional stopReason,
/// artifacts, claims, unknowns and checks. Pure conversion; no check is rerun.
pub fn round_summary(report: &AcceptanceReport) -> Value {
    let claims: Vec<Value> = report
        .claims
        .iter()
        .map(|claim| {
            let mut out = json!({
                "id": claim.id,
                "kind": claim.kind.label(),
                "text": claim.text,
                "passed": claim.passed,
            });
            if let Some(expected) = &claim.expected {
                out["expected"] = json!(expected);
            }
            if let Some(actual) = &claim.actual {
                out["actual"] = json!(actual);
            }
            if let Some(artifact) = &claim.artifact {
                out["artifact"] = json!(artifact);
            }
            out
        })
        .collect();
    let unknowns: Vec<Value> = report
        .unknowns
        .iter()
        .map(|unknown| {
            let mut out = json!({
                "id": unknown.id,
                "text": unknown.text,
            });
            if let Some(kind) = unknown.kind {
                out["kind"] = json!(kind.label());
            }
            if let Some(value) = &unknown.value {
                out["value"] = json!(value);
            }
            out
        })
        .collect();
    let checks: Vec<Value> = report
        .checks
        .iter()
        .map(|check| {
            let mut out = json!({
                "id": check.id,
                "kind": check.kind.label(),
                "title": check.title,
                "required": check.required,
                "passed": check.passed,
            });
            if let Some(exit_code) = check.exit_code {
                out["exitCode"] = json!(exit_code);
            }
            if let Some(error) = &check.error {
                out["error"] = json!(error);
            }
            if check.is_skipped() {
                out["skipped"] = json!(true);
                out["skipReason"] = json!(check.skip_reason().unwrap_or("skipped"));
                out["noTestsRan"] = json!(check.no_tests_ran());
            }
            out
        })
        .collect();
    let skipped: Vec<Value> = report
        .skipped
        .iter()
        .map(|entry| {
            let mut out = json!({
                "id": entry.id,
                "reason": entry.reason,
                "required": entry.required,
                "noTestsRan": entry.no_tests_ran,
            });
            if let Some(kind) = entry.kind {
                out["kind"] = json!(kind.label());
            }
            if let Some(title) = &entry.title {
                out["title"] = json!(title);
            }
            out
        })
        .collect();
    let mut out = json!({
        "round": report.round,
        "passed": report.passed,
        "score": report.score,
        "threshold": report.threshold,
        "refinable": report.refinable,
        "artifacts": report.artifacts,
        "claims": claims,
        "unknowns": unknowns,
        "checks": checks,
    });
    if !skipped.is_empty() {
        out["skipped"] = json!(skipped);
    }
    if report.no_tests_ran {
        out["noTestsRan"] = json!(true);
    }
    if let Some(reason) = &report.stop_reason {
        out["stopReason"] = json!(reason);
    }
    out
}

/// Structured refinement prompt for the next round: priorities, failed checks and claims with
/// exact expected/actual values, artifact paths, unknowns and the final self-check instruction.
pub fn feedback(
    report: &AcceptanceReport,
    workspace: &Path,
    env: &crate::prompt_env::PromptEnvironment,
) -> String {
    let remaining = report.max_rounds.saturating_sub(report.round + 1);
    let mut out = format!(
        "Check round {} of {} failed. Score {:.2} below threshold {:.2}. Refinement attempts remaining after this failed round: {}.\n",
        report.round + 1,
        report.max_rounds,
        report.score,
        report.threshold,
        remaining
    );
    if let Some(reason) = &report.stop_reason {
        out.push_str(&format!("Stop reason: {reason}\n"));
    }
    if let Some(artifact) = report.artifacts.first() {
        out.push_str(&format!(
            "Builder check report artifact (relative to the workspace): {artifact}\n"
        ));
    }
    let mut failed_checks: Vec<&CheckResult> = report
        .checks
        .iter()
        .filter(|check| !check.passed && !check.is_skipped())
        .collect();
    failed_checks.sort_by_key(|check| {
        (
            if check.required { 0 } else { 1 },
            std::cmp::Reverse(check.weight),
        )
    });
    if !failed_checks.is_empty() {
        out.push_str("\nPrioritized failures (fix the highest priority first):\n");
        for (index, check) in failed_checks.iter().enumerate() {
            out.push_str(&format!(
                "P{} [{}] {} ({}){}\n",
                index + 1,
                check.kind.label(),
                check.id,
                check.title,
                if check.required { ", required" } else { "" }
            ));
            if let Some(code) = check.exit_code {
                out.push_str(&format!("  exit code: {code}\n"));
            }
            if let Some(error) = &check.error {
                out.push_str(&format!("  error: {error}\n"));
            }
            for claim in check.claims.iter().filter(|claim| !claim.passed) {
                out.push_str(&format!("  claim {}: FAILED — {}\n", claim.id, claim.text));
                if let Some(expected) = &claim.expected {
                    out.push_str(&format!("    expected: {expected}\n"));
                }
                if let Some(actual) = &claim.actual {
                    out.push_str(&format!("    actual: {actual}\n"));
                }
                if let Some(artifact) = &claim.artifact {
                    out.push_str(&format!("    artifact: {artifact}\n"));
                }
            }
        }
    }
    let failed_claims: Vec<&Claim> = report.claims.iter().filter(|claim| !claim.passed).collect();
    if !failed_claims.is_empty() {
        out.push_str("\nFailed claims summary:\n");
        for claim in failed_claims {
            out.push_str(&format!("- [{}] {}", claim.id, claim.text));
            if let Some(expected) = &claim.expected {
                out.push_str(&format!(" | expected={expected}"));
            }
            if let Some(actual) = &claim.actual {
                out.push_str(&format!(" | actual={actual}"));
            }
            if let Some(artifact) = &claim.artifact {
                out.push_str(&format!(" | artifact={artifact}"));
            }
            out.push('\n');
        }
    }
    if !report.unknowns.is_empty() {
        out.push_str("\nUnknowns (not verified; do not present them as done):\n");
        for unknown in report.unknowns.iter().take(25) {
            out.push_str(&format!("- [{}] {}", unknown.id, unknown.text));
            if let Some(value) = &unknown.value {
                out.push_str(&format!(" | value={value}"));
            }
            out.push('\n');
        }
    }
    if !report.skipped.is_empty() {
        out.push_str("\nSkipped checks (not failures; not verified, do not present them as passed):\n");
        for entry in report.skipped.iter().take(25) {
            out.push_str(&format!("- [{}] {}", entry.id, entry.reason));
            if entry.no_tests_ran {
                out.push_str(" | no tests ran");
            }
            out.push('\n');
        }
    }
    let plan = env.script_plan();
    if plan.available {
        out.push_str(&format!(
            "\nFix the failures above inside the Builder workspace: {}. Run `{}` (and `{}` when present) before finishing; keep every requirement from the request; if something still cannot be verified, report it under unknowns instead of claiming success.\n",
            workspace.display(),
            plan.verify.command,
            plan.tests.command
        ));
    } else {
        out.push_str(&format!(
            "\nFix the failures above inside the Builder workspace: {}. No executable shell was detected, so `{}` and `{}` cannot run here; use the available native checks and report every unverified item under unknowns instead of claiming success.\n",
            workspace.display(),
            plan.verify_name(),
            plan.tests_name()
        ));
    }
    let redacted = redact_text(&out);
    redacted.chars().take(12000).collect()
}

