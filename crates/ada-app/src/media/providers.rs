//! The paid media providers, ported from `src/main/media/providers.ts`: ElevenLabs (speech and
//! sound effects) and Higgsfield (pictures and video), each billed from the person's own account.
//! PixelVibing is deliberately absent: the product retired it.
//!
//! The table ([`PaidMediaId`], [`Price`]) is the legacy one, verbatim: kinds, labels and dollars,
//! so a caller prices a call from the same numbers the person sees. [`paid_media_ready`] answers
//! presence only: it reads the keyring slot as a boolean and drops the secret unread. The secret is
//! returned by one place, [`key_for`], and only inside a call the person started.
//!
//! Keys live under the port's asset slot (`asset.elevenlabs.key`, `asset.higgsfield.key`); the
//! legacy name is `<provider>.key` (`credentials.ts:27`, `assetSlot`), and the keyring service
//! namespace is `ADA` (`KEYRING_SERVICE`). Nothing in this module logs a key, and no failure
//! carries it.
//!
//! Two rules the calls keep from the legacy (`providers.ts:79-213`):
//!
//! * The answer is kept in the project, under `media/generated`, named for the provider and the
//!   moment, with its SHA-256 and a recipe sidecar (`.ada/media/<assetId>.json`) that records the
//!   provider, model, voice or endpoint, the prompt and the estimated dollars.
//! * A provider without a key is unavailable, never silently skipped: the call refuses with
//!   `main.error.mediaNoKey`, the legacy's own string.
//!
//! Commands (a post: an action name and one camelCase JSON object). Every call runs on its own
//! thread and answers with `media.done` or `media.error`, so the UI thread only parses and spawns
//! (rule 45); the provider list is answered by a thread too because the keyring may block.
//!
//! * `media.providers` `{}` → `media.providers { keyring, providers: [...] }`: the table with its
//!   kinds, prices and whether each key is present.
//! * `media.speech` `{ jobId, projectId, text, voice?, model? }` → `media.done`/`media.error`.
//!   `POST /v1/text-to-speech/<voice>`; when the caller names no voice or model, the host asks
//!   `GET /v1/voices` and `GET /v1/models` with the user's key and uses the first usable choices,
//!   refusing honestly (`no-voice`/`no-model`) when the provider publishes none.
//! * `media.sfx` `{ jobId, projectId, text, seconds? }` → the same events.
//!   `POST /v1/sound-generation`; seconds is clamped to 0.5…22 as the legacy clamps it.
//! * `media.higgsfield` `{ jobId, projectId, endpoint, body, prompt, ext, name?, kind, units? }`.
//!   `POST <base><endpoint>`, then the status URL it answers is polled; the file it names is
//!   downloaded. The body is the model's own and is sent untouched, as the legacy does.
//!
//! `media.done` is `{ jobId, provider, kind, usd, sha256, path, asset: {id, name, kind, mime,
//! bytes} }`; `media.error` is `{ jobId, provider, code, message, key?, params?, url? }`, with the
//! legacy's i18n key when the refusal is ours (`no-key`, `no-price`, `too-large`, `no-job`,
//! `timeout`) and the provider's own text otherwise.
use std::collections::BTreeMap;
use std::fs;
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ada_domain::Project;
use ada_store::{KEYRING_SERVICE, Keyring, SecretSlot};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use super::{Emit, MAX_JOB_ID_CHARS};
use crate::library;

/// The official endpoints. Tests never reach them: every call test injects its own [`Endpoints`]
/// pointing at a loopback fake that answers the documented shape.
pub const ELEVENLABS_BASE: &str = "https://api.elevenlabs.io";
pub const HIGGSFIELD_BASE: &str = "https://api.higgsfield.ai";
/// `providers.ts:79`: how long one request may take.
pub const TIMEOUT: Duration = Duration::from_secs(180);
/// `providers.ts:80`: the largest answer the library accepts.
pub const OUTPUT_CAP: u64 = 64 * 1024 * 1024;
/// The largest JSON read from a provider.
const MAX_JSON: u64 = 1024 * 1024;
/// How much of an error body is quoted, as `errorOf` does (`providers.ts:82-85`).
const SNIPPET_CHARS: usize = 400;
/// The prompt a sidecar records, capped as the legacy caps it (`providers.ts:99-103`).
pub const MAX_RECORDED_CHARS: usize = 4_000;
/// The longest speech or sfx text accepted before sending; the legacy sent the text as given, and
/// this bound only keeps an unbounded body out of one request.
pub const MAX_TEXT_CHARS: usize = 10_000;
/// The SFX duration window of the legacy (`providers.ts:133`).
pub const SFX_MIN_SECONDS: f64 = 0.5;
pub const SFX_MAX_SECONDS: f64 = 22.0;

// ---- commands and events ---------------------------------------------------------------------

pub const LIST: &str = "media.providers";
pub const SPEECH: &str = "media.speech";
pub const SFX: &str = "media.sfx";
pub const HIGGSFIELD: &str = "media.higgsfield";
pub const DONE: &str = "media.done";
pub const ERROR: &str = "media.error";

// The legacy's error keys (`src/shared/locales/en.ts:3012-3014`, `:2677`, `:2710-2712`).
pub const NO_KEY: &str = "main.error.mediaNoKey";
pub const NO_PRICE: &str = "main.error.mediaNoPrice";
pub const NO_JOB: &str = "main.error.mediaNoJob";
pub const TIMEOUT_KEY: &str = "main.error.mediaTimeout";
pub const TOO_LARGE: &str = "main.error.mediaTooLarge";

// ---- the table -------------------------------------------------------------------------------

/// `PAID_MEDIA_KINDS` of the legacy, without `pixel-art`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaidMediaKind {
    Speech,
    Music,
    Sfx,
    Image,
    Video,
}

impl PaidMediaKind {
    pub fn id(self) -> &'static str {
        match self {
            Self::Speech => "speech",
            Self::Music => "music",
            Self::Sfx => "sfx",
            Self::Image => "image",
            Self::Video => "video",
        }
    }

    pub fn parse(id: &str) -> Option<Self> {
        match id.trim() {
            "speech" => Some(Self::Speech),
            "music" => Some(Self::Music),
            "sfx" => Some(Self::Sfx),
            "image" => Some(Self::Image),
            "video" => Some(Self::Video),
            _ => None,
        }
    }
}

/// One row of a provider's price table, in the provider's own unit (`providers.ts:18-27`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Price {
    pub kind: PaidMediaKind,
    pub label: &'static str,
    pub usd: f64,
}

const ELEVENLABS_PRICING: [Price; 3] = [
    Price {
        kind: PaidMediaKind::Speech,
        label: "Speech, per 1,000 characters",
        usd: 0.15,
    },
    Price {
        kind: PaidMediaKind::Music,
        label: "Music, per minute",
        usd: 0.4,
    },
    Price {
        kind: PaidMediaKind::Sfx,
        label: "Sound effect",
        usd: 0.05,
    },
];
const HIGGSFIELD_PRICING: [Price; 2] = [
    Price {
        kind: PaidMediaKind::Image,
        label: "Picture",
        usd: 0.05,
    },
    Price {
        kind: PaidMediaKind::Video,
        label: "Video, per 5 seconds",
        usd: 0.3,
    },
];

/// `PAID_MEDIA_IDS` of the legacy, minus PixelVibing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaidMediaId {
    ElevenLabs,
    Higgsfield,
}

impl PaidMediaId {
    pub const ALL: [Self; 2] = [Self::ElevenLabs, Self::Higgsfield];

    pub fn id(self) -> &'static str {
        match self {
            Self::ElevenLabs => "elevenlabs",
            Self::Higgsfield => "higgsfield",
        }
    }

    /// `PAID_MEDIA[id].label` (`providers.ts:34-66`).
    pub fn label(self) -> &'static str {
        match self {
            Self::ElevenLabs => "ElevenLabs",
            Self::Higgsfield => "Higgsfield",
        }
    }

    /// `keyEnv` of the legacy table: the name the key has outside the keyring.
    pub fn key_env(self) -> &'static str {
        match self {
            Self::ElevenLabs => "ELEVENLABS_API_KEY",
            Self::Higgsfield => "HF_API_KEY",
        }
    }

    /// The keyring slot the port stores, `asset.<id>.key` (`credentials.ts:27`).
    pub fn slot(self) -> SecretSlot {
        match self {
            Self::ElevenLabs => SecretSlot::ElevenLabs,
            Self::Higgsfield => SecretSlot::Higgsfield,
        }
    }

    /// `keyUrl` of the legacy table: where the person creates the key.
    pub fn key_url(self) -> &'static str {
        match self {
            Self::ElevenLabs => "https://elevenlabs.io/app/settings/api-keys",
            Self::Higgsfield => "https://higgsfield.ai",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::ElevenLabs => "Speech, music and sound effects from your ElevenLabs account.",
            Self::Higgsfield => "Pictures and video from your Higgsfield account, submitted and polled.",
        }
    }

    pub fn pricing(self) -> &'static [Price] {
        match self {
            Self::ElevenLabs => &ELEVENLABS_PRICING,
            Self::Higgsfield => &HIGGSFIELD_PRICING,
        }
    }

    /// The kinds the table prices; this is what the providers card lists.
    pub fn kinds(self) -> Vec<PaidMediaKind> {
        self.pricing().iter().map(|row| row.kind).collect()
    }
}

/// `paidMediaPrice` (`providers.ts:68-72`): the row's dollars per `units`, never an invented one.
pub fn paid_media_price(
    id: PaidMediaId,
    kind: PaidMediaKind,
    units: u32,
) -> Result<f64, Failure> {
    let row = id
        .pricing()
        .iter()
        .find(|entry| entry.kind == kind)
        .ok_or_else(|| {
            Failure::keyed(
                "no-price",
                NO_PRICE,
                [
                    ("provider", id.label().to_owned()),
                    ("kind", kind.id().to_owned()),
                ],
            )
        })?;
    Ok(row.usd * f64::from(units))
}

/// `paidMediaReady` (`providers.ts:75-77`): the key is present. The secret is dropped unread, so a
/// presence check can never leak or spend anything.
pub fn paid_media_ready(ring: &dyn Keyring, id: PaidMediaId) -> bool {
    matches!(
        ring.get(KEYRING_SERVICE, &id.slot().account()),
        Ok(Some(secret)) if !secret.trim().is_empty()
    )
}

/// `keyFor` (`providers.ts:87-91`): the key or the legacy's own refusal. Only a call the person
/// started reaches this, and the value never leaves the request headers.
fn key_for(ring: &dyn Keyring, id: PaidMediaId) -> Result<String, Failure> {
    match ring.get(KEYRING_SERVICE, &id.slot().account()) {
        Ok(Some(secret)) if !secret.trim().is_empty() => Ok(secret.trim().to_owned()),
        _ => Err(Failure::keyed(
            "no-key",
            NO_KEY,
            [("provider", id.label().to_owned())],
        )),
    }
}

// ---- failures --------------------------------------------------------------------------------

/// A refusal with its own code, the legacy i18n key when the text is ours, and a readable cause
/// otherwise. A provider's own words travel in `message`; the key never appears anywhere.
#[derive(Debug, Clone, PartialEq)]
pub struct Failure {
    pub code: &'static str,
    pub key: Option<&'static str>,
    pub params: BTreeMap<&'static str, String>,
    pub message: String,
    pub url: Option<String>,
}

impl Failure {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            key: None,
            params: BTreeMap::new(),
            message: message.into(),
            url: None,
        }
    }

    pub fn keyed(
        code: &'static str,
        key: &'static str,
        params: impl IntoIterator<Item = (&'static str, String)>,
    ) -> Self {
        Self {
            code,
            key: Some(key),
            params: params.into_iter().collect(),
            message: String::new(),
            url: None,
        }
    }

    fn provider(provider: &str, detail: &str) -> Self {
        Self::new("provider", format!("{provider}: {detail}"))
    }

    fn at(mut self, url: &str) -> Self {
        self.url = Some(url.to_owned());
        self
    }

    pub fn to_json(&self, job_id: &str, provider: PaidMediaId) -> Value {
        let mut data = json!({
            "jobId": job_id,
            "provider": provider.id(),
            "code": self.code,
            "message": self.message,
        });
        if let Some(key) = self.key {
            data["key"] = json!(key);
            data["params"] = json!(self.params);
        }
        if let Some(url) = &self.url {
            data["url"] = json!(url);
        }
        data
    }
}

// ---- endpoints and timing --------------------------------------------------------------------

/// The two bases. Production uses the constants above; a test injects a loopback fake.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoints {
    pub elevenlabs: String,
    pub higgsfield: String,
}

impl Default for Endpoints {
    fn default() -> Self {
        Self {
            elevenlabs: ELEVENLABS_BASE.to_owned(),
            higgsfield: HIGGSFIELD_BASE.to_owned(),
        }
    }
}

/// `TIMEOUT_MS`, the 2.5 s poll and the 120 attempts of `higgsfieldRun` (`providers.ts:79,166-184`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timing {
    pub request: Duration,
    pub poll: Duration,
    pub attempts: u32,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            request: TIMEOUT,
            poll: Duration::from_millis(2_500),
            attempts: 120,
        }
    }
}

fn agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .timeout_connect(Some(Duration::from_secs(5)))
        .timeout_global(Some(timeout))
        .build()
        .into()
}

/// An HTTP answer, body already read under a cap.
struct Answer {
    status: u16,
    reason: String,
    body: Vec<u8>,
}

fn finish(
    provider: PaidMediaId,
    url: &str,
    response: ureq::http::Response<ureq::Body>,
    cap: u64,
) -> Result<Answer, Failure> {
    let status = response.status().as_u16();
    let reason = response.status().canonical_reason().unwrap_or("").to_owned();
    let mut reader = response.into_body().into_reader();
    let mut body = Vec::new();
    reader
        .by_ref()
        .take(cap.saturating_add(1))
        .read_to_end(&mut body)
        .map_err(|error| {
            Failure::new(
                "unreachable",
                format!("cannot read the answer from {}: {error}", provider.label()),
            )
            .at(url)
        })?;
    Ok(Answer {
        status,
        reason,
        body,
    })
}

fn network(provider: PaidMediaId, url: &str, error: &ureq::Error) -> Failure {
    Failure::new(
        "unreachable",
        format!("cannot reach {}: {error}", provider.label()),
    )
    .at(url)
}

fn ensure_ok(provider: PaidMediaId, url: &str, answer: &Answer) -> Result<(), Failure> {
    if (200..300).contains(&answer.status) {
        return Ok(());
    }
    let text = String::from_utf8_lossy(&answer.body);
    let trimmed = text.trim();
    let detail = if trimmed.is_empty() {
        format!("{} {}", answer.status, answer.reason)
    } else {
        trimmed.chars().take(SNIPPET_CHARS).collect()
    };
    Err(Failure::provider(provider.label(), &detail).at(url))
}

fn parse_json(provider: PaidMediaId, url: &str, answer: &Answer) -> Result<Value, Failure> {
    serde_json::from_slice(&answer.body).map_err(|error| {
        Failure::new(
            "bad-response",
            format!("{} answered something that is not JSON: {error}", provider.label()),
        )
        .at(url)
    })
}

fn post_json(
    agent: &ureq::Agent,
    provider: PaidMediaId,
    url: &str,
    headers: &[(&str, &str)],
    body: &Value,
) -> Result<Answer, Failure> {
    let mut request = agent
        .post(url)
        .header("content-type", "application/json");
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let response = request
        .send(body.to_string())
        .map_err(|error| network(provider, url, &error))?;
    finish(provider, url, response, MAX_JSON)
}

fn get_json(
    agent: &ureq::Agent,
    provider: PaidMediaId,
    url: &str,
    headers: &[(&str, &str)],
) -> Result<Answer, Failure> {
    let mut request = agent.get(url).header("accept", "application/json");
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let response = request.call().map_err(|error| network(provider, url, &error))?;
    finish(provider, url, response, MAX_JSON)
}

fn get_bytes(
    agent: &ureq::Agent,
    provider: PaidMediaId,
    url: &str,
) -> Result<Vec<u8>, Failure> {
    let response = agent
        .get(url)
        .call()
        .map_err(|error| network(provider, url, &error))?;
    let answer = finish(provider, url, response, OUTPUT_CAP)?;
    if answer.body.len() as u64 > OUTPUT_CAP {
        return Err(Failure::keyed("too-large", TOO_LARGE, []));
    }
    ensure_ok(provider, url, &answer)?;
    Ok(answer.body)
}

/// Trims a base and requires an http(s) URL, as the ComfyUI client does.
fn base_of(provider: PaidMediaId, value: &str) -> Result<String, Failure> {
    let base = value.trim().trim_end_matches('/').to_owned();
    let valid = ureq::http::Uri::try_from(base.as_str()).is_ok_and(|uri| {
        matches!(uri.scheme_str(), Some("http" | "https")) && uri.authority().is_some()
    });
    if !valid {
        return Err(Failure::new(
            "unreachable",
            format!("the {} address {value:?} is not an http(s) URL", provider.label()),
        ));
    }
    Ok(base)
}

/// `encodeURIComponent` for the voice id.
fn encode(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len());
    for byte in segment.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'!' | b'~' | b'*'
            | b'\'' | b'(' | b')' => out.push(byte as char),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

// ---- keeping the answer ----------------------------------------------------------------------

/// What a kept answer is: the library entry, its content hash and the price the table estimated.
#[derive(Debug, Clone, PartialEq)]
pub struct Kept {
    pub asset: library::Asset,
    pub sha256: String,
    pub usd: f64,
}

struct Keep<'a> {
    bytes: &'a [u8],
    ext: &'a str,
    /// The display name the sidecar records (`speech-…mp3` in the legacy).
    name: &'a str,
    source: &'a str,
    prompt: &'a str,
    model: Option<&'a str>,
    voice: Option<&'a str>,
    endpoint: Option<&'a str>,
}

fn sanitize_ext(ext: &str) -> String {
    let clean: String = ext
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(8)
        .collect::<String>()
        .to_ascii_lowercase();
    if clean.is_empty() {
        "bin".to_owned()
    } else {
        clean
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// `keep` (`providers.ts:94-105`): the bytes in `media/generated`, named for the provider and the
/// moment, then the library entry, its hash and the sidecar. The folder is resolved inside the
/// project and never follows a symlink out of it.
fn keep(
    root: &Path,
    provider: PaidMediaId,
    kind: PaidMediaKind,
    input: Keep<'_>,
    usd: f64,
) -> Result<Kept, Failure> {
    if input.bytes.len() as u64 > OUTPUT_CAP {
        return Err(Failure::keyed("too-large", TOO_LARGE, []));
    }
    let dir = root.join("media").join("generated");
    if let Err(error) = fs::create_dir_all(&dir) {
        return Err(Failure::new(
            "save-failed",
            format!("cannot create {}: {error}", dir.display()),
        ));
    }
    let resolved = fs::canonicalize(&dir)
        .map_err(|error| Failure::new("save-failed", format!("cannot resolve {}: {error}", dir.display())))?;
    if !resolved.starts_with(root) {
        return Err(Failure::new(
            "save-failed",
            format!("{} resolves outside the project folder", dir.display()),
        ));
    }
    let sha256 = hex(&Sha256::digest(input.bytes));
    let ext = sanitize_ext(input.ext);
    let prefix: String = input
        .source
        .split(':')
        .next()
        .unwrap_or("media")
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(24)
        .collect();
    let stamp = now_ms();
    let mut written = None;
    for attempt in 1..=10_000u32 {
        let name = if attempt == 1 {
            format!("{prefix}-{stamp}.{ext}")
        } else {
            format!("{prefix}-{stamp}-{attempt}.{ext}")
        };
        let path = resolved.join(&name);
        let mut options = crate::platform::fs::open_options_private();
        options.write(true).create_new(true);
        match options.open(&path) {
            Ok(mut file) => {
                file.write_all(input.bytes)
                    .map_err(|error| Failure::new("save-failed", format!("cannot write {}: {error}", path.display())))?;
                written = Some(path);
                break;
            }
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => {
                return Err(Failure::new(
                    "save-failed",
                    format!("cannot write {}: {error}", path.display()),
                ));
            }
        }
    }
    let Some(path) = written else {
        return Err(Failure::new(
            "save-failed",
            format!("every name for {prefix}-{stamp} is taken in {}", resolved.display()),
        ));
    };
    let asset = library::asset_at(root, &path).ok_or_else(|| {
        Failure::new(
            "save-failed",
            format!("the saved file {} is not inside the project's media folders", path.display()),
        )
    })?;
    let relative = library::relative_path(root, &path).unwrap_or_default();
    if let Err(reason) = crate::recipe::write_paid(
        root,
        &asset.id,
        &crate::recipe::Paid {
            source: input.source,
            provider: provider.id(),
            kind: kind.id(),
            name: input.name,
            file: &relative,
            sha256: &sha256,
            usd,
            prompt: Some(input.prompt).filter(|prompt| !prompt.is_empty()),
            model: input.model,
            voice: input.voice,
            endpoint: input.endpoint,
        },
    ) {
        // The bytes are already the person's; a sidecar that cannot be written is traced, never
        // turned into a lost result (the same rule the ComfyUI path keeps).
        eprintln!("ADA: the recipe of asset {} was not written: {reason}", asset.id);
    }
    Ok(Kept {
        asset,
        sha256,
        usd,
    })
}

fn display_name(prefix: &str, ext: &str) -> String {
    format!("{prefix}-{}.{ext}", now_ms())
}

// ---- ElevenLabs ------------------------------------------------------------------------------

/// Chooses the first voice the provider publishes for the key, or refuses honestly.
fn discover_voice(agent: &ureq::Agent, key: &str, base: &str) -> Result<String, Failure> {
    let url = format!("{base}/v1/voices");
    let outcome = get_json(
        agent,
        PaidMediaId::ElevenLabs,
        &url,
        &[("xi-api-key", key)],
    )
    .and_then(|answer| {
        ensure_ok(PaidMediaId::ElevenLabs, &url, &answer)?;
        parse_json(PaidMediaId::ElevenLabs, &url, &answer)
    })
    .and_then(|body| {
        body.get("voices")
            .and_then(Value::as_array)
            .and_then(|voices| {
                voices.iter().find_map(|voice| {
                    voice
                        .get("voice_id")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|id| !id.is_empty())
                        .map(str::to_owned)
                })
            })
            .ok_or_else(|| {
                Failure::new(
                    "no-voice",
                    "ElevenLabs published no voice for this account",
                )
            })
    });
    match outcome {
        Ok(voice) => Ok(voice),
        Err(failure) if failure.code == "no-voice" => Err(failure.at(&url)),
        Err(failure) => Err(Failure::new(
            "no-voice",
            format!("cannot choose an ElevenLabs voice: {}", failure.message),
        )
        .at(&url)),
    }
}

/// Chooses the first non-empty text-to-speech model the provider publishes, or refuses honestly.
fn discover_model(agent: &ureq::Agent, key: &str, base: &str) -> Result<String, Failure> {
    let url = format!("{base}/v1/models");
    let outcome = get_json(
        agent,
        PaidMediaId::ElevenLabs,
        &url,
        &[("xi-api-key", key)],
    )
    .and_then(|answer| {
        ensure_ok(PaidMediaId::ElevenLabs, &url, &answer)?;
        parse_json(PaidMediaId::ElevenLabs, &url, &answer)
    })
    .and_then(|body| {
        let models = match &body {
            Value::Array(models) => Some(models),
            Value::Object(map) => map.get("models").and_then(Value::as_array),
            _ => None,
        };
        models
            .and_then(|models| {
                models.iter().find_map(|entry| {
                    let id = entry
                        .get("model_id")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|id| !id.is_empty())?;
                    match entry.get("can_do_text_to_speech") {
                        None => Some(id.to_owned()),
                        Some(value) if value.as_bool() == Some(true) => Some(id.to_owned()),
                        _ => None,
                    }
                })
            })
            .ok_or_else(|| {
                Failure::new(
                    "no-model",
                    "ElevenLabs published no text-to-speech model for this account",
                )
            })
    });
    match outcome {
        Ok(model) => Ok(model),
        Err(failure) if failure.code == "no-model" => Err(failure.at(&url)),
        Err(failure) => Err(Failure::new(
            "no-model",
            format!("cannot choose an ElevenLabs model: {}", failure.message),
        )
        .at(&url)),
    }
}

/// `elevenSpeech` (`providers.ts:108-125`): text to an MP3 with the chosen voice.
pub fn eleven_speech(
    ring: &dyn Keyring,
    root: &Path,
    text: &str,
    voice: Option<&str>,
    model: Option<&str>,
    endpoints: &Endpoints,
    timing: &Timing,
) -> Result<Kept, Failure> {
    let key = key_for(ring, PaidMediaId::ElevenLabs)?;
    let price = paid_media_price(PaidMediaId::ElevenLabs, PaidMediaKind::Speech, 1)?;
    let base = base_of(PaidMediaId::ElevenLabs, &endpoints.elevenlabs)?;
    let agent = agent(timing.request);
    let voice = match voice.map(str::trim).filter(|value| !value.is_empty()) {
        Some(voice) => voice.to_owned(),
        None => discover_voice(&agent, &key, &base)?,
    };
    let model = match model.map(str::trim).filter(|value| !value.is_empty()) {
        Some(model) => model.to_owned(),
        None => discover_model(&agent, &key, &base)?,
    };
    let url = format!("{base}/v1/text-to-speech/{}", encode(&voice));
    let answer = post_json(
        &agent,
        PaidMediaId::ElevenLabs,
        &url,
        &[("xi-api-key", &key), ("accept", "audio/mpeg")],
        &json!({ "text": text, "model_id": &model }),
    )?;
    ensure_ok(PaidMediaId::ElevenLabs, &url, &answer)?;
    if answer.body.len() as u64 > OUTPUT_CAP {
        return Err(Failure::keyed("too-large", TOO_LARGE, []));
    }
    let source = format!("elevenlabs:{model}:{voice}");
    let name = display_name("speech", "mp3");
    let prompt: String = text.chars().take(MAX_RECORDED_CHARS).collect();
    keep(
        root,
        PaidMediaId::ElevenLabs,
        PaidMediaKind::Speech,
        Keep {
            bytes: &answer.body,
            ext: "mp3",
            name: &name,
            source: &source,
            prompt: &prompt,
            model: Some(model.as_str()),
            voice: Some(voice.as_str()),
            endpoint: None,
        },
        price,
    )
}

/// `elevenSfx` (`providers.ts:128-138`): one prompt to an MP3, duration clamped as the legacy.
pub fn eleven_sfx(
    ring: &dyn Keyring,
    root: &Path,
    text: &str,
    seconds: Option<f64>,
    endpoints: &Endpoints,
    timing: &Timing,
) -> Result<Kept, Failure> {
    let key = key_for(ring, PaidMediaId::ElevenLabs)?;
    let price = paid_media_price(PaidMediaId::ElevenLabs, PaidMediaKind::Sfx, 1)?;
    let base = base_of(PaidMediaId::ElevenLabs, &endpoints.elevenlabs)?;
    let url = format!("{base}/v1/sound-generation");
    let agent = agent(timing.request);
    let mut body = json!({ "text": text });
    if let Some(seconds) = seconds.filter(|value| value.is_finite()) {
        body["duration_seconds"] = json!(seconds.clamp(SFX_MIN_SECONDS, SFX_MAX_SECONDS));
    }
    let answer = post_json(
        &agent,
        PaidMediaId::ElevenLabs,
        &url,
        &[("xi-api-key", &key), ("accept", "audio/mpeg")],
        &body,
    )?;
    ensure_ok(PaidMediaId::ElevenLabs, &url, &answer)?;
    if answer.body.len() as u64 > OUTPUT_CAP {
        return Err(Failure::keyed("too-large", TOO_LARGE, []));
    }
    let name = display_name("sfx", "mp3");
    let prompt: String = text.chars().take(MAX_RECORDED_CHARS).collect();
    keep(
        root,
        PaidMediaId::ElevenLabs,
        PaidMediaKind::Sfx,
        Keep {
            bytes: &answer.body,
            ext: "mp3",
            name: &name,
            source: "elevenlabs:sfx",
            prompt: &prompt,
            model: None,
            voice: None,
            endpoint: None,
        },
        price,
    )
}

// ---- Higgsfield ------------------------------------------------------------------------------

/// A endpoint is a path on the provider's own host: never a full URL, never a parent segment.
fn endpoint_path(endpoint: &str) -> Result<&str, Failure> {
    let value = endpoint.trim();
    let valid = value.starts_with('/')
        && !value.contains("://")
        && !value.chars().any(|c| c.is_whitespace() || c.is_control())
        && !value.split('/').any(|part| part == "..");
    if !valid {
        return Err(Failure::new(
            "invalid-request",
            format!("{endpoint:?} is not a model path on the provider's host, like /v1/text2image"),
        ));
    }
    Ok(value)
}

/// A status URL must stay on the provider whose key the poll carries. A path is resolved against
/// the configured base, as the provider documents; anything else is refused before the key moves.
fn status_url(base: &str, value: &str) -> Result<String, Failure> {
    let value = value.trim();
    if value.starts_with('/') {
        return Ok(format!("{base}{value}"));
    }
    if value.starts_with(&format!("{base}/")) {
        return Ok(value.to_owned());
    }
    Err(Failure::new(
        "bad-response",
        "the provider named a status URL outside its own host",
    ))
}

/// `higgsfieldRun` (`providers.ts:145-186`): submit, poll, download. The body is the model's own
/// and is sent untouched; the status URL and the result file are read for `url`/`result.url`.
pub fn higgsfield_run(
    ring: &dyn Keyring,
    root: &Path,
    endpoint: &str,
    body: &Map<String, Value>,
    prompt: &str,
    ext: &str,
    name: Option<&str>,
    kind: PaidMediaKind,
    units: u32,
    endpoints: &Endpoints,
    timing: &Timing,
) -> Result<Kept, Failure> {
    if !matches!(kind, PaidMediaKind::Image | PaidMediaKind::Video) {
        return Err(Failure::new(
            "invalid-request",
            "Higgsfield prices pictures and video only",
        ));
    }
    let key = key_for(ring, PaidMediaId::Higgsfield)?;
    let price = paid_media_price(PaidMediaId::Higgsfield, kind, units)?;
    let base = base_of(PaidMediaId::Higgsfield, &endpoints.higgsfield)?;
    let path = endpoint_path(endpoint)?;
    let url = format!("{base}{path}");
    let agent = agent(timing.request);
    let authorization = format!("Key {key}");
    let submitted = post_json(
        &agent,
        PaidMediaId::Higgsfield,
        &url,
        &[("authorization", &authorization), ("accept", "application/json")],
        &Value::Object(body.clone()),
    )?;
    ensure_ok(PaidMediaId::Higgsfield, &url, &submitted)?;
    let job = parse_json(PaidMediaId::Higgsfield, &url, &submitted)?;
    let status = job
        .get("status_url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            job.get("id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .map(|id| format!("{base}{path}/{id}"))
        })
        .ok_or_else(|| Failure::keyed("no-job", NO_JOB, []))?;
    let status = status_url(&base, &status)?;
    for _ in 0..timing.attempts {
        std::thread::sleep(timing.poll);
        let poll = get_json(
            &agent,
            PaidMediaId::Higgsfield,
            &status,
            &[("authorization", &authorization)],
        )?;
        if !(200..300).contains(&poll.status) {
            continue;
        }
        let state = parse_json(PaidMediaId::Higgsfield, &status, &poll)?;
        if state.get("status").and_then(Value::as_str) == Some("failed")
            || state.get("error").is_some_and(|error| !error.is_null())
        {
            let detail = state
                .get("error")
                .and_then(Value::as_str)
                .or_else(|| state.get("status").and_then(Value::as_str))
                .unwrap_or("the job failed");
            return Err(Failure::provider(PaidMediaId::Higgsfield.label(), detail).at(&status));
        }
        let file = state
            .get("url")
            .and_then(Value::as_str)
            .or_else(|| state.pointer("/result/url").and_then(Value::as_str));
        if let Some(file) = file.map(str::trim).filter(|value| !value.is_empty()) {
            let bytes = get_bytes(&agent, PaidMediaId::Higgsfield, file)?;
            let ext = sanitize_ext(ext);
            let display = name
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| display_name("higgsfield", &ext));
            let prompt: String = prompt.chars().take(MAX_RECORDED_CHARS).collect();
            return keep(
                root,
                PaidMediaId::Higgsfield,
                kind,
                Keep {
                    bytes: &bytes,
                    ext: &ext,
                    name: &display,
                    source: "higgsfield",
                    prompt: &prompt,
                    model: None,
                    voice: None,
                    endpoint: Some(path),
                },
                price,
            );
        }
    }
    Err(Failure::keyed("timeout", TIMEOUT_KEY, []))
}

// ---- commands --------------------------------------------------------------------------------

/// `media.providers` data.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ListData {}

/// `media.speech` data.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SpeechData {
    pub job_id: String,
    #[serde(default)]
    pub project_id: Option<String>,
    pub text: String,
    #[serde(default)]
    pub voice: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
}

/// `media.sfx` data.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SfxData {
    pub job_id: String,
    #[serde(default)]
    pub project_id: Option<String>,
    pub text: String,
    #[serde(default)]
    pub seconds: Option<f64>,
}

/// `media.higgsfield` data.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HiggsfieldData {
    pub job_id: String,
    #[serde(default)]
    pub project_id: Option<String>,
    pub endpoint: String,
    pub body: Map<String, Value>,
    pub prompt: String,
    pub ext: String,
    #[serde(default)]
    pub name: Option<String>,
    pub kind: String,
    #[serde(default = "one")]
    pub units: u32,
}

fn one() -> u32 {
    1
}

/// The providers card's data: the table plus the presence of each key. The keyring is passed in so
/// a test never opens the real one.
pub fn list_reply(
    ring: &Result<std::sync::Arc<dyn Keyring>, ada_store::KeyringError>,
) -> Value {
    let keyring = if ring.is_ok() { "ok" } else { "unavailable" };
    let providers: Vec<Value> = PaidMediaId::ALL
        .iter()
        .map(|id| {
            let ready = ring
                .as_ref()
                .ok()
                .is_some_and(|ring| paid_media_ready(ring.as_ref(), *id));
            json!({
                "id": id.id(),
                "label": id.label(),
                "keyEnv": id.key_env(),
                "keySlot": id.slot().id(),
                "keyUrl": id.key_url(),
                "description": id.description(),
                "ready": ready,
                "kinds": id.kinds().iter().map(|kind| kind.id()).collect::<Vec<_>>(),
                "pricing": id.pricing().iter().map(|row| json!({
                    "kind": row.kind.id(),
                    "label": row.label,
                    "usd": row.usd,
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    json!({ "keyring": keyring, "providers": providers })
}

/// The folder the project id names, when the shell knows it.
fn folder_of(projects: &[Project], id: Option<&str>) -> Option<PathBuf> {
    let id = id?;
    projects
        .iter()
        .find(|project| project.id.as_str() == id)
        .map(|project| PathBuf::from(&project.folder))
}

fn refuse(emit: &Emit, job_id: &str, provider: PaidMediaId, failure: Failure) {
    emit(ERROR, failure.to_json(job_id, provider));
}

fn done_reply(job_id: &str, provider: PaidMediaId, kind: PaidMediaKind, kept: &Kept) -> Value {
    json!({
        "jobId": job_id,
        "provider": provider.id(),
        "kind": kind.id(),
        "usd": kept.usd,
        "sha256": kept.sha256,
        "path": kept.asset.path.to_string_lossy(),
        "asset": {
            "id": kept.asset.id,
            "name": kept.asset.name,
            "kind": kept.asset.kind,
            "mime": kept.asset.mime,
            "bytes": kept.asset.bytes,
        },
    })
}

fn validate_job(job_id: &str) -> Result<(), Failure> {
    if job_id.is_empty() || job_id.chars().count() > MAX_JOB_ID_CHARS {
        return Err(Failure::new(
            "invalid-request",
            format!("jobId must be 1 to {MAX_JOB_ID_CHARS} characters"),
        ));
    }
    Ok(())
}

fn validate_text(text: &str) -> Result<(), Failure> {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.chars().count() > MAX_TEXT_CHARS {
        return Err(Failure::new(
            "invalid-request",
            format!("the text must be 1 to {MAX_TEXT_CHARS} characters"),
        ));
    }
    Ok(())
}

/// Starts one call on its own thread and answers `media.done` or `media.error`. A spawn that
/// fails (no thread) is reported at once, so every job gets exactly one terminal event.
fn spawn_paid(
    emit: &Emit,
    job: &str,
    provider: PaidMediaId,
    kind: PaidMediaKind,
    call: impl FnOnce() -> Result<Kept, Failure> + Send + 'static,
) {
    let thread_emit = emit.clone();
    let thread_job = job.to_owned();
    let spawned = std::thread::Builder::new()
        .name(format!("ada-media-{}-{job}", provider.id()))
        .spawn(move || match call() {
            Ok(kept) => thread_emit(DONE, done_reply(&thread_job, provider, kind, &kept)),
            Err(failure) => refuse(&thread_emit, &thread_job, provider, failure),
        });
    if let Err(error) = spawned {
        refuse(
            emit,
            job,
            provider,
            Failure::new("invalid-request", format!("cannot start the call: {error}")),
        );
    }
}

/// Runs one post off the UI thread. `folder` is resolved from the project list, never from a path
/// the view sends. Answers on `media.done` or `media.error`.
pub fn handle(projects: &[Project], action: &str, data: Value, emit: &Emit) {
    match action {
        LIST => {
            if let Err(error) = serde_json::from_value::<ListData>(data) {
                eprintln!("ADA: malformed {LIST}: {error}");
                return;
            }
            let emit = emit.clone();
            let spawned = std::thread::Builder::new()
                .name("ada-media-providers".into())
                .spawn(move || {
                    let ring = crate::providers::open_keyring();
                    emit(LIST, list_reply(&ring));
                });
            if let Err(error) = spawned {
                eprintln!("ADA: cannot list the paid media providers: {error}");
            }
        }
        SPEECH => match serde_json::from_value::<SpeechData>(data) {
            Ok(post) => {
                let job = post.job_id.trim().to_owned();
                if let Err(failure) = validate_job(&job).and_then(|()| validate_text(&post.text)) {
                    return refuse(emit, &job, PaidMediaId::ElevenLabs, failure);
                }
                let folder = folder_of(projects, post.project_id.as_deref());
                spawn_paid(
                    emit,
                    &job,
                    PaidMediaId::ElevenLabs,
                    PaidMediaKind::Speech,
                    move || call_speech(folder, &post),
                );
            }
            Err(error) => refuse(
                emit,
                "",
                PaidMediaId::ElevenLabs,
                Failure::new("invalid-request", format!("malformed {SPEECH}: {error}")),
            ),
        },
        SFX => match serde_json::from_value::<SfxData>(data) {
            Ok(post) => {
                let job = post.job_id.trim().to_owned();
                if let Err(failure) = validate_job(&job).and_then(|()| validate_text(&post.text)) {
                    return refuse(emit, &job, PaidMediaId::ElevenLabs, failure);
                }
                let folder = folder_of(projects, post.project_id.as_deref());
                spawn_paid(
                    emit,
                    &job,
                    PaidMediaId::ElevenLabs,
                    PaidMediaKind::Sfx,
                    move || call_sfx(folder, &post),
                );
            }
            Err(error) => refuse(
                emit,
                "",
                PaidMediaId::ElevenLabs,
                Failure::new("invalid-request", format!("malformed {SFX}: {error}")),
            ),
        },
        HIGGSFIELD => match serde_json::from_value::<HiggsfieldData>(data) {
            Ok(post) => {
                let job = post.job_id.trim().to_owned();
                let kind = PaidMediaKind::parse(&post.kind)
                    .filter(|kind| matches!(kind, PaidMediaKind::Image | PaidMediaKind::Video));
                let Some(kind) = kind else {
                    return refuse(
                        emit,
                        &job,
                        PaidMediaId::Higgsfield,
                        Failure::new(
                            "invalid-request",
                            format!("{:?} is not an image or video kind", post.kind),
                        ),
                    );
                };
                if let Err(failure) = validate_job(&job) {
                    return refuse(emit, &job, PaidMediaId::Higgsfield, failure);
                }
                if post.prompt.trim().is_empty() {
                    return refuse(
                        emit,
                        &job,
                        PaidMediaId::Higgsfield,
                        Failure::new("invalid-request", "the prompt must not be empty"),
                    );
                }
                let folder = folder_of(projects, post.project_id.as_deref());
                spawn_paid(emit, &job, PaidMediaId::Higgsfield, kind, move || {
                    call_higgsfield(folder, &post, kind)
                });
            }
            Err(error) => refuse(
                emit,
                "",
                PaidMediaId::Higgsfield,
                Failure::new("invalid-request", format!("malformed {HIGGSFIELD}: {error}")),
            ),
        },
        other => eprintln!("ADA: unknown paid media command {other}"),
    }
}

fn root_of(folder: Option<PathBuf>) -> Result<PathBuf, Failure> {
    library::usable_root(folder.as_deref()).map_err(|reason| Failure::new("no-project-folder", reason))
}

fn call_speech(folder: Option<PathBuf>, post: &SpeechData) -> Result<Kept, Failure> {
    let root = root_of(folder)?;
    let ring = crate::providers::open_keyring()
        .map_err(|error| Failure::new("no-key", error.to_string()))?;
    eleven_speech(
        ring.as_ref(),
        &root,
        post.text.trim(),
        post.voice.as_deref(),
        post.model.as_deref(),
        &Endpoints::default(),
        &Timing::default(),
    )
}

fn call_sfx(folder: Option<PathBuf>, post: &SfxData) -> Result<Kept, Failure> {
    let root = root_of(folder)?;
    let ring = crate::providers::open_keyring()
        .map_err(|error| Failure::new("no-key", error.to_string()))?;
    eleven_sfx(
        ring.as_ref(),
        &root,
        post.text.trim(),
        post.seconds,
        &Endpoints::default(),
        &Timing::default(),
    )
}

fn call_higgsfield(
    folder: Option<PathBuf>,
    post: &HiggsfieldData,
    kind: PaidMediaKind,
) -> Result<Kept, Failure> {
    let root = root_of(folder)?;
    let ring = crate::providers::open_keyring()
        .map_err(|error| Failure::new("no-key", error.to_string()))?;
    higgsfield_run(
        ring.as_ref(),
        &root,
        &post.endpoint,
        &post.body,
        post.prompt.trim(),
        &post.ext,
        post.name.as_deref(),
        kind,
        post.units.max(1),
        &Endpoints::default(),
        &Timing::default(),
    )
}

// ---- tests -----------------------------------------------------------------------------------

