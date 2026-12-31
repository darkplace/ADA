//! Per-call safeguard refusal rendezvous (`ada.chat.refusal` / `ada.chat.refusal.answer`).
//! Registration precedes emission, so immediate replies from the UI are never lost.
use std::{
    collections::HashMap,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, SyncSender},
    },
    time::Duration,
};

use ada_domain::TaskId;
use serde::{Deserialize, Serialize};

pub const REFUSAL: &str = "ada.chat.refusal";
pub const REFUSAL_ANSWER: &str = "ada.chat.refusal.answer";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RefusalAlternative {
    pub runtime: String,
    pub model: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RefusalRequest {
    pub task_id: TaskId,
    pub call_id: String,
    pub runtime: String,
    pub model: String,
    pub reason: String,
    pub alternatives: Vec<RefusalAlternative>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RefusalAction {
    Retry,
    Cancel,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RefusalAnswerPost {
    pub task_id: TaskId,
    pub call_id: String,
    pub action: RefusalAction,
    #[serde(default)]
    pub runtime: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub request_id: Option<String>,
}

struct Pending {
    request: RefusalRequest,
    sender: SyncSender<RefusalAnswerPost>,
}

/// Holds in-flight safeguard refusals waiting on the user's retry or cancel decision.
#[derive(Default)]
pub struct RefusalBroker {
    pending: Mutex<HashMap<(TaskId, String), Pending>>,
}

impl RefusalBroker {
    pub fn wait(
        &self,
        request: RefusalRequest,
        cancel: &AtomicBool,
        emit: &mut dyn FnMut(RefusalRequest),
    ) -> Option<RefusalAnswerPost> {
        let key = (request.task_id.clone(), request.call_id.clone());
        let (tx, rx) = mpsc::sync_channel(1);
        {
            let mut map = self.pending.lock().unwrap_or_else(|p| p.into_inner());
            map.insert(
                key.clone(),
                Pending {
                    request: request.clone(),
                    sender: tx,
                },
            );
        }
        emit(request);
        let answer = loop {
            if cancel.load(Ordering::Acquire) {
                break None;
            }
            match rx.recv_timeout(Duration::from_millis(25)) {
                Ok(post) => break Some(post),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break None,
            }
        };
        if let Ok(mut map) = self.pending.lock() {
            map.remove(&key);
        }
        answer
    }

    pub fn resolve(&self, post: RefusalAnswerPost) -> Result<(), String> {
        let key = (post.task_id.clone(), post.call_id.clone());
        let sender = {
            let mut map = self.pending.lock().unwrap_or_else(|p| p.into_inner());
            map.remove(&key).map(|p| p.sender)
        };
        let Some(sender) = sender else {
            return Err("No pending refusal matches this task and callId.".into());
        };
        sender
            .send(post)
            .map_err(|_| "The waiting turn is no longer active.".to_owned())
    }

    /// Pending refusal requests currently awaiting user input for `task_id`.
    pub fn pending_for(&self, task_id: &TaskId) -> Vec<RefusalRequest> {
        let Ok(map) = self.pending.lock() else {
            return Vec::new();
        };
        map.values()
            .filter(|entry| &entry.request.task_id == task_id)
            .map(|entry| entry.request.clone())
            .collect()
    }
}

