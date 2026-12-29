//! Synchronous command bus for the ADA S0 skeleton.
//!
//! A [`CommandBus`] turns one [`ada_domain::Command`] into an ordered
//! [`ada_domain::DomainEvent`] sequence and asks a [`Provider`] for the
//! assistant text. It does not orchestrate tools, approvals or subagents, and
//! it does not open a database, use the network, spawn a thread or sleep.

#![forbid(unsafe_code)]

mod bus;
mod error;
mod provider;
mod sink;

pub use bus::{CommandBus, DispatchOutcome};
pub use error::BusError;
pub use provider::{CompletionRequest, CompletionResponse, Provider, ProviderError, Usage};
pub use sink::{EventSink, MemoryEventSink};
