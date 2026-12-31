//! The independent progress audit at the end of a goal turn and the synthetic continuation it
//! feeds (legacy `orchestrator/goal.ts` and `runner.ts:1650`).
//!
//! Every ended turn of an active goal persists its counters and one explicit audit outcome.
//! After a normal turn, an active goal is measured against its budget and turn cap; with the
//! experience block on, a separate model call decides whether the turn made progress and whether
//! the objective is met. Only progress plus `goalAutoContinue` opens another turn, and only the
//! switch or the cap stops it — the agent never declares its own goal complete. Cancelled or
//! failed turns never call the auditor and never continue.
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use ada_domain::{EventDraft, TaskGoal, TaskGoalAudit, TaskGoalStatus, TaskId, TaskState};
use ada_store::{Keyring, Store};
use serde_json::{Value, json};

use super::{ChatError, model};

// Method wording aligned with Craft Anything's evidence and acceptance approach
// (`storytold/craft-anything`, MIT OR Apache-2.0).
const SYSTEM: &str = "You are an independent auditor of an agent's progress toward a goal.
Read the objective, the detected environment facts and the agent's last answer.
Decide two things: whether the turn materially advanced the objective, and whether the objective is fully met.
Judge only from evidence in the answer: separate observed facts and verified results from plans, promises or intended next steps. A plan, a promise or a next step is progress at most, never completion. Check the acceptance criteria one by one; a claim without supporting evidence in the answer does not satisfy a criterion, and any unverified or unknown item means the objective is not complete. Validate commands against the detected OS and shell: do not accept POSIX-only commands or tools that the environment does not have.
Reply with one JSON object and nothing else:
{\"progress\": true|false, \"complete\": true|false, \"reason\": \"one short sentence\"}";

/// How the turn that just ended finished. Only a completed turn may call the audit model; a
/// cancelled or failed turn still counts and records a skipped audit outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TurnEnd {
    Completed,
    Cancelled,
    Failed,
}

/// The synthetic turn after an audit that found progress (`goalContinue`, `runner.ts:156`).
pub(crate) fn continue_prompt(
    objective: &str,
    env: &crate::prompt_env::PromptEnvironment,
) -> String {
    [
        format!("Continue toward the goal: {objective}"),
        String::new(),
        crate::prompt_env::context_line(env),
        format!(
            "Use only commands, variables ({}) and tools valid for this detected environment.",
            crate::prompt_env::env_example(env.shell_kind())
        ),
        "Use the files, working brief/plan and verified evidence already in the task. Do not repeat work that is already verified; derive observable acceptance criteria if they are still missing."
            .into(),
        "End the turn with a handoff: what is done, what is verified (with evidence), and what remains pending or unknown. If the goal is complete and every acceptance criterion is verified, say so and stop; do not claim unverified work as done."
            .into(),
        "Escalation reminder: asking the user (`ask_user`), deep analysis with `delegate` and Jev advice remain available in goal mode. Ask before guessing on a decision only the user can make; an open question pauses auto-continuation until it is answered or settles. A default settled with origin `timeout`/`cap`/`stopped` is never the user's choice."
            .into(),
    ]
    .join("\n")
}

/// Whether the task has a `question.asked` event without a later `question.answered` for the same
/// id (the same rule `snapshot::pending_questions` uses).
fn has_unanswered_question(store: &Store, task_id: &TaskId) -> bool {
    let Ok(events) = store.events().list_for_task(task_id) else {
        return false;
    };
    let answered: std::collections::BTreeSet<&str> = events
        .iter()
        .filter(|event| event.kind == "question.answered")
        .filter_map(|event| event.payload["questionId"].as_str())
        .collect();
    events
        .iter()
        .filter(|event| event.kind == "question.asked")
        .any(|event| {
            event.payload["questionId"]
                .as_str()
                .is_none_or(|id| !answered.contains(id))
        })
}

/// What the audit asks the model, as one JSON object.
fn parse_audit(text: &str) -> Result<(bool, bool, String), String> {
    let start = text.find('{').ok_or("The goal audit answered no JSON")?;
    let end = text.rfind('}').ok_or("The goal audit answered no JSON")?;
    let value: Value = serde_json::from_str(&text[start..=end])
        .map_err(|_| "The goal audit answered invalid JSON".to_owned())?;
    let progress = value
        .get("progress")
        .and_then(Value::as_bool)
        .ok_or("The goal audit answered no progress flag")?;
    let complete = value
        .get("complete")
        .and_then(Value::as_bool)
        .ok_or("The goal audit answered no complete flag")?;
    let reason = value
        .get("reason")
        .and_then(Value::as_str)
        .unwrap_or("")
        .chars()
        .take(500)
        .collect();
    Ok((progress, complete, reason))
}

fn write(store: &Store, task: &mut ada_domain::Task, goal: &TaskGoal, kind: &str, summary: &str) {
    task.goal = Some(goal.clone());
    task.updated_at = task.updated_at.max(goal.updated_at);
    let _ = store.tasks().update(task);
    let _ = store.events().append(&EventDraft {
        task_id: task.id.clone(),
        at: goal.updated_at,
        kind: kind.into(),
        summary: summary.chars().take(200).collect(),
        payload: json!({ "goal": goal }),
    });
}

/// Whether the last event is already the run-loop outcome for this exact stored goal. A repeated
/// terminal signal for the same ended turn must not count the turn again or re-emit the outcome;
/// a new turn always persists its `chat.turn` / `chat.error` event before the goal handler runs.
fn already_recorded(store: &Store, task: &ada_domain::Task, goal: &TaskGoal) -> bool {
    const OUTCOMES: [&str; 9] = [
        "goal.audit",
        "goal.auditSkipped",
        "goal.auditFailed",
        "goal.budget",
        "goal.blocked",
        "goal.waiting",
        "goal.progress",
        "goal.complete",
        "goal.continue",
    ];
    let Ok(events) = store.events().list_for_task(&task.id) else {
        return false;
    };
    let Some(last) = events.last() else {
        return false;
    };
    if !OUTCOMES.contains(&last.kind.as_str()) {
        return false;
    }
    let stored = serde_json::to_value(goal).ok();
    stored
        .as_ref()
        .is_some_and(|value| last.payload.get("goal") == Some(value))
}

/// Audits the turn that just ended. `Some(prompt)` is the next turn's message; `None` leaves the
/// task where the turn left it (goal complete, blocked, over budget, paused, the audit off, or a
/// cancelled/failed turn). Counters are persisted on every path for an active goal.
pub(crate) fn after_turn(
    store: &Store,
    keyring: &dyn Keyring,
    task_id: &TaskId,
    settings: &Value,
    cancel: Arc<AtomicBool>,
    end: TurnEnd,
) -> Result<Option<String>, String> {
    let mut task = store
        .tasks()
        .get(task_id)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| ChatError::TaskNotFound.to_string())?;
    let Some(goal) = task.goal.clone() else {
        return Ok(None);
    };
    if goal.status != TaskGoalStatus::Active {
        return Ok(None);
    }
    if already_recorded(store, &task, &goal) {
        return Ok(None);
    }
    let now = super::now();
    let used = task
        .tokens_in
        .saturating_add(task.tokens_out)
        .saturating_sub(goal.baseline_tokens);
    let mut next = TaskGoal {
        tokens_used: used,
        turns_used: goal.turns_used.saturating_add(1),
        updated_at: now,
        ..goal
    };
    // An open question keeps the goal active but blocks the audit and any continuation turn:
    // the user must answer (or the question settle with an honest default) first.
    if task.state == TaskState::Waiting || has_unanswered_question(store, task_id) {
        let reason = "The goal is waiting for the user to answer an open question.";
        next.status_reason = reason.into();
        write(store, &mut task, &next, "goal.waiting", reason);
        return Ok(None);
    }
    if next.token_budget > 0 && used >= next.token_budget {
        next.status = TaskGoalStatus::BudgetLimited;
        next.status_reason = "The goal reached its token budget.".into();
        write(store, &mut task, &next, "goal.budget", &next.status_reason);
        let reason = next.status_reason.clone();
        skip_audit(store, &mut task, &mut next, now, &reason);
        return Ok(None);
    }
    if next.turns_used >= next.max_turns {
        next.status = TaskGoalStatus::Blocked;
        next.status_reason = format!(
            "The goal reached its {}-turn limit.",
            next.max_turns
        );
        write(store, &mut task, &next, "goal.blocked", &next.status_reason);
        let reason = next.status_reason.clone();
        skip_audit(store, &mut task, &mut next, now, &reason);
        return Ok(None);
    }
    if end != TurnEnd::Completed {
        let reason = match end {
            TurnEnd::Cancelled => "The turn was cancelled before the goal audit.".to_owned(),
            TurnEnd::Failed => {
                let error = task.error.trim();
                if error.is_empty() {
                    "The turn failed before the goal audit.".to_owned()
                } else {
                    format!("The turn failed before the goal audit: {error}")
                }
            }
            TurnEnd::Completed => unreachable!(),
        };
        skip_audit(store, &mut task, &mut next, now, &reason);
        return Ok(None);
    }
    if settings
        .get("experienceOptIn")
        .and_then(Value::as_bool)
        != Some(true)
    {
        skip_audit(
            store,
            &mut task,
            &mut next,
            now,
            "The experience block is off, so the goal was not audited.",
        );
        return Ok(None);
    }
    let project = match store.projects().get(&task.project_id) {
        Ok(Some(project)) => project,
        Ok(None) => {
            fail_audit(
                store,
                &mut task,
                &mut next,
                now,
                "The goal audit could not find the task project",
            );
            return Ok(None);
        }
        Err(error) => return Err(error.to_string()),
    };
    let catalog = crate::models::ModelCatalog::for_store(store);
    let pair = crate::pair::effective_task_pair(&task, Some(&project), &catalog);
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
    let fallback = || model::plan(settings, keyring, &catalog, &pair.provider, &named);
    let plan = match model::small(settings, keyring, &catalog) {
        Ok(Some(plan)) => Some(plan),
        Ok(None) => None,
        Err(ChatError::OpenCodeCliOnly) => {
            fail_audit(
                store,
                &mut task,
                &mut next,
                now,
                &ChatError::OpenCodeCliOnly.to_string(),
            );
            return Ok(None);
        }
        Err(_) => None,
    };
    let plan = match plan {
        Some(plan) => Some(plan),
        None => match fallback() {
            Ok(plan) => Some(plan),
            Err(ChatError::OpenCodeCliOnly) => {
                fail_audit(
                    store,
                    &mut task,
                    &mut next,
                    now,
                    &ChatError::OpenCodeCliOnly.to_string(),
                );
                return Ok(None);
            }
            Err(_) => None,
        },
    };
    let Some(plan) = plan else {
        fail_audit(
            store,
            &mut task,
            &mut next,
            now,
            "No model can audit the goal",
        );
        return Ok(None);
    };
    if cancel.load(Ordering::Acquire) {
        skip_audit(
            store,
            &mut task,
            &mut next,
            now,
            "The turn was cancelled before the goal audit.",
        );
        return Ok(None);
    }
    let task_env = crate::prompt_env::PromptEnvironment::from_current(project.folder.trim());
    let answer = task.result.trim().chars().take(6000).collect::<String>();
    let user = format!(
        "Objective:\n{}\n\n{}\n\nLast answer:\n{}",
        next.objective,
        crate::prompt_env::context_line(&task_env),
        if answer.is_empty() {
            "(no answer yet)".to_owned()
        } else {
            answer
        }
    );
    let completion = match model::complete(&plan, SYSTEM, &user, plan.lowest_effort(), cancel) {
        Ok(completion) => completion,
        Err(ChatError::Provider(ada_llm::chat::ChatError::Cancelled)) => {
            skip_audit(
                store,
                &mut task,
                &mut next,
                now,
                "The turn was cancelled before the goal audit.",
            );
            return Ok(None);
        }
        Err(error) => {
            fail_audit(store, &mut task, &mut next, now, &error.to_string());
            return Ok(None);
        }
    };
    // The audit call is the task's spend too (legacy `log.addUsage`); the goal write below
    // persists it with the audit.
    task.tokens_in = task.tokens_in.saturating_add(completion.input_tokens);
    task.tokens_out = task.tokens_out.saturating_add(completion.output_tokens);
    let total = task.cost_usd + completion.cost_usd;
    task.cost_usd = if total.is_finite() { total } else { f64::MAX };
    next.tokens_used = task
        .tokens_in
        .saturating_add(task.tokens_out)
        .saturating_sub(next.baseline_tokens);
    next.updated_at = now;
    let (progress, complete, reason) = match parse_audit(&completion.text) {
        Ok(parsed) => parsed,
        Err(error) => {
            fail_audit(store, &mut task, &mut next, now, &error);
            return Ok(None);
        }
    };
    next.last_audit = Some(TaskGoalAudit {
        at: now,
        progress,
        complete,
        reason: reason.clone(),
        model: plan.model.clone(),
    });
    write(
        store,
        &mut task,
        &next,
        "goal.audit",
        if reason.is_empty() {
            if progress { "Progress" } else { "No progress" }
        } else {
            reason.as_str()
        },
    );
    if complete {
        next.status = TaskGoalStatus::Complete;
        next.status_reason = reason;
        write(
            store,
            &mut task,
            &next,
            "goal.complete",
            "The goal is complete.",
        );
        return Ok(None);
    }
    if !progress {
        next.fail_streak = next.fail_streak.saturating_add(1);
        if next.fail_streak >= 2 {
            next.status = TaskGoalStatus::Blocked;
            next.status_reason = if reason.is_empty() {
                "The goal made no progress twice.".into()
            } else {
                reason
            };
            write(
                store,
                &mut task,
                &next,
                "goal.blocked",
                &next.status_reason,
            );
        } else {
            write(
                store,
                &mut task,
                &next,
                "goal.waiting",
                "The goal made no progress this turn.",
            );
        }
        return Ok(None);
    }
    next.fail_streak = 0;
    write(
        store,
        &mut task,
        &next,
        "goal.progress",
        "The goal advanced this turn.",
    );
    if !next.auto_continue {
        return Ok(None);
    }
    let _ = store.events().append(&EventDraft {
        task_id: task.id.clone(),
        at: now,
        kind: "goal.continue".into(),
        summary: "The goal continues.".into(),
        payload: json!({ "goal": next }),
    });
    Ok(Some(continue_prompt(&next.objective, &task_env)))
}

/// A turn that ended without an audit attempt (cancelled, failed, experience off, or a limit
/// reached): persist a non-model record so the audit gap never stays empty.
fn skip_audit(
    store: &Store,
    task: &mut ada_domain::Task,
    goal: &mut TaskGoal,
    at: i64,
    reason: &str,
) {
    goal.updated_at = at;
    goal.last_audit = Some(TaskGoalAudit {
        at,
        progress: false,
        complete: false,
        reason: reason.chars().take(500).collect(),
        model: String::new(),
    });
    write(
        store,
        task,
        goal,
        "goal.auditSkipped",
        &reason.chars().take(200).collect::<String>(),
    );
}

fn fail_audit(
    store: &Store,
    task: &mut ada_domain::Task,
    goal: &mut TaskGoal,
    at: i64,
    reason: &str,
) {
    goal.updated_at = at;
    goal.last_audit = Some(TaskGoalAudit {
        at,
        progress: false,
        complete: false,
        reason: reason.chars().take(500).collect(),
        model: String::new(),
    });
    write(
        store,
        task,
        goal,
        "goal.auditFailed",
        &reason.chars().take(200).collect::<String>(),
    );
}

