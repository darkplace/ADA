//! The stacks catalogue, with ADA's derived destination/capabilities.
//!
//! Ported/adapted from `storytold/craft-anything` `crates/ai/src/rebuild/stacks.rs` and
//! `stacks.toml`, licensed MIT OR Apache-2.0. Copyright Craft Anything contributors.
//! Adapted for ADA: the data is embedded, `value` is the stack name stored in the project
//! (`buildWith`), and destination/capabilities are derived from the ported fields instead of a
//! TypeScript list.

use std::sync::OnceLock;

use serde::Deserialize;

/// One stack ("React + TypeScript (Vite)", "Unity"…).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Stack {
    /// Shown to the person and stored in the project (`buildWith`).
    pub name: String,
    #[serde(default)]
    pub engine: Option<String>,
    #[serde(default)]
    pub asked_by: Vec<String>,
    #[serde(default)]
    pub uses: Vec<String>,
    #[serde(default)]
    pub needs: Vec<String>,
    #[serde(default)]
    pub found_by: Vec<String>,
    #[serde(default)]
    pub site: bool,
    #[serde(default)]
    pub program: Option<String>,
    #[serde(default)]
    pub program_from: Option<String>,
    #[serde(default)]
    pub toolchains: Vec<String>,
}

/// A component or styling library asked for on top of a stack ("shadcn/ui", "Tailwind CSS").
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Library {
    pub name: String,
    #[serde(default)]
    pub asked_by: Vec<String>,
    #[serde(default)]
    pub stacks: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
struct Table {
    #[serde(default)]
    stack: Vec<Stack>,
    #[serde(default)]
    library: Vec<Library>,
}

pub const BUILDERS_CHOICE: &str = "Builder's choice";

fn parse(text: &str) -> Result<Table, toml::de::Error> {
    toml::from_str::<Table>(text)
}

fn table() -> &'static Table {
    static TABLE: OnceLock<Table> = OnceLock::new();
    TABLE.get_or_init(|| parse(include_str!("catalogs/stacks.toml")).unwrap_or_default())
}

/// The embedded stacks in catalogue order.
pub fn catalogue() -> &'static [Stack] {
    &table().stack
}

/// The embedded libraries in catalogue order.
pub fn libraries() -> &'static [Library] {
    &table().library
}

/// The stack that leaves the choice to the builder.
pub fn get(name: &str) -> Option<&'static Stack> {
    catalogue().iter().find(|stack| stack.name == name)
}

/// A stack picked by name: its full name or its engine id, ignoring case.
pub fn resolve(name: &str) -> Option<&'static Stack> {
    let trimmed = name.trim();
    catalogue().iter().find(|stack| {
        stack.name.eq_ignore_ascii_case(trimmed)
            || stack
                .engine
                .as_deref()
                .is_some_and(|engine| engine.eq_ignore_ascii_case(trimmed))
    })
}

/// A request with lower-case words, punctuation turned into spaces, padded with spaces.
pub fn words(request: &str) -> String {
    let lower = request.to_lowercase();
    let read: Vec<String> = lower
        .split_whitespace()
        .map(|raw| {
            if raw.contains("://") || raw.contains("www.") {
                return raw.to_string();
            }
            let parts = raw.split('/').map(|part| {
                let word = part
                    .trim_matches(|c: char| !c.is_alphanumeric() && !matches!(c, '.' | '#'))
                    .trim_end_matches('.');
                match word {
                    ".net" => "dotnet".into(),
                    "asp.net" => "asp dotnet".into(),
                    _ => part.replace("c#", "csharp"),
                }
            });
            parts.collect::<Vec<String>>().join(" ")
        })
        .collect();
    let read = read.join(" ");
    format!(
        " {} ",
        read.split(|c: char| !c.is_alphanumeric())
            .filter(|word| !word.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    )
}

/// The first stack whose phrases appear in `words`.
pub fn asked_for(words: &str) -> Option<&'static Stack> {
    let find = |ports: bool| {
        catalogue().iter().find(|stack| {
            stack
                .asked_by
                .iter()
                .any(|phrase| (!ports || phrase.contains(" to ")) && words.contains(phrase.as_str()))
        })
    };
    find(true).or_else(|| find(false))
}

/// Whether a stack makes a console program ("Rust (console)").
pub fn is_console(stack: &str) -> bool {
    words(stack).contains(" console ")
}

/// One stack row for `snapshot.detection.stacks` (and the Builder selector).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackOption {
    /// Stack name stored in the project (`buildWith`).
    pub value: String,
    pub label: String,
    /// `Games|Apps|Web|Console|""`.
    pub destination: String,
    pub capabilities: Vec<String>,
}

impl StackOption {
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "value": self.value,
            "label": self.label,
            "destination": self.destination,
            "capabilities": self.capabilities,
        })
    }
}

fn has_use(stack: &Stack, name: &str) -> bool {
    stack.uses.iter().any(|used| used == name)
}

/// Destination and capabilities derived only from the ported fields (`engine`, `site`, `uses`,
/// `toolchains`, `name`). Never invents a stack or a capability token outside the UI's set.
fn derive(stack: &Stack) -> (&'static str, Vec<&'static str>) {
    if stack.name == BUILDERS_CHOICE {
        return ("", Vec::new());
    }
    if let Some(engine) = stack.engine.as_deref() {
        return match engine {
            "unity" => ("Games", vec!["2d", "3d", "desktop", "web"]),
            "unreal" => ("Games", vec!["3d", "desktop"]),
            "godot" => ("Games", vec!["2d", "3d", "desktop"]),
            "rust" => ("Games", vec!["2d", "desktop", "web"]),
            _ => ("Games", Vec::new()),
        };
    }
    if stack.site {
        return ("Web", vec!["ui", "web"]);
    }
    if has_use(stack, "electron") || has_use(stack, "eframe") || has_use(stack, "egui") {
        return ("Apps", vec!["ui", "desktop"]);
    }
    if has_use(stack, "bevy") {
        return ("Games", vec!["3d", "desktop"]);
    }
    if has_use(stack, "phaser") {
        return ("Games", vec!["2d", "web"]);
    }
    if !stack.toolchains.is_empty() {
        return ("Console", vec!["console"]);
    }
    ("", Vec::new())
}

/// Resolve the embedded catalogue to the rows consumed by the UI snapshot.
pub fn options() -> Vec<StackOption> {
    catalogue()
        .iter()
        .map(|stack| {
            let (destination, capabilities) = derive(stack);
            StackOption {
                value: stack.name.clone(),
                label: stack.name.clone(),
                destination: destination.to_owned(),
                capabilities: capabilities.into_iter().map(str::to_owned).collect(),
            }
        })
        .collect()
}

