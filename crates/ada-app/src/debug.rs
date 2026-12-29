//! Diagnostic metadata for the desktop host and the headless CLI. Only the enums and numeric
//! fields below enter the journal. Request bodies, paths, error messages and environment values
//! stay at their sources.

use std::collections::{BTreeMap, VecDeque};
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{
    OnceLock,
    mpsc::{self, SyncSender, TrySendError},
};
use std::time::Duration;

use nsh_engine::HostCall;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub(crate) const COMMAND: &str = "ada.debug.report";
pub(crate) const LOG_FILE: &str = "debug.jsonl";
const RING_SIZE: usize = 500;
const COMPACT_INTERVAL: usize = 500;
const REPORT_ERRORS: usize = 50;
const MAX_LOG_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Subsystem {
    Host,
    Views,
    Store,
    Locks,
    Builder,
    Engines,
    Comfyui,
    LocalEngine,
    Media,
    Chat,
    Terminal,
    Plugins,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum State {
    NotChecked,
    Ready,
    Missing,
    Unreachable,
    Failed,
    NotConfigured,
}

impl State {
    pub(crate) fn from_probe(state: &str) -> Self {
        match state {
            "ready" => Self::Ready,
            "missing" | "not-installed" => Self::Missing,
            "unreachable" => Self::Unreachable,
            "no-url" => Self::NotConfigured,
            _ => Self::Failed,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Level {
    Info,
    Warn,
    Error,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Event {
    Started,
    Stopped,
    Mounted,
    StartupFailed,
    CallbackFailed,
    DeliveryFailed,
    Reloaded,
    MutationFailed,
    Acquired,
    Released,
    LockFailed,
    Probe,
    OperationStarted,
    OperationFinished,
    OperationCancelled,
    OperationFailed,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum Hook {
    AdaOpenTask,
    AdaPanel,
    AdaOpenAsset,
    AdaScreen,
    AdaSettingsGroup,
    AdaCloud,
    AdaStudio,
    AdaStudioBrief,
    AdaWorldMode,
    AdaSkipSetup,
    AdaBuilderRequest,
    AdaTerminalCmd,
    AdaTerminalTrace,
    AdaLayoutDebug,
    AdaNshBundle,
    AdaKeyring,
    AdaLocale,
    AdaTheme,
}

fn active_hooks() -> Vec<Hook> {
    let hooks = crate::snapshot::DevHooks::from_env();
    [
        (Hook::AdaOpenTask, hooks.open_task.is_some()),
        (Hook::AdaPanel, hooks.panel.is_some()),
        (Hook::AdaOpenAsset, hooks.open_asset.is_some()),
        (Hook::AdaScreen, hooks.screen.is_some()),
        (Hook::AdaSettingsGroup, hooks.settings_group.is_some()),
        (Hook::AdaCloud, hooks.cloud),
        (Hook::AdaStudio, hooks.studio),
        (Hook::AdaStudioBrief, hooks.studio_brief.is_some()),
        (Hook::AdaWorldMode, hooks.world_mode.is_some()),
        (Hook::AdaSkipSetup, hooks.skip_setup),
        (Hook::AdaBuilderRequest, hooks.builder_request.is_some()),
        (Hook::AdaTerminalCmd, debug_override("ADA_TERMINAL_CMD")),
        (
            Hook::AdaTerminalTrace,
            std::env::var_os("ADA_TERMINAL_TRACE").is_some(),
        ),
        (
            Hook::AdaLayoutDebug,
            std::env::var("ADA_LAYOUT_DEBUG").as_deref() == Ok("1"),
        ),
        (Hook::AdaNshBundle, debug_override("ADA_NSH_BUNDLE")),
        (
            Hook::AdaKeyring,
            cfg!(debug_assertions) && std::env::var("ADA_KEYRING").as_deref() == Ok("memory"),
        ),
        (
            Hook::AdaTheme,
            std::env::var("ADA_THEME")
                .is_ok_and(|theme| crate::settings::THEMES.iter().any(|(id, _)| *id == theme)),
        ),
        (
            Hook::AdaLocale,
            std::env::var("ADA_LOCALE").is_ok_and(|s| !s.trim().is_empty()),
        ),
    ]
    .into_iter()
    .filter_map(|(hook, active)| active.then_some(hook))
    .collect()
}

fn debug_override(name: &str) -> bool {
    cfg!(debug_assertions) && std::env::var_os(name).is_some_and(|value| !value.is_empty())
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Line {
    timestamp: i64,
    level: Level,
    subsystem: Subsystem,
    event: Event,
    #[serde(skip_serializing_if = "Option::is_none")]
    state: Option<State>,
    #[serde(skip_serializing_if = "Option::is_none")]
    available: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    missing: Option<usize>,
}

impl Line {
    fn new(subsystem: Subsystem, level: Level, event: Event) -> Self {
        Self {
            timestamp: crate::usage::now_ms(),
            level,
            subsystem,
            event,
            state: None,
            available: None,
            missing: None,
        }
    }
}

// This record keeps the hook list and last observations available even if a subsystem is busy.
#[derive(Clone, Default, Deserialize, Serialize)]
struct Observations {
    pid: u32,
    hooks: Vec<Hook>,
    probes: BTreeMap<Subsystem, Line>,
    #[serde(default)]
    errors: VecDeque<Line>,
}

#[derive(Deserialize, Serialize)]
#[serde(untagged)]
enum Entry {
    Event(Line),
    Observations(Observations),
}

#[derive(Default)]
struct History {
    rings: BTreeMap<Subsystem, VecDeque<(u64, Line)>>,
    next: u64,
    observed: Observations,
}

impl History {
    fn push(&mut self, line: Line) {
        if line.state.is_some() {
            self.observed.probes.insert(line.subsystem, line.clone());
        }
        if line.level == Level::Error {
            if self.observed.errors.len() == REPORT_ERRORS {
                self.observed.errors.pop_back();
            }
            self.observed.errors.push_front(line.clone());
        }
        let ring = self.rings.entry(line.subsystem).or_default();
        if ring.len() == RING_SIZE {
            ring.pop_front();
        }
        ring.push_back((self.next, line));
        self.next += 1;
    }

    fn ordered(&self) -> Vec<&Line> {
        let mut lines = self.rings.values().flatten().collect::<Vec<_>>();
        lines.sort_unstable_by_key(|(sequence, _)| *sequence);
        lines.into_iter().map(|(_, line)| line).collect()
    }
}

enum Job {
    Record(Line),
    Report(HostCall),
    Stop(mpsc::Sender<()>),
}

static WRITER: OnceLock<SyncSender<Job>> = OnceLock::new();

pub(crate) fn start(dir: PathBuf) {
    let (sender, receiver) = mpsc::sync_channel(1024);
    if std::thread::Builder::new()
        .name("ada-debug".into())
        .spawn(move || {
            let path = dir.join(LOG_FILE);
            let mut history = read_history(&path);
            history.observed.pid = std::process::id();
            history.observed.hooks = active_hooks();
            history.observed.probes.clear();
            history.push(Line::new(Subsystem::Host, Level::Info, Event::Started));
            let mut log = compact(&path, &history).ok();
            if log.is_none() {
                eprintln!("ADA: cannot write the diagnostic log");
            }
            let mut written = 0;
            for job in receiver {
                match job {
                    Job::Record(line) => {
                        let saved = log
                            .as_mut()
                            .is_some_and(|file| write_entry(file, &line).is_ok());
                        history.push(line);
                        written += 1;
                        if !saved || written == COMPACT_INTERVAL {
                            log = compact(&path, &history).ok();
                            written = 0;
                        }
                    }
                    Job::Report(call) => call.resolve(report(&dir, &history)),
                    Job::Stop(done) => {
                        history.observed.pid = 0;
                        history.observed.hooks.clear();
                        history.push(Line::new(Subsystem::Host, Level::Info, Event::Stopped));
                        let _ = compact(&path, &history);
                        let _ = done.send(());
                        break;
                    }
                }
            }
        })
        .is_ok()
    {
        let _ = WRITER.set(sender);
    }
}

pub(crate) fn stop() {
    if let Some(writer) = WRITER.get() {
        let (done, reply) = mpsc::channel();
        if writer.try_send(Job::Stop(done)).is_ok() {
            let _ = reply.recv_timeout(Duration::from_secs(2));
        }
    }
}

pub(crate) fn handle(call: HostCall) {
    if call.is_post() {
        return;
    }
    let Some(writer) = WRITER.get() else {
        call.reject("Debug report unavailable");
        return;
    };
    if let Err(
        TrySendError::Full(Job::Report(call)) | TrySendError::Disconnected(Job::Report(call)),
    ) = writer.try_send(Job::Report(call))
    {
        call.reject("Debug report unavailable");
    }
}

fn record(line: Line) {
    if let Some(writer) = WRITER.get() {
        let _ = writer.try_send(Job::Record(line));
    }
}

pub(crate) fn event(subsystem: Subsystem, level: Level, event: Event) {
    record(Line::new(subsystem, level, event));
}

pub(crate) fn probe(subsystem: Subsystem, state: State, engines: Option<(usize, usize)>) {
    let level = match state {
        State::Unreachable | State::Failed => Level::Error,
        State::Missing | State::NotConfigured => Level::Warn,
        State::Ready | State::NotChecked => Level::Info,
    };
    let mut line = Line::new(subsystem, level, Event::Probe);
    line.state = Some(state);
    if let Some((available, missing)) = engines {
        line.available = Some(available);
        line.missing = Some(missing);
    }
    record(line);
}

fn write_entry(file: &mut File, entry: &impl Serialize) -> io::Result<()> {
    let mut bytes = serde_json::to_vec(entry)?;
    bytes.push(b'\n');
    file.write_all(&bytes)
}

fn compact(path: &Path, history: &History) -> io::Result<File> {
    let mut temp = tempfile::NamedTempFile::new_in(path.parent().unwrap_or(Path::new(".")))?;
    for line in history.ordered() {
        write_entry(temp.as_file_mut(), line)?;
    }
    // Written after the retained events so old sessions cannot overwrite current observations.
    write_entry(temp.as_file_mut(), &history.observed)?;
    Ok(temp.persist(path)?)
}

fn read_history(path: &Path) -> History {
    let mut history = History::default();
    let Ok(file) = crate::platform::fs::open_nofollow_nonblock_read(path) else {
        return history;
    };
    if !file.metadata().is_ok_and(|metadata| metadata.is_file()) {
        return history;
    }
    for bytes in BufReader::new(file.take(MAX_LOG_BYTES))
        .split(b'\n')
        .map_while(Result::ok)
    {
        match serde_json::from_slice::<Entry>(&bytes) {
            Ok(Entry::Event(line)) => history.push(line),
            Ok(Entry::Observations(mut observed)) => {
                observed.errors.truncate(REPORT_ERRORS);
                history.observed = observed;
            }
            Err(_) => {}
        }
    }
    history
}

fn task_state_key(state: ada_domain::TaskState) -> &'static str {
    use ada_domain::TaskState;
    match state {
        TaskState::Pending => "pending",
        TaskState::Running => "running",
        TaskState::Waiting => "waiting",
        TaskState::AwaitingUser => "awaitingUser",
        TaskState::Stopped => "stopped",
        TaskState::Done => "done",
        TaskState::Failed => "failed",
        TaskState::Cancelled => "cancelled",
        TaskState::Interrupted => "interrupted",
        TaskState::Refused => "refused",
    }
}

/// Real task counts from the ADA store. `.ada/board.json` is a per-project board and is never
/// consulted here.
fn task_counts(dir: &Path) -> Value {
    let tasks = ada_store::Store::open_read_only(&dir.join(ada_store::DATABASE_FILE))
        .and_then(|store| store.tasks().list())
        .unwrap_or_default();
    let mut by_state = BTreeMap::new();
    for state in ada_domain::TaskState::ALL {
        by_state.insert(task_state_key(*state), 0usize);
    }
    for task in &tasks {
        *by_state.entry(task_state_key(task.state)).or_insert(0) += 1;
    }
    json!({ "total": tasks.len(), "byState": by_state })
}

fn report(dir: &Path, history: &History) -> Value {
    let observed = &history.observed;
    let probe = |subsystem| observed.probes.get(&subsystem);
    let state = |subsystem| {
        probe(subsystem)
            .and_then(|line| line.state)
            .unwrap_or(State::NotChecked)
    };
    let hooks = if crate::locks::pid_alive(observed.pid) {
        observed.hooks.clone()
    } else {
        active_hooks()
    };
    let ordered = history.ordered();
    let events = ordered.iter().rev().take(100).collect::<Vec<_>>();
    // `states.builder` and `states.engines.available`/`missing` were always null/not-checked:
    // no probe populates them, so they are omitted instead of reporting invented data. The
    // real engine probes (`engines.backend`, `comfyui`, `localEngine`) stay.
    json!({
        "version": env!("CARGO_PKG_VERSION"),
        "buildTag": crate::build_tag(),
        "states": {
            "engines": {
                "backend": state(Subsystem::Engines),
            },
            "comfyui": state(Subsystem::Comfyui),
            "localEngine": state(Subsystem::LocalEngine),
        },
        "tasks": task_counts(dir),
        "locks": crate::locks::debug_counts(dir),
        "qaHooks": hooks,
        "events": events,
        "errors": observed.errors,
    })
}

/// Read-only entry point, before any platform, window, or credential backend is initialized.
pub fn print_report() -> io::Result<()> {
    let dir = ada_store::data_dir_from_env().map_err(io::Error::other)?;
    let value = report(&dir, &read_history(&dir.join(LOG_FILE)));
    let mut stdout = io::stdout().lock();
    serde_json::to_writer_pretty(&mut stdout, &value)?;
    writeln!(stdout)
}

/// Log the outcome of selected host events without recording any of their payload.
pub(crate) fn outgoing(name: &str, data: &Value) {
    use Event::{OperationCancelled, OperationFailed, OperationFinished, OperationStarted};
    use Level::{Error, Info};
    use Subsystem::*;

    let (subsystem, level, outcome) = match name {
        crate::nsh::MUTATION if data["ok"] == false => (Store, Error, Event::MutationFailed),
        crate::nsh::MUTATION => (Store, Info, OperationFinished),
        crate::chat::STARTED => (Chat, Info, OperationStarted),
        crate::chat::DONE => (Chat, Info, OperationFinished),
        crate::chat::ERROR => (Chat, Error, OperationFailed),
        crate::terminal::STARTED => (Terminal, Info, OperationStarted),
        crate::terminal::EXIT => (Terminal, Info, OperationFinished),
        crate::terminal::ERROR => (Terminal, Error, OperationFailed),
        crate::media::QUEUED => (Media, Info, OperationStarted),
        crate::media::DONE => (Media, Info, OperationFinished),
        crate::media::CANCELLED => (Media, Info, OperationCancelled),
        crate::media::ERROR => (Media, Error, OperationFailed),
        crate::builder::runs::EVENT_RUN => match data["run"]["status"].as_str() {
            Some("done") => (Builder, Info, OperationFinished),
            Some("cancelled" | "interrupted") => (Builder, Info, OperationCancelled),
            Some("failed") => (Builder, Error, OperationFailed),
            None if data["error"].is_object() => (Builder, Error, OperationFailed),
            _ => return,
        },
        crate::plugins::panel::REPLY | crate::plugins::page::REPLY if data["ok"] == false => {
            (Plugins, Error, OperationFailed)
        }
        _ => return,
    };
    event(subsystem, level, outcome);
}

