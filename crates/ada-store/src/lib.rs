//! Persistence for ADA: data directory, example manifest, SQLite and OS credential storage.
//!
//! The database file is [`DATABASE_FILE`] inside the data directory. It is not
//! `rea-harness.db`. Migrations are forward-only and recorded in `schema_version`.
//! [`LegacyDatabase`] reads a legacy `rea-harness.db` without writing it.
//! Runtime code in this crate does not use the network.

#![deny(unsafe_code)]

mod builder;
mod error;
mod examples;
mod keyring;
mod legacy;
mod migrate;
mod patches;
pub mod paths;
mod pipeline;
mod quality;
pub mod redact;
mod repo;
mod settings;
mod store;
mod unknowns;
mod usage;
#[cfg(target_os = "windows")]
mod winapi;

pub use builder::{
    BuilderCall, BuilderEvidence, BuilderRepository, BuilderRun, CallStatus, EVIDENCE_PAYLOAD_CAP,
    NewEvidence, RunStatus,
};
pub use error::StoreError;
pub use examples::{
    ExampleCatalog, examples_manifest_path, parse_example_manifest, read_example_manifest,
    read_examples,
};
pub use keyring::{
    CachedKeyring, KEYRING_SERVICE, Keyring, KeyringError, MemoryKeyring, SecretServiceKeyring,
    SecretSlot, provider_account,
};
#[cfg(target_os = "macos")]
pub use keyring::{BUNDLE_ACCOUNT, BUNDLE_MAX_BYTES, MacBundleKeyring};
pub use legacy::{ConversationReport, ImportReport, LegacyDatabase, LegacyError};
pub use migrate::{AppliedMigration, SCHEMA_VERSION};
pub use patches::PatchRepository;
pub use paths::{
    DataDirError, PathOs, data_dir_from_env, data_dir_from_lookup, resolve_data_dir,
    resolve_data_dir_for,
};
pub use pipeline::{PipelineRecord, PipelineRepository};
pub use quality::{QualityRecord, QualityRepository};
pub use repo::{
    EventRepository, MessageRepository, ProjectRepository, PruneAction, TaskRepository,
};
pub use store::{DATABASE_FILE, Store};
pub use unknowns::{CloseUnknown, IgnoredClose, LedgerChange, NewUnknown, UnknownRepository};
pub use usage::{
    DAY_MS, HOUR_MS, SpendRow, TaskSpend, UsageRepository, UsageWindow, UsageWindowKey, WEEK_MS,
    round4,
};

pub use settings::{DEFAULT_MODEL_KEY, DEFAULT_PROVIDER_KEY, Setting, SettingsRepository};
