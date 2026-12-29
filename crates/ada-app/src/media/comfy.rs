//! The ComfyUI HTTP client: `POST /prompt`, `GET /history/{id}`, `GET /queue`,
//! `GET /view`, `POST /interrupt` and `POST /queue`. Blocking `ureq`; it is only ever called from
//! a job thread (see [`super::Generator`]), never from the UI thread.
use std::io::Read;
use std::time::Duration;

use serde_json::{Value, json};

use super::{Code, Failure};

/// The largest JSON answer read from `/history` or `/queue`.
const MAX_JSON_BYTES: u64 = 8 * 1024 * 1024;
/// The largest source image sent to `/upload/image`.
const MAX_UPLOAD_BYTES: u64 = 64 * 1024 * 1024;
/// How much of an error body is quoted in a message.
const SNIPPET: usize = 240;

/// Where a job is, from ComfyUI's own `/queue`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Running,
    /// 1-based position in `queue_pending`: 1 is next to run.
    Queued(usize),
    /// In neither list.
    Absent,
}

/// An image the history names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageRef {
    pub filename: String,
    pub subfolder: String,
    pub kind: String,
    pub video_extension: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum History {
    /// Not in the history yet.
    Pending,
    Done(ImageRef),
}

pub struct Client {
    agent: ureq::Agent,
    base: String,
}

impl Client {
    pub fn new(url: &str) -> Result<Self, Failure> {
        let base = url.trim().trim_end_matches('/').to_owned();
        let valid = ureq::http::Uri::try_from(base.as_str()).is_ok_and(|uri| {
            matches!(uri.scheme_str(), Some("http" | "https")) && uri.authority().is_some()
        });
        if !valid {
            return Err(Failure::new(
                Code::Unreachable,
                format!("the configured ComfyUI address {url:?} is not an http(s) URL"),
            )
            .with_url(url));
        }
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .max_redirects_will_error(false)
            .timeout_connect(Some(Duration::from_secs(5)))
            .timeout_per_read(Some(Duration::from_secs(30)))
            .timeout_per_write(Some(Duration::from_secs(10)))
            .build()
            .into();
        Ok(Self { agent, base })
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    pub fn object_info(&self) -> Result<Value, Failure> {
        let url = self.url("/object_info");
        let (status, bytes) = self.get_json(&url)?;
        ensure_ok(&url, status, &bytes)?;
        let info = parse_json(&url, &bytes)?;
        if !info.is_object() {
            return Err(bad(&url, "object_info is not an object", None));
        }
        Ok(info)
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    /// `POST /prompt`; the `prompt_id` ComfyUI assigned.
    pub fn submit(&self, workflow: &Value) -> Result<String, Failure> {
        let url = self.url("/prompt");
        let body = json!({ "prompt": workflow, "client_id": uuid::Uuid::new_v4().to_string() });
        let (status, bytes) = self.post(&url, &body)?;
        if status == 400 {
            return Err(rejected_workflow(&url, &bytes));
        }
        ensure_ok(&url, status, &bytes)?;
        let reply = parse_json(&url, &bytes)?;
        reply["prompt_id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| {
                Failure::new(
                    Code::BadResponse,
                    "ComfyUI accepted the prompt without a prompt_id",
                )
                .with_url(&url)
            })
    }

    /// `GET /history/{id}`.
    pub fn history(&self, prompt_id: &str) -> Result<History, Failure> {
        let url = self.url(&format!("/history/{}", encode(prompt_id)));
        let (status, bytes) = self.get_json(&url)?;
        ensure_ok(&url, status, &bytes)?;
        let reply = parse_json(&url, &bytes)?;
        let Some(map) = reply.as_object() else {
            return Err(bad(&url, "the history is not a JSON object", None));
        };
        let Some(entry) = map.get(prompt_id) else {
            return Ok(History::Pending);
        };
        let status = &entry["status"];
        if status["status_str"] == "error" {
            return Err(execution_error(&url, status));
        }
        if let Some(image) = first_image(&entry["outputs"]) {
            return Ok(History::Done(image));
        }
        if status["completed"] == true {
            return Err(bad(
                &url,
                "ComfyUI finished the job but returned no image or recognizable video; video saving requires gifs/videos entries with a webm/mp4 filename (audio needs wav/flac/mp3/ogg and 3D glb/gltf/obj/fbx)",
                None,
            ));
        }
        Ok(History::Pending)
    }

    /// `GET /queue`: where `prompt_id` is.
    pub fn place(&self, prompt_id: &str) -> Result<Place, Failure> {
        let url = self.url("/queue");
        let (status, bytes) = self.get_json(&url)?;
        ensure_ok(&url, status, &bytes)?;
        let reply = parse_json(&url, &bytes)?;
        let list = |key: &str| -> Result<Vec<String>, Failure> {
            reply[key]
                .as_array()
                .ok_or_else(|| bad(&url, &format!("the queue has no {key} list"), None))
                .map(|items| {
                    items
                        .iter()
                        .map(|item| item[1].as_str().unwrap_or_default().to_owned())
                        .collect()
                })
        };
        if list("queue_running")?.iter().any(|id| id == prompt_id) {
            return Ok(Place::Running);
        }
        Ok(list("queue_pending")?
            .iter()
            .position(|id| id == prompt_id)
            .map_or(Place::Absent, |index| Place::Queued(index + 1)))
    }

    /// `POST /interrupt`, naming the prompt so a different running job is left alone.
    pub fn interrupt(&self, prompt_id: &str) -> Result<(), Failure> {
        let url = self.url("/interrupt");
        let (status, bytes) = self.post(&url, &json!({ "prompt_id": prompt_id }))?;
        ensure_ok(&url, status, &bytes)
    }

    /// `POST /queue` with `{"delete": [id]}`: removes a job that has not started.
    pub fn delete_queued(&self, prompt_id: &str) -> Result<(), Failure> {
        let url = self.url("/queue");
        let (status, bytes) = self.post(&url, &json!({ "delete": [prompt_id] }))?;
        ensure_ok(&url, status, &bytes)
    }

    /// `GET /view`. The body is handed to `consume` as a reader so a large image is streamed to
    /// disk instead of held in memory.
    pub fn view<T>(
        &self,
        image: &ImageRef,
        consume: impl FnOnce(&mut dyn Read) -> Result<T, Failure>,
    ) -> Result<T, Failure> {
        let url = self.url(&format!(
            "/view?filename={}&subfolder={}&type={}",
            encode(&image.filename),
            encode(&image.subfolder),
            encode(&image.kind)
        ));
        let response = self
            .agent
            .get(&url)
            .call()
            .map_err(|error| network(&url, &error))?;
        let status = response.status().as_u16();
        let mut reader = response.into_body().into_reader();
        if !(200..300).contains(&status) {
            let bytes = read_limited(&mut reader, 4096).unwrap_or_default();
            ensure_ok(&url, status, &bytes)?;
        }
        consume(&mut reader).map_err(|mut failure| {
            // The save codes are about the disk, not about this URL.
            if matches!(failure.code, Code::BadResponse | Code::Unreachable)
                && failure.url.is_none()
            {
                failure.url = Some(url.clone());
            }
            failure
        })
    }

    /// `POST /upload/image`: copies a project image into ComfyUI's own input folder and answers
    /// the name its `LoadImage` node must use, as `subfolder/name` when it has a subfolder.
    pub fn upload_image(&self, path: &std::path::Path, name: &str) -> Result<String, Failure> {
        let url = self.url("/upload/image");
        let meta = std::fs::metadata(path).map_err(|error| {
            Failure::new(
                Code::InvalidRequest,
                format!("cannot read the source image {}: {error}", path.display()),
            )
        })?;
        if meta.len() > MAX_UPLOAD_BYTES {
            return Err(Failure::new(
                Code::InvalidRequest,
                format!(
                    "the source image {} is larger than {MAX_UPLOAD_BYTES} bytes",
                    path.display()
                ),
            ));
        }
        let bytes = std::fs::read(path).map_err(|error| {
            Failure::new(
                Code::InvalidRequest,
                format!("cannot read the source image {}: {error}", path.display()),
            )
        })?;
        let extension = std::path::Path::new(name)
            .extension()
            .and_then(std::ffi::OsStr::to_str)
            .map(str::to_ascii_lowercase)
            .filter(|ext| ext.chars().all(|c| c.is_ascii_alphanumeric()))
            .unwrap_or_else(|| "png".into());
        let content_type = match extension.as_str() {
            "jpg" | "jpeg" => "image/jpeg",
            "webp" => "image/webp",
            "gif" => "image/gif",
            "avif" => "image/avif",
            _ => "image/png",
        };
        let boundary = format!("ada-{}", uuid::Uuid::new_v4().simple());
        let filename = format!("ada-source-{}.{extension}", uuid::Uuid::new_v4().simple());
        let mut body = Vec::with_capacity(bytes.len() + 512);
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"image\"; filename=\"{filename}\"\r\nContent-Type: {content_type}\r\n\r\n"
            )
            .as_bytes(),
        );
        body.extend_from_slice(&bytes);
        body.extend_from_slice(
            format!(
                "\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"overwrite\"\r\n\r\ntrue\r\n--{boundary}--\r\n"
            )
            .as_bytes(),
        );
        let content_type = format!("multipart/form-data; boundary={boundary}");
        let response = self
            .agent
            .post(&url)
            .header("Content-Type", &content_type)
            .send(body)
            .map_err(|error| network(&url, &error))?;
        let (status, bytes) = finish(&url, response)?;
        ensure_ok(&url, status, &bytes)?;
        let reply = parse_json(&url, &bytes)?;
        let name = reply["name"]
            .as_str()
            .filter(|name| !name.is_empty())
            .ok_or_else(|| bad(&url, "ComfyUI accepted the upload without a name", None))?;
        let subfolder = reply["subfolder"].as_str().unwrap_or_default();
        Ok(if subfolder.is_empty() {
            name.to_owned()
        } else {
            format!("{subfolder}/{name}")
        })
    }

    /// A read error while streaming a body, as the failure a job reports.
    pub fn io_failure(&self, error: &std::io::Error) -> Failure {
        Failure::new(
            Code::Unreachable,
            format!("the connection to ComfyUI at {} broke: {error}", self.base),
        )
        .with_url(&self.base)
    }

    fn get_json(&self, url: &str) -> Result<(u16, Vec<u8>), Failure> {
        let response = self
            .agent
            .get(url)
            .header("Accept", "application/json")
            .call()
            .map_err(|error| network(url, &error))?;
        finish(url, response)
    }

    fn post(&self, url: &str, body: &Value) -> Result<(u16, Vec<u8>), Failure> {
        let response = self
            .agent
            .post(url)
            .header("Content-Type", "application/json")
            .send(body.to_string())
            .map_err(|error| network(url, &error))?;
        finish(url, response)
    }
}

/// Returns all missing nodes, required inputs and unavailable enum values (including models).
pub fn validate(workflow: &Value, info: &Value) -> Vec<String> {
    let mut missing = Vec::new();
    let Some(nodes) = workflow.as_object().filter(|nodes| !nodes.is_empty()) else {
        return vec!["workflow is not a nonempty graph".to_owned()];
    };
    for (id, node) in nodes {
        let class = node["class_type"].as_str().unwrap_or("");
        let Some(definition) = info.get(class).filter(|value| value.is_object()) else {
            missing.push(format!("node {id}: {class}"));
            continue;
        };
        let inputs = &node["inputs"];
        if let Some(inputs) = inputs.as_object() {
            for name in inputs.keys() {
                if definition["input"]["required"].get(name).is_none()
                    && definition["input"]["optional"].get(name).is_none()
                {
                    missing.push(format!("node {id}: unknown {class}.{name}"));
                }
            }
        }
        if let Some(required) = definition["input"]["required"].as_object() {
            for name in required.keys() {
                if inputs.get(name).is_none_or(Value::is_null) {
                    missing.push(format!("node {id}: {class}.{name}"));
                }
            }
        }
        for section in ["required", "optional"] {
            if let Some(fields) = definition["input"][section].as_object() {
                for (name, field) in fields {
                    let choices = field[0]
                        .as_array()
                        .or_else(|| field[1]["options"].as_array());
                    if let (Some(value), Some(choices)) = (inputs.get(name), choices) {
                        if !value.is_array() && !choices.contains(value) {
                            missing.push(
                                value
                                    .as_str()
                                    .map(str::to_owned)
                                    .unwrap_or_else(|| format!("{class}.{name}: {value}")),
                            );
                        }
                    }
                }
            }
        }
    }
    missing.sort();
    missing.dedup();
    missing
}

fn finish(
    url: &str,
    response: ureq::http::Response<ureq::Body>,
) -> Result<(u16, Vec<u8>), Failure> {
    let status = response.status().as_u16();
    let mut reader = response.into_body().into_reader();
    let bytes = read_limited(&mut reader, MAX_JSON_BYTES).map_err(|error| {
        Failure::new(
            Code::Unreachable,
            format!("cannot read the answer from {url}: {error}"),
        )
        .with_url(url)
    })?;
    Ok((status, bytes))
}

fn read_limited(reader: &mut dyn Read, limit: u64) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader.take(limit).read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn network(url: &str, error: &ureq::Error) -> Failure {
    Failure::new(
        Code::Unreachable,
        format!("cannot reach ComfyUI at {url}: {error}"),
    )
    .with_url(url)
}

fn bad(url: &str, message: &str, node: Option<String>) -> Failure {
    let mut failure =
        Failure::new(Code::BadResponse, format!("{message} (at {url})")).with_url(url);
    failure.node = node;
    failure
}

fn ensure_ok(url: &str, status: u16, body: &[u8]) -> Result<(), Failure> {
    if (200..300).contains(&status) {
        return Ok(());
    }
    Err(bad(
        url,
        &format!("ComfyUI answered HTTP {status}: {}", snippet(body)),
        None,
    ))
}

fn parse_json(url: &str, bytes: &[u8]) -> Result<Value, Failure> {
    serde_json::from_slice(bytes).map_err(|error| {
        bad(
            url,
            &format!(
                "ComfyUI answered something that is not JSON ({error}): {}",
                snippet(bytes)
            ),
            None,
        )
    })
}

fn snippet(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let text = text.trim();
    let mut out: String = text.chars().take(SNIPPET).collect();
    if text.chars().count() > SNIPPET {
        out.push('…');
    }
    out
}

/// `POST /prompt` answered 400: the graph was refused, usually naming the node.
fn rejected_workflow(url: &str, bytes: &[u8]) -> Failure {
    let reply: Value = serde_json::from_slice(bytes).unwrap_or(Value::Null);
    let headline = reply["error"]["message"]
        .as_str()
        .unwrap_or("the workflow was rejected");
    let mut message = format!("ComfyUI rejected the workflow: {headline}");
    let mut node = None;
    if let Some((id, detail)) = reply["node_errors"]
        .as_object()
        .and_then(|map| map.iter().next())
    {
        let class = detail["class_type"].as_str().unwrap_or("unknown node");
        let first = &detail["errors"][0];
        let reason = first["message"].as_str().unwrap_or("invalid");
        let extra = first["details"].as_str().filter(|text| !text.is_empty());
        message.push_str(&format!(" — node {id} ({class}): {reason}"));
        if let Some(extra) = extra {
            message.push_str(&format!(" [{extra}]"));
        }
        node = Some(id.clone());
    } else if reply.is_null() {
        message = format!("ComfyUI rejected the workflow: {}", snippet(bytes));
    }
    let mut failure =
        Failure::new(Code::WorkflowInvalid, format!("{message} (at {url})")).with_url(url);
    failure.node = node;
    failure
}

/// `status_str == "error"` in the history: the node and message ComfyUI recorded.
fn execution_error(url: &str, status: &Value) -> Failure {
    let mut node = None;
    let mut reason = "the execution failed".to_owned();
    if let Some(messages) = status["messages"].as_array() {
        for message in messages {
            let (Some(kind), data) = (message[0].as_str(), &message[1]) else {
                continue;
            };
            if kind == "execution_error" || kind == "execution_interrupted" {
                if let Some(text) = data["exception_message"].as_str() {
                    reason = text.trim().to_owned();
                } else {
                    reason = kind.replace('_', " ");
                }
                node = data["node_id"].as_str().map(str::to_owned);
                if let Some(class) = data["node_type"].as_str() {
                    reason = format!("{class}: {reason}");
                }
            }
        }
    }
    let at = node
        .as_deref()
        .map_or(String::new(), |id| format!(" at node {id}"));
    bad(
        url,
        &format!("ComfyUI reported an execution error{at}: {reason}"),
        node,
    )
}

/// The container extensions each `/history` output key may carry. `images` is always a PNG.
fn allowed_extensions(key: &str) -> &'static [&'static str] {
    match key {
        "videos" | "gifs" => &["webm", "mp4"],
        "audio" => &["wav", "flac", "mp3", "ogg"],
        "3d" | "meshes" | "gltf" => &["glb", "gltf", "obj", "fbx"],
        _ => &[],
    }
}

fn first_image(outputs: &Value) -> Option<ImageRef> {
    let mut nodes: Vec<(&String, &Value)> = outputs.as_object()?.iter().collect();
    nodes.sort_by(|a, b| a.0.cmp(b.0));
    ["videos", "gifs", "audio", "3d", "meshes", "gltf", "images"]
        .into_iter()
        .find_map(|key| {
            nodes.iter().find_map(|(_, output)| {
                output[key].as_array()?.iter().find_map(|image| {
                    let filename = image["filename"].as_str().filter(|name| !name.is_empty())?;
                    let video_extension = if key == "images" {
                        None
                    } else {
                        let extension = filename.rsplit_once('.')?.1.to_ascii_lowercase();
                        if !allowed_extensions(key).contains(&extension.as_str()) {
                            return None;
                        }
                        Some(extension)
                    };
                    Some(ImageRef {
                        filename: filename.to_owned(),
                        subfolder: image["subfolder"].as_str().unwrap_or_default().to_owned(),
                        kind: image["type"].as_str().unwrap_or("output").to_owned(),
                        video_extension,
                    })
                })
            })
        })
}

/// Percent-encodes everything except RFC 3986 unreserved characters.
pub fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}
