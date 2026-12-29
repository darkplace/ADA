use std::fmt;

use crate::ProviderError;

/// Failure from [`crate::CommandBus::dispatch`].
///
/// On [`BusError::Provider`], the sink has already received `TaskQueued`,
/// `TaskStarted` and `TaskFailed`. This error does not repeat that sequence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BusError {
    Provider(ProviderError),
}

impl fmt::Display for BusError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Provider(error) => write!(f, "provider failed: {error}"),
        }
    }
}

impl std::error::Error for BusError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Provider(error) => Some(error),
        }
    }
}
