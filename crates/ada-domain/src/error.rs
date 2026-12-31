//! Typed failures for domain validation. These are not I/O errors.

/// A domain value failed a rule checked by `validate` or an id constructor.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ValidationError {
    #[error("Invalid attachment: {0}")]
    Attachment(&'static str),
    #[error("{entity} id is empty")]
    EmptyId { entity: &'static str },

    #[error("{entity} id is {len} characters; the maximum is {max}")]
    IdTooLong {
        entity: &'static str,
        len: usize,
        max: usize,
    },

    #[error("{entity} id contains whitespace or control characters")]
    InvalidIdChars { entity: &'static str },

    #[error("{field} is empty")]
    EmptyField { field: &'static str },

    #[error("{field} is longer than {max} (got {len})")]
    FieldTooLong {
        field: &'static str,
        len: usize,
        max: usize,
    },

    #[error("{field} {value:?} must be a relative path inside the project")]
    UnsafePath {
        field: &'static str,
        value: String,
    },

    #[error("{field} must be a JSON object")]
    NotAnObject { field: &'static str },

    #[error("{field} must be >= {min}, got {got}")]
    BelowMinimum {
        field: &'static str,
        min: i64,
        got: i64,
    },

    #[error("updated_at {updated_at} is earlier than created_at {created_at}")]
    TimestampOrder { created_at: i64, updated_at: i64 },

    #[error("goal unlock requires private_use_acknowledged")]
    PrivateUseRequired,

    #[error("target_path must be an http or https url when target_kind is url")]
    TargetUrl,

    #[error("{field} must be a finite number >= 0")]
    InvalidCost { field: &'static str },

    #[error("{field} must be a finite number")]
    NonFinite { field: &'static str },

    #[error("{field} does not fit in a signed 64-bit integer")]
    IntegerRange { field: &'static str },

    #[error("unknown {field}: {value}")]
    UnknownValue { field: &'static str, value: String },

    #[error("plugin id {id} must match [a-z0-9][a-z0-9._-]{{2,63}}")]
    PluginId { id: String },

    #[error("plugin version {version} is not semver")]
    PluginVersion { version: String },

    #[error("plugin manifest schemaVersion {got} is not supported; expected 1")]
    ManifestSchema { got: u64 },

    #[error("plugin apiVersion {got:?} is not supported; expected \"1\"")]
    ApiVersion { got: String },

    #[error("a {kind} plugin needs {field}")]
    KindNeeds {
        kind: &'static str,
        field: &'static str,
    },

    #[error("{field} does not match the manifest grammar ({rule})")]
    FieldFormat {
        field: &'static str,
        rule: &'static str,
    },

    #[error("{field} must be a relative path inside the plugin folder")]
    PluginPath { field: &'static str },

    #[error("{field} has {len} items; the maximum is {max}")]
    TooManyItems {
        field: &'static str,
        len: usize,
        max: usize,
    },

    #[error("{field} has {len} items; the minimum is {min}")]
    TooFewItems {
        field: &'static str,
        len: usize,
        min: usize,
    },

    #[error("{field} must be {min}..={max} (got {got})")]
    OutOfRange {
        field: &'static str,
        min: i64,
        max: i64,
        got: i64,
    },

    #[error("plugin requires app version {required} or newer; this app is {app}")]
    MinAppVersion { required: String, app: String },

    #[error("plugin checksum {value:?} must be sha256:<64 lowercase hex>")]
    PluginChecksum { value: String },

    #[error("provider {id} needs a non-empty model list that contains its default model")]
    ProviderModel { id: String },

    #[error("provider {id} base url must be empty or an http(s) url")]
    ProviderUrl { id: String },

    #[error("evidence claim must be 1..=2000 non-blank characters")]
    EvidenceClaim,

    #[error("model_text belongs to a user message only")]
    ModelText,

    #[error("reasoning belongs to an assistant message only")]
    Reasoning,

    #[error("line evidence needs a path and an end line >= start line >= 1")]
    EvidenceLines,

    #[error("address evidence needs a path and a 0x reference")]
    EvidenceAddress,

    #[error("rea evidence needs an ev_ or unk_ id and an empty path")]
    EvidenceRea,

    #[error("example asset {id} field {field} is invalid")]
    ExampleField { id: String, field: &'static str },

    #[error("example asset {id} path escapes the examples folder")]
    ExamplePath { id: String },

    #[error("example asset could not be decoded: {message}")]
    ExampleDecode { message: String },
}
