use std::cell::RefCell;

use ada_domain::DomainEvent;

/// Receives each [`DomainEvent`] as the bus emits it.
///
/// `emit` takes `&self` so a bus can dispatch through a shared reference.
/// Implementations that store events need interior mutability.
pub trait EventSink {
    fn emit(&self, event: &DomainEvent);
}

/// Process-local sink. Tests read it back with [`MemoryEventSink::events`].
///
/// The vec is single-threaded. A re-entrant `emit` on the same sink panics.
/// The bus owns the sink; read it back with [`crate::CommandBus::sink`].
#[derive(Debug, Default)]
pub struct MemoryEventSink {
    events: RefCell<Vec<DomainEvent>>,
}

impl MemoryEventSink {
    pub fn new() -> Self {
        Self::default()
    }

    /// Events in emission order. This clones the vec so the sink can keep it.
    pub fn events(&self) -> Vec<DomainEvent> {
        self.events.borrow().clone()
    }
}

impl EventSink for MemoryEventSink {
    fn emit(&self, event: &DomainEvent) {
        self.events.borrow_mut().push(event.clone());
    }
}
