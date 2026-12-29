//! Settings → Assets: the GPU card and the three media-engine probes, ported from the legacy
//! `src/main/resources/gpu.ts`, `src/main/media/engines.ts` and `src/main/core.ts`.
//!
//! Commands (a post: an action name and one camelCase JSON object). Every one answers with an
//! event of the same name, sent from its own worker thread, so the UI thread only parses the post
//! and spawns (rule 45: nothing on the UI path waits).
//!
//! * `assets.gpu.status` `{}` → `assets.gpu.status`:
//!   `{ available: true, totalMiB, usedMiB, freeMiB, holders, platform, name, backend, unified,
//!      detail, adapters, checkedAt }`, or
//!   `{ available: false, error, platform, checkedAt }` when the operating system exposes no GPU
//!   adapter. Each field is honest and optional (absent when no source reports it); memory is MiB
//!   from the neutral OS probe (`readVram`, `gpu.ts:28-68`), with one row per adapter and the
//!   primary chosen by stable OS order. `holders` is deduplicated by executable and kept only
//!   with a finite size; the 1 GiB floor the legacy card applies before listing a holder
//!   (`GpuCard.tsx:20`) stays in the view.
//!
//! * `assets.gpu.release` `{}` → `assets.gpu.release`
//!   `{ released, local, comfyui, status, checkedAt }`: asks the local model server and ComfyUI to
//!   give the card back, exactly as `gpuFree` does (`core.ts:600-604`):
//!   `POST <origin of localEndpoint>/unload?wait=0` with `{}` and
//!   `POST <origin of mediaEngines.comfyui.url>/free` with
//!   `{ "unload_models": true, "free_memory": true }`, each bounded by the legacy's 5 s and sent
//!   at the same time. `released` is `local || comfyui`; `status` is a fresh reading of the card
//!   so the panel updates in one round trip.
//!
//! * `assets.engine.test` `{ engine: "comfyui" | "piper" | "whisper", url?, model? }` →
//!   `assets.engine.test`
//!   `{ engine, ok, status, version, error, url, choices, latencyMs?, binary, model, modelFile,
//!      checkedAt }`.
//!   `url` and `model` are drafts: the legacy Test button probes the input's value, not the saved
//!   one (`MediaEngines.tsx:64-76`), so a URL can be checked before it is saved. Without them the
//!   saved settings are read.
//!
//!   `status` is one of:
//!   * `ready`: the engine answered its probe (and, for Piper and Whisper, with the list of
//!     voices or models it publishes).
//!   * `unreachable`: nothing answered (refused, no route, timeout).
//!   * `failed`: it answered, but not with a 2xx and the JSON shape it promises.
//!   * `not-installed`: Piper or Whisper only: nothing answered and the binary is not on `PATH`.
//!   * `not-local`: the URL is not localhost or a private address, so the probe refuses instead of
//!     sending the request out (`isLocalEndpoint`, `local.ts:10-27`).
//!   * `no-url`: the URL setting is empty.
//!   * `invalid-url`: the URL does not parse as http(s).
//!
//!   The probe is the legacy's, with its exact request: `GET <url>/object_info` for ComfyUI
//!   (`engines.ts:38-53`, the sampler and guider names as `choices`, at most 40),
//!   `GET <url>/voices` for Piper (`engines.ts:56-69`) and `GET <url>/v1/models` for Whisper
//!   (`engines.ts:72-82`). `version` is only reported when the engine answers one (ComfyUI's
//!   `/system_stats` says `system.comfyui_version`); a `null` is no claim, never an invented
//!   number. `binary` is the executable found on `PATH` (`piper`; `whisper` or `whisper-cli`) and
//!   `model` the configured voice or model, with `modelFile` saying whether it names an existing
//!   file when it looks like a path (`null` when it is a bare name the server owns).
//!
//!   Two deliberate changes from the legacy: the probe answers within [`PROBE_TIMEOUT`] instead of
//!   the shared 120 s that exists for generation calls, and a missing Piper or Whisper binary is
//!   named as the reason rather than left to a bare connection error.
//!
//! The generation calls themselves are ported here too, with the legacy's own bounds, messages and
//! file layout:
//!
//! * [`pick_voice`] (`engines.ts:92-94`): the configured voice, or the first the server lists.
//! * [`piper_speech`] (`engines.ts:100-128`): `POST <url>/synthesize` with `{ text, voice }`, the
//!   WAV written as `media/generated/piper-<ms>.wav` inside the project folder, the library entry
//!   being that file. A missing voice is `main.error.mediaNoVoice` and a result past
//!   [`OUTPUT_CAP`] is `main.error.mediaTooLarge`.
//! * [`whisper_transcribe`] (`engines.ts:131-139`): the audio file as a multipart `file` part and
//!   the configured model when there is one, `POST <url>/v1/audio/transcriptions`, the `text` of
//!   the answer.
//!
//! Both calls refuse a non-local URL with `main.error.localOnly` before sending anything, and a
//! non-2xx answer is reported as the legacy reports it: `{status} {statusText}`.
use std::collections::HashSet;
use std::fs::OpenOptions;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

pub const GPU_STATUS: &str = "assets.gpu.status";
pub const GPU_RELEASE: &str = "assets.gpu.release";
pub const ENGINE_TEST: &str = "assets.engine.test";
pub const COMMANDS: [&str; 3] = [GPU_STATUS, GPU_RELEASE, ENGINE_TEST];

/// How long one engine probe may take. The legacy bounds these calls at 120 s
/// (`engines.ts:17`), a figure shared with generation requests; a Test button that hangs that
/// long is worse than an honest `unreachable`.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(10);
/// How long an optional vendor tool enrichment may take to answer.
pub const SMI_TIMEOUT: Duration = Duration::from_secs(5);
/// `gpu.ts:89` and `:100`: how long one release request may take.
pub const RELEASE_TIMEOUT: Duration = Duration::from_secs(5);
/// `gpu.ts:10`: how long `ensureVramForImage` waits for the card to come back.
pub const RELEASE_WAIT: Duration = Duration::from_secs(20);
/// The most JSON read from one engine answer.
const MAX_JSON_BYTES: usize = 24 * 1024 * 1024;
/// How much of a holder list is kept; the driver prints one line per process.
const MAX_HOLDERS: usize = 64;

/// `ENGINES` defaults (`media-engines.ts:21-43`), used when a setting is absent or blank.
const COMFYUI_DEFAULT_URL: &str = "http://127.0.0.1:8188";
const PIPER_DEFAULT_URL: &str = "http://127.0.0.1:5000";
const WHISPER_DEFAULT_URL: &str = "http://127.0.0.1:9000";

/// `main.error.localOnly`, the legacy's English text (locales `en.ts:2132`).
const LOCAL_ONLY: &str = "The local model endpoint must be localhost or a private address.";

// ---- the card ------------------------------------------------------------------------------

mod gpu;
pub use gpu::{
    GpuHost, GpuReading, GpuReport, Holder, Vram, gpu_status_json, parse_holders, parse_memory,
    probe_gpu_with, read_vram,
};
#[allow(unused_imports)]
pub(crate) use gpu::{GpuSnapshot, system_gpu_report};
use gpu::first_line;

fn unavailable(reason: &str, checked_at: i64) -> Value {
    json!({"available": false, "error": reason, "checkedAt": checked_at})
}

// ---- asking the engines for the card ---------------------------------------------------------

/// `new URL(endpoint).origin` (`gpu.ts:88` and `:99`): scheme, host and a non-default port. An
/// endpoint that does not parse, or is not http(s), has no origin and the request is not sent.
pub fn origin(endpoint: &str) -> Option<String> {
    let url = url::Url::parse(endpoint.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let host = url.host_str()?;
    Some(match url.port() {
        Some(port) => format!("{}://{host}:{port}", url.scheme()),
        None => format!("{}://{host}", url.scheme()),
    })
}

/// `isLocalEndpoint` (`local.ts:10-27`): the local reversing layer never points at a public host.
/// An empty value counts as not configured and passes, as in the legacy.
pub fn is_local_endpoint(value: &str) -> bool {
    let value = value.trim();
    if value.is_empty() {
        return true;
    }
    let Ok(url) = url::Url::parse(value) else {
        return false;
    };
    if !matches!(url.scheme(), "http" | "https") {
        return false;
    }
    if !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    match url.host() {
        Some(url::Host::Domain(domain)) => {
            let domain = domain.to_ascii_lowercase();
            domain == "localhost" || domain.ends_with(".local")
        }
        Some(url::Host::Ipv4(ip)) => {
            let octets = ip.octets();
            octets[0] == 127
                || octets[0] == 10
                || (octets[0] == 192 && octets[1] == 168)
                || (octets[0] == 172 && (16..=31).contains(&octets[1]))
        }
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

/// `releaseLocalModel` (`gpu.ts:85-93`) and `releaseComfy` (`gpu.ts:96-104`), sent at the same time
/// as `gpuFree` does (`core.ts:600-604`).
pub fn release(settings: &Value) -> (bool, bool) {
    let local_origin = settings["localEndpoint"]
        .as_str()
        .and_then(origin);
    let comfy_origin = settings["mediaEngines"]["comfyui"]["url"]
        .as_str()
        .and_then(origin);
    let local = local_origin.map(|base| {
        std::thread::Builder::new()
            .name("ada-gpu-unload-local".into())
            .spawn(move || {
                post_ok(
                    &format!("{base}/unload?wait=0"),
                    &json!({}),
                    RELEASE_TIMEOUT,
                )
            })
    });
    let comfy = comfy_origin.map(|base| {
        std::thread::Builder::new()
            .name("ada-gpu-unload-comfy".into())
            .spawn(move || {
                post_ok(
                    &format!("{base}/free"),
                    &json!({"unload_models": true, "free_memory": true}),
                    RELEASE_TIMEOUT,
                )
            })
    });
    let join = |spawned: Option<std::io::Result<std::thread::JoinHandle<bool>>>| {
        spawned
            .and_then(|handle| handle.ok())
            .and_then(|handle| handle.join().ok())
            .unwrap_or(false)
    };
    (join(local), join(comfy))
}

/// `ensureVramForImage` (`gpu.ts:118-127`): makes room for a ComfyUI job before it starts.
///
/// It reads the card first; when the free memory already covers `needed_mib` nothing is asked of
/// anybody. Otherwise the local model endpoint is told to drop its model and the card is polled
/// until the room is there or the legacy's 20 s deadline passes. Every step is best-effort: a
/// missing driver, endpoint or answer is not a failure, and the caller proceeds as the engine
/// itself decides whether it can run.
pub fn ensure_vram_for_image(local_endpoint: &str, needed_mib: f64) -> Option<Vram> {
    let before = read_vram().ok()?;
    if before.free_mib >= needed_mib {
        return Some(before);
    }
    release_local_model(local_endpoint);
    wait_for_free(needed_mib);
    read_vram().ok()
}

/// `releaseLocalModel` (`gpu.ts:85-93`) with no thread of its own: the job thread is already off
/// the UI, and the caller wants the card before it continues.
pub(crate) fn release_local_model(endpoint: &str) -> bool {
    origin(endpoint)
        .is_some_and(|base| post_ok(&format!("{base}/unload?wait=0"), &json!({}), RELEASE_TIMEOUT))
}

/// `waitForFree` (`gpu.ts:106-116`): polls the card every 500 ms; a driver that stops answering
/// ends the wait as a success, exactly as `!vram` does in the legacy.
fn wait_for_free(needed_mib: f64) -> bool {
    let deadline = Instant::now() + RELEASE_WAIT;
    loop {
        match read_vram() {
            Ok(vram) if vram.free_mib >= needed_mib => return true,
            Ok(_) => {}
            Err(_) => return true,
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// `gpuFree` (`core.ts:600-604`) as the event's payload.
pub fn gpu_release_json(settings: &Value) -> Value {
    let (local, comfyui) = release(settings);
    let status = gpu_status_json();
    json!({
        "released": local || comfyui,
        "local": local,
        "comfyui": comfyui,
        "status": status,
        "checkedAt": crate::usage::now_ms(),
    })
}

// ---- the media engines ----------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Engine {
    Comfyui,
    Piper,
    Whisper,
}

impl Engine {
    pub const ALL: [Engine; 3] = [Self::Comfyui, Self::Piper, Self::Whisper];

    pub fn parse(engine: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|known| known.as_str() == engine)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Comfyui => "comfyui",
            Self::Piper => "piper",
            Self::Whisper => "whisper",
        }
    }

    fn default_url(self) -> &'static str {
        match self {
            Self::Comfyui => COMFYUI_DEFAULT_URL,
            Self::Piper => PIPER_DEFAULT_URL,
            Self::Whisper => WHISPER_DEFAULT_URL,
        }
    }

    /// The path each probe asks for.
    fn path(self) -> &'static str {
        match self {
            Self::Comfyui => "/object_info",
            Self::Piper => "/voices",
            Self::Whisper => "/v1/models",
        }
    }

    fn binaries(self) -> &'static [&'static str] {
        match self {
            Self::Comfyui => &[],
            Self::Piper => &["piper"],
            Self::Whisper => &["whisper", "whisper-cli"],
        }
    }
}

/// The engine's configured endpoint and model/voice, with the legacy defaults when the setting is
/// absent (a blank URL is kept blank, as `?? default` does: only `null` falls back).
pub(crate) fn engine_settings(settings: &Value, engine: Engine) -> (String, String) {
    let entry = &settings["mediaEngines"][engine.as_str()];
    let url = match entry["url"].as_str() {
        Some(url) => url.trim().to_owned(),
        None => engine.default_url().to_owned(),
    };
    let model = entry["model"]
        .as_str()
        .unwrap_or_default()
        .trim()
        .to_owned();
    (url, model)
}

/// What one probe found, before it becomes JSON.
struct Tested {
    ok: bool,
    status: &'static str,
    error: Option<String>,
    version: Option<String>,
    choices: Vec<String>,
    latency_ms: Option<u64>,
}

impl Tested {
    fn failed(status: &'static str, error: impl Into<String>) -> Self {
        Self {
            ok: false,
            status,
            error: Some(error.into()),
            version: None,
            choices: Vec::new(),
            latency_ms: None,
        }
    }
}

pub(crate) fn diagnostic_endpoints(settings: &Value) -> (String, String) {
    let (comfyui, _) = engine_settings(settings, Engine::Comfyui);
    let local = settings["localEndpoint"].as_str().unwrap_or_default().trim();
    (comfyui, local.to_owned())
}

/// Read-only checks of the saved endpoints. A newer settings change supersedes an in-flight check.
pub(crate) fn diagnostic_probes(settings: &Value) {
    use crate::debug::{self, State, Subsystem};
    use std::sync::atomic::{AtomicU64, Ordering};

    static GENERATION: AtomicU64 = AtomicU64::new(0);
    let generation = GENERATION.fetch_add(1, Ordering::Relaxed) + 1;
    let (comfyui, local) = diagnostic_endpoints(settings);
    for (subsystem, endpoint, route) in [
        (Subsystem::Comfyui, comfyui, "/system_stats"),
        (Subsystem::LocalEngine, local, "/models"),
    ] {
        debug::probe(subsystem, State::NotChecked, None);
        let spawned = std::thread::Builder::new().name("ada-engine-health".into()).spawn(move || {
            let state = diagnostic_health(&endpoint, route);
            if GENERATION.load(Ordering::Relaxed) == generation {
                debug::probe(subsystem, state, None);
            }
        });
        if spawned.is_err() {
            debug::probe(subsystem, State::Failed, None);
        }
    }
}

fn diagnostic_health(endpoint: &str, route: &str) -> crate::debug::State {
    use crate::debug::State;
    if endpoint.is_empty() {
        return State::NotConfigured;
    }
    let Ok(mut url) = url::Url::parse(endpoint) else {
        return State::Failed;
    };
    if !matches!(url.scheme(), "http" | "https") || !is_local_endpoint(endpoint) {
        return State::Failed;
    }
    let _ = url.set_username("");
    let _ = url.set_password(None);
    url.set_query(None);
    url.set_fragment(None);
    let target = format!("{}{route}", url.as_str().trim_end_matches('/'));
    match get_json(&target, Duration::from_secs(3)) {
        Ok((200..=299, body)) => {
            let Ok(body) = serde_json::from_slice::<Value>(&body) else {
                return State::Failed;
            };
            let ready = match route {
                "/models" => body["data"].is_array(),
                _ => body["system"].is_object(),
            };
            if ready { State::Ready } else { State::Failed }
        }
        Ok(_) => State::Failed,
        Err(_) => State::Unreachable,
    }
}

/// The request `probeMediaEngine` makes (`engines.ts:84-88`), with its own bound.
fn probe(engine: Engine, url: &str, timeout: Duration, version: bool, local_only: bool) -> Tested {
    if url.is_empty() {
        return Tested::failed(
            "no-url",
            "no URL is configured for this engine in Settings → Assets",
        );
    }
    if local_only && !is_local_endpoint(url) {
        return Tested::failed("not-local", LOCAL_ONLY);
    }
    let Ok(base) = base_url(url) else {
        return Tested::failed("invalid-url", format!("{url} is not an http(s) URL"));
    };
    let target = format!("{base}{}", engine.path());
    let started = Instant::now();
    let reply = get_json(&target, timeout);
    let latency_ms = Some(elapsed_ms(started));
    match reply {
        Err(Net::Timeout(seconds)) => Tested {
            latency_ms,
            ..Tested::failed("unreachable", timeout_reason(&target, seconds))
        },
        Err(Net::Unreachable(error)) => Tested {
            latency_ms,
            ..Tested::failed("unreachable", format!("cannot reach {target}: {error}"))
        },
        Ok((status, _)) if !(200..300).contains(&status) => Tested {
            latency_ms,
            ..Tested::failed("failed", format!("{target} answered HTTP {status}"))
        },
        Ok((_, body)) => match choices(engine, &body) {
            Some(choices) => Tested {
                ok: true,
                status: "ready",
                error: None,
                version: (version && engine == Engine::Comfyui)
                    .then(|| comfy_version(&base, timeout.min(Duration::from_secs(5))))
                    .flatten(),
                choices,
                latency_ms,
            },
            None => Tested {
                latency_ms,
                ..Tested::failed(
                    "failed",
                    format!("{target} did not answer the JSON this engine publishes"),
                )
            },
        },
    }
}

pub(crate) fn media_readiness(engine: Engine, url: &str, timeout: Duration) -> Result<Vec<String>, String> {
    let tested = probe(engine, url, timeout, false, engine != Engine::Comfyui);
    match tested.error {
        Some(error) => Err(error),
        None => Ok(tested.choices),
    }
}

/// `probeMediaEngine` (`engines.ts:84-88`) as the event's payload.
pub fn engine_test_json(engine: Engine, url: &str, model: &str) -> Value {
    let url = url.trim();
    let binary = find_binary(engine.binaries());
    let tested = probe(engine, url, PROBE_TIMEOUT, true, true);
    // A probe that got no answer and a binary that is not on PATH are the same fact: the engine
    // is not installed on this machine.
    let (status, error) =
        if !tested.ok && tested.status == "unreachable" && binary.is_null() && !engine.binaries().is_empty() {
            (
                "not-installed",
                Some(format!(
                    "{}. No {} executable is on PATH either, so the engine is not installed",
                    tested.error.clone().unwrap_or_default(),
                    engine.binaries().join(" or ")
                )),
            )
        } else {
            (tested.status, tested.error.clone())
        };
    let mut out = json!({
        "engine": engine.as_str(),
        "ok": tested.ok,
        "status": status,
        "version": tested.version,
        "error": error,
        "url": url,
        "choices": tested.choices,
        "binary": binary,
        "model": if model.is_empty() { Value::Null } else { json!(model) },
        "modelFile": Value::Null,
        "checkedAt": crate::usage::now_ms(),
    });
    if let Some((value, exists)) = model_file(model) {
        out["model"] = json!(value);
        out["modelFile"] = json!(exists);
    }
    if let Some(latency) = tested.latency_ms {
        out["latencyMs"] = json!(latency);
    }
    out
}

/// The entries an engine publishes, from its own answer.
fn choices(engine: Engine, body: &[u8]) -> Option<Vec<String>> {
    let value: Value = serde_json::from_slice(body).ok()?;
    match engine {
        // `engines.ts:42-48`: the nodes whose name says sampler or guider, at most 40.
        Engine::Comfyui => {
            let nodes = value.as_object()?;
            let mut choices: Vec<String> = nodes
                .keys()
                .filter(|key| {
                    key.to_ascii_lowercase().contains("sampler")
                        || key.to_ascii_lowercase().contains("guider")
                })
                .take(40)
                .cloned()
                .collect();
            choices.sort();
            Some(choices)
        }
        // `engines.ts:62-64`: a bare list or `{ voices: [...] }`.
        Engine::Piper => {
            let list = value
                .as_array()
                .cloned()
                .or_else(|| value["voices"].as_array().cloned())?;
            Some(
                list.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect(),
            )
        }
        // `engines.ts:76-77`: an OpenAI-compatible `/v1/models`.
        Engine::Whisper => {
            let data = value["data"].as_array()?;
            Some(
                data.iter()
                    .filter_map(|item| item["id"].as_str())
                    .map(str::to_owned)
                    .collect(),
            )
        }
    }
}

/// `system.comfyui_version` from `/system_stats`; nothing is invented when it does not answer.
fn comfy_version(base: &str, timeout: Duration) -> Option<String> {
    let Ok((status, body)) = get_json(&format!("{base}/system_stats"), timeout) else {
        return None;
    };
    if !(200..300).contains(&status) {
        return None;
    }
    let value: Value = serde_json::from_slice(&body).ok()?;
    value["system"]["comfyui_version"]
        .as_str()
        .or_else(|| value["system"]["version"].as_str())
        .map(str::to_owned)
}

/// The trailing-slash-free base the legacy builds with `localUrl` (`engines.ts:26-29`).
fn base_url(url: &str) -> Result<String, ()> {
    let base = url.trim().trim_end_matches('/').to_owned();
    let valid = ureq::http::Uri::try_from(base.as_str()).is_ok_and(|uri| {
        matches!(uri.scheme_str(), Some("http" | "https")) && uri.authority().is_some()
    });
    if valid { Ok(base) } else { Err(()) }
}

/// `engineBinary` (`engines.ts:239-247`) without running the binary: the first executable of
/// `names` on `PATH`.
pub fn find_binary(names: &[&str]) -> Value {
    let Some(path) = std::env::var_os("PATH") else {
        return Value::Null;
    };
    for name in names {
        for directory in std::env::split_paths(&path) {
            let candidate = directory.join(name);
            if is_executable(&candidate) {
                return json!(candidate.to_string_lossy());
            }
        }
    }
    Value::Null
}

fn is_executable(path: &Path) -> bool {
    crate::platform::fs::is_executable(path)
}

/// A configured voice or model, and whether it names an existing file. A bare name belongs to the
/// engine (a Piper voice, a Whisper model id) and is not a path this app can check.
fn model_file(model: &str) -> Option<(String, bool)> {
    let model = model.trim();
    if model.is_empty() {
        return None;
    }
    let looks_like_path = model.contains('/')
        || model.contains('\\')
        || model.starts_with('~')
        || [".gguf", ".bin", ".onnx", ".pt", ".safetensors"]
            .iter()
            .any(|extension| model.to_ascii_lowercase().ends_with(extension));
    looks_like_path.then(|| (model.to_owned(), Path::new(model).is_file()))
}

fn timeout_reason(url: &str, seconds: u64) -> String {
    format!("{url} did not answer within {seconds} s")
}

fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

// ---- speech and transcription ---------------------------------------------------------------

/// `TIMEOUT_MS` (`engines.ts:17`): the bound of one generation call, shared by every engine.
pub const GENERATION_TIMEOUT: Duration = Duration::from_secs(120);
/// `OUTPUT_CAP` (`engines.ts:25`): the largest result copied into the library.
pub const OUTPUT_CAP: usize = 128 * 1024 * 1024;
/// The folders, below the project folder, a generated WAV lands in (`mediaRoot`, `store.ts:97`).
const AUDIO_DIR: [&str; 2] = ["media", "generated"];
/// The most a Whisper answer may carry.
const MAX_TRANSCRIPT_BYTES: usize = 8 * 1024 * 1024;

/// `main.error.mediaNoVoice` (`src/shared/locales/en.ts:2709`).
const MEDIA_NO_VOICE: &str =
    "The Piper server lists no voice. Add one, or set a voice in Settings → Assets.";
/// `main.error.mediaTooLarge` (`src/shared/locales/en.ts:2712`).
const MEDIA_TOO_LARGE: &str = "The result is larger than the library accepts.";

/// The step of a speech or transcription call that failed, so the caller can name its code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallKind {
    /// The URL is not localhost or a private address (`localUrl`, `engines.ts:26-29`).
    LocalOnly,
    /// Piper published no voice and none was configured.
    NoVoice,
    /// The result is past [`OUTPUT_CAP`].
    TooLarge,
    /// The engine answered a non-2xx.
    Http,
    /// The request never got an answer.
    Unreachable,
    /// The local audio file could not be read.
    Read,
    /// The result could not be written into the project's library.
    Save,
}

/// Why a call failed, in the legacy's own words where it has them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallFailure {
    pub kind: CallKind,
    pub message: String,
}

impl CallFailure {
    fn new(kind: CallKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }
}

/// What `piperSpeech` left in the library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Speech {
    pub path: PathBuf,
    pub bytes: u64,
    pub voice: String,
}

/// The arguments of `piperSpeech` (`engines.ts:102-105`).
pub struct PiperInput<'a> {
    pub url: &'a str,
    pub text: &'a str,
    pub voice: &'a str,
    pub choices: &'a [String],
}

/// The voice a Piper request should use: the configured one, or the first the server lists
/// (`engines.ts:92-94`).
pub fn pick_voice(configured: &str, choices: &[String]) -> String {
    let configured = configured.trim();
    if configured.is_empty() {
        choices.first().cloned().unwrap_or_default()
    } else {
        configured.to_owned()
    }
}

/// `localUrl` (`engines.ts:26-29`): the engine must be local, and the base carries no trailing
/// slash.
fn local_url(url: &str) -> Result<String, CallFailure> {
    if !is_local_endpoint(url) {
        return Err(CallFailure::new(CallKind::LocalOnly, LOCAL_ONLY));
    }
    Ok(url.trim().trim_end_matches('/').to_owned())
}

/// `${status} ${statusText}`, the legacy's own message for a non-2xx answer.
fn http_failure(status: u16) -> CallFailure {
    let reason = ureq::http::StatusCode::from_u16(status)
        .ok()
        .and_then(|status| status.canonical_reason())
        .unwrap_or_default();
    CallFailure::new(CallKind::Http, format!("{status} {reason}").trim_end().to_owned())
}

fn call_failure(url: &str, error: ureq::Error, timeout: Duration) -> CallFailure {
    match network(url, error, timeout) {
        Net::Timeout(seconds) => {
            CallFailure::new(CallKind::Unreachable, timeout_reason(url, seconds))
        }
        Net::Unreachable(reason) => CallFailure::new(CallKind::Unreachable, reason),
    }
}

enum Capped {
    Over,
    Read(std::io::Error),
}

/// Reads at most `max` bytes; one more ends the read as [`Capped::Over`] instead of growing.
fn read_capped(mut reader: impl Read, max: usize) -> Result<Vec<u8>, Capped> {
    let mut kept = Vec::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => return Ok(kept),
            Ok(read) => {
                if kept.len() + read > max {
                    return Err(Capped::Over);
                }
                kept.extend_from_slice(&buffer[..read]);
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => return Err(Capped::Read(error)),
        }
    }
}

/// `piperSpeech` (`engines.ts:100-128`): one `/synthesize` call, its WAV written under
/// `<project>/media/generated/`, named as the legacy names it. The library entry is the file
/// itself; the caller records its sidecar.
pub fn piper_speech(root: &Path, input: PiperInput<'_>) -> Result<Speech, CallFailure> {
    let base = local_url(input.url)?;
    let voice = pick_voice(input.voice, input.choices);
    if voice.is_empty() {
        return Err(CallFailure::new(CallKind::NoVoice, MEDIA_NO_VOICE));
    }
    let target = format!("{base}/synthesize");
    let response = agent(GENERATION_TIMEOUT)
        .post(&target)
        .header("Content-Type", "application/json")
        .send(json!({ "text": input.text, "voice": voice }).to_string())
        .map_err(|error| call_failure(&target, error, GENERATION_TIMEOUT))?;
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(http_failure(status));
    }
    let bytes = read_capped(response.into_body().into_reader(), OUTPUT_CAP).map_err(|failure| {
        match failure {
            Capped::Over => CallFailure::new(CallKind::TooLarge, MEDIA_TOO_LARGE),
            Capped::Read(error) => {
                CallFailure::new(CallKind::Unreachable, format!("{target} failed: {error}"))
            }
        }
    })?;
    let path = write_audio(root, &bytes)?;
    Ok(Speech {
        path,
        bytes: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
        voice,
    })
}

/// `<project>/media/generated`, created and resolved inside the project folder.
fn audio_dir(root: &Path) -> Result<PathBuf, CallFailure> {
    let dir = AUDIO_DIR
        .iter()
        .fold(root.to_path_buf(), |path, part| path.join(part));
    let save = |message: String| CallFailure::new(CallKind::Save, message);
    std::fs::create_dir_all(&dir)
        .map_err(|error| save(format!("cannot create {}: {error}", dir.display())))?;
    let resolved = std::fs::canonicalize(&dir)
        .map_err(|error| save(format!("cannot resolve {}: {error}", dir.display())))?;
    let base = std::fs::canonicalize(root)
        .map_err(|error| save(format!("cannot resolve the project folder: {error}")))?;
    if !resolved.starts_with(&base) {
        return Err(save(format!(
            "{} resolves to {}, outside the project folder",
            dir.display(),
            resolved.display()
        )));
    }
    Ok(resolved)
}

/// Writes the WAV as `piper-<ms>.wav`, never replacing a file that is already there.
fn write_audio(root: &Path, bytes: &[u8]) -> Result<PathBuf, CallFailure> {
    let dir = audio_dir(root)?;
    let save = |message: String| CallFailure::new(CallKind::Save, message);
    for attempt in 1..=10_000u32 {
        let stamp = crate::usage::now_ms();
        let name = if attempt == 1 {
            format!("piper-{stamp}.wav")
        } else {
            format!("piper-{stamp}-{attempt}.wav")
        };
        let path = dir.join(&name);
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                file.write_all(bytes)
                    .map_err(|error| save(format!("cannot write {}: {error}", path.display())))?;
                file.flush()
                    .map_err(|error| save(format!("cannot write {}: {error}", path.display())))?;
                return Ok(path);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => {
                return Err(save(format!("cannot write {}: {error}", path.display())));
            }
        }
    }
    Err(save(format!(
        "every name for the speech file is taken in {}",
        dir.display()
    )))
}

/// The arguments of `whisperTranscribe` (`engines.ts:132`).
pub struct WhisperInput<'a> {
    pub url: &'a str,
    pub path: &'a Path,
    pub model: &'a str,
}

/// `whisperTranscribe` (`engines.ts:131-139`): the file as a multipart `file` part, the configured
/// model when there is one, and the `text` the server answers.
pub fn whisper_transcribe(input: WhisperInput<'_>) -> Result<String, CallFailure> {
    let base = local_url(input.url)?;
    let audio = std::fs::read(input.path).map_err(|error| {
        CallFailure::new(
            CallKind::Read,
            format!("cannot read {}: {error}", input.path.display()),
        )
    })?;
    let boundary = format!("ada-{}-{}", crate::usage::now_ms(), std::process::id());
    let mut body = Vec::with_capacity(audio.len() + 512);
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"audio\"\r\nContent-Type: application/octet-stream\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(&audio);
    body.extend_from_slice(b"\r\n");
    let model = input.model.trim();
    if !model.is_empty() {
        body.extend_from_slice(
            format!("--{boundary}\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\n{model}\r\n")
                .as_bytes(),
        );
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    let target = format!("{base}/v1/audio/transcriptions");
    let response = agent(GENERATION_TIMEOUT)
        .post(&target)
        .header(
            "Content-Type",
            &format!("multipart/form-data; boundary={boundary}"),
        )
        .send(body)
        .map_err(|error| call_failure(&target, error, GENERATION_TIMEOUT))?;
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(http_failure(status));
    }
    let bytes = read_limited(response.into_body().into_reader(), MAX_TRANSCRIPT_BYTES)
        .map_err(|error| {
            CallFailure::new(CallKind::Unreachable, format!("{target} failed: {error}"))
        })?;
    let body: Value = serde_json::from_slice(&bytes).map_err(|error| {
        CallFailure::new(
            CallKind::Http,
            format!("{target} did not answer the transcription JSON: {error}"),
        )
    })?;
    Ok(body["text"].as_str().unwrap_or_default().to_owned())
}

// ---- HTTP -----------------------------------------------------------------------------------

enum Net {
    /// The URL stopped answering (refused, no route, TLS).
    Unreachable(String),
    /// The bound ran out.
    Timeout(u64),
}

fn agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .timeout_global(Some(timeout))
        .build()
        .into()
}

fn network(url: &str, error: ureq::Error, timeout: Duration) -> Net {
    let timed_out = matches!(error, ureq::Error::Timeout(_))
        || matches!(&error, ureq::Error::Io(io) if io.kind() == std::io::ErrorKind::TimedOut);
    if timed_out {
        Net::Timeout(timeout.as_secs())
    } else {
        Net::Unreachable(format!("{url} failed: {error}"))
    }
}

/// `GET url` with the status kept, so a non-2xx is reported as the engine's answer. Redirects are
/// not followed, as in the legacy's `fetch` with no `redirect` option and in the integrations
/// checks.
fn get_json(url: &str, timeout: Duration) -> Result<(u16, Vec<u8>), Net> {
    let response = agent(timeout)
        .get(url)
        .header("Accept", "application/json")
        .call()
        .map_err(|error| network(url, error, timeout))?;
    let status = response.status().as_u16();
    let body = read_limited(response.into_body().into_reader(), MAX_JSON_BYTES)
        .map_err(|error| Net::Unreachable(format!("{url} failed: {error}")))?;
    Ok((status, body))
}

/// `POST url` asking for the card back; true for a 2xx (`gpu.ts:70-82`).
fn post_ok(url: &str, body: &Value, timeout: Duration) -> bool {
    let Ok(response) = agent(timeout)
        .post(url)
        .header("Content-Type", "application/json")
        .send(body.to_string())
    else {
        return false;
    };
    let ok = (200..300).contains(&response.status().as_u16());
    // Draining the answer keeps the connection state clean; the body is not read.
    let _ = read_limited(response.into_body().into_reader(), 4096);
    ok
}

fn read_limited(mut reader: impl Read, max: usize) -> std::io::Result<Vec<u8>> {
    let mut kept = Vec::new();
    let mut buffer = [0u8; 16 * 1024];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => {
                if kept.len() + read > max {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        format!("the answer is larger than {max} bytes"),
                    ));
                }
                kept.extend_from_slice(&buffer[..read]);
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
    Ok(kept)
}

// ---- processes ------------------------------------------------------------------------------

/// Runs a command with a bound, killing it when the bound runs out, so a stuck probe cannot leave
/// the worker waiting for ever. Both pipes are drained on their own threads (a full pipe would
/// stop the child before it exits). The error names the program generically, never a vendor tool.
pub(crate) fn run_process(program: &str, args: &[&str], timeout: Duration) -> Result<String, String> {
    use std::process::Stdio;
    let mut command = std::process::Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    crate::platform::process::hide_console_window(&mut command);
    let mut child = command
        .spawn()
        .map_err(|error| format!("cannot start {program}: {error}"))?;
    let stdout = child.stdout.take().map(drain);
    let stderr = child.stderr.take().map(drain);
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("cannot follow {program}: {error}"));
            }
        }
        if started.elapsed() >= timeout {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!(
                "{program} did not answer within {} s",
                timeout.as_secs()
            ));
        }
        std::thread::sleep(Duration::from_millis(25));
    };
    let out = stdout.and_then(|reader| reader.join().ok()).unwrap_or_default();
    let err = stderr.and_then(|reader| reader.join().ok()).unwrap_or_default();
    if !status.success() {
        let text = String::from_utf8_lossy(&err);
        let text = text.trim();
        return Err(if text.is_empty() {
            format!("{program} failed and printed nothing")
        } else {
            first_line(text)
        });
    }
    Ok(String::from_utf8_lossy(&out).into_owned())
}

fn drain(mut pipe: impl Read + Send + 'static) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut kept = Vec::new();
        let mut buffer = [0u8; 16 * 1024];
        loop {
            match pipe.read(&mut buffer) {
                Ok(0) => break,
                Ok(read) => kept.extend_from_slice(&buffer[..read]),
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
        kept
    })
}

// ---- running a command on a worker thread ---------------------------------------------------

/// Delivers a finished reply to the shell. Called from a worker thread, so it must not block.
pub type Emit = Arc<dyn Fn(&'static str, Value) + Send + Sync>;

/// The `assets.*` commands in flight: a press while the same command (or the same engine) is
/// running is dropped, so presses never queue probes up.
#[derive(Default)]
pub struct Assets {
    busy: Arc<Mutex<HashSet<String>>>,
}

struct Flight {
    busy: Arc<Mutex<HashSet<String>>>,
    key: String,
}

impl Drop for Flight {
    fn drop(&mut self) {
        self.busy
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.key);
    }
}

impl Assets {
    pub fn new() -> Self {
        Self::default()
    }

    /// Parses one post and spawns its work. The settings are taken on the UI thread and moved into
    /// the worker, so it never touches the shell's data. Returns false when the command is not
    /// one of [`COMMANDS`] or the same one is already running.
    pub fn handle(&self, settings: &Value, action: &str, data: &Value, emit: &Emit) -> bool {
        let settings = settings.clone();
        match action {
            GPU_STATUS => self.run(
                "gpu.status",
                GPU_STATUS,
                emit,
                move || gpu_status_json(),
                unavailable("the probe could not be started", crate::usage::now_ms()),
            ),
            GPU_RELEASE => self.run(
                "gpu.release",
                GPU_RELEASE,
                emit,
                move || gpu_release_json(&settings),
                json!({
                    "released": false,
                    "local": false,
                    "comfyui": false,
                    "error": "the release could not be started",
                    "checkedAt": crate::usage::now_ms(),
                }),
            ),
            ENGINE_TEST => {
                let Some(engine) = data
                    .get("engine")
                    .and_then(Value::as_str)
                    .and_then(Engine::parse)
                else {
                    eprintln!("ADA: {ENGINE_TEST} rejected: unknown engine");
                    return false;
                };
                let (saved_url, saved_model) = engine_settings(&settings, engine);
                // A field the view sends is its draft, even when empty (the legacy probes the
                // input's value); only an absent field falls back to the saved setting.
                let url = match data.get("url").and_then(Value::as_str) {
                    Some(url) => url.trim().to_owned(),
                    None => saved_url,
                };
                let model = match data.get("model").and_then(Value::as_str) {
                    Some(model) => model.trim().to_owned(),
                    None => saved_model,
                };
                self.run(
                    &format!("engine.{}", engine.as_str()),
                    ENGINE_TEST,
                    emit,
                    move || engine_test_json(engine, &url, &model),
                    json!({
                        "engine": engine.as_str(),
                        "ok": false,
                        "status": "failed",
                        "version": Value::Null,
                        "error": "the probe could not be started",
                        "choices": Vec::<String>::new(),
                        "checkedAt": crate::usage::now_ms(),
                    }),
                )
            }
            _ => false,
        }
    }

    fn run(
        &self,
        key: &str,
        name: &'static str,
        emit: &Emit,
        work: impl FnOnce() -> Value + Send + 'static,
        failure: Value,
    ) -> bool {
        let key = key.to_owned();
        if !self
            .busy
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key.clone())
        {
            return false;
        }
        let flight = Flight {
            busy: self.busy.clone(),
            key: key.clone(),
        };
        let emit = emit.clone();
        let on_failure = emit.clone();
        let spawned = std::thread::Builder::new()
            .name(format!("ada-assets-{key}"))
            .spawn(move || {
                let _flight = flight;
                emit(name, work());
            });
        match spawned {
            Ok(_) => true,
            Err(error) => {
                // The closure, and with it the flight, was dropped by `spawn`; the button is
                // answered instead of left waiting.
                eprintln!("ADA: cannot start {name}: {error}");
                on_failure(name, failure);
                false
            }
        }
    }
}

