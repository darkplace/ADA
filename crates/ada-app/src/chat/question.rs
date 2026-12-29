//! A turn's question to the user: the legacy schema and validation (`src/shared/chat.ts:82-140`)
//! and the rendezvous with its cap and timeout (`src/main/orchestrator/runner.ts:2191-2249`).
//!
//! Registration precedes emission, so an answer that arrives at once is never lost (same rule as
//! `chat/approval.rs`). The waiting turn polls its cancel flag, so a cancelled task settles every
//! pending question with its default and origin `stopped`.
use ada_domain::{TaskId, TaskState};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error as _};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, SyncSender},
    },
    time::{Duration, Instant},
};

/// Legacy `QUESTION_KINDS`; the schema and the tool offer exactly these.
pub const QUESTION_KINDS: [&str; 4] = ["choice", "yesno", "number", "text"];
/// Legacy `QUESTION_CAP`: questions one turn may put before every further one takes its default.
pub const QUESTION_CAP: u32 = 5;
/// Legacy `main.error.questionNotWaiting`.
pub const NOT_WAITING: &str = "That question is not waiting for an answer.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum QuestionKind {
    Choice,
    Yesno,
    Number,
    Text,
}

impl QuestionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Choice => "choice",
            Self::Yesno => "yesno",
            Self::Number => "number",
            Self::Text => "text",
        }
    }
}

/// Legacy `AnswerSchema`: text of at most 4000 characters, a finite number or a boolean.
#[derive(Debug, Clone, PartialEq)]
pub enum Answer {
    Text(String),
    Number(f64),
    Bool(bool),
}

impl Answer {
    /// The answer as the legacy `String(answer)` writes it in an event summary.
    fn summary_text(&self) -> String {
        match self {
            Self::Text(text) => text.clone(),
            Self::Number(number) => number.to_string(),
            Self::Bool(value) => value.to_string(),
        }
    }
}

impl Serialize for Answer {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Text(text) => serializer.serialize_str(text),
            Self::Number(number) => serializer.serialize_f64(*number),
            Self::Bool(value) => serializer.serialize_bool(*value),
        }
    }
}

impl<'de> Deserialize<'de> for Answer {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match Value::deserialize(deserializer)? {
            Value::String(text) if text.chars().count() <= 4000 => Ok(Self::Text(text)),
            Value::String(_) => Err(D::Error::custom("an answer is at most 4000 characters")),
            // A number that does not fit `f64` never reaches this point: the JSON parser refuses
            // it ("number out of range"), which is the legacy `z.number().finite()`.
            Value::Number(number) => number
                .as_f64()
                .filter(|number| number.is_finite())
                .map(Self::Number)
                .ok_or_else(|| D::Error::custom("an answer number must be finite")),
            Value::Bool(value) => Ok(Self::Bool(value)),
            _ => Err(D::Error::custom("an answer is text, a number or true/false")),
        }
    }
}

/// Legacy `QuestionSchema`. Unknown fields are dropped, as zod's default object does.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Question {
    pub prompt: String,
    pub reason: String,
    pub kind: QuestionKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choices: Option<Vec<String>>,
    pub default: Answer,
}

impl Question {
    /// The tool's arguments, trimmed and bounded exactly as `QuestionSchema` does before the tool
    /// body runs. A schema failure is the model's error, never a question put to the user.
    pub fn parse(arguments: &str) -> Result<Self, String> {
        let mut question: Self = serde_json::from_str(arguments)
            .map_err(|error| format!("Invalid question: {error}"))?;
        question.prompt = question.prompt.trim().to_owned();
        question.reason = question.reason.trim().to_owned();
        if question.prompt.is_empty() || question.prompt.chars().count() > 2000 {
            return Err("The question's prompt is 1–2000 characters.".into());
        }
        if question.reason.is_empty() || question.reason.chars().count() > 1000 {
            return Err("The question's reason is 1–1000 characters.".into());
        }
        if let Some(choices) = &mut question.choices {
            if choices.len() > 10 {
                return Err("A question has at most 10 choices.".into());
            }
            for choice in choices.iter_mut() {
                *choice = choice.trim().to_owned();
                if choice.is_empty() || choice.chars().count() > 200 {
                    return Err("Each choice is 1–200 characters.".into());
                }
            }
        }
        Ok(question)
    }

    /// Legacy `questionProblem`: why the question cannot be asked as it stands, or `None`.
    pub fn problem(&self) -> Option<&'static str> {
        match self.kind {
            QuestionKind::Choice => match self.choices.as_deref() {
                Some(choices) if choices.len() >= 2 => {
                    let default = self.default.summary_text();
                    if choices.iter().any(|choice| choice == &default) {
                        None
                    } else {
                        Some("the default must be one of the choices")
                    }
                }
                _ => Some("a choice question needs at least two choices"),
            },
            QuestionKind::Yesno => {
                if matches!(self.default, Answer::Bool(_)) {
                    None
                } else {
                    Some("a yes/no question's default must be true or false")
                }
            }
            QuestionKind::Number => {
                if matches!(self.default, Answer::Number(_)) {
                    None
                } else {
                    Some("a number question's default must be a number")
                }
            }
            QuestionKind::Text => {
                if matches!(self.default, Answer::Text(_)) {
                    None
                } else {
                    Some("a text question's default must be text")
                }
            }
        }
    }

    /// Legacy `checkAnswer`: the answer must fit the kind, and the error names what the kind takes.
    pub fn check_answer(&self, answer: &Answer) -> Result<(), String> {
        let fits = match self.kind {
            QuestionKind::Choice => matches!(answer, Answer::Text(text) if self
                .choices
                .as_deref()
                .is_some_and(|choices| choices.iter().any(|choice| choice == text))),
            QuestionKind::Yesno => matches!(answer, Answer::Bool(_)),
            QuestionKind::Number => matches!(answer, Answer::Number(_)),
            QuestionKind::Text => matches!(answer, Answer::Text(_)),
        };
        if fits {
            return Ok(());
        }
        Err(format!(
            "That answer does not fit a {} question: it takes {}.",
            self.kind.as_str(),
            self.expected()
        ))
    }

    fn expected(&self) -> String {
        match self.kind {
            QuestionKind::Choice => format!(
                "one of {}",
                self.choices
                    .as_deref()
                    .unwrap_or_default()
                    .iter()
                    .map(|choice| format!("{choice:?}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            QuestionKind::Yesno => "true or false".into(),
            QuestionKind::Number => "a number".into(),
            QuestionKind::Text => "text".into(),
        }
    }
}

/// Who settled a question (legacy `Origin`). `orchestrator` is the legacy's model answering a
/// specialist's question (`runner.ts:2171-2180`); this backend has no specialist question channel
/// yet, so nothing produces it today.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Origin {
    User,
    #[allow(dead_code)]
    Orchestrator,
    Timeout,
    Cap,
    Stopped,
}

impl Origin {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Orchestrator => "orchestrator",
            Self::Timeout => "timeout",
            Self::Cap => "cap",
            Self::Stopped => "stopped",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Settled {
    pub answer: Answer,
    pub origin: Origin,
}

/// What the views receive on `ada.chat.question`: the legacy `question.asked` payload plus the
/// task it belongs to, which the event row carries in the database.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestionRequest {
    pub task_id: TaskId,
    pub question_id: String,
    pub question: Question,
    pub agent: &'static str,
}

/// The legacy `answerOf`: a bare answer, or the `{answer, origin}` record a client hands back as
/// it is. The record's `origin` is the caller's claim and is never read.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum AnswerInput {
    Bare(Answer),
    Record(AnswerRecord),
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AnswerRecord {
    pub answer: Answer,
    /// The caller's claim, accepted and never read (legacy `answerOf`).
    #[serde(default, rename = "origin")]
    pub _origin: Option<String>,
}

impl AnswerInput {
    fn into_answer(self) -> Answer {
        match self {
            Self::Bare(answer) => answer,
            Self::Record(record) => record.answer,
        }
    }
}

/// `ada.chat.question.answer`: the user's answer to a waiting question.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AnswerPost {
    pub task_id: TaskId,
    pub question_id: String,
    pub answer: AnswerInput,
}

type Pending = HashMap<(TaskId, String), (Question, SyncSender<Settled>)>;

/// The questions a turn is waiting on, by task and question id.
#[derive(Default)]
pub struct QuestionBroker {
    pending: Mutex<Pending>,
}

impl QuestionBroker {
    /// Settles a waiting question with the user's answer. An answer that does not fit its kind,
    /// or a question that is no longer waiting, leaves the question pending and returns the
    /// message to show (legacy `answerQuestion`, `runner.ts:2296-2301`).
    pub fn resolve(&self, post: AnswerPost) -> Result<(), String> {
        let answer = post.answer.into_answer();
        let mut pending = self.pending.lock().map_err(|_| NOT_WAITING.to_owned())?;
        let key = (post.task_id, post.question_id);
        let Some((question, _)) = pending.get(&key) else {
            return Err(NOT_WAITING.into());
        };
        question.check_answer(&answer)?;
        let (_, sender) = pending.remove(&key).ok_or_else(|| NOT_WAITING.to_owned())?;
        sender
            .try_send(Settled {
                answer,
                origin: Origin::User,
            })
            .map_err(|_| NOT_WAITING.to_owned())
    }

    /// Registers the question, announces it, and waits: the answer, the default once `timeout`
    /// runs out, or the default with `stopped` when the turn is cancelled.
    fn wait(
        &self,
        question: &Question,
        task_id: &TaskId,
        question_id: &str,
        timeout: Duration,
        cancel: &AtomicBool,
        announce: &mut dyn FnMut(),
    ) -> Settled {
        let default = Settled {
            answer: question.default.clone(),
            origin: Origin::Timeout,
        };
        let stopped = Settled {
            origin: Origin::Stopped,
            ..default.clone()
        };
        let (tx, rx) = mpsc::sync_channel(1);
        let key = (task_id.clone(), question_id.to_owned());
        let Ok(mut pending) = self.pending.lock() else {
            return stopped;
        };
        pending.insert(key.clone(), (question.clone(), tx));
        drop(pending);
        announce();
        let started = Instant::now();
        let settled = loop {
            if cancel.load(Ordering::Acquire) {
                break stopped.clone();
            }
            match rx.recv_timeout(Duration::from_millis(25)) {
                Ok(settled) => break settled,
                Err(mpsc::RecvTimeoutError::Timeout) if started.elapsed() >= timeout => {
                    break default.clone();
                }
                Err(mpsc::RecvTimeoutError::Timeout) => (),
                Err(mpsc::RecvTimeoutError::Disconnected) => break stopped.clone(),
            }
        };
        if let Ok(mut pending) = self.pending.lock() {
            pending.remove(&key);
        }
        settled
    }

}

/// The `questionTimeoutMinutes` of the settings (legacy `defaults.ts:122`: 10), multiplied by
/// 60 000 ms exactly as `runner.ts:2243` does.
pub(super) fn timeout(settings: &Value) -> Duration {
    let minutes = settings["questionTimeoutMinutes"]
        .as_f64()
        .filter(|minutes| minutes.is_finite() && *minutes > 0.0)
        .unwrap_or(10.0);
    Duration::from_secs_f64(minutes * 60.0)
}

/// Legacy `askUser` (`runner.ts:2191-2249`): validate, apply the cap, announce, wait, and record
/// both events. `asked` counts this turn's questions, as `live.asked` does.
#[allow(clippy::too_many_arguments)]
pub(super) fn ask(
    arguments: &str,
    broker: Option<&QuestionBroker>,
    task_id: &TaskId,
    agent: &'static str,
    asked: &mut u32,
    timeout: Duration,
    cancel: &AtomicBool,
    emit: &mut dyn FnMut(QuestionRequest),
    log: &mut dyn FnMut(&str, String, Value) -> Result<(), String>,
    state: &mut dyn FnMut(TaskState) -> Result<(), String>,
) -> Result<Value, String> {
    let question = Question::parse(arguments)?;
    if let Some(problem) = question.problem() {
        return Err(format!("ERROR: {problem}."));
    }
    // Legacy `askUserTool`: with no channel to the user the default is returned as a timeout.
    let Some(broker) = broker else {
        return Ok(json!({"answer":question.default,"origin":Origin::Timeout}));
    };
    if cancel.load(Ordering::Acquire) {
        return Ok(json!({"answer":question.default,"origin":Origin::Stopped}));
    }
    if *asked >= QUESTION_CAP {
        log(
            "question.capped",
            "Question limit reached; used the default".into(),
            json!({"question":question,"answer":question.default,"origin":Origin::Cap}),
        )?;
        return Ok(json!({"answer":question.default,"origin":Origin::Cap}));
    }
    *asked += 1;
    let question_id = uuid::Uuid::new_v4().to_string();
    log(
        "question.asked",
        question.prompt.chars().take(200).collect(),
        json!({"questionId":question_id,"question":question,"agent":agent}),
    )?;
    state(TaskState::Waiting)?;
    let request = QuestionRequest {
        task_id: task_id.clone(),
        question_id: question_id.clone(),
        question: question.clone(),
        agent,
    };
    let settled = broker.wait(
        &question,
        task_id,
        &question_id,
        timeout,
        cancel,
        &mut || emit(request.clone()),
    );
    log(
        "question.answered",
        format!(
            "{} ({})",
            settled.answer.summary_text().chars().take(120).collect::<String>(),
            settled.origin.as_str()
        ),
        json!({"questionId":question_id,"answer":settled.answer,"origin":settled.origin}),
    )?;
    state(TaskState::Running)?;
    Ok(json!({"answer":settled.answer,"origin":settled.origin}))
}
