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
    /// The tool's arguments for a single legacy question, trimmed and bounded exactly as
    /// `QuestionSchema` does before the tool body runs. A schema failure is the model's error,
    /// never a question put to the user.
    pub fn parse(arguments: &str) -> Result<Self, String> {
        let question: Self = serde_json::from_str(arguments)
            .map_err(|error| format!("Invalid question: {error}"))?;
        question.normalize()
    }

    fn from_value(value: Value) -> Result<Self, String> {
        let question: Self = serde_json::from_value(value)
            .map_err(|error| format!("Invalid question: {error}"))?;
        question.normalize()
    }

    fn normalize(mut self) -> Result<Self, String> {
        self.prompt = self.prompt.trim().to_owned();
        self.reason = self.reason.trim().to_owned();
        if self.prompt.is_empty() || self.prompt.chars().count() > 2000 {
            return Err("The question's prompt is 1–2000 characters.".into());
        }
        if self.reason.is_empty() || self.reason.chars().count() > 1000 {
            return Err("The question's reason is 1–1000 characters.".into());
        }
        if let Some(choices) = &mut self.choices {
            if choices.len() > 5 {
                return Err("A question has at most 5 choices.".into());
            }
            for choice in choices.iter_mut() {
                *choice = choice.trim().to_owned();
                if choice.is_empty() || choice.chars().count() > 200 {
                    return Err("Each choice is 1–200 characters.".into());
                }
            }
        }
        Ok(self)
    }

    /// Parses the `ask_user` arguments: either the legacy single-question fields or a `questions`
    /// array of 1–5 question objects. Every question is parsed and normalized before any of them
    /// is announced; one invalid question refuses the whole call.
    pub fn parse_batch(arguments: &str) -> Result<Vec<Self>, String> {
        let value: Value = serde_json::from_str(arguments)
            .map_err(|error| format!("Invalid question: {error}"))?;
        if let Some(questions) = value.get("questions").filter(|value| !value.is_null()) {
            let array = questions
                .as_array()
                .ok_or("The `questions` field must be an array of 1–5 questions.")?;
            if array.is_empty() || array.len() > QUESTION_CAP as usize {
                return Err("A question batch has 1–5 questions.".into());
            }
            return array
                .iter()
                .cloned()
                .map(Self::from_value)
                .collect::<Result<Vec<_>, _>>();
        }
        Ok(vec![Self::parse(arguments)?])
    }

    /// Legacy `questionProblem`: why the question cannot be asked as it stands, or `None`.
    pub fn problem(&self) -> Option<&'static str> {
        match self.kind {
            QuestionKind::Choice => match self.choices.as_deref() {
                Some(choices) if (2..=5).contains(&choices.len()) => {
                    let default = self.default.summary_text();
                    if choices.iter().any(|choice| choice == &default) {
                        None
                    } else {
                        Some("the default must be one of the choices")
                    }
                }
                Some(choices) if choices.len() > 5 => {
                    Some("a choice question has at most five choices")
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
            // A choice accepts one of its options or any non-empty free text of at most 4000
            // characters (the bound `Answer` deserialization enforces).
            QuestionKind::Choice => match answer {
                Answer::Text(text) => {
                    self.choices
                        .as_deref()
                        .is_some_and(|choices| choices.iter().any(|choice| choice == text))
                        || (!text.trim().is_empty() && text.chars().count() <= 4000)
                }
                _ => false,
            },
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
                "one of {}, or free text",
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
    #[serde(default)]
    pub request_id: Option<String>,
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

    /// Registers one pending question before its card is announced, so an answer that arrives at
    /// once is never lost. A batch registers every question before emitting any of them.
    fn register(
        &self,
        question: &Question,
        task_id: &TaskId,
        question_id: &str,
    ) -> Option<mpsc::Receiver<Settled>> {
        let (tx, rx) = mpsc::sync_channel(1);
        let mut pending = self.pending.lock().ok()?;
        pending.insert(
            (task_id.clone(), question_id.to_owned()),
            (question.clone(), tx),
        );
        Some(rx)
    }

    /// Drops a pending registration after it settled (or when announcing failed). Safe to call
    /// after `resolve`, which already removed the entry.
    fn unregister(&self, task_id: &TaskId, question_id: &str) {
        if let Ok(mut pending) = self.pending.lock() {
            pending.remove(&(task_id.clone(), question_id.to_owned()));
        }
    }

    /// Waits for one registered question: the answer, the default once `timeout` from `started`
    /// runs out, or the default with `stopped` when the turn is cancelled. An answer already
    /// queued keeps its user origin even if cancellation arrives afterwards.
    fn wait_registered(
        &self,
        rx: &mpsc::Receiver<Settled>,
        question: &Question,
        started: Instant,
        timeout: Duration,
        cancel: &AtomicBool,
    ) -> Settled {
        let default = Settled {
            answer: question.default.clone(),
            origin: Origin::Timeout,
        };
        let stopped = Settled {
            origin: Origin::Stopped,
            ..default.clone()
        };
        loop {
            match rx.try_recv() {
                Ok(settled) => return settled,
                Err(mpsc::TryRecvError::Disconnected) => return stopped,
                Err(mpsc::TryRecvError::Empty) => (),
            }
            if cancel.load(Ordering::Acquire) {
                return stopped;
            }
            match rx.recv_timeout(Duration::from_millis(25)) {
                Ok(settled) => return settled,
                Err(mpsc::RecvTimeoutError::Timeout) if started.elapsed() >= timeout => {
                    return default;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => (),
                Err(mpsc::RecvTimeoutError::Disconnected) => return stopped,
            }
        }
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

/// Legacy `askUser` (`runner.ts:2191-2249`) extended to a batch: validate every question, apply
/// the turn cap, register and announce all pending questions together, wait for each answer and
/// record both events per question. `asked` counts this turn's questions, as `live.asked` does.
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
    let questions = Question::parse_batch(arguments)?;
    for question in &questions {
        if let Some(problem) = question.problem() {
            return Err(format!("ERROR: {problem}."));
        }
    }
    let question_ids: Vec<String> = questions
        .iter()
        .map(|_| uuid::Uuid::new_v4().to_string())
        .collect();
    let answers_value = |settled: &[Settled]| {
        let answers: Vec<Value> = question_ids
            .iter()
            .zip(settled)
            .map(|(question_id, settled)| {
                json!({
                    "questionId": question_id,
                    "answer": settled.answer,
                    "origin": settled.origin,
                })
            })
            .collect();
        json!({ "answers": answers })
    };
    let defaults = |origin: Origin| -> Vec<Settled> {
        questions
            .iter()
            .map(|question| Settled {
                answer: question.default.clone(),
                origin,
            })
            .collect()
    };
    // Legacy `askUserTool`: with no channel to the user the defaults are returned as timeouts.
    let Some(broker) = broker else {
        return Ok(answers_value(&defaults(Origin::Timeout)));
    };
    if cancel.load(Ordering::Acquire) {
        return Ok(answers_value(&defaults(Origin::Stopped)));
    }
    let remaining = QUESTION_CAP.saturating_sub(*asked) as usize;
    let active_count = questions.len().min(remaining);
    let started = Instant::now();
    let mut receivers: Vec<Option<mpsc::Receiver<Settled>>> = Vec::with_capacity(active_count);
    for (index, question) in questions.iter().take(active_count).enumerate() {
        let Some(rx) = broker.register(question, task_id, &question_ids[index]) else {
            for done in 0..receivers.len() {
                broker.unregister(task_id, &question_ids[done]);
            }
            return Ok(answers_value(&defaults(Origin::Stopped)));
        };
        receivers.push(Some(rx));
    }
    *asked = asked.saturating_add(active_count as u32);
    let mut settled: Vec<Option<Settled>> = vec![None; questions.len()];
    let announcement = (|| -> Result<(), String> {
        // Every `question.asked` event is persisted before any card is emitted, so the views
        // snapshot sees the whole batch and shows one 1/N pager from the first refresh.
        for index in 0..active_count {
            let question = &questions[index];
            log(
                "question.asked",
                question.prompt.chars().take(200).collect(),
                json!({"questionId":question_ids[index],"question":question,"agent":agent}),
            )?;
        }
        for index in active_count..questions.len() {
            let question = &questions[index];
            log(
                "question.capped",
                "Question limit reached; used the default".into(),
                json!({"question":question,"answer":question.default,"origin":Origin::Cap}),
            )?;
            settled[index] = Some(Settled {
                answer: question.default.clone(),
                origin: Origin::Cap,
            });
        }
        if active_count > 0 {
            state(TaskState::Waiting)?;
            for index in 0..active_count {
                let request = QuestionRequest {
                    task_id: task_id.clone(),
                    question_id: question_ids[index].clone(),
                    question: questions[index].clone(),
                    agent,
                };
                emit(request);
            }
        }
        Ok(())
    })();
    if let Err(error) = announcement {
        for index in 0..active_count {
            broker.unregister(task_id, &question_ids[index]);
        }
        return Err(error);
    }
    for index in 0..active_count {
        let Some(rx) = receivers[index].take() else {
            continue;
        };
        let outcome =
            broker.wait_registered(&rx, &questions[index], started, timeout, cancel);
        broker.unregister(task_id, &question_ids[index]);
        if let Err(error) = log(
            "question.answered",
            format!(
                "{} ({})",
                outcome.answer.summary_text().chars().take(120).collect::<String>(),
                outcome.origin.as_str()
            ),
            json!({"questionId":question_ids[index],"answer":outcome.answer,"origin":outcome.origin}),
        ) {
            for remaining_index in (index + 1)..active_count {
                broker.unregister(task_id, &question_ids[remaining_index]);
            }
            return Err(error);
        }
        settled[index] = Some(outcome);
    }
    if active_count > 0 {
        state(TaskState::Running)?;
    }
    let settled: Vec<Settled> = settled
        .into_iter()
        .map(|outcome| outcome.expect("every question settled"))
        .collect();
    Ok(answers_value(&settled))
}
