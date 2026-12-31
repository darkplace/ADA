//! Recap of a task's last turns.
//!
//! The configured small model writes it when Settings name one (`smallModelProvider` +
//! `smallModel`, legacy `runner.ts:480` and `recap()` at `runner.ts:1879`); the answer is stored as
//! a `task.recap` event beside the turn it closes. Without a small model the local endpoint and
//! model from Settings keep writing it from the stored events.
use ada_domain::{EventDraft, Task, TaskId};
use ada_store::{Keyring, Store};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::chat::model;

pub const COMMAND: &str = "ada.recap.generate";
pub const EVENT: &str = "ada.recap";

/// Returned when neither the small model, the local endpoint nor the task effective provider/model
/// can generate a recap, so the panel declares why instead of inventing one.
pub const NO_MODEL_MESSAGE: &str = "No model can generate the recap: configure a small model, a local endpoint, or the task model/key.";

const SYSTEM: &str = "Write a compact recap of this coding task in at most 120 words: 2 or 3 bullet points of what was actually done or established, then one concrete next step. No tools, no claims without evidence in the transcript. Stay neutral about the host: if the detected environment facts are given, do not invent shell commands, host paths, tools or operating systems beyond them.";


fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis().min(i64::MAX as u128) as i64)
}

/// The recent turns as the recap model reads them: what the conversation recorded, oldest first.
fn transcript(store: &Store, task: &Task) -> String {
    const KINDS: [&str; 6] = [
        "chat.user",
        "chat.turn",
        "chat.tool",
        "goal.audit",
        "goal.progress",
        "specialist.report",
    ];
    let Ok(events) = store.events().list_for_task(&task.id) else {
        return String::new();
    };
    let mut lines: Vec<String> = events
        .iter()
        .rev()
        .filter(|event| KINDS.contains(&event.kind.as_str()))
        .take(30)
        .map(|event| {
            let output = event
                .payload
                .get("output")
                .and_then(Value::as_str)
                .unwrap_or(&event.summary);
            format!("{}: {output}", event.kind)
        })
        .collect();
    lines.reverse();
    let joined = lines.join("\n");
    let count = joined.chars().count();
    if count > 12_000 {
        joined.chars().skip(count - 12_000).collect()
    } else {
        joined
    }
}

/// Writes the recap with `plan` and stores it as `task.recap`, adding the model call's usage to the
/// task in the same transaction. The expected state is the one just read: a turn that started
/// meanwhile refuses the write instead of being overwritten by a stale copy.
fn with_model(
    store: &Store,
    task: &Task,
    plan: &model::Plan,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> Result<String, String> {
    let recent = transcript(store, task);
    let env = store
        .projects()
        .get(&task.project_id)
        .ok()
        .and_then(|project| {
            project.map(|project| {
                crate::prompt_env::PromptEnvironment::from_current(project.folder.trim())
            })
        });
    let env_block = env
        .as_ref()
        .map(|env| env.environment_block())
        .unwrap_or_else(|| "Detected environment: unknown (project folder not available).".into());
    let prompt = [
        format!("Task: {}", task.request),
        task.goal
            .as_ref()
            .map(|goal| format!("Goal: {}", goal.objective))
            .unwrap_or_default(),
        String::new(),
        env_block,
        String::new(),
        "Recent turns:".to_owned(),
        if recent.is_empty() {
            "(no turns yet)".to_owned()
        } else {
            recent
        },
    ]
    .into_iter()
    .filter(|part| !part.is_empty())
    .collect::<Vec<_>>()
    .join("\n");
    let completion = model::complete(plan, SYSTEM, &prompt, plan.lowest_effort(), cancel)
        .map_err(|error| error.to_string())?;
    let output = completion.text.trim().chars().take(4000).collect::<String>();
    if output.is_empty() {
        return Err("The recap was empty".into());
    }
    let at = now();
    let mut current = store
        .tasks()
        .get(&task.id)
        .map_err(|error| error.to_string())?
        .ok_or("Task missing")?;
    let expected = current.state;
    current.tokens_in = current.tokens_in.saturating_add(completion.input_tokens);
    current.tokens_out = current.tokens_out.saturating_add(completion.output_tokens);
    let total = current.cost_usd + completion.cost_usd;
    current.cost_usd = if total.is_finite() { total } else { f64::MAX };
    current.updated_at = at.max(current.updated_at);
    store
        .tasks()
        .update_with_message_event(
            &current,
            expected,
            None,
            &EventDraft {
                task_id: task.id.clone(),
                at,
                kind: "task.recap".into(),
                summary: output.chars().take(200).collect(),
                payload: json!({"output":output, "model": plan.model}),
            },
        )
        .map_err(|error| error.to_string())?;
    Ok(output)
}

pub fn generate(
    store: &Store,
    keyring: Option<&dyn Keyring>,
    data: Value,
) -> Result<Value, String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Request {
        task_id: TaskId,
    }
    let request: Request = serde_json::from_value(data).map_err(|e| e.to_string())?;
    let task = store
        .tasks()
        .get(&request.task_id)
        .map_err(|e| e.to_string())?
        .ok_or("Task missing")?;
    let project = store
        .projects()
        .get(&task.project_id)
        .map_err(|e| e.to_string())?
        .ok_or("Project missing")?;
    let settings = crate::usage::stored_settings(store).map_err(|e| e.to_string())?;
    // Manual recap order: configured small model, configured local endpoint, then the task's
    // effective provider/model. `OpenCodeCliOnly` and provider call errors stay honest.
    let catalog = crate::models::ModelCatalog::for_store(store);
    if let Some(keyring) = keyring {
        match model::small(&settings, keyring, &catalog) {
            Ok(Some(plan)) => {
                let output = with_model(store, &task, &plan, std::sync::Arc::default())?;
                return Ok(json!({"taskId":task.id,"output":output,"model":plan.model}));
            }
            Err(crate::chat::ChatError::OpenCodeCliOnly) => {
                return Err(crate::chat::ChatError::OpenCodeCliOnly.to_string());
            }
            _ => {}
        }
    }
    let director = crate::prompt::Director::from_settings(&settings);
    if !director.endpoint.is_empty() && !director.model.is_empty() {
        let events = store
            .events()
            .list_for_task(&task.id)
            .map_err(|e| e.to_string())?;
        let summaries: Vec<_> = events
            .iter()
            .rev()
            .take(10)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .map(|e| format!("{}: {}", e.kind, e.summary))
            .collect();
        let context: String = json!({"request":task.request,"result":task.result,"goal":task.goal,"projectGoal":project.goal,"state":task.state,"model":if task.model.is_empty() { &project.model } else { &task.model },"events":summaries}).to_string().chars().take(6000).collect();
        let output = director.recap(&context)?;
        let at = now();
        store
            .events()
            .append(&EventDraft {
                task_id: task.id.clone(),
                at,
                kind: "task.recap".into(),
                summary: "Recap generated with the local model".into(),
                payload: json!({"output":output}),
            })
            .map_err(|e| e.to_string())?;
        return Ok(json!({"taskId":task.id,"output":output}));
    }
    if let Some(keyring) = keyring {
        let pair = crate::pair::effective_task_pair(&task, Some(&project), &catalog);
        // A blank model with the local provider falls back to `localModel` (goal.rs rule).
        let named = if pair.model.is_empty() && pair.provider == "local" {
            settings
                .get("localModel")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("")
                .to_owned()
        } else {
            pair.model.clone()
        };
        match model::plan(&settings, keyring, &catalog, &pair.provider, &named) {
            Ok(plan) => {
                let output = with_model(store, &task, &plan, std::sync::Arc::default())?;
                return Ok(json!({"taskId":task.id,"output":output,"model":plan.model}));
            }
            Err(crate::chat::ChatError::OpenCodeCliOnly) => {
                return Err(crate::chat::ChatError::OpenCodeCliOnly.to_string());
            }
            Err(_) => {}
        }
    }
    Err(NO_MODEL_MESSAGE.to_owned())
}

/// The recap the end of a turn writes on its own (legacy `autoRecap`, `runner.ts:1861`): only with
/// the experience block, the `autoRecap` switch and a small model configured, and never over a
/// recap newer than the turn that just closed. A failure leaves the turn as it is.
pub fn auto_recap(
    store: &Store,
    keyring: &dyn Keyring,
    task_id: &TaskId,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
) {
    let Ok(settings) = crate::usage::stored_settings(store) else {
        return;
    };
    if settings.get("experienceOptIn").and_then(Value::as_bool) != Some(true)
        || settings.get("autoRecap").and_then(Value::as_bool) != Some(true)
        || settings
            .get("smallModelProvider")
            .and_then(Value::as_str)
            .is_none_or(|provider| provider.trim().is_empty())
    {
        return;
    }
    let catalog = crate::models::ModelCatalog::for_store(store);
    let Ok(Some(plan)) = model::small(&settings, keyring, &catalog) else {
        return;
    };
    let Ok(Some(task)) = store.tasks().get(task_id) else {
        return;
    };
    let Ok(events) = store.events().list_for_task(task_id) else {
        return;
    };
    let last_turn = events
        .iter()
        .rev()
        .find(|event| event.kind == "chat.turn")
        .map(|event| event.id.get());
    let last_recap = events
        .iter()
        .rev()
        .find(|event| event.kind == "task.recap")
        .map(|event| event.id.get());
    if let (Some(turn), Some(recap)) = (last_turn, last_recap)
        && recap > turn
    {
        return;
    }
    let _ = with_model(store, &task, &plan, cancel);
}

pub fn handle(path: std::path::PathBuf, data: Value, emit: crate::fs_pick::Emit) {
    std::thread::spawn(move || {
        let id = data["taskId"].clone();
        let keyring = crate::providers::open_keyring().ok();
        let result = Store::open(&path)
            .map_err(|e| e.to_string())
            .and_then(|store| {
                generate(&store, keyring.as_deref(), data)
            });
        emit(
            EVENT,
            result.unwrap_or_else(|error| json!({"taskId":id,"error":error})),
        );
    });
}
