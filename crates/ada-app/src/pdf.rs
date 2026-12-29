//! Offline HTML-to-PDF A4 export (`ada.pdf.export` and plugin panel `exportPdf`).
//!
//! Renders an HTML report via `ada-render --pdf` (sibling beside ADA or on PATH; the native
//! per-OS backend is WebKitGTK on Linux, WKWebView on macOS and WebView2 on Windows, with
//! JavaScript disabled and all `http://`/`https://` requests blocked), optionally appends a
//! standard PDF
//! incremental update setting `/Title`, `/Creator (ADA)`, `/Producer (ADA)` and embedding any
//! JSON attachments under `/EmbeddedFiles`, and writes atomically to `ADA_PDF_OUT` or to the
//! destination chosen via the XDG Save File portal (`crate::fs_pick::portal`).
//!
//! Everything runs on a dedicated worker thread; the UI thread never blocks (rule 45).

use std::ffi::OsStr;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::fs_pick::{self, Dialog, Failure};

/// NSH command and host event name.
pub const COMMAND: &str = "ada.pdf.export";
pub const EVENT: &str = "ada.pdf.export";

/// Maximum HTML input length (16 MiB).
pub const MAX_HTML_BYTES: usize = 16 * 1024 * 1024;
/// Maximum attachments allowed per export.
pub const MAX_ATTACHMENTS: usize = 10;
/// Maximum byte length of a single attachment (4 MiB).
pub const MAX_ATTACHMENT_BYTES: usize = 4 * 1024 * 1024;
/// Maximum filename characters for an attachment entry inside the PDF.
const MAX_ATTACHMENT_NAME_CHARS: usize = 120;
/// Maximum safe base filename length.
const MAX_SAFE_FILENAME_CHARS: usize = 80;
/// Outer timeout for the `ada-render --pdf` child process (above its internal 15 s timeout).
const RENDER_TIMEOUT: Duration = Duration::from_secs(20);

/// How a worker thread hands the host event back to the shell.
pub type Emit = Arc<dyn Fn(&'static str, Value) + Send + Sync>;

/// One machine-readable attachment embedded inside the PDF.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PdfAttachment {
    pub name: String,
    pub content: String,
}

/// Input contract for `ada.pdf.export` and `plugin.panel.exportPdf`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PdfExportInput {
    #[serde(default, rename = "rid")]
    pub rid: Option<Value>,
    pub html: String,
    pub title: String,
    #[serde(default)]
    pub filename: Option<String>,
    #[serde(default)]
    pub attachments: Vec<PdfAttachment>,
}

/// Successful export outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExportOutcome {
    Saved { path: PathBuf, filename: String },
    Cancelled,
}

/// Errors returned by PDF export validation, rendering, embedding, or saving.
#[derive(Debug, thiserror::Error)]
pub enum PdfError {
    #[error("Malformed PDF export request: {0}")]
    Malformed(String),
    #[error("{0}")]
    Validation(String),
    #[error("PDF render failed: {0}")]
    Render(String),
    #[error("PDF attachment embedding failed: {0}")]
    Embed(String),
    #[error("{0}")]
    Save(String),
}

/// Validates a `PdfExportInput` against size and count limits.
pub fn validate_input(input: &PdfExportInput) -> Result<(), PdfError> {
    if input.html.is_empty() {
        return Err(PdfError::Validation("html must not be empty".into()));
    }
    if input.html.len() > MAX_HTML_BYTES {
        return Err(PdfError::Validation(format!(
            "html exceeds {} bytes",
            MAX_HTML_BYTES
        )));
    }
    if input.title.trim().is_empty() {
        return Err(PdfError::Validation("title must not be empty".into()));
    }
    if input.attachments.len() > MAX_ATTACHMENTS {
        return Err(PdfError::Validation(format!(
            "at most {MAX_ATTACHMENTS} attachments are allowed"
        )));
    }
    for attachment in &input.attachments {
        if attachment.name.trim().is_empty() {
            return Err(PdfError::Validation(
                "attachment name must not be empty".into(),
            ));
        }
        if attachment.content.len() > MAX_ATTACHMENT_BYTES {
            return Err(PdfError::Validation(format!(
                "attachment {:?} exceeds {} bytes",
                attachment.name, MAX_ATTACHMENT_BYTES
            )));
        }
    }
    Ok(())
}

/// Builds a safe base file name (without `.pdf` extension), faithful to legacy `pdf.ts`.
pub fn safe_filename_base(filename: Option<&str>, title: &str) -> String {
    let raw = filename
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| title.trim());
    let without_ext = if raw.len() >= 4 && raw[raw.len() - 4..].eq_ignore_ascii_case(".pdf") {
        &raw[..raw.len() - 4]
    } else {
        raw
    };
    let mut cleaned = String::new();
    let mut prev_dash = false;
    for ch in without_ext.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-') {
            cleaned.push(ch);
            prev_dash = false;
        } else if !prev_dash {
            cleaned.push('-');
            prev_dash = true;
        }
    }
    let trimmed = cleaned.trim_matches(['-', '.']);
    let truncated: String = trimmed.chars().take(MAX_SAFE_FILENAME_CHARS).collect();
    let final_base = truncated.trim_matches(['-', '.']);
    if final_base.is_empty() {
        "report".to_owned()
    } else {
        final_base.to_owned()
    }
}

/// Runs the full PDF export flow using the real `ada-render --pdf` binary, `ADA_PDF_OUT` if set,
/// and the XDG Save File portal otherwise. Blocking: call only from a worker thread.
pub fn export(input: &PdfExportInput) -> Result<ExportOutcome, PdfError> {
    let direct = std::env::var_os("ADA_PDF_OUT")
        .filter(|value| !value.to_string_lossy().trim().is_empty())
        .map(PathBuf::from);
    export_with(
        input,
        direct.as_deref(),
        render_via_ada_render,
        |dialog| fs_pick::portal(dialog),
    )
}

/// Testable core of [`export`] with injectable renderer, `ADA_PDF_OUT` override, and save portal.
pub fn export_with<R, P>(
    input: &PdfExportInput,
    direct_out: Option<&Path>,
    render_pdf: R,
    pick_save: P,
) -> Result<ExportOutcome, PdfError>
where
    R: FnOnce(&Path, &Path) -> Result<(), String>,
    P: FnOnce(&Dialog) -> Result<Vec<String>, Failure>,
{
    validate_input(input)?;

    let temp_dir = tempfile::Builder::new()
        .prefix("ada-pdf-")
        .tempdir()
        .map_err(|err| PdfError::Render(format!("cannot create temporary directory: {err}")))?;
    let html_path = temp_dir.path().join("report.html");
    let raw_pdf_path = temp_dir.path().join("report.pdf");
    std::fs::write(&html_path, input.html.as_bytes())
        .map_err(|err| PdfError::Render(format!("cannot write temporary HTML: {err}")))?;

    render_pdf(&html_path, &raw_pdf_path).map_err(PdfError::Render)?;

    let raw_pdf = std::fs::read(&raw_pdf_path)
        .map_err(|err| PdfError::Render(format!("cannot read rendered PDF: {err}")))?;
    if raw_pdf.is_empty() {
        return Err(PdfError::Render("rendered PDF is empty".into()));
    }

    let final_pdf = apply_metadata_and_attachments(&raw_pdf, input.title.trim(), &input.attachments)?;

    let (destination, create_parent) = if let Some(path) = direct_out {
        let resolved = if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir()
                .map_err(|err| PdfError::Save(format!("cannot resolve working directory: {err}")))?
                .join(path)
        };
        (resolved, true)
    } else {
        let suggested = format!("{}.pdf", safe_filename_base(input.filename.as_deref(), &input.title));
        let dialog = Dialog::Save {
            title: Some(input.title.trim().to_owned()),
            suggested_name: Some(suggested),
            filters: vec!["pdf".to_owned()],
        };
        match pick_save(&dialog) {
            Ok(uris) => {
                let paths = fs_pick::paths_from_uris(&uris)
                    .map_err(|err| PdfError::Save(err.to_string()))?;
                let first = paths
                    .into_iter()
                    .next()
                    .ok_or_else(|| PdfError::Save("The dialog returned no file.".into()))?;
                (PathBuf::from(first), false)
            }
            Err(Failure::Cancelled) => return Ok(ExportOutcome::Cancelled),
            Err(Failure::Unavailable(reason)) => return Err(PdfError::Save(reason)),
        }
    };

    if create_parent
        && let Some(parent) = destination.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|err| {
            PdfError::Save(format!(
                "cannot create output directory {}: {err}",
                parent.display()
            ))
        })?;
    }

    atomic_write(&destination, &final_pdf).map_err(|err| {
        PdfError::Save(format!(
            "cannot write PDF {}: {err}",
            destination.display()
        ))
    })?;

    let filename = destination
        .file_name()
        .unwrap_or_else(|| OsStr::new("report.pdf"))
        .to_string_lossy()
        .into_owned();
    Ok(ExportOutcome::Saved {
        path: destination,
        filename,
    })
}

/// Shell entry point for `ada.pdf.export`: spawns a worker thread and emits `ada.pdf.export`.
pub fn handle(data: Value, emit: Emit) {
    let rid = data.get("rid").cloned();
    let worker = emit.clone();
    let spawned = thread::Builder::new()
        .name("ada-pdf-export".into())
        .spawn(move || {
            let reply = reply_for(&data);
            worker(EVENT, reply);
        });
    if let Err(error) = spawned {
        let mut payload = json!({
            "ok": false,
            "error": format!("Cannot start PDF export thread: {error}"),
        });
        if let Some(rid) = rid {
            payload["rid"] = rid;
        }
        emit(EVENT, payload);
    }
}

/// Computes the JSON payload for `ada.pdf.export`.
pub fn reply_for(data: &Value) -> Value {
    let rid = data.get("rid").cloned();
    let parsed = serde_json::from_value::<PdfExportInput>(data.clone())
        .map_err(|err| PdfError::Malformed(err.to_string()));
    let outcome = parsed.and_then(|input| export(&input));
    format_event(rid, outcome)
}

pub(crate) fn format_event(rid: Option<Value>, outcome: Result<ExportOutcome, PdfError>) -> Value {
    let mut out = match outcome {
        Ok(ExportOutcome::Saved { path, filename }) => json!({
            "ok": true,
            "path": path.to_string_lossy(),
            "filename": filename,
        }),
        Ok(ExportOutcome::Cancelled) => json!({
            "ok": true,
            "cancelled": true,
            "result": Value::Null,
        }),
        Err(error) => json!({
            "ok": false,
            "error": error.to_string(),
        }),
    };
    if let Some(rid) = rid {
        out["rid"] = rid;
    }
    out
}

/// Process group guard that kills and reaps `ada-render` on timeout or error.
struct RunningChild(Option<Child>);

impl Drop for RunningChild {
    fn drop(&mut self) {
        if let Some(child) = &mut self.0 {
            crate::platform::process::kill_process_group(child.id());
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn render_via_ada_render(html: &Path, output_pdf: &Path) -> Result<(), String> {
    let executable = crate::platform::process::require_program("ada-render", "PDF rendering")?;

    let parent = output_pdf
        .parent()
        .ok_or_else(|| "temporary PDF path has no parent directory".to_owned())?;
    let mut stderr = tempfile::tempfile_in(parent)
        .map_err(|err| format!("cannot open stderr capture file: {err}"))?;
    let stderr_dup = stderr
        .try_clone()
        .map_err(|err| format!("cannot clone stderr capture file: {err}"))?;

    let mut command = Command::new(&executable);
    crate::platform::process::set_new_process_group(&mut command);
    command
        .arg("--pdf")
        .arg(html)
        .arg(output_pdf)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(stderr_dup);

    let child = command
        .spawn()
        .map_err(|err| format!("cannot launch ada-render --pdf: {err}"))?;
    let mut running = RunningChild(Some(child));
    let deadline = Instant::now() + RENDER_TIMEOUT;

    loop {
        let Some(child) = running.0.as_mut() else {
            return Err("ada-render child handle missing".into());
        };
        match child
            .try_wait()
            .map_err(|err| format!("waiting for ada-render failed: {err}"))?
        {
            Some(status) => {
                running.0 = None;
                if status.success() {
                    return Ok(());
                }
                let _ = stderr.seek(SeekFrom::Start(0));
                let mut details = Vec::new();
                let _ = stderr.take(8192).read_to_end(&mut details);
                let text = String::from_utf8_lossy(&details);
                let trimmed = text.trim();
                return Err(if trimmed.is_empty() {
                    format!("ada-render --pdf exited with {status}")
                } else {
                    format!("ada-render --pdf exited with {status}: {trimmed}")
                });
            }
            None => {
                if Instant::now() >= deadline {
                    return Err(format!(
                        "ada-render --pdf timed out after {} s",
                        RENDER_TIMEOUT.as_secs()
                    ));
                }
                thread::sleep(Duration::from_millis(25));
            }
        }
    }
}

fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    crate::platform::fs::atomic_write_regular(path, bytes, ".ada-pdf-").map_err(|e| {
        if e.to_string() == "The path is not absolute" {
            io::Error::other("Destination path must be absolute")
        } else {
            e
        }
    })
}

// ---- Pure-Rust standard PDF incremental update (/Info + /EmbeddedFiles) -------------------------

/// Appends a standard PDF incremental update that sets `/Title`, `/Creator (ADA)`, and
/// `/Producer (ADA)` in the `/Info` dictionary, and embeds `attachments` under the catalog's
/// `/Names << /EmbeddedFiles ... >>` name tree when non-empty.
pub fn apply_metadata_and_attachments(
    pdf: &[u8],
    title: &str,
    attachments: &[PdfAttachment],
) -> Result<Vec<u8>, PdfError> {
    if !pdf.starts_with(b"%PDF-") {
        return Err(PdfError::Embed("input is not a valid PDF header".into()));
    }
    let prev_xref = find_last_startxref(pdf)
        .ok_or_else(|| PdfError::Embed("cannot locate startxref in rendered PDF".into()))?;
    let trailer = parse_last_trailer(pdf)
        .ok_or_else(|| PdfError::Embed("cannot parse PDF trailer (/Root and /Size)".into()))?;

    let max_seen = scan_max_object_id(pdf);
    let mut next_id = trailer.size.max(max_seen.saturating_add(1)).max(1);

    let mut out = pdf.to_vec();
    if !out.ends_with(b"\n") {
        out.push(b'\n');
    }

    // (obj_id, gen, byte_offset)
    let mut entries: Vec<(u32, u16, usize)> = Vec::new();

    // 1. /Info dictionary with /Title, /Creator (ADA), /Producer (ADA).
    let info_id = next_id;
    next_id += 1;
    let info_offset = out.len();
    let info_obj = format!(
        "{info_id} 0 obj\n<< /Title {} /Creator (ADA) /Producer (ADA) >>\nendobj\n",
        pdf_text_string(title)
    );
    out.extend_from_slice(info_obj.as_bytes());
    entries.push((info_id, 0, info_offset));

    // 2. /EmbeddedFiles name tree + updated /Root catalog when attachments exist.
    if !attachments.is_empty() {
        let catalog_dict = find_object_dict(pdf, trailer.root_id, trailer.root_gen)
            .ok_or_else(|| {
                PdfError::Embed(format!(
                    "cannot locate catalog object {} {} obj",
                    trailer.root_id, trailer.root_gen
                ))
            })?;

        let mut prepared: Vec<(String, &[u8])> = attachments
            .iter()
            .map(|att| {
                let name: String = att.name.trim().chars().take(MAX_ATTACHMENT_NAME_CHARS).collect();
                (name, att.content.as_bytes())
            })
            .collect();
        // PDF Name Tree keys MUST be sorted in lexicographical order.
        prepared.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));

        let mut filespecs: Vec<(String, u32)> = Vec::with_capacity(prepared.len());
        for (name, bytes) in prepared {
            let stream_id = next_id;
            next_id += 1;
            let stream_offset = out.len();
            let header = format!(
                "{stream_id} 0 obj\n<< /Type /EmbeddedFile /Subtype /application#2Fjson /Length {} /Params << /Size {} >> >>\nstream\n",
                bytes.len(),
                bytes.len()
            );
            out.extend_from_slice(header.as_bytes());
            out.extend_from_slice(bytes);
            out.extend_from_slice(b"\nendstream\nendobj\n");
            entries.push((stream_id, 0, stream_offset));

            let filespec_id = next_id;
            next_id += 1;
            let filespec_offset = out.len();
            let ascii_name = pdf_ascii_filename(&name);
            let unicode_name = pdf_text_string(&name);
            let filespec = format!(
                "{filespec_id} 0 obj\n<< /Type /Filespec /F {} /UF {} /Desc (Report data) /EF << /F {stream_id} 0 R /UF {stream_id} 0 R >> >>\nendobj\n",
                pdf_literal_string(&ascii_name),
                unicode_name
            );
            out.extend_from_slice(filespec.as_bytes());
            entries.push((filespec_id, 0, filespec_offset));
            filespecs.push((name, filespec_id));
        }

        let ef_tree_id = next_id;
        next_id += 1;
        let ef_tree_offset = out.len();
        let mut names_array = String::new();
        for (index, (name, filespec_id)) in filespecs.iter().enumerate() {
            if index > 0 {
                names_array.push(' ');
            }
            names_array.push_str(&pdf_text_string(name));
            names_array.push_str(&format!(" {filespec_id} 0 R"));
        }
        let ef_tree_obj = format!(
            "{ef_tree_id} 0 obj\n<< /Names [ {names_array} ] >>\nendobj\n"
        );
        out.extend_from_slice(ef_tree_obj.as_bytes());
        entries.push((ef_tree_id, 0, ef_tree_offset));

        let names_id = next_id;
        next_id += 1;
        let names_offset = out.len();
        let names_obj = format!(
            "{names_id} 0 obj\n<< /EmbeddedFiles {ef_tree_id} 0 R >>\nendobj\n"
        );
        out.extend_from_slice(names_obj.as_bytes());
        entries.push((names_id, 0, names_offset));

        let updated_catalog = inject_names_entry(&catalog_dict, names_id)?;
        let root_offset = out.len();
        let root_obj = format!(
            "{} {} obj\n{updated_catalog}\nendobj\n",
            trailer.root_id, trailer.root_gen
        );
        out.extend_from_slice(root_obj.as_bytes());
        entries.push((trailer.root_id, trailer.root_gen, root_offset));
    }

    // 3. Incremental xref table (sorted by object id, grouped into contiguous subsections).
    entries.sort_by_key(|(id, _, _)| *id);
    let xref_offset = out.len();
    out.extend_from_slice(b"xref\n");

    let mut i = 0;
    while i < entries.len() {
        let start_id = entries[i].0;
        let mut end = i + 1;
        while end < entries.len() && entries[end].0 == entries[end - 1].0 + 1 {
            end += 1;
        }
        let count = end - i;
        out.extend_from_slice(format!("{start_id} {count}\n").as_bytes());
        for &(_, generation, offset) in &entries[i..end] {
            // Exact 20-byte PDF xref entry line: 10 digits + SP + 5 digits + SP + 'n' + SP + LF.
            out.extend_from_slice(format!("{offset:010} {generation:05} n \n").as_bytes());
        }
        i = end;
    }

    let trailer_block = format!(
        "trailer\n<< /Size {next_id} /Root {} {} R /Info {info_id} 0 R /Prev {prev_xref} >>\nstartxref\n{xref_offset}\n%%EOF\n",
        trailer.root_id, trailer.root_gen
    );
    out.extend_from_slice(trailer_block.as_bytes());
    Ok(out)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TrailerInfo {
    size: u32,
    root_id: u32,
    root_gen: u16,
}

fn find_last_startxref(pdf: &[u8]) -> Option<usize> {
    let needle = b"startxref";
    let pos = rfind_bytes(pdf, needle)?;
    let rest = &pdf[pos + needle.len()..];
    let text = std::str::from_utf8(rest).ok()?;
    let number = text.split_whitespace().next()?;
    number.parse::<usize>().ok()
}

fn parse_last_trailer(pdf: &[u8]) -> Option<TrailerInfo> {
    let needle = b"trailer";
    let mut search_end = pdf.len();
    while let Some(pos) = rfind_bytes(&pdf[..search_end], needle) {
        let after = &pdf[pos + needle.len()..];
        if let Some(dict_bytes) = extract_first_dict(after)
            && let Ok(dict) = std::str::from_utf8(dict_bytes)
            && let (Some(size), Some((root_id, root_gen))) =
                (parse_int_entry(dict, "/Size"), parse_ref_entry(dict, "/Root"))
        {
            return Some(TrailerInfo {
                size,
                root_id,
                root_gen,
            });
        }
        if pos == 0 {
            break;
        }
        search_end = pos;
    }
    None
}

fn scan_max_object_id(pdf: &[u8]) -> u32 {
    let mut max_id = 0u32;
    let mut idx = 0;
    while idx < pdf.len() {
        let line_start = idx;
        while idx < pdf.len() && pdf[idx] != b'\n' && pdf[idx] != b'\r' {
            idx += 1;
        }
        let line = &pdf[line_start..idx];
        while idx < pdf.len() && (pdf[idx] == b'\n' || pdf[idx] == b'\r') {
            idx += 1;
        }
        if line.ends_with(b" obj") || line.windows(4).any(|w| w == b" obj") {
            if let Ok(s) = std::str::from_utf8(line) {
                let mut parts = s.split_whitespace();
                if let (Some(id_s), Some(gen_s), Some(kw)) =
                    (parts.next(), parts.next(), parts.next())
                    && kw == "obj"
                    && gen_s.parse::<u16>().is_ok()
                    && let Ok(id) = id_s.parse::<u32>()
                {
                    max_id = max_id.max(id);
                }
            }
        }
    }
    max_id
}

fn find_object_dict(pdf: &[u8], obj_id: u32, obj_gen: u16) -> Option<String> {
    let marker = format!("{obj_id} {obj_gen} obj");
    let needle = marker.as_bytes();
    let mut search_end = pdf.len();
    while let Some(pos) = rfind_bytes(&pdf[..search_end], needle) {
        let valid_before = pos == 0 || matches!(pdf[pos - 1], b'\n' | b'\r' | b' ' | b'\t');
        let after_idx = pos + needle.len();
        let valid_after = after_idx < pdf.len()
            && matches!(pdf[after_idx], b'\n' | b'\r' | b' ' | b'\t' | b'<');
        if valid_before && valid_after {
            if let Some(dict_bytes) = extract_first_dict(&pdf[after_idx..])
                && let Ok(dict) = std::str::from_utf8(dict_bytes)
            {
                return Some(dict.to_owned());
            }
        }
        if pos == 0 {
            break;
        }
        search_end = pos;
    }
    None
}

/// Extracts the first balanced `<< ... >>` PDF dictionary slice from `input`.
fn extract_first_dict(input: &[u8]) -> Option<&[u8]> {
    let mut start = None;
    let mut i = 0;
    while i + 1 < input.len() {
        if input[i] == b'<' && input[i + 1] == b'<' {
            start = Some(i);
            break;
        }
        if !matches!(input[i], b' ' | b'\t' | b'\r' | b'\n') {
            return None;
        }
        i += 1;
    }
    let start = start?;
    let mut depth = 0usize;
    let mut in_string = false;
    let mut paren_depth = 0usize;
    let mut escaped = false;
    let mut idx = start;
    while idx < input.len() {
        let byte = input[idx];
        if in_string {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'(' {
                paren_depth += 1;
            } else if byte == b')' {
                if paren_depth == 0 {
                    in_string = false;
                } else {
                    paren_depth -= 1;
                }
            }
            idx += 1;
            continue;
        }
        if byte == b'(' {
            in_string = true;
            paren_depth = 0;
            idx += 1;
            continue;
        }
        if idx + 1 < input.len() && byte == b'<' && input[idx + 1] == b'<' {
            depth += 1;
            idx += 2;
            continue;
        }
        if idx + 1 < input.len() && byte == b'>' && input[idx + 1] == b'>' {
            depth = depth.saturating_sub(1);
            idx += 2;
            if depth == 0 {
                return Some(&input[start..idx]);
            }
            continue;
        }
        idx += 1;
    }
    None
}

fn parse_int_entry(dict: &str, key: &str) -> Option<u32> {
    let pos = find_pdf_key(dict, key)?;
    let rest = &dict[pos + key.len()..];
    rest.split_whitespace().next()?.parse::<u32>().ok()
}

fn parse_ref_entry(dict: &str, key: &str) -> Option<(u32, u16)> {
    let pos = find_pdf_key(dict, key)?;
    let rest = &dict[pos + key.len()..];
    let mut parts = rest.split_whitespace();
    let id = parts.next()?.parse::<u32>().ok()?;
    let generation = parts.next()?.parse::<u16>().ok()?;
    let r = parts.next()?;
    if r == "R" || r.starts_with("R/") || r.starts_with("R>") {
        Some((id, generation))
    } else {
        None
    }
}

fn find_pdf_key(dict: &str, key: &str) -> Option<usize> {
    let bytes = dict.as_bytes();
    let kbytes = key.as_bytes();
    let mut offset = 0;
    while let Some(rel) = dict[offset..].find(key) {
        let pos = offset + rel;
        let after = pos + kbytes.len();
        let boundary = after >= bytes.len()
            || matches!(
                bytes[after],
                b' ' | b'\t' | b'\r' | b'\n' | b'<' | b'[' | b'(' | b'/'
            );
        if boundary {
            return Some(pos);
        }
        offset = after;
    }
    None
}

/// Inserts or replaces top-level `/Names <names_id> 0 R` inside a PDF catalog dictionary `<< ... >>`.
fn inject_names_entry(catalog_dict: &str, names_id: u32) -> Result<String, PdfError> {
    let trimmed = catalog_dict.trim();
    if !(trimmed.starts_with("<<") && trimmed.ends_with(">>")) {
        return Err(PdfError::Embed("catalog object is not a PDF dictionary".into()));
    }
    let inner = &trimmed[2..trimmed.len() - 2];
    let cleaned = strip_top_level_names(inner);
    Ok(format!("<< {} /Names {names_id} 0 R >>", cleaned.trim()))
}

/// Removes any existing top-level `/Names <val>` entry from the inside of a PDF dictionary.
fn strip_top_level_names(inner: &str) -> String {
    let bytes = inner.as_bytes();
    let mut out = String::with_capacity(inner.len());
    let mut i = 0;
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    while i < bytes.len() {
        let b = bytes[i];
        if in_string {
            out.push(b as char);
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b')' {
                in_string = false;
            }
            i += 1;
            continue;
        }
        if b == b'(' {
            in_string = true;
            out.push('(');
            i += 1;
            continue;
        }
        if i + 1 < bytes.len() && b == b'<' && bytes[i + 1] == b'<' {
            depth += 1;
            out.push_str("<<");
            i += 2;
            continue;
        }
        if i + 1 < bytes.len() && b == b'>' && bytes[i + 1] == b'>' {
            depth = depth.saturating_sub(1);
            out.push_str(">>");
            i += 2;
            continue;
        }
        if depth == 0 && inner[i..].starts_with("/Names") {
            let after = i + "/Names".len();
            let boundary = after >= bytes.len()
                || matches!(bytes[after], b' ' | b'\t' | b'\r' | b'\n' | b'<');
            if boundary {
                // Skip `/Names` and its value (either `<< ... >>` or `<id> <gen> R`).
                i = skip_pdf_value(bytes, after);
                continue;
            }
        }
        out.push(b as char);
        i += 1;
    }
    out
}

fn skip_pdf_value(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | b'\r' | b'\n') {
        i += 1;
    }
    if i + 1 < bytes.len() && bytes[i] == b'<' && bytes[i + 1] == b'<' {
        let mut depth = 0usize;
        while i < bytes.len() {
            if i + 1 < bytes.len() && bytes[i] == b'<' && bytes[i + 1] == b'<' {
                depth += 1;
                i += 2;
            } else if i + 1 < bytes.len() && bytes[i] == b'>' && bytes[i + 1] == b'>' {
                depth = depth.saturating_sub(1);
                i += 2;
                if depth == 0 {
                    return i;
                }
            } else {
                i += 1;
            }
        }
        return i;
    }
    // Otherwise skip up to the next top-level `/` key or end of dictionary.
    while i < bytes.len() && bytes[i] != b'/' {
        i += 1;
    }
    i
}

fn rfind_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .rposition(|window| window == needle)
}

fn pdf_literal_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('(');
    for byte in value.bytes() {
        match byte {
            b'\\' => out.push_str("\\\\"),
            b'(' => out.push_str("\\("),
            b')' => out.push_str("\\)"),
            b'\r' => out.push_str("\\r"),
            b'\n' => out.push_str("\\n"),
            0x20..=0x7e => out.push(byte as char),
            other => out.push_str(&format!("\\{other:03o}")),
        }
    }
    out.push(')');
    out
}

/// Encodes a PDF text string: escaped ASCII literal when purely printable ASCII, or UTF-16BE
/// hex string with BOM (`<FEFF...>`) when non-ASCII characters are present.
fn pdf_text_string(value: &str) -> String {
    if value.bytes().all(|b| matches!(b, 0x20..=0x7e)) {
        pdf_literal_string(value)
    } else {
        let mut out = String::from("<FEFF");
        for unit in value.encode_utf16() {
            out.push_str(&format!("{unit:04X}"));
        }
        out.push('>');
        out
    }
}

fn pdf_ascii_filename(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for ch in name.chars() {
        if ch.is_ascii() && !ch.is_ascii_control() {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        "attachment.json".to_owned()
    } else {
        out
    }
}

