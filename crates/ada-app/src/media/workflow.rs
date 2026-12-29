//! The embedded workflows and their markers.
//!
//! The template is parsed as JSON and the markers are replaced on parsed string values, never on
//! the raw text: a prompt with quotes, backslashes or a `{{seed}}` of its own cannot change the
//! shape of the graph that is sent.
use serde_json::{Number, Value};

use super::{Code, Failure};

/// The 14-node image workflow the user picks in M1 ("Image 1024"). `SaveImage` is node 14.
pub const RAW_1024: &str = include_str!("raw_1024.json");
pub const ZIMAGE_1024: &str = include_str!("zimage_1024.json");
pub const WAN_T2V: &str = include_str!("wan_t2v.json");
/// The legacy edit graph, byte for byte. Its `seed` is the literal 42 the graph ships with and it
/// loads one reference picture (node 7, `LoadImage`).
pub const QWEN_EDIT_2511: &str = include_str!("qwen_edit_2511.json");
/// Audio music template: `{{prompt}}` is the style tags, the clip is 30 s and `SaveAudio` is node 8.
pub const ACESTEP_AUDIO: &str = include_str!("acestep_audio.json");
/// Prompt to GLB template: a picture of the prompt feeds the 3D graph; `SaveGLB` is node 18.
pub const HUNYUAN3D_GLB: &str = include_str!("hunyuan3d_glb.json");

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Category {
    Images,
    Video,
    #[serde(rename = "3d")]
    ThreeD,
    Edit,
    Audio,
    Motion,
}

impl Category {
    /// What the category produces, as `mediaWorkflows.kind` names it.
    pub fn kind(self) -> &'static str {
        match self {
            Self::Images | Self::Edit => "image",
            Self::Video | Self::Motion => "video",
            Self::ThreeD => "model",
            Self::Audio => "audio",
        }
    }
}

/// Categories without a prompt-only workflow remain explicit in discovery. `Edit`, `Audio` and
/// `ThreeD` now have built-in workflows in [`CATALOG`].
pub const DECLARED: &[(Category, &str)] = &[(Category::Motion, "none")];

/// One embedded workflow template. The graph is a ComfyUI template, never a catalogue of models:
/// what is available on the person's engine comes from `/object_info` validation.
pub struct Workflow {
    pub category: Category,
    pub id: &'static str,
    pub label: &'static str,
    pub template: &'static str,
}

pub const CATALOG: &[Workflow] = &[
    Workflow {
        id: "raw-1024",
        category: Category::Images,
        label: "Image 1024",
        template: RAW_1024,
    },
    Workflow {
        id: "zimage-1024",
        category: Category::Images,
        label: "Image Turbo 1024",
        template: ZIMAGE_1024,
    },
    Workflow {
        id: "wan-t2v",
        category: Category::Video,
        label: "Video",
        template: WAN_T2V,
    },
    Workflow {
        // The legacy table's own edit row: kind image, source "project image". Node 7 is the
        // `LoadImage` the source fills.
        id: "qwen-edit-2511",
        category: Category::Edit,
        label: "Image edit",
        template: QWEN_EDIT_2511,
    },
    Workflow {
        id: "acestep-audio",
        category: Category::Audio,
        label: "Audio",
        template: ACESTEP_AUDIO,
    },
    Workflow {
        id: "hunyuan3d-glb",
        category: Category::ThreeD,
        label: "3D model",
        template: HUNYUAN3D_GLB,
    },
];

pub const PROMPT_MARKER: &str = "{{prompt}}";
pub const SEED_MARKER: &str = "{{seed}}";

/// The seed is a JSON integer that must survive a JS number round trip in ComfyUI's tooling.
pub const MAX_SEED: u64 = (1 << 53) - 1;

/// A random seed in `0..=MAX_SEED`.
pub fn random_seed() -> u64 {
    // A v4 UUID carries 122 random bits; the app already depends on `uuid`.
    (uuid::Uuid::new_v4().as_u128() as u64) & MAX_SEED
}

/// Parses `template` and substitutes the markers.
///
/// `{{prompt}}` is required: a workflow that ignores the prompt would fake a result. `{{seed}}`
/// is optional, because the legacy graph fills only the markers it has and sends the rest as
/// written (`src/main/media/engines.ts:184`); `qwen-edit-2511` ships with the literal seed 42. A
/// template whose seed marker is present still gets `seed`.
pub fn render(template: &str, prompt: &str, seed: u64) -> Result<Value, Failure> {
    let mut workflow: Value = serde_json::from_str(template)
        .map_err(|error| invalid(format!("the workflow template is not valid JSON: {error}")))?;
    if seed > MAX_SEED {
        return Err(invalid(format!("the seed {seed} is out of range")));
    }
    let mut found = Found::default();
    substitute(&mut workflow, prompt, seed, &mut found);
    if !found.prompt {
        return Err(invalid(format!(
            "the workflow template has no {PROMPT_MARKER} marker"
        )));
    }
    Ok(workflow)
}

#[derive(Default)]
struct Found {
    prompt: bool,
}

fn substitute(value: &mut Value, prompt: &str, seed: u64, found: &mut Found) {
    match value {
        Value::String(text) if text == SEED_MARKER => {
            *value = Value::Number(Number::from(seed));
        }
        Value::String(text) => {
            if text.contains(PROMPT_MARKER) {
                found.prompt = true;
                *text = text.replace(PROMPT_MARKER, prompt);
            }
            if text.contains(SEED_MARKER) {
                *text = text.replace(SEED_MARKER, &seed.to_string());
            }
        }
        Value::Array(items) => {
            for item in items {
                substitute(item, prompt, seed, found);
            }
        }
        Value::Object(map) => {
            for item in map.values_mut() {
                substitute(item, prompt, seed, found);
            }
        }
        _ => {}
    }
}

/// One user-defined ComfyUI workflow stored in `settings.mediaWorkflows`.
#[derive(Debug, Clone, PartialEq)]
pub struct SavedWorkflow {
    pub id: String,
    pub name: String,
    pub kind: &'static str,
    pub category: Category,
    pub needs_image: bool,
    pub graph: Value,
}

/// Extracts valid saved workflows from `settings.mediaWorkflows`, ignoring malformed rows, empty
/// graphs, duplicates and any id already claimed by [`CATALOG`].
pub fn saved_from_settings(settings: &Value) -> Vec<SavedWorkflow> {
    let Some(list) = settings.get("mediaWorkflows").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut seen: std::collections::BTreeSet<String> = CATALOG
        .iter()
        .map(|entry| entry.id.to_owned())
        .collect();
    let mut out = Vec::new();
    for entry in list {
        let Some(object) = entry.as_object() else {
            continue;
        };
        let Some(id) = object
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|id| !id.is_empty() && id.chars().count() <= 100)
        else {
            continue;
        };
        if !seen.insert(id.to_owned()) {
            continue;
        }
        let Some(graph) = object
            .get("graph")
            .filter(|graph| graph.as_object().is_some_and(|nodes| !nodes.is_empty()))
        else {
            continue;
        };
        let name = object
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .unwrap_or(id)
            .to_owned();
        let needs_image = load_image_count(graph) > 0;
        let (kind, category) = match object
            .get("kind")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("image")
        {
            "video" => ("video", Category::Video),
            "model" => ("model", Category::ThreeD),
            "audio" => ("audio", Category::Audio),
            _ => (
                "image",
                if needs_image {
                    Category::Edit
                } else {
                    Category::Images
                },
            ),
        };
        out.push(SavedWorkflow {
            id: id.to_owned(),
            name,
            kind,
            category,
            needs_image,
            graph: graph.clone(),
        });
    }
    out
}

/// Whether `graph` carries at least one `{{prompt}}` marker.
pub fn has_prompt_marker(graph: &Value) -> bool {
    match graph {
        Value::String(text) => text.contains(PROMPT_MARKER),
        Value::Array(items) => items.iter().any(has_prompt_marker),
        Value::Object(map) => map.values().any(has_prompt_marker),
        _ => false,
    }
}

/// Renders a user-saved workflow graph, substituting `{{prompt}}`, `{{seed}}` and `values`.
/// Unlike embedded templates, a saved graph does not require `{{prompt}}`.
pub fn render_saved(
    graph: &Value,
    prompt: &str,
    seed: u64,
    values: &std::collections::BTreeMap<String, String>,
) -> Result<Value, Failure> {
    if !graph.as_object().is_some_and(|nodes| !nodes.is_empty()) {
        return Err(invalid("the saved workflow graph is empty".to_owned()));
    }
    if seed > MAX_SEED {
        return Err(invalid(format!("the seed {seed} is out of range")));
    }
    let mut rendered = graph.clone();
    let mut found = Found::default();
    substitute(&mut rendered, prompt, seed, &mut found);
    fill_values(&mut rendered, values);
    Ok(rendered)
}

/// Substitutes the remaining `{{key}}` placeholders on parsed string values with `values[key]`.
/// A key that is not in `values` is left as written: a prompt that happens to contain braces is
/// the user's text, not a marker this command may silently empty.
pub fn fill_values(graph: &mut Value, values: &std::collections::BTreeMap<String, String>) {
    for (key, value) in values {
        if key == "prompt" || key == "seed" {
            continue;
        }
        substitute_value(graph, &format!("{{{{{key}}}}}"), value);
    }
}

fn substitute_value(value: &mut Value, marker: &str, replacement: &str) {
    match value {
        Value::String(text) if text.contains(marker) => {
            *text = text.replace(marker, replacement);
        }
        Value::Array(items) => {
            for item in items {
                substitute_value(item, marker, replacement);
            }
        }
        Value::Object(map) => {
            for item in map.values_mut() {
                substitute_value(item, marker, replacement);
            }
        }
        _ => {}
    }
}

/// Whether the template loads an image, which is what `sourceAssetId` fills.
pub fn needs_image(template: &str) -> bool {
    serde_json::from_str::<Value>(template)
        .as_ref()
        .map(load_image_count)
        .unwrap_or(0)
        > 0
}

/// How many `LoadImage` nodes the rendered graph has.
pub fn load_image_count(graph: &Value) -> usize {
    graph
        .as_object()
        .map(|nodes| {
            nodes
                .values()
                .filter(|node| node["class_type"] == "LoadImage")
                .count()
        })
        .unwrap_or(0)
}

/// Points every `LoadImage` node at `name`, the file name ComfyUI answered for the upload.
pub fn apply_source(graph: &mut Value, name: &str) -> usize {
    let Some(nodes) = graph.as_object_mut() else {
        return 0;
    };
    let mut count = 0;
    for node in nodes.values_mut() {
        if node["class_type"] != "LoadImage" {
            continue;
        }
        if let Some(inputs) = node["inputs"].as_object_mut() {
            inputs.insert("image".into(), Value::String(name.to_owned()));
        } else {
            let mut inputs = serde_json::Map::new();
            inputs.insert("image".into(), Value::String(name.to_owned()));
            node["inputs"] = Value::Object(inputs);
        }
        count += 1;
    }
    count
}

fn invalid(message: String) -> Failure {
    Failure::new(Code::WorkflowInvalid, message)
}
