//! One delivery plan for capability checks and execution.
mod router;
mod types;

pub(crate) use router::{AgentMessenger, DeliveryAdapter, Transport};
pub(crate) use types::*;
