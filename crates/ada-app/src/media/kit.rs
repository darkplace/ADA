//! Project UI kit export (`ada.media.exportUiKit`), ported 1:1 from
//! `legacy-local/beta:src/main/media/kit.ts` and `src/shared/ui-kit.ts`.
//!
//! Writes `<project>/ui-kit/` beside the project's media:
//! - `assets/<role>-<id>.<ext>` for every visual asset with a UI role
//! - `ui-kit.json` (`0o600`) manifest with roles, recipes, prompts, licences and 9-slice insets
//! - `ui-kit.css` (`0o600`) stylesheet turning frame/button 9-slice insets into `border-image`
//! - `preview.html` (`0o600`) live preview page using sample text
//! - `README.md` (`0o600`) summary of the exported kit
//!
//! Runs on a dedicated worker thread; never blocks the UI thread (rule 45).

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::library::{self, Asset};

/// NSH command and host event name.
pub const COMMAND: &str = "ada.media.exportUiKit";
pub const EVENT: &str = "ada.media.exportUiKit";

/// Manifest schema version, matching `UI_KIT_VERSION` in legacy `src/shared/ui-kit.ts`.
pub const UI_KIT_VERSION: u32 = 1;
/// Maximum number of asset ids accepted in an optional filter list.
pub const MAX_IDS: usize = 200;
/// Default project asset style from legacy `src/shared/asset-presets.ts`.
pub const DEFAULT_ASSET_STYLE: &str =
    "clean shapes, clear silhouette, limited palette, soft even light, no text";

const SAMPLE_TITLE: &str = "Your workspace";
const SAMPLE_BODY: &str = "Everything you need, in one place. The labels are live text; the kit only draws the surface.";
const SAMPLE_PRIMARY: &str = "Get started";
const SAMPLE_SECONDARY: &str = "Learn more";
const SAMPLE_DISABLED: &str = "Unavailable";
const SAMPLE_NOTE: &str =
    "Hover and press the buttons: normal, hover, pressed and disabled share one geometry.";

/// How a worker thread hands the host event back to the shell.
pub type Emit = Arc<dyn Fn(&'static str, Value) + Send + Sync>;

/// The ordered UI kit roles, matching `UI_KIT_ROLES` in legacy `src/shared/ui-kit.ts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UiKitRole {
    Frame,
    Button,
    Icon,
    Logo,
    Illustration,
    Background,
    Mockup,
    Other,
}

impl UiKitRole {
    pub const ALL: [Self; 8] = [
        Self::Frame,
        Self::Button,
        Self::Icon,
        Self::Logo,
        Self::Illustration,
        Self::Background,
        Self::Mockup,
        Self::Other,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Frame => "frame",
            Self::Button => "button",
            Self::Icon => "icon",
            Self::Logo => "logo",
            Self::Illustration => "illustration",
            Self::Background => "background",
            Self::Mockup => "mockup",
            Self::Other => "other",
        }
    }

    pub const fn order(self) -> usize {
        match self {
            Self::Frame => 0,
            Self::Button => 1,
            Self::Icon => 2,
            Self::Logo => 3,
            Self::Illustration => 4,
            Self::Background => 5,
            Self::Mockup => 6,
            Self::Other => 7,
        }
    }
}

/// Maps a generation `presetId` to its UI kit role (`uiKitRole` in legacy `src/shared/ui-kit.ts`).
pub fn ui_kit_role(preset_id: Option<&str>) -> UiKitRole {
    match preset_id {
        Some("ui-frame") => UiKitRole::Frame,
        Some("ui-button") => UiKitRole::Button,
        Some("app-icon") | Some("app-icon-redmond") => UiKitRole::Icon,
        Some("logo") => UiKitRole::Logo,
        Some("ui-illustration") => UiKitRole::Illustration,
        Some("ui-background") => UiKitRole::Background,
        Some("ui-mockup") => UiKitRole::Mockup,
        _ => UiKitRole::Other,
    }
}

/// 9-slice insets in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaSlice {
    pub left: u32,
    pub top: u32,
    pub right: u32,
    pub bottom: u32,
}

/// One asset entry written into `ui-kit.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiKitAsset {
    pub id: String,
    pub role: UiKitRole,
    pub name: String,
    /// Relative path inside `ui-kit/`, always `assets/<role>-<id>.<ext>`.
    pub file: String,
    pub bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub licence: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub credit: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preset_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slice: Option<MediaSlice>,
}

/// The `ui-kit.json` manifest written alongside the exported assets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiKitManifest {
    pub version: u32,
    pub project_id: String,
    pub style: String,
    pub created_at: u64,
    pub assets: Vec<UiKitAsset>,
}

/// Result returned by [`export_ui_kit`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiKitExport {
    pub path: String,
    pub manifest: UiKitManifest,
}

/// Input item for [`ui_kit_css`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiKitCssAsset {
    pub role: UiKitRole,
    pub url: String,
    pub slice: Option<MediaSlice>,
}

/// Request payload for `ada.media.exportUiKit`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExportRequest {
    pub project_id: String,
    #[serde(default)]
    pub ids: Option<Vec<String>>,
    #[serde(default)]
    pub roles: Option<BTreeMap<String, UiKitRole>>,
    #[serde(default)]
    pub accent_color: Option<String>,
}

#[derive(Debug, Default)]
struct AssetMeta {
    width: Option<u32>,
    height: Option<u32>,
    licence: Option<String>,
    credit: Option<String>,
    prompt: Option<String>,
    preset_id: Option<String>,
    slice: Option<MediaSlice>,
}

/// Reads whether `<project>/ui-kit/ui-kit.json` exists and how many assets it lists.
pub fn read_ui_kit(project_folder: &Path) -> (bool, usize) {
    let manifest = project_folder.join("ui-kit").join("ui-kit.json");
    if !manifest.is_file() {
        return (false, 0);
    }
    match fs::read_to_string(&manifest)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
    {
        Some(parsed) => {
            let count = parsed
                .get("assets")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            (true, count)
        }
        None => (true, 0),
    }
}

/// Escapes HTML text/attribute values placed in `preview.html`.
pub fn escape_html(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            other => out.push(other),
        }
    }
    out
}

fn css_url(url: &str) -> String {
    let clean: String = url
        .chars()
        .filter(|ch| !matches!(ch, '"' | '\\' | '\n' | '\r'))
        .collect();
    format!("url(\"{clean}\")")
}

fn slice_rule(slice: MediaSlice) -> String {
    format!(
        "{} {} {} {} fill",
        slice.top, slice.right, slice.bottom, slice.left
    )
}

fn sanitize_hex_color(value: Option<&str>) -> &str {
    let Some(raw) = value.map(str::trim) else {
        return "#7c9cff";
    };
    let valid_len = raw.len() == 4 || raw.len() == 7;
    if valid_len && raw.starts_with('#') && raw[1..].bytes().all(|b| b.is_ascii_hexdigit()) {
        raw
    } else {
        "#7c9cff"
    }
}

/// Generates `ui-kit.css` verbatim from legacy `src/shared/ui-kit.ts`.
pub fn ui_kit_css(assets: &[UiKitCssAsset]) -> String {
    ui_kit_css_with_accent(assets, None)
}

/// Generates `ui-kit.css` with an optional `--kit-accent` color override.
pub fn ui_kit_css_with_accent(assets: &[UiKitCssAsset], accent: Option<&str>) -> String {
    let mut by_role: BTreeMap<UiKitRole, &UiKitCssAsset> = BTreeMap::new();
    for asset in assets {
        by_role.entry(asset.role).or_insert(asset);
    }
    let frame = by_role.get(&UiKitRole::Frame).copied();
    let button = by_role.get(&UiKitRole::Button).copied();
    let background = by_role.get(&UiKitRole::Background).copied();
    let accent_hex = sanitize_hex_color(accent);

    let mut lines: Vec<String> = vec![
        "/* Generated by ADA. Re-exporting replaces this file; put overrides in your own stylesheet. */".into(),
        ":root {".into(),
        "  --kit-ink: #e9edf7;".into(),
        "  --kit-muted: #9aa4b8;".into(),
        format!("  --kit-accent: {accent_hex};"),
        "  --kit-surface: #171b24;".into(),
        "  --kit-line: #2a3040;".into(),
        "}".into(),
        "".into(),
        "*, *::before, *::after { box-sizing: border-box; }".into(),
        "".into(),
        ".kit-frame {".into(),
        "  color: var(--kit-ink);".into(),
        "  padding: 22px 24px;".into(),
    ];

    if let Some(frame) = frame
        && let Some(slice) = frame.slice
    {
        lines.push("  border-style: solid;".into());
        lines.push("  border-width: 24px;".into());
        lines.push(format!("  border-image-source: {};", css_url(&frame.url)));
        lines.push(format!("  border-image-slice: {};", slice_rule(slice)));
        lines.push("  border-image-width: 1;".into());
        lines.push("  border-image-repeat: stretch;".into());
    } else {
        lines.push("  border: 1px solid var(--kit-line);".into());
        lines.push("  border-radius: 16px;".into());
        lines.push(
            "  background: color-mix(in srgb, var(--kit-surface) 82%, transparent);".into(),
        );
    }
    lines.push("}".into());
    lines.push("".into());

    lines.extend([
        ".kit-button {".into(),
        "  display: inline-flex;".into(),
        "  align-items: center;".into(),
        "  justify-content: center;".into(),
        "  min-height: 38px;".into(),
        "  padding: 4px 16px;".into(),
        "  color: var(--kit-ink);".into(),
        "  background: transparent;".into(),
        "  font: inherit;".into(),
        "  font-weight: 600;".into(),
        "  cursor: pointer;".into(),
        "  transition: filter 150ms ease, transform 80ms ease;".into(),
    ]);

    if let Some(button) = button
        && let Some(slice) = button.slice
    {
        lines.push("  border-style: solid;".into());
        lines.push("  border-width: 10px;".into());
        lines.push(format!("  border-image-source: {};", css_url(&button.url)));
        lines.push(format!("  border-image-slice: {};", slice_rule(slice)));
        lines.push("  border-image-width: 1;".into());
        lines.push("  border-image-repeat: stretch;".into());
    } else {
        lines.push("  border: 1px solid var(--kit-line);".into());
        lines.push("  border-radius: 10px;".into());
        lines.push(
            "  background: color-mix(in srgb, var(--kit-accent) 22%, var(--kit-surface));".into(),
        );
    }

    lines.extend([
        "}".into(),
        ".kit-button:hover { filter: brightness(1.14); }".into(),
        ".kit-button:active { filter: brightness(0.9); transform: translateY(1px); }".into(),
        ".kit-button:disabled { opacity: 0.45; cursor: not-allowed; filter: none; transform: none; }".into(),
        "".into(),
        ".kit-icon { width: 32px; height: 32px; object-fit: contain; flex: none; }".into(),
        ".kit-logo { width: 72px; height: 72px; object-fit: contain; flex: none; }".into(),
        ".kit-illustration { display: block; max-width: 100%; max-height: 220px; margin: 18px auto; object-fit: contain; }".into(),
    ]);

    if let Some(background) = background {
        lines.push(format!(
            ".kit-background {{ background-image: {}; background-size: cover; background-position: center; }}",
            css_url(&background.url)
        ));
    }

    lines.extend([
        "".into(),
        ".kit-preview-page { margin: 0; min-height: 100vh; display: grid; place-items: center; padding: 32px; background: #0b0d12; color: var(--kit-ink); font-family: ui-sans-serif, system-ui, -apple-system, 'Segoe UI', sans-serif; }".into(),
        ".kit-preview-board { width: min(100%, 880px); padding: 36px; border-radius: 20px; }".into(),
        ".kit-preview-card { width: 100%; }".into(),
        ".kit-preview-head { display: flex; align-items: center; gap: 16px; }".into(),
        ".kit-preview-title { margin: 0; font-size: 22px; line-height: 1.2; }".into(),
        ".kit-preview-body { margin: 5px 0 0; color: var(--kit-muted); font-size: 13px; line-height: 1.55; }".into(),
        ".kit-preview-actions { display: flex; flex-wrap: wrap; gap: 10px; margin-top: 22px; }".into(),
        ".kit-preview-note { margin: 14px 0 0; color: var(--kit-muted); font-size: 11px; }".into(),
        "".into(),
    ]);

    lines.join("\n")
}

/// Exports the project's UI kit into `<project_folder>/ui-kit/`.
pub fn export_ui_kit(
    project_folder: &Path,
    project_id: &str,
    ids: Option<&[String]>,
) -> Result<UiKitExport, String> {
    export_ui_kit_with_options(project_folder, project_id, ids, None, None)
}

/// Exports the project's UI kit with explicit per-asset role overrides and accent token.
pub fn export_ui_kit_with_options(
    project_folder: &Path,
    project_id: &str,
    ids: Option<&[String]>,
    roles: Option<&BTreeMap<String, UiKitRole>>,
    accent_color: Option<&str>,
) -> Result<UiKitExport, String> {
    if let Some(list) = ids
        && list.len() > MAX_IDS
    {
        return Err(format!("at most {MAX_IDS} asset ids may be exported at once"));
    }

    let root = library::usable_root(Some(project_folder)).map_err(str::to_owned)?;
    let all_assets = library::all(&root);
    let filter_set: Option<HashSet<&str>> = ids
        .filter(|list| !list.is_empty())
        .map(|list| list.iter().map(String::as_str).collect());

    struct VisualEntry {
        asset: Asset,
        meta: AssetMeta,
        role: UiKitRole,
    }

    let mut visual: Vec<VisualEntry> = Vec::new();
    for asset in all_assets {
        if asset.kind != "image" {
            continue;
        }
        if let Some(allowed) = &filter_set
            && !allowed.contains(asset.id.as_str())
        {
            continue;
        }
        let meta = read_asset_meta(&root, &asset);
        let override_role = roles.and_then(|map| map.get(&asset.id)).copied();
        let role = override_role.unwrap_or_else(|| ui_kit_role(meta.preset_id.as_deref()));
        if role == UiKitRole::Other {
            continue;
        }
        visual.push(VisualEntry { asset, meta, role });
    }

    visual.sort_by_key(|entry| entry.role.order());

    if visual.is_empty() {
        return Err(
            "There are no UI assets to export. Generate a frame, a button or an icon first.".into(),
        );
    }

    let kit_dir = root.join("ui-kit");
    if let Ok(meta) = fs::symlink_metadata(&kit_dir) {
        if is_reparse(&meta) {
            return Err("Refused to export UI kit: ui-kit is a symlink".into());
        }
        if meta.is_dir() {
            fs::remove_dir_all(&kit_dir)
                .map_err(|err| format!("cannot replace {}: {err}", kit_dir.display()))?;
        } else {
            fs::remove_file(&kit_dir)
                .map_err(|err| format!("cannot replace {}: {err}", kit_dir.display()))?;
        }
    }

    let assets_dir = kit_dir.join("assets");
    fs::create_dir_all(&assets_dir)
        .map_err(|err| format!("cannot create {}: {err}", assets_dir.display()))?;

    let real_kit = fs::canonicalize(&kit_dir)
        .map_err(|err| format!("cannot resolve {}: {err}", kit_dir.display()))?;
    let real_assets = fs::canonicalize(&assets_dir)
        .map_err(|err| format!("cannot resolve {}: {err}", assets_dir.display()))?;
    if !real_kit.starts_with(&root) || !real_assets.starts_with(&real_kit) {
        return Err("Refused to export UI kit outside the project folder".into());
    }

    struct CopiedRecord {
        asset: Asset,
        meta: AssetMeta,
        role: UiKitRole,
        rel_file: String,
    }

    let mut records: Vec<CopiedRecord> = Vec::with_capacity(visual.len());
    for entry in visual {
        let src_meta = fs::symlink_metadata(&entry.asset.path).map_err(|err| {
            format!("cannot read asset {}: {err}", entry.asset.path.display())
        })?;
        if is_reparse(&src_meta) || !src_meta.is_file() {
            return Err(format!(
                "Refused unsafe asset path {}",
                entry.asset.path.display()
            ));
        }
        let real_src = fs::canonicalize(&entry.asset.path).map_err(|err| {
            format!("cannot resolve asset {}: {err}", entry.asset.path.display())
        })?;
        if !real_src.starts_with(&root) {
            return Err(format!(
                "Asset {} is outside the project folder",
                entry.asset.id
            ));
        }
        let ext = entry
            .asset
            .path
            .extension()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric()))
            .map(|s| format!(".{s}"))
            .unwrap_or_else(|| ".png".to_owned());
        let file_name = format!("{}-{}{ext}", entry.role.as_str(), entry.asset.id);
        let rel_file = format!("assets/{file_name}");
        let dest = real_assets.join(&file_name);
        let bytes = fs::read(&real_src)
            .map_err(|err| format!("cannot read asset {}: {err}", real_src.display()))?;
        write_private(&dest, &bytes)
            .map_err(|err| format!("cannot write {}: {err}", dest.display()))?;
        records.push(CopiedRecord {
            asset: entry.asset,
            meta: entry.meta,
            role: entry.role,
            rel_file,
        });
    }

    let style = read_project_style(&root);
    let assets: Vec<UiKitAsset> = records
        .iter()
        .map(|rec| UiKitAsset {
            id: rec.asset.id.clone(),
            role: rec.role,
            name: rec.asset.name.clone(),
            file: rec.rel_file.clone(),
            bytes: rec.asset.bytes,
            width: rec.meta.width,
            height: rec.meta.height,
            licence: rec.meta.licence.clone(),
            credit: rec.meta.credit.clone(),
            prompt: rec.meta.prompt.clone(),
            preset_id: rec.meta.preset_id.clone(),
            slice: rec.meta.slice,
        })
        .collect();

    let manifest = UiKitManifest {
        version: UI_KIT_VERSION,
        project_id: project_id.to_owned(),
        style,
        created_at: now_ms(),
        assets,
    };

    let mut first: BTreeMap<UiKitRole, &CopiedRecord> = BTreeMap::new();
    for rec in &records {
        first.entry(rec.role).or_insert(rec);
    }

    let css_inputs: Vec<UiKitCssAsset> = first
        .values()
        .map(|rec| UiKitCssAsset {
            role: rec.role,
            url: rec.rel_file.replace('\\', "/"),
            slice: rec.meta.slice,
        })
        .collect();
    let css = ui_kit_css_with_accent(&css_inputs, accent_color);
    let manifest_json = serde_json::to_string_pretty(&manifest)
        .map_err(|err| format!("cannot encode ui-kit.json: {err}"))?;
    let first_files: BTreeMap<UiKitRole, &str> = first
        .iter()
        .map(|(&role, rec)| (role, rec.rel_file.as_str()))
        .collect();
    let html = preview_html(&first_files);
    let md = readme(&manifest);

    write_private(&real_kit.join("ui-kit.json"), manifest_json.as_bytes())
        .map_err(|err| format!("cannot write ui-kit.json: {err}"))?;
    write_private(&real_kit.join("ui-kit.css"), css.as_bytes())
        .map_err(|err| format!("cannot write ui-kit.css: {err}"))?;
    write_private(&real_kit.join("preview.html"), html.as_bytes())
        .map_err(|err| format!("cannot write preview.html: {err}"))?;
    write_private(&real_kit.join("README.md"), md.as_bytes())
        .map_err(|err| format!("cannot write README.md: {err}"))?;

    Ok(UiKitExport {
        path: real_kit.to_string_lossy().into_owned(),
        manifest,
    })
}

/// Runs `ada.media.exportUiKit` on a background thread and emits `ada.media.exportUiKit`.
pub fn handle(data: Value, folder: Option<PathBuf>, emit: Emit) {
    let fallback_project = data
        .get("projectId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let worker = emit.clone();
    let spawned = thread::Builder::new()
        .name("ada-media-export-uikit".into())
        .spawn(move || {
            let reply = reply_for(&data, folder.as_deref());
            worker(EVENT, reply);
        });
    if let Err(error) = spawned {
        emit(
            EVENT,
            json!({
                "projectId": fallback_project,
                "ok": false,
                "error": format!("Cannot start UI kit export thread: {error}"),
            }),
        );
    }
}

/// Computes the JSON response payload for `ada.media.exportUiKit`.
pub fn reply_for(data: &Value, folder: Option<&Path>) -> Value {
    let fallback_project = data
        .get("projectId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let request = match serde_json::from_value::<ExportRequest>(data.clone()) {
        Ok(req) => req,
        Err(error) => {
            return json!({
                "projectId": fallback_project,
                "ok": false,
                "error": format!("Malformed {COMMAND} request: {error}"),
            });
        }
    };
    let project_id = request.project_id.trim();
    if project_id.is_empty() {
        return json!({
            "projectId": "",
            "ok": false,
            "error": "projectId is required",
        });
    }
    let Some(folder) = folder else {
        return json!({
            "projectId": project_id,
            "ok": false,
            "error": "Project not found or has no folder",
        });
    };
    match export_ui_kit_with_options(
        folder,
        project_id,
        request.ids.as_deref(),
        request.roles.as_ref(),
        request.accent_color.as_deref(),
    ) {
        Ok(exported) => json!({
            "projectId": project_id,
            "ok": true,
            "path": exported.path,
            "manifest": exported.manifest,
        }),
        Err(error) => json!({
            "projectId": project_id,
            "ok": false,
            "error": error,
        }),
    }
}

fn read_project_style(root: &Path) -> String {
    let path = root.join("asset-style.json");
    let Ok(meta) = fs::symlink_metadata(&path) else {
        return DEFAULT_ASSET_STYLE.to_owned();
    };
    if is_reparse(&meta) || !meta.is_file() {
        return DEFAULT_ASSET_STYLE.to_owned();
    }
    fs::read_to_string(&path)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|val| {
            val.as_str()
                .or_else(|| val.get("text").and_then(Value::as_str))
                .map(str::trim)
                .map(str::to_owned)
        })
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| DEFAULT_ASSET_STYLE.to_owned())
}

fn read_asset_meta(root: &Path, asset: &Asset) -> AssetMeta {
    let mut meta = AssetMeta::default();
    let sidecar = crate::recipe::load_sidecar(root, &asset.id)
        .ok()
        .flatten()
        .or_else(|| read_legacy_sidecar(root, &asset.path));

    if let Some(sc) = sidecar {
        meta.width = sc.get("width").and_then(Value::as_u64).and_then(|v| u32::try_from(v).ok()).filter(|&v| v > 0);
        meta.height = sc.get("height").and_then(Value::as_u64).and_then(|v| u32::try_from(v).ok()).filter(|&v| v > 0);
        meta.licence = non_empty_str(sc.get("licence"));
        meta.credit = non_empty_str(sc.get("credit"));
        meta.prompt = non_empty_str(sc.get("prompt"));
        if let Some(recipe) = sc.get("recipe").and_then(Value::as_object) {
            meta.preset_id = non_empty_str(recipe.get("presetId"));
            if meta.prompt.is_none() {
                meta.prompt = non_empty_str(recipe.get("prompt"));
            }
            if let Some(slice_val) = recipe.get("slice") {
                meta.slice = parse_slice(slice_val);
            }
        }
    }

    if (meta.width.is_none() || meta.height.is_none())
        && let Some((w, h)) = png_dimensions(&asset.path)
    {
        meta.width = Some(w);
        meta.height = Some(h);
    }

    meta
}

fn read_legacy_sidecar(root: &Path, asset_path: &Path) -> Option<Value> {
    let candidate = asset_path.with_extension("json");
    let meta = fs::symlink_metadata(&candidate).ok()?;
    if is_reparse(&meta) || !meta.is_file() {
        return None;
    }
    let real = fs::canonicalize(&candidate).ok()?;
    if !real.starts_with(root) {
        return None;
    }
    let text = fs::read_to_string(&real).ok()?;
    serde_json::from_str(&text).ok()
}

fn non_empty_str(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn parse_slice(value: &Value) -> Option<MediaSlice> {
    let obj = value.as_object()?;
    let side = |key: &str| -> Option<u32> {
        let v = obj.get(key)?;
        if let Some(u) = v.as_u64() {
            u32::try_from(u).ok()
        } else if let Some(f) = v.as_f64() {
            if f.is_finite() && f >= 0.0 {
                Some(f.round() as u32)
            } else {
                None
            }
        } else {
            None
        }
    };
    Some(MediaSlice {
        left: side("left")?,
        top: side("top")?,
        right: side("right")?,
        bottom: side("bottom")?,
    })
}

fn png_dimensions(path: &Path) -> Option<(u32, u32)> {
    let file = fs::File::open(path).ok()?;
    let decoder = png::Decoder::new(file);
    let reader = decoder.read_info().ok()?;
    let info = reader.info();
    (info.width > 0 && info.height > 0).then_some((info.width, info.height))
}

fn preview_html(first: &BTreeMap<UiKitRole, &str>) -> String {
    let icon = first.get(&UiKitRole::Icon).copied();
    let logo = first.get(&UiKitRole::Logo).copied();
    let illustration = first.get(&UiKitRole::Illustration).copied();
    let background = first.get(&UiKitRole::Background).copied();
    let mark = logo.or(icon);

    let board_class = if background.is_some() {
        "kit-preview-board kit-background"
    } else {
        "kit-preview-board"
    };
    let mark_tag = match mark {
        Some(file) => {
            let class = if logo.is_some() { "kit-logo" } else { "kit-icon" };
            format!(
                "<img class=\"{class}\" src=\"{}\" alt=\"\" />",
                escape_html(file)
            )
        }
        None => String::new(),
    };
    let illustration_tag = match illustration {
        Some(file) => format!(
            "<img class=\"kit-illustration\" src=\"{}\" alt=\"\" />",
            escape_html(file)
        ),
        None => String::new(),
    };

    format!(
        r#"<!doctype html>
<html lang="en">
  <head>
    <meta charset="utf-8" />
    <meta name="viewport" content="width=device-width, initial-scale=1" />
    <title>UI kit preview</title>
    <link rel="stylesheet" href="ui-kit.css" />
  </head>
  <body class="kit-preview-page">
    <main class="{board_class}">
      <section class="kit-frame kit-preview-card">
        <div class="kit-preview-head">
          {mark_tag}
          <div>
            <h1 class="kit-preview-title">{title}</h1>
            <p class="kit-preview-body">{body}</p>
          </div>
        </div>
        {illustration_tag}
        <div class="kit-preview-actions">
          <button class="kit-button" type="button">{primary}</button>
          <button class="kit-button" type="button">{secondary}</button>
          <button class="kit-button" type="button" disabled>{disabled}</button>
        </div>
        <p class="kit-preview-note">{note}</p>
      </section>
    </main>
  </body>
</html>
"#,
        title = escape_html(SAMPLE_TITLE),
        body = escape_html(SAMPLE_BODY),
        primary = escape_html(SAMPLE_PRIMARY),
        secondary = escape_html(SAMPLE_SECONDARY),
        disabled = escape_html(SAMPLE_DISABLED),
        note = escape_html(SAMPLE_NOTE),
    )
}

fn readme(manifest: &UiKitManifest) -> String {
    let mut roles: Vec<&str> = Vec::new();
    for asset in &manifest.assets {
        let name = asset.role.as_str();
        if !roles.contains(&name) {
            roles.push(name);
        }
    }
    let roles_joined = roles.join(", ");
    let style = if manifest.style.is_empty() {
        "(project default)"
    } else {
        &manifest.style
    };
    format!(
        "# UI kit\n\n\
Exported by ADA. Re-exporting replaces this folder.\n\n\
- `assets/` — the generated pictures ({roles_joined}).\n\
- `ui-kit.json` — roles, recipes, prompts, licences and the 9-slice insets.\n\
- `ui-kit.css` — `.kit-frame`, `.kit-button` (normal, hover, pressed, disabled), `.kit-icon`, `.kit-logo`, `.kit-illustration`, `.kit-background`.\n\
- `preview.html` — one page using the kit with live sample text.\n\n\
The labels are HTML, not part of the images. A frame or button uses `border-image` and the insets\n\
recorded in `ui-kit.json`; if a corner does not match, review it in the asset viewer before shipping.\n\n\
Style: {style}\n"
    )
}

#[cfg(windows)]
fn is_reparse(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    meta.file_attributes() & 0x400 != 0
}

#[cfg(not(windows))]
fn is_reparse(meta: &fs::Metadata) -> bool {
    meta.file_type().is_symlink()
}

fn write_private(path: &Path, body: &[u8]) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        let mut file = crate::platform::fs::create_private_file(path)?;
        file.write_all(body)?;
        crate::platform::fs::set_private_file_mode(path)?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let mut file = crate::platform::fs::open_options_private()
            .write(true)
            .create(true)
            .truncate(true)
            .open(path)?;
        file.write_all(body)?;
        crate::platform::fs::set_private_file_mode(path)?;
        Ok(())
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

