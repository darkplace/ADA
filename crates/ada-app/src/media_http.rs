//! Read-only loopback HTTP server (`127.0.0.1:0`) for streaming local media files (`<Video>`,
//! audio) without opening `capabilities.fs.read` in NSH.
//!
//! Every session binds an ephemeral loopback socket with a random 32-character hex token:
//! * `GET|HEAD /m/<token>/examples/<rel_path>` serves files strictly confined inside `examplesDir`.
//! * `GET|HEAD /m/<token>/project/<project_id>/<asset_id>` resolves and streams project assets
//!   through [`crate::library`].
//!
//! Supports RFC 9110 `Range: bytes=...` (`206 Partial Content` / `416 Range Not Satisfiable`) and
//! streams files in 64 KiB chunks so large videos never load into RAM.
use std::{
    collections::HashMap,
    ffi::OsStr,
    fs::File,
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    path::{Component, Path, PathBuf},
    sync::{
        Arc, RwLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread::JoinHandle,
    time::Duration,
};

use ada_domain::Project;

const MAX_HEADER_BYTES: usize = 16 * 1024;
const CHUNK_BYTES: usize = 64 * 1024;
const READ_TIMEOUT: Duration = Duration::from_secs(5);
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_ACTIVE_CONNS: usize = 32;

/// Read-only loopback HTTP media server bound to `127.0.0.1:0`.
pub struct MediaHttp {
    port: u16,
    token: String,
    projects: Arc<RwLock<HashMap<String, PathBuf>>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl MediaHttp {
    /// Starts the loopback server on `127.0.0.1:0` in a dedicated background thread.
    pub fn start(examples_dir: PathBuf, initial_projects: &[Project]) -> io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        let token = uuid::Uuid::new_v4().simple().to_string();
        let projects = Arc::new(RwLock::new(project_map(initial_projects)));
        let stop = Arc::new(AtomicBool::new(false));
        let active = Arc::new(AtomicUsize::new(0));

        let srv_token = token.clone();
        let srv_examples = examples_dir;
        let srv_projects = Arc::clone(&projects);
        let srv_stop = Arc::clone(&stop);

        let thread = std::thread::Builder::new()
            .name("ada-media-http".into())
            .spawn(move || {
                accept_loop(listener, srv_token, srv_examples, srv_projects, srv_stop, active);
            })?;

        Ok(Self {
            port,
            token,
            projects,
            stop,
            thread: Some(thread),
        })
    }

    /// Base URL for this session: `http://127.0.0.1:<port>/m/<token>`.
    pub fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}/m/{}", self.port, self.token)
    }

    /// Updates the known `project_id -> folder` map after project changes.
    pub fn update_projects(&self, updated: &[Project]) {
        let next = project_map(updated);
        let mut guard = self
            .projects
            .write()
            .unwrap_or_else(|poison| poison.into_inner());
        *guard = next;
    }

    /// Stops the accept loop and joins the listener thread cleanly.
    pub fn stop(&mut self) {
        if self.stop.swap(true, Ordering::SeqCst) {
            if let Some(handle) = self.thread.take() {
                let _ = handle.join();
            }
            return;
        }
        let addr = SocketAddr::from(([127, 0, 0, 1], self.port));
        let _ = TcpStream::connect_timeout(&addr, Duration::from_millis(100));
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for MediaHttp {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Builds a project asset URL from the session's `base_url`.
pub fn project_media_url(base_url: &str, project_id: &str, asset_id: &str) -> String {
    format!(
        "{}/project/{}/{}",
        base_url.trim_end_matches('/'),
        encode_segment(project_id),
        encode_segment(asset_id)
    )
}

/// MIME type for media extensions served over loopback HTTP.
pub fn mime_for_path(name: &str) -> &'static str {
    let ext = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("mp4") => "video/mp4",
        Some("webm") => "video/webm",
        Some("mkv") => "video/x-matroska",
        Some("mov") => "video/quicktime",
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        Some("ogg") => "audio/ogg",
        Some("flac") => "audio/flac",
        Some("m4a") => "audio/mp4",
        Some("opus") => "audio/opus",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("svg") => "image/svg+xml",
        Some("avif") => "image/avif",
        Some("bmp") => "image/bmp",
        Some("glb") => "model/gltf-binary",
        Some("gltf") => "model/gltf+json",
        _ => "application/octet-stream",
    }
}

fn encode_segment(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len());
    for byte in segment.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(*byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn project_map(projects: &[Project]) -> HashMap<String, PathBuf> {
    projects
        .iter()
        .filter(|p| !p.folder.trim().is_empty())
        .map(|p| (p.id.as_str().to_owned(), PathBuf::from(p.folder.trim())))
        .collect()
}

struct ConnSlot(Arc<AtomicUsize>);

impl ConnSlot {
    fn acquire(counter: &Arc<AtomicUsize>) -> Option<Self> {
        let mut current = counter.load(Ordering::Acquire);
        loop {
            if current >= MAX_ACTIVE_CONNS {
                return None;
            }
            match counter.compare_exchange_weak(
                current,
                current + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return Some(Self(Arc::clone(counter))),
                Err(observed) => current = observed,
            }
        }
    }
}

impl Drop for ConnSlot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

fn accept_loop(
    listener: TcpListener,
    token: String,
    examples_dir: PathBuf,
    projects: Arc<RwLock<HashMap<String, PathBuf>>>,
    stop: Arc<AtomicBool>,
    active: Arc<AtomicUsize>,
) {
    loop {
        match listener.accept() {
            Ok((mut stream, _)) => {
                if stop.load(Ordering::Acquire) {
                    break;
                }
                let Some(slot) = ConnSlot::acquire(&active) else {
                    let _ = stream.set_write_timeout(Some(WRITE_TIMEOUT));
                    let _ = send_status(&mut stream, 503, "Service Unavailable");
                    continue;
                };
                let token = token.clone();
                let examples_dir = examples_dir.clone();
                let projects = Arc::clone(&projects);
                let spawned = std::thread::Builder::new()
                    .name("ada-media-http-conn".into())
                    .spawn(move || {
                        let _slot = slot;
                        handle_connection(stream, &token, &examples_dir, &projects);
                    });
                if let Err(error) = spawned {
                    eprintln!("ADA: media_http failed to spawn connection thread: {error}");
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                if stop.load(Ordering::Acquire) {
                    break;
                }
            }
            Err(_) => break,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Method {
    Get,
    Head,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedRequest {
    method: Method,
    path: String,
    range: Option<String>,
}

enum ParseError {
    BadRequest,
    MethodNotAllowed,
    HeaderTooLarge,
}

fn read_request(stream: &TcpStream) -> Result<Option<ParsedRequest>, ParseError> {
    let mut reader = BufReader::new(stream.take(MAX_HEADER_BYTES as u64 + 1));
    let mut lines = Vec::new();
    let mut total = 0usize;

    loop {
        let mut line = String::new();
        let read = match reader.read_line(&mut line) {
            Ok(n) => n,
            Err(_) => return Err(ParseError::BadRequest),
        };
        if read == 0 {
            if total == 0 {
                return Ok(None);
            }
            break;
        }
        total = total.saturating_add(read);
        if total > MAX_HEADER_BYTES {
            return Err(ParseError::HeaderTooLarge);
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        lines.push(trimmed.to_owned());
    }

    let Some(request_line) = lines.first() else {
        return Ok(None);
    };
    let mut parts = request_line.split_whitespace();
    let method_str = parts.next().ok_or(ParseError::BadRequest)?;
    let target = parts.next().ok_or(ParseError::BadRequest)?;
    let version = parts.next().ok_or(ParseError::BadRequest)?;
    if parts.next().is_some() || !version.starts_with("HTTP/1.") {
        return Err(ParseError::BadRequest);
    }

    let method = match method_str {
        "GET" => Method::Get,
        "HEAD" => Method::Head,
        _ => return Err(ParseError::MethodNotAllowed),
    };

    let path = target.split(['?', '#']).next().unwrap_or("").to_owned();
    let mut range = None;
    for header in lines.iter().skip(1) {
        if let Some((name, value)) = header.split_once(':')
            && name.trim().eq_ignore_ascii_case("range")
        {
            range = Some(value.trim().to_owned());
        }
    }

    Ok(Some(ParsedRequest {
        method,
        path,
        range,
    }))
}

fn constant_time_eq(a: &str, b: &str) -> bool {
    let a = a.as_bytes();
    let b = b.as_bytes();
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn percent_decode_segment(raw: &str) -> Result<String, ()> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return Err(());
            }
            let hi = (bytes[i + 1] as char).to_digit(16).ok_or(())?;
            let lo = (bytes[i + 2] as char).to_digit(16).ok_or(())?;
            out.push(((hi << 4) | lo) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    let decoded = String::from_utf8(out).map_err(|_| ())?;
    if decoded.is_empty()
        || decoded == "."
        || decoded == ".."
        || decoded.contains(['/', '\\', '\0'])
    {
        return Err(());
    }
    Ok(decoded)
}

fn decode_rel_segments(raw: &str) -> Result<Vec<String>, ()> {
    if raw.is_empty() {
        return Err(());
    }
    let mut segments = Vec::new();
    for part in raw.split('/') {
        segments.push(percent_decode_segment(part)?);
    }
    if segments.is_empty() {
        return Err(());
    }
    Ok(segments)
}

fn open_confined_file(root: &Path, segments: &[String]) -> Result<File, u16> {
    if std::fs::symlink_metadata(root)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(true)
    {
        return Err(403);
    }
    let canonical_root = root.canonicalize().map_err(|_| 404u16)?;
    let mut joined = root.to_path_buf();
    for seg in segments {
        joined.push(seg);
    }
    let canonical_file = joined.canonicalize().map_err(|_| 404u16)?;
    if !canonical_file.starts_with(&canonical_root) {
        return Err(403);
    }
    let parts: Vec<&OsStr> = segments.iter().map(OsStr::new).collect();
    let file = crate::platform::fs::open_confined_components_read(root, &parts).map_err(|e| {
        if crate::platform::fs::is_eloop(&e) {
            403u16
        } else {
            404u16
        }
    })?;
    let meta = file.metadata().map_err(|_| 404u16)?;
    if !meta.is_file() {
        return Err(404);
    }
    Ok(file)
}

fn resolve_project_file(
    projects: &RwLock<HashMap<String, PathBuf>>,
    project_id: &str,
    asset_id: &str,
) -> Result<(File, &'static str), u16> {
    let folder = {
        let guard = projects
            .read()
            .unwrap_or_else(|poison| poison.into_inner());
        guard.get(project_id).cloned().ok_or(404u16)?
    };
    if std::fs::symlink_metadata(&folder)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(true)
    {
        return Err(403);
    }
    let asset = crate::library::find(&folder, asset_id).ok_or(404u16)?;
    let relative = crate::library::relative_path(&folder, &asset.path).ok_or(403u16)?;
    let mut segments = Vec::new();
    for comp in Path::new(&relative).components() {
        match comp {
            Component::Normal(part) => {
                let s = part.to_str().ok_or(403u16)?;
                segments.push(s.to_owned());
            }
            _ => return Err(403),
        }
    }
    if segments.is_empty() {
        return Err(403);
    }
    let file = open_confined_file(&folder, &segments)?;
    let mime = mime_for_path(&asset.name);
    Ok((file, mime))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ByteRange {
    Span { start: u64, end: u64 },
}

fn parse_range_header(header: &str, total_len: u64) -> Result<ByteRange, ()> {
    if total_len == 0 {
        return Err(());
    }
    let spec = header
        .get(..6)
        .filter(|prefix| prefix.eq_ignore_ascii_case("bytes="))
        .map(|_| header[6..].trim())
        .ok_or(())?;
    if spec.is_empty() || spec.contains(',') {
        return Err(());
    }
    let (start_str, end_str) = spec.split_once('-').ok_or(())?;
    let start_str = start_str.trim();
    let end_str = end_str.trim();

    if start_str.is_empty() {
        // Suffix byte range: bytes=-<suffix>
        let suffix: u64 = end_str.parse().map_err(|_| ())?;
        if suffix == 0 {
            return Err(());
        }
        let start = total_len.saturating_sub(suffix);
        return Ok(ByteRange::Span {
            start,
            end: total_len - 1,
        });
    }

    let start: u64 = start_str.parse().map_err(|_| ())?;
    if start >= total_len {
        return Err(());
    }
    let end = if end_str.is_empty() {
        total_len - 1
    } else {
        let requested_end: u64 = end_str.parse().map_err(|_| ())?;
        if requested_end < start {
            return Err(());
        }
        requested_end.min(total_len - 1)
    };
    Ok(ByteRange::Span { start, end })
}

fn handle_connection(
    mut stream: TcpStream,
    token: &str,
    examples_dir: &Path,
    projects: &RwLock<HashMap<String, PathBuf>>,
) {
    let _ = stream.set_read_timeout(Some(READ_TIMEOUT));
    let _ = stream.set_write_timeout(Some(WRITE_TIMEOUT));

    let req = match read_request(&stream) {
        Ok(Some(req)) => req,
        Ok(None) => return,
        Err(ParseError::BadRequest) => {
            let _ = send_status(&mut stream, 400, "Bad Request");
            return;
        }
        Err(ParseError::MethodNotAllowed) => {
            let _ = write!(
                stream,
                "HTTP/1.1 405 Method Not Allowed\r\nAllow: GET, HEAD\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            let _ = stream.flush();
            return;
        }
        Err(ParseError::HeaderTooLarge) => {
            let _ = send_status(&mut stream, 431, "Request Header Fields Too Large");
            return;
        }
    };

    let Some(after_m) = req.path.strip_prefix("/m/") else {
        let _ = send_status(&mut stream, 404, "Not Found");
        return;
    };
    let Some((req_token, rest)) = after_m.split_once('/') else {
        let _ = send_status(&mut stream, 403, "Forbidden");
        return;
    };
    if !constant_time_eq(req_token, token) {
        let _ = send_status(&mut stream, 403, "Forbidden");
        return;
    }

    let (mut file, mime) = if let Some(rel) = rest.strip_prefix("examples/") {
        let Ok(segments) = decode_rel_segments(rel) else {
            let _ = send_status(&mut stream, 400, "Bad Request");
            return;
        };
        let last = segments.last().map(String::as_str).unwrap_or("");
        let mime = mime_for_path(last);
        match open_confined_file(examples_dir, &segments) {
            Ok(file) => (file, mime),
            Err(403) => {
                let _ = send_status(&mut stream, 403, "Forbidden");
                return;
            }
            Err(_) => {
                let _ = send_status(&mut stream, 404, "Not Found");
                return;
            }
        }
    } else if let Some(proj_rest) = rest.strip_prefix("project/") {
        let Some((raw_pid, raw_aid)) = proj_rest.split_once('/') else {
            let _ = send_status(&mut stream, 400, "Bad Request");
            return;
        };
        if raw_aid.contains('/') {
            let _ = send_status(&mut stream, 400, "Bad Request");
            return;
        }
        let (Ok(project_id), Ok(asset_id)) = (
            percent_decode_segment(raw_pid),
            percent_decode_segment(raw_aid),
        ) else {
            let _ = send_status(&mut stream, 400, "Bad Request");
            return;
        };
        match resolve_project_file(projects, &project_id, &asset_id) {
            Ok(found) => found,
            Err(403) => {
                let _ = send_status(&mut stream, 403, "Forbidden");
                return;
            }
            Err(_) => {
                let _ = send_status(&mut stream, 404, "Not Found");
                return;
            }
        }
    } else {
        let _ = send_status(&mut stream, 404, "Not Found");
        return;
    };

    let Ok(meta) = file.metadata() else {
        let _ = send_status(&mut stream, 404, "Not Found");
        return;
    };
    let total_len = meta.len();

    if let Some(range_header) = req.range.as_deref() {
        let Ok(ByteRange::Span { start, end }) = parse_range_header(range_header, total_len) else {
            let _ = write!(
                stream,
                "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{total_len}\r\nAccept-Ranges: bytes\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            let _ = stream.flush();
            return;
        };
        if file.seek(SeekFrom::Start(start)).is_err() {
            let _ = send_status(&mut stream, 500, "Internal Server Error");
            return;
        }
        let len = end - start + 1;
        if write!(
            stream,
            "HTTP/1.1 206 Partial Content\r\nContent-Type: {mime}\r\nContent-Range: bytes {start}-{end}/{total_len}\r\nAccept-Ranges: bytes\r\nContent-Length: {len}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n"
        )
        .is_err()
        {
            return;
        }
        if req.method == Method::Get {
            let _ = stream_range(&mut file, &mut stream, len);
        } else {
            let _ = stream.flush();
        }
    } else {
        if write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nAccept-Ranges: bytes\r\nContent-Length: {total_len}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n"
        )
        .is_err()
        {
            return;
        }
        if req.method == Method::Get {
            let _ = stream_range(&mut file, &mut stream, total_len);
        } else {
            let _ = stream.flush();
        }
    }
}

fn stream_range(file: &mut File, stream: &mut TcpStream, mut remaining: u64) -> io::Result<()> {
    let mut buf = vec![0u8; CHUNK_BYTES];
    while remaining > 0 {
        let to_read = remaining.min(buf.len() as u64) as usize;
        match file.read(&mut buf[..to_read]) {
            Ok(0) => break,
            Ok(n) => {
                stream.write_all(&buf[..n])?;
                remaining -= n as u64;
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
    stream.flush()
}

fn send_status(stream: &mut TcpStream, code: u16, reason: &str) -> io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 {code} {reason}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    )?;
    stream.flush()
}

