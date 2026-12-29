//! The independent progress audit at the end of a goal turn and the synthetic continuation it
//! feeds (legacy `orchestrator/goal.ts` and `runner.ts:1650`).
//!
//! After a normal turn, an active goal is measured against its budget and turn cap; with the
//! experience block on, a separate model call decides whether the turn made progress and whether
//! the objective is met. Only progress plus `goalAutoContinue` opens another turn, and only the
//! switch or the cap stops it — the agent never declares its own goal complete.
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use ada_domain::{EventDraft, TaskGoal, TaskGoalAudit, TaskGoalStatus, TaskId};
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
    ]
    .join("\n")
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

/// Audits the turn that just ended. `Some(prompt)` is the next turn's message; `None` leaves the
/// task where the turn left it (goal complete, blocked, over budget, paused, or the audit off).
pub(crate) fn after_turn(
    store: &Store,
    keyring: &dyn Keyring,
    task_id: &TaskId,
    settings: &Value,
    cancel: Arc<AtomicBool>,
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
    let now = super::now();
    let used = task
        .tokens_in
        .saturating_add(task.tokens_out)
        .saturating_sub(goal.baseline_tokens);
    let mut next = TaskGoal {
        tokens_used: used,
        updated_at: now,
        ..goal
    };
    if next.token_budget > 0 && used >= next.token_budget {
        next.status = TaskGoalStatus::BudgetLimited;
        next.status_reason = "The goal reached its token budget.".into();
        write(store, &mut task, &next, "goal.budget", &next.status_reason);
        return Ok(None);
    }
    if next.turns_used >= next.max_turns {
        next.status = TaskGoalStatus::Blocked;
        next.status_reason = format!(
            "The goal reached its {}-turn limit.",
            next.max_turns
        );
        write(store, &mut task, &next, "goal.blocked", &next.status_reason);
        return Ok(None);
    }
    if settings
        .get("experienceOptIn")
        .and_then(Value::as_bool)
        != Some(true)
    {
        write(
            store,
            &mut task,
            &next,
            "goal.auditSkipped",
            "The experience block is off, so the goal was not audited.",
        );
        return Ok(None);
    }
    let project = store
        .projects()
        .get(&task.project_id)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| ChatError::ProjectNotFound.to_string())?;
    let provider = task
        .provider
        .as_ref()
        .map(|p| p.as_str().to_owned())
        .unwrap_or_else(|| project.provider.as_str().to_owned());
    let named = if task.model.trim().is_empty() {
        project.model.clone()
    } else {
        task.model.clone()
    };
    let catalog = crate::models::ModelCatalog::for_store(store);
    let fallback = || model::plan(settings, keyring, &catalog, &provider, &named);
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
    let (progress, complete, reason) = match parse_audit(&completion.text) {
        Ok(parsed) => parsed,
        Err(error) => {
            fail_audit(store, &mut task, &mut next, now, &error);
            return Ok(None);
        }
    };
    next.tokens_used = task
        .tokens_in
        .saturating_add(task.tokens_out)
        .saturating_sub(next.baseline_tokens);
    next.turns_used = next.turns_used.saturating_add(1);
    next.updated_at = now;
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

