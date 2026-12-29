use ada_domain::{Command, DomainEvent, MessageId, MessageRole, TaskId};

use crate::{CompletionRequest, EventSink, Provider};

/// Events produced by one successful [`CommandBus::dispatch`], in emission order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DispatchOutcome {
    pub events: Vec<DomainEvent>,
}

/// Runs [`Command`] values against a [`Provider`] and an [`EventSink`].
///
/// The bus owns the model and the system prompt. [`Command::StartTask`] carries
/// the task id, the pre-allocated assistant message id and the user prompt. One
/// dispatch samples the clock once, so every event in that call shares the same
/// `at`. The bus never invents a message id: the facade/store owns identity, so
/// a retry cannot silently collide with an earlier row.
#[derive(Debug)]
pub struct CommandBus<P, S> {
    provider: P,
    sink: S,
    model: String,
    system_prompt: String,
    now_millis: fn() -> i64,
}

impl<P, S> CommandBus<P, S> {
    pub fn new(
        provider: P,
        sink: S,
        model: impl Into<String>,
        system_prompt: impl Into<String>,
    ) -> Self {
        Self {
            provider,
            sink,
            model: model.into(),
            system_prompt: system_prompt.into(),
            now_millis: system_now_millis,
        }
    }

    /// Replace the clock. `now_millis` returns Unix time in milliseconds.
    /// The pointer does not capture state and does not allocate.
    pub fn with_clock(mut self, now_millis: fn() -> i64) -> Self {
        self.now_millis = now_millis;
        self
    }

    pub fn provider(&self) -> &P {
        &self.provider
    }

    pub fn sink(&self) -> &S {
        &self.sink
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    pub fn system_prompt(&self) -> &str {
        &self.system_prompt
    }
}

impl<P, S> CommandBus<P, S>
where
    P: Provider,
    S: EventSink,
{
    pub fn dispatch(&self, command: Command) -> Result<DispatchOutcome, crate::BusError> {
        match command {
            Command::StartTask {
                task_id,
                message_id,
                prompt,
            } => self.start_task(task_id, message_id, prompt),
        }
    }

    fn start_task(
        &self,
        task_id: TaskId,
        message_id: MessageId,
        prompt: String,
    ) -> Result<DispatchOutcome, crate::BusError> {
        let at = (self.now_millis)();
        let mut events = Vec::with_capacity(4);
        self.push(
            &mut events,
            DomainEvent::TaskQueued {
                task_id: task_id.clone(),
                at,
            },
        );
        self.push(
            &mut events,
            DomainEvent::TaskStarted {
                task_id: task_id.clone(),
                at,
            },
        );

        let response = match self.provider.complete(CompletionRequest {
            model: self.model.clone(),
            system_prompt: self.system_prompt.clone(),
            user_prompt: prompt,
        }) {
            Ok(response) => response,
            Err(error) => {
                let failed = DomainEvent::TaskFailed {
                    task_id,
                    at,
                    error: error.message.clone(),
                };
                self.push(&mut events, failed);
                return Err(crate::BusError::Provider(error));
            }
        };

        self.push(
            &mut events,
            DomainEvent::MessageAppended {
                task_id: task_id.clone(),
                at,
                message_id,
                role: MessageRole::Assistant,
                body: response.text,
            },
        );
        self.push(&mut events, DomainEvent::TaskCompleted { task_id, at });
        Ok(DispatchOutcome { events })
    }

    fn push(&self, events: &mut Vec<DomainEvent>, event: DomainEvent) {
        self.sink.emit(&event);
        events.push(event);
    }
}

fn system_now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| {
            i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
        })
}
