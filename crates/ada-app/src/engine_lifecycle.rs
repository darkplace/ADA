//! Each engine has a worker that owns its process, readiness checks and idle timer. Callers
//! hold a lease for the whole job. The shell only sends messages and reads published state.
use std::collections::BTreeMap;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{Value, json};

use crate::assets::{self, Engine};

pub(crate) const STOP: &str = "generate.engine.stop";
pub(crate) const DEFAULT_IDLE_MINUTES: u64 = 5;
pub(crate) const MAX_IDLE_MINUTES: u64 = 1440;
const READY_TIMEOUT: Duration = Duration::from_secs(120);
const COMMAND_TIMEOUT: Duration = Duration::from_secs(10);
const PROBE_TIMEOUT: Duration = Duration::from_secs(2);
const POLL: Duration = Duration::from_millis(100);

fn idle(minutes: u64) -> Duration {
    Duration::from_secs(minutes.clamp(1, MAX_IDLE_MINUTES) * 60)
}

#[derive(Clone, PartialEq, Eq)]
enum Launch {
    Systemd,
    Shell { start: String, stop: Option<String> },
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Config {
    id: &'static str,
    url: String,
    enabled: bool,
    launch: Option<Launch>,
    idle: Duration,
}

impl Config {
    pub(crate) fn media(settings: &Value, engine: Engine) -> Self {
        let id = engine.as_str();
        let entry = &settings["mediaEngines"][id];
        let (url, _) = assets::engine_settings(settings, engine);
        let enabled = entry["enabled"].as_bool().unwrap_or(false);
        let command = |field| {
            entry[field]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
        let launch =
            if enabled && entry["startOnDemand"].as_bool().unwrap_or(true) && loopback(&url) {
                command("startCommand")
                    .map(|start| Launch::Shell {
                        start,
                        stop: command("stopCommand"),
                    })
                    .or_else(|| cfg!(target_os = "linux").then_some(Launch::Systemd))
            } else {
                None
            };
        Self {
            id,
            url,
            enabled,
            launch,
            idle: idle(
                entry["idleStopMinutes"]
                    .as_u64()
                    .unwrap_or(DEFAULT_IDLE_MINUTES),
            ),
        }
    }

    fn probe(&self, timeout: Duration) -> Result<Vec<String>, String> {
        let engine = Engine::parse(self.id).ok_or_else(|| format!("unknown engine {}", self.id))?;
        assets::media_readiness(engine, &self.url, timeout)
    }
}

fn loopback(value: &str) -> bool {
    url::Url::parse(value).is_ok_and(|url| {
        matches!(url.scheme(), "http" | "https")
            && url.username().is_empty()
            && url.password().is_none()
            && match url.host() {
                Some(url::Host::Domain(host)) => host.eq_ignore_ascii_case("localhost"),
                Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
                Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
                None => false,
            }
    })
}

#[derive(Clone, Copy, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Phase {
    #[default]
    Stopped,
    Starting,
    Ready,
    Error,
}

#[derive(Clone, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct Status {
    state: Phase,
    reason: Option<String>,
    started_by_ada: bool,
    busy: bool,
    can_start: bool,
}

type Notify = Arc<dyn Fn() + Send + Sync>;
type Statuses = Arc<Mutex<BTreeMap<&'static str, Status>>>;

struct EngineThread {
    tx: Sender<Message>,
    join: JoinHandle<()>,
}

pub(crate) struct Lifecycle {
    threads: Mutex<BTreeMap<&'static str, EngineThread>>,
    statuses: Statuses,
    notify: Arc<Mutex<Option<Notify>>>,
    closing: Arc<AtomicBool>,
    systemctl: PathBuf,
    timeout: Duration,
}

impl Lifecycle {
    fn new(systemctl: PathBuf, timeout: Duration) -> Self {
        Self {
            threads: Mutex::default(),
            statuses: Arc::default(),
            notify: Arc::default(),
            closing: Arc::default(),
            systemctl,
            timeout,
        }
    }

    pub(crate) fn subscribe(&self, notify: Notify) {
        *self.notify.lock().unwrap_or_else(|e| e.into_inner()) = Some(notify);
    }

    pub(crate) fn snapshot(&self) -> Value {
        let statuses = self.statuses.lock().unwrap_or_else(|e| e.into_inner());
        json!(BTreeMap::from(["comfyui", "piper", "whisper"].map(
            |id| { (id, statuses.get(id).cloned().unwrap_or_default()) }
        )))
    }

    pub(crate) fn refresh(&self, settings: &Value) {
        for engine in Engine::ALL {
            let config = Config::media(settings, engine);
            if let Ok(tx) = self.thread(config.id) {
                let _ = tx.send(Message::Observe(config));
            }
        }
    }

    fn thread(&self, id: &'static str) -> Result<Sender<Message>, String> {
        let mut threads = self.threads.lock().unwrap_or_else(|e| e.into_inner());
        if self.closing.load(Ordering::Acquire) {
            return Err("ADA is closing".into());
        }
        if let Some(worker) = threads.get(id) {
            return Ok(worker.tx.clone());
        }
        let (tx, rx) = mpsc::channel();
        let mut worker = Worker {
            id,
            statuses: self.statuses.clone(),
            notify: self.notify.clone(),
            closing: self.closing.clone(),
            systemctl: self.systemctl.clone(),
            timeout: self.timeout,
            owned: None,
            current: None,
            observed: None,
            jobs: 0,
            idle_since: None,
            stop_requested: false,
            choices: Vec::new(),
            status: Status::default(),
        };
        let worker_tx = tx.clone();
        let join = thread::Builder::new()
            .name(format!("ada-engine-{id}"))
            .spawn(move || worker.run(rx, worker_tx))
            .map_err(|error| format!("Cannot start the {id} lifecycle thread: {error}"))?;
        threads.insert(
            id,
            EngineThread {
                tx: tx.clone(),
                join,
            },
        );
        Ok(tx)
    }

    pub(crate) fn acquire(
        &self,
        config: Config,
        cancelled: impl Fn() -> bool,
    ) -> Result<Lease, AcquireError> {
        let tx = self.thread(config.id).map_err(AcquireError::Failed)?;
        let (reply, result) = mpsc::channel();
        let abandon = Arc::new(AtomicBool::new(false));
        tx.send(Message::Acquire(config, reply, abandon.clone()))
            .map_err(|_| AcquireError::Failed("Engine worker stopped".into()))?;
        loop {
            if cancelled() {
                abandon.store(true, Ordering::Release);
                // If a reply raced with cancellation, its lease is dropped with the receiver.
                return Err(AcquireError::Cancelled);
            }
            match result.recv_timeout(POLL) {
                Ok(outcome) => return outcome,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(AcquireError::Failed("Engine worker stopped".into()));
                }
            }
        }
    }

    pub(crate) fn stop(&self, id: &str) {
        if let Some(worker) = self
            .threads
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
        {
            let _ = worker.tx.send(Message::Stop);
        }
    }

    pub(crate) fn begin_close(&self) {
        self.closing.store(true, Ordering::Release);
        for worker in self
            .threads
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
        {
            let _ = worker.tx.send(Message::Close);
        }
    }

    /// The platform loop has already returned. Its quit callback only requests the stops.
    pub(crate) fn finish_close(&self) {
        self.begin_close();
        let threads = std::mem::take(&mut *self.threads.lock().unwrap_or_else(|e| e.into_inner()));
        for worker in threads.into_values() {
            let _ = worker.join.join();
        }
    }
}

pub(crate) fn shared() -> &'static Lifecycle {
    static LIFECYCLE: OnceLock<Lifecycle> = OnceLock::new();
    LIFECYCLE.get_or_init(|| Lifecycle::new("systemctl".into(), READY_TIMEOUT))
}

pub(crate) enum AcquireError {
    Cancelled,
    Failed(String),
}

pub(crate) struct Lease {
    tx: Sender<Message>,
    pub(crate) choices: Vec<String>,
}

impl Drop for Lease {
    fn drop(&mut self) {
        let _ = self.tx.send(Message::Release);
    }
}

enum Message {
    Acquire(Config, Sender<Result<Lease, AcquireError>>, Arc<AtomicBool>),
    Release,
    Stop,
    Observe(Config),
    Close,
}

struct Worker {
    id: &'static str,
    statuses: Statuses,
    notify: Arc<Mutex<Option<Notify>>>,
    closing: Arc<AtomicBool>,
    systemctl: PathBuf,
    timeout: Duration,
    owned: Option<Owned>,
    current: Option<Config>,
    observed: Option<Config>,
    jobs: usize,
    idle_since: Option<Instant>,
    stop_requested: bool,
    choices: Vec<String>,
    status: Status,
}

impl Worker {
    fn publish(&mut self, state: Phase, reason: Option<String>) {
        let status = Status {
            state,
            reason,
            started_by_ada: self.owned.is_some(),
            busy: self.jobs > 0,
            can_start: self
                .observed
                .as_ref()
                .or(self.current.as_ref())
                .is_some_and(|config| config.launch.is_some()),
        };
        if status != self.status {
            self.status = status.clone();
            self.statuses
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(self.id, status);
            let notify = self.notify.lock().unwrap_or_else(|e| e.into_inner()).clone();
            if let Some(notify) = notify {
                notify();
            }
        }
    }

    fn run(&mut self, rx: Receiver<Message>, tx: Sender<Message>) {
        while !self.closing.load(Ordering::Acquire) {
            let message = match self.idle_since.zip(self.current.as_ref()) {
                Some((since, config)) => {
                    rx.recv_timeout(config.idle.saturating_sub(since.elapsed()))
                }
                None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            match message {
                Ok(Message::Acquire(config, reply, abandon)) => {
                    let result = self.acquire(config, &abandon).map(|()| {
                        self.jobs += 1;
                        self.idle_since = None;
                        self.publish(Phase::Ready, None);
                        Lease {
                            tx: tx.clone(),
                            choices: self.choices.clone(),
                        }
                    });
                    let _ = reply.send(result);
                }
                Ok(Message::Release) => {
                    self.jobs -= 1;
                    if self.jobs == 0 {
                        if self.stop_requested {
                            self.stop();
                        } else if self.owned.is_some() {
                            self.idle_since = Some(Instant::now());
                        }
                    }
                    self.publish(self.status.state, self.status.reason.clone());
                }
                Ok(Message::Stop) => {
                    if self.jobs == 0 {
                        self.stop();
                    } else {
                        self.stop_requested = true;
                    }
                }
                Ok(Message::Observe(config)) => {
                    if let Some(current) = self.current.as_mut() {
                        current.idle = config.idle;
                    }
                    self.observe(config);
                }
                Err(RecvTimeoutError::Timeout) => {
                    self.stop();
                }
                Ok(Message::Close) | Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        self.stop();
    }

    fn observe(&mut self, config: Config) {
        let same = self
            .observed
            .as_ref()
            .is_some_and(|old| old.url == config.url && old.enabled == config.enabled);
        self.observed = Some(config);
        if same || self.jobs > 0 || self.owned.is_some() {
            self.publish(self.status.state, self.status.reason.clone());
            return;
        }
        let Some(config) = self.observed.as_ref() else {
            return;
        };
        self.current = None;
        if config.enabled && config.probe(PROBE_TIMEOUT).is_ok() {
            self.publish(Phase::Ready, None);
        } else {
            self.publish(Phase::Stopped, None);
        }
    }

    fn acquire(&mut self, config: Config, abandon: &AtomicBool) -> Result<(), AcquireError> {
        let closing = self.closing.clone();
        let cancelled = || closing.load(Ordering::Acquire) || abandon.load(Ordering::Acquire);
        if cancelled() {
            return Err(AcquireError::Cancelled);
        }
        let same = self.current.as_ref().is_some_and(|old| {
            old.url == config.url
                && (self.owned.is_none() || config.launch.is_none() || old.launch == config.launch)
        });
        if self.jobs > 0 {
            if !same || self.stop_requested {
                return Err(AcquireError::Failed(format!("{} is in use", self.id)));
            }
            // Keep the latest idle setting while preserving how the process was actually launched.
            self.set_current(config);
            return Ok(());
        }
        if !same && self.owned.is_some() {
            if let Some(reason) = self.stop() {
                return Err(AcquireError::Failed(reason));
            }
        }
        let config = self.set_current(config).clone();
        let started = Instant::now();
        let outcome = self.ensure_ready(&config, started, &cancelled);
        if outcome.is_err() {
            let stop_error = self.stop();
            match &outcome {
                Err(AcquireError::Failed(reason)) => {
                    let reason = match stop_error {
                        Some(stop) => format!("{reason}. {stop}"),
                        None => reason.clone(),
                    };
                    self.publish(Phase::Error, Some(reason));
                }
                _ if self.owned.is_none() => self.publish(Phase::Stopped, None),
                _ => {}
            }
        }
        outcome
    }

    fn set_current(&mut self, mut config: Config) -> &Config {
        if self.owned.is_some()
            && let Some(old) = &self.current
        {
            config.launch.clone_from(&old.launch);
        }
        self.current.insert(config)
    }

    fn ensure_ready(
        &mut self,
        config: &Config,
        started: Instant,
        cancelled: &impl Fn() -> bool,
    ) -> Result<(), AcquireError> {
        let mut reason = match config.probe(PROBE_TIMEOUT.min(self.timeout)) {
            Ok(choices) => {
                self.choices = choices;
                return Ok(());
            }
            Err(reason) => reason,
        };
        if cancelled() {
            return Err(AcquireError::Cancelled);
        }
        if self
            .owned
            .as_mut()
            .is_some_and(|owned| !owned.is_alive(&self.systemctl))
        {
            self.owned = None;
        }
        if self.owned.is_none() && config.launch.is_none() {
            return Err(AcquireError::Failed(reason));
        }
        self.publish(Phase::Starting, None);
        if self.owned.is_none()
            && let Some(launch) = &config.launch
        {
            self.owned = launch
                .start(config.id, &self.systemctl)
                .map_err(AcquireError::Failed)?;
            self.publish(Phase::Starting, None);
        }
        loop {
            if cancelled() {
                return Err(AcquireError::Cancelled);
            }
            if let Some(owned) = self.owned.as_mut() {
                owned.check().map_err(AcquireError::Failed)?;
            }
            let remaining = self.timeout.saturating_sub(started.elapsed());
            if remaining.is_zero() {
                return Err(AcquireError::Failed(format!(
                    "{} did not become ready within {} s: {reason}",
                    self.id,
                    self.timeout.as_secs()
                )));
            }
            thread::sleep(POLL.min(remaining));
            let remaining = self.timeout.saturating_sub(started.elapsed());
            if !remaining.is_zero() {
                match config.probe(remaining.min(PROBE_TIMEOUT)) {
                    Ok(choices) => {
                        self.choices = choices;
                        return Ok(());
                    }
                    Err(error) => reason = error,
                }
            }
        }
    }

    fn stop(&mut self) -> Option<String> {
        self.idle_since = None;
        self.stop_requested = false;
        let Some(owned) = self.owned.as_mut() else {
            return None;
        };
        match owned.stop(&self.systemctl) {
            Ok(()) => {
                self.owned = None;
                self.current = None;
                self.publish(Phase::Stopped, None);
                None
            }
            Err(reason) => {
                eprintln!("ADA: {}: {reason}", self.id);
                self.publish(Phase::Error, Some(reason.clone()));
                Some(reason)
            }
        }
    }
}

impl Launch {
    fn start(&self, id: &str, systemctl: &std::path::Path) -> Result<Option<Owned>, String> {
        match self {
            Self::Systemd => {
                let unit = format!("ada-{id}.service");
                let state = systemd(
                    systemctl,
                    &["show", "--property=ActiveState", "--value", &unit],
                )?;
                match state.trim() {
                    "active" | "activating" | "reloading" | "refreshing" => return Ok(None),
                    "inactive" | "failed" => {}
                    state => {
                        return Err(format!("Cannot start {unit} while its state is {state:?}"));
                    }
                }
                systemd(systemctl, &["start", "--no-block", &unit])?;
                Ok(Some(Owned::Unit(unit)))
            }
            Self::Shell { start, stop } => {
                let command = shell(start)
                    .map_err(|error| format!("Cannot run the {id} start command: {error}"))?;
                let child = spawn(command, Stdio::null())
                    .map_err(|error| format!("Cannot run the {id} start command: {error}"))?;
                Ok(Some(Owned::Process {
                    child,
                    stop: stop.clone(),
                }))
            }
        }
    }
}

enum Owned {
    Unit(String),
    Process { child: Child, stop: Option<String> },
}

impl Owned {
    fn is_alive(&mut self, systemctl: &std::path::Path) -> bool {
        match self {
            Self::Unit(unit) => systemd(
                systemctl,
                &["show", "--property=ActiveState", "--value", unit],
            )
            .is_ok_and(|state| !matches!(state.trim(), "inactive" | "failed")),
            Self::Process { child, stop } => match child.try_wait() {
                Ok(None) => true,
                Ok(Some(status)) => stop.is_some() && status.success(),
                Err(_) => false,
            },
        }
    }

    fn check(&mut self) -> Result<(), String> {
        if let Self::Process { child, stop } = self
            && let Some(status) = child
                .try_wait()
                .map_err(|error| format!("Cannot check the engine process: {error}"))?
            && (!status.success() || stop.is_none())
        {
            return Err(format!(
                "The engine process exited before readiness ({status})"
            ));
        }
        Ok(())
    }

    fn stop(&mut self, systemctl: &std::path::Path) -> Result<(), String> {
        match self {
            Self::Unit(unit) => systemd(systemctl, &["stop", unit]).map(|_| ()),
            Self::Process { child, stop } => {
                let command_result = stop.as_deref().map_or(Ok(()), |script| {
                    shell(script)
                        .and_then(|command| run_command(command, false))
                        .map(|_| ())
                        .map_err(|error| format!("Engine stop command failed: {error}"))
                });
                let killed =
                    kill(child).map_err(|error| format!("Cannot stop the engine process: {error}"));
                command_result.and(killed)
            }
        }
    }
}

fn shell(script: &str) -> Result<Command, String> {
    crate::platform::process::shell_command(script)
}

fn systemd(binary: &std::path::Path, args: &[&str]) -> Result<String, String> {
    let mut command = Command::new(binary);
    command.arg("--user").args(args);
    let action = args.first().copied().unwrap_or_default();
    let target = args.last().copied().unwrap_or_default();
    run_command(command, action == "show")
        .map_err(|error| format!("systemctl {action} {target} failed: {error}"))
}

fn spawn(mut command: Command, stdout: Stdio) -> std::io::Result<Child> {
    crate::platform::process::set_new_process_group(&mut command);
    command
        .stdin(Stdio::null())
        .stdout(stdout)
        .stderr(Stdio::null())
        .spawn()
}

fn kill(child: &mut Child) -> std::io::Result<()> {
    crate::platform::process::kill_process_group(child.id());
    if child.try_wait()?.is_none() {
        child.kill()?;
        child.wait()?;
    }
    Ok(())
}

fn run_command(command: Command, capture: bool) -> Result<String, String> {
    let stdout = if capture {
        Stdio::piped()
    } else {
        Stdio::null()
    };
    let mut child = spawn(command, stdout).map_err(|error| error.to_string())?;
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait().map_err(|error| error.to_string())? {
            if !status.success() {
                return Err(status.to_string());
            }
            let mut output = String::new();
            if let Some(stdout) = child.stdout.take() {
                stdout
                    .take(128)
                    .read_to_string(&mut output)
                    .map_err(|error| error.to_string())?;
            }
            return Ok(output);
        }
        if started.elapsed() >= COMMAND_TIMEOUT {
            let _ = kill(&mut child);
            return Err(format!("timed out after {} s", COMMAND_TIMEOUT.as_secs()));
        }
        thread::sleep(POLL);
    }
}

