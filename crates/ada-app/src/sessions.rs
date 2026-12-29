//! Sessions retention: the manual "Clean up now" behind Settings → Sessions → Retention.
//!
//! Two posts, both answered with the `ada.sessions.prune.reply` host event keyed by the `rid` the
//! post carried:
//!
//! * `ada.sessions.prune.preview` counts what a prune would touch. It never writes.
//! * `ada.sessions.prune` runs it, and only when the post says `confirm: true`.
//!
//! Both read the stored `sessionRetentionDays` and `retentionAction`. A task is eligible when it is
//! `done`, `failed`, `cancelled`, `stopped`, `interrupted` or `refused`, was last updated before
//! `now - days`, and is neither pinned nor in work (the one definition lives in `ada-store`, so the
//! count and the write cannot disagree). Zero days means retention is off: nothing is eligible.
//!
//! The same window runs once on its own at launch, behind `autoDeleteEnabled`: see
//! [`auto_prune`]. The manual posts never read that flag, so the two paths cannot disagree about
//! the cutoff, the action or the eligible rows.
use ada_store::{PruneAction, Store, StoreError};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::data::AppData;

pub const PREVIEW: &str = "ada.sessions.prune.preview";
pub const PRUNE: &str = "ada.sessions.prune";
pub const REPLY: &str = "ada.sessions.prune.reply";

const DAY_MS: i64 = 86_400_000;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Input {
    /// Echoed back from the raw post; accepted here so `deny_unknown_fields` lets it through.
    #[serde(default, rename = "rid")]
    _rid: Value,
    #[serde(default)]
    confirm: bool,
}

/// The stored window: days kept and what happens to the older finished tasks.
struct Window {
    days: i64,
    action: PruneAction,
}

impl Window {
    /// The window a saved settings document describes. Anything missing or malformed reads as
    /// "retention off" with the default delete action, like the legacy `getSettings()` fallbacks.
    fn from_settings(settings: &Value) -> Self {
        let days = settings["sessionRetentionDays"]
            .as_i64()
            .unwrap_or(0)
            .max(0);
        let action = match settings["retentionAction"].as_str() {
            Some("archive") => PruneAction::Archive,
            _ => PruneAction::Delete,
        };
        Self { days, action }
    }

    fn read(data: &AppData) -> Self {
        Self::from_settings(&data.effective_settings())
    }

    fn cutoff(&self, now_ms: i64) -> i64 {
        now_ms.saturating_sub(self.days.saturating_mul(DAY_MS))
    }

    fn name(&self) -> &'static str {
        match self.action {
            PruneAction::Archive => "archive",
            PruneAction::Delete => "delete",
        }
    }
}

/// The launch-time prune behind `autoDeleteEnabled` (legacy `pruneFinishedTasks()` with no force
/// flag, called once after start-up). It runs only when the saved window keeps more than zero days
/// and the automatic flag is on; it then applies the same cutoff and action as the manual post,
/// through the same store entry point.
///
/// Returns how many tasks were archived or deleted. A closed database has nothing to prune and
/// returns `Ok(0)`; a store failure is handed back so the caller can log it.
pub fn auto_prune(data: &AppData, now_ms: i64) -> Result<usize, StoreError> {
    let Some(store) = &data.store else {
        return Ok(0);
    };
    auto_prune_store(store, &data.effective_settings(), now_ms)
}

/// [`auto_prune`] over an already open store and a settings snapshot, for the launch worker that
/// opens its own connection instead of touching the shell's.
pub fn auto_prune_store(
    store: &Store,
    settings: &Value,
    now_ms: i64,
) -> Result<usize, StoreError> {
    let window = Window::from_settings(settings);
    if window.days == 0 || settings["autoDeleteEnabled"].as_bool() != Some(true) {
        return Ok(0);
    }
    let done = store.tasks().prune(window.cutoff(now_ms), window.action)?;
    Ok(usize::try_from(done).unwrap_or(usize::MAX))
}

/// Answers one post. The flag says whether the database changed, so the shell reloads its snapshot.
pub fn answer(data: &AppData, action: &str, value: Value, now_ms: i64) -> (Value, bool) {
    let rid = value.get("rid").cloned().unwrap_or(Value::Null);
    let op = if action == PRUNE { "prune" } else { "preview" };
    let fail = |error: String| json!({ "rid": rid, "op": op, "ok": false, "error": error });
    let input: Input = match serde_json::from_value(value) {
        Ok(input) => input,
        Err(error) => return (fail(format!("invalid request: {error}")), false),
    };
    let Some(store) = &data.store else {
        return (fail("The database is not open.".into()), false);
    };
    let window = Window::read(data);
    let cutoff = window.cutoff(now_ms);
    let base = json!({
        "days": window.days,
        "action": window.name(),
        "autoDeleteEnabled": data.effective_settings()["autoDeleteEnabled"].as_bool().unwrap_or(false),
    });
    let mut out = base.clone();
    let run = |out: &mut Value| -> Result<bool, ada_store::StoreError> {
        if action == PREVIEW {
            let eligible = if window.days == 0 {
                0
            } else {
                store.tasks().prunable_count(cutoff, window.action)?
            };
            out["eligible"] = json!(eligible);
            return Ok(false);
        }
        if !input.confirm {
            out["eligible"] = json!(0);
            return Err(ada_store::StoreError::Conflict {
                entity: "confirmation",
            });
        }
        let done = if window.days == 0 {
            0
        } else {
            store.tasks().prune(cutoff, window.action)?
        };
        out["eligible"] = json!(done);
        out["archived"] = json!(if window.action == PruneAction::Archive {
            done
        } else {
            0
        });
        out["deleted"] = json!(if window.action == PruneAction::Delete {
            done
        } else {
            0
        });
        Ok(done > 0)
    };
    match run(&mut out) {
        Ok(changed) => (
            json!({ "rid": rid, "op": op, "ok": true, "data": out }),
            changed,
        ),
        Err(ada_store::StoreError::Conflict {
            entity: "confirmation",
        }) => (
            fail("Cleanup needs confirm: true; nothing was changed.".into()),
            false,
        ),
        Err(error) => (fail(error.to_string()), false),
    }
}
