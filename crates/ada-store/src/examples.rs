use std::path::{Path, PathBuf};

use ada_domain::ExampleAsset;
use serde_json::Value;

use crate::error::StoreError;

/// Assets read from `examples/manifest.json`. Malformed slots are counted in `skipped`
/// and do not fail the rest of the file.
#[derive(Debug, Clone, PartialEq)]
pub struct ExampleCatalog {
    pub version: u64,
    pub updated_at: i64,
    pub assets: Vec<ExampleAsset>,
    pub skipped: u64,
}

impl ExampleCatalog {
    pub fn empty() -> Self {
        Self {
            version: 1,
            updated_at: 0,
            assets: Vec::new(),
            skipped: 0,
        }
    }
}

/// `data_dir/examples/manifest.json`. This does not create the directory.
pub fn examples_manifest_path(data_dir: &Path) -> PathBuf {
    data_dir.join("examples").join("manifest.json")
}

/// Reads the example manifest. A missing file is an empty catalog, matching the legacy
/// reader. Invalid JSON is an error: the legacy reader swallowed it, and that hides a
/// corrupt file. This function never writes the manifest.
pub fn read_examples(data_dir: &Path) -> Result<ExampleCatalog, StoreError> {
    read_example_manifest(&examples_manifest_path(data_dir))
}

pub fn read_example_manifest(path: &Path) -> Result<ExampleCatalog, StoreError> {
    match std::fs::read_to_string(path) {
        Ok(text) => parse_example_manifest(&text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(ExampleCatalog::empty()),
        Err(error) => Err(error.into()),
    }
}

/// Parses a manifest document. Unknown asset keys are kept on [`ExampleAsset::extra`].
/// Assets that fail decoding or validation are skipped, as the legacy `isAsset` filter does.
/// A missing `assets` array yields an empty asset list. A present non-array `assets` is an error.
pub fn parse_example_manifest(text: &str) -> Result<ExampleCatalog, StoreError> {
    let value: Value = serde_json::from_str(text).map_err(|error| StoreError::Manifest {
        message: format!("invalid json: {error}"),
    })?;
    let Some(object) = value.as_object() else {
        return Err(StoreError::Manifest {
            message: "manifest must be a JSON object".to_owned(),
        });
    };
    let version = object.get("version").and_then(Value::as_u64).unwrap_or(1);
    let updated_at = object.get("updatedAt").and_then(json_i64).unwrap_or(0);
    let Some(assets_value) = object.get("assets") else {
        return Ok(ExampleCatalog {
            version,
            updated_at,
            assets: Vec::new(),
            skipped: 0,
        });
    };
    let Some(list) = assets_value.as_array() else {
        return Err(StoreError::Manifest {
            message: "assets must be an array".to_owned(),
        });
    };
    let mut assets = Vec::new();
    let mut skipped = 0u64;
    for item in list {
        match ExampleAsset::from_json_value(item) {
            Ok(asset) => assets.push(asset),
            Err(_) => skipped += 1,
        }
    }
    Ok(ExampleCatalog {
        version,
        updated_at,
        assets,
        skipped,
    })
}

fn json_i64(value: &Value) -> Option<i64> {
    value
        .as_i64()
        .or_else(|| value.as_u64().and_then(|number| i64::try_from(number).ok()))
}
