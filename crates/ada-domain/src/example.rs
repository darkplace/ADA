use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ValidationError;
use crate::id::ExampleId;
use crate::text::is_blank;

/// Section ids in the legacy `EXAMPLE_SECTIONS` list. The reader also accepts
/// other non-empty section strings so a new gallery section does not fail the file.
pub const EXAMPLE_SECTIONS: &[&str] = &[
    "app", "gameui", "pixel", "game3d", "web", "brand", "texture", "dataviz", "motion", "audio",
    "world",
];

/// Legacy `EXAMPLE_KINDS`.
pub const EXAMPLE_KINDS: &[&str] = &["image", "video", "gif", "model", "audio"];

/// Legacy example slot statuses.
pub const EXAMPLE_STATUSES: &[&str] = &["pending", "running", "done", "failed"];

/// One gallery asset. Field names follow `examples/manifest.json`.
///
/// Unknown keys are kept in [`ExampleAsset::extra`] and are not a parse error.
/// `duration` is a float because audio slots store fractional seconds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExampleAsset {
    pub id: ExampleId,
    pub section: String,
    pub group: String,
    pub title: String,
    /// Empty on some generated GIF slots.
    pub prompt: String,
    pub kind: String,
    pub file: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poster: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub status: String,
    pub workflow: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub black_retries: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renderer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera_pitch: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub qa: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mean: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub std: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loop_diff: Option<f64>,
    /// Keys the live manifest may grow. S0 never writes the manifest back.
    #[serde(default, flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl ExampleAsset {
    pub fn from_json_value(value: &Value) -> Result<Self, ValidationError> {
        let asset = Self::deserialize(value).map_err(|error| ValidationError::ExampleDecode {
            message: error.to_string(),
        })?;
        asset.validate()?;
        Ok(asset)
    }

    pub fn validate(&self) -> Result<(), ValidationError> {
        let id = self.id.as_str();
        require_label(id, &self.section, "section")?;
        require_label(id, &self.group, "group")?;
        require_label(id, &self.title, "title")?;
        require_label(id, &self.kind, "kind")?;
        require_label(id, &self.status, "status")?;
        require_label(id, &self.workflow, "workflow")?;
        if !is_safe_relative(&self.file) {
            return Err(ValidationError::ExamplePath { id: id.to_owned() });
        }
        for (field, value) in [
            ("preview", &self.preview),
            ("poster", &self.poster),
            ("model", &self.model),
            ("presetId", &self.preset_id),
            ("source", &self.source),
            ("error", &self.error),
            ("renderer", &self.renderer),
            ("voice", &self.voice),
            ("text", &self.text),
            ("qa", &self.qa),
        ] {
            if let Some(text) = value
                && (is_blank(text) || !is_safe_relative_optional(field, text))
            {
                return Err(ValidationError::ExampleField {
                    id: id.to_owned(),
                    field,
                });
            }
        }
        self.validate_numbers()
    }

    fn validate_numbers(&self) -> Result<(), ValidationError> {
        let id = self.id.as_str().to_owned();
        if let Some(duration) = self.duration
            && (!duration.is_finite() || duration < 0.0)
        {
            return Err(ValidationError::ExampleField {
                id,
                field: "duration",
            });
        }
        if matches!(self.width, Some(0)) {
            return Err(ValidationError::ExampleField { id, field: "width" });
        }
        if matches!(self.height, Some(0)) {
            return Err(ValidationError::ExampleField {
                id,
                field: "height",
            });
        }
        if matches!(self.created_at, Some(value) if value < 0) {
            return Err(ValidationError::ExampleField {
                id,
                field: "createdAt",
            });
        }
        for (field, value) in [
            ("cameraPitch", self.camera_pitch),
            ("mean", self.mean),
            ("std", self.std),
            ("loopDiff", self.loop_diff),
        ] {
            if let Some(number) = value
                && !number.is_finite()
            {
                return Err(ValidationError::ExampleField { id, field });
            }
        }
        Ok(())
    }
}

fn require_label(id: &str, value: &str, field: &'static str) -> Result<(), ValidationError> {
    if is_blank(value) {
        Err(ValidationError::ExampleField {
            id: id.to_owned(),
            field,
        })
    } else {
        Ok(())
    }
}

/// Relative paths that stay inside the examples folder. Asset files may use
/// subdirectories (`audio/click.ogg`). Optional text that is not a path is
/// checked only for blankness by the caller; path fields are listed here.
fn is_safe_relative_optional(field: &str, value: &str) -> bool {
    match field {
        "preview" | "poster" | "model" | "source" => is_safe_relative(value),
        _ => !value.chars().any(|c| c.is_control()),
    }
}

fn is_safe_relative(path: &str) -> bool {
    if path.is_empty() || path.len() > 1_024 || path.chars().any(|c| c.is_control()) {
        return false;
    }
    if path.starts_with('/') || path.starts_with('\\') {
        return false;
    }
    if path.as_bytes().get(1) == Some(&b':') {
        return false;
    }
    path.split(['/', '\\'])
        .all(|segment| !segment.is_empty() && segment != "." && segment != "..")
}
