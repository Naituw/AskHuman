//! iOS channel (docs/specs/ios-channel.md, docs/plans/ios-channel.md).
//!
//! The protocol-level pieces here (crypto, envelope, wire messages) are independent of the daemon so
//! they can be tested against the cross-language fixtures in `ios/Fixtures/wire-v1/`.

pub(crate) mod bonjour;
pub mod connstr;
pub mod crypto;
pub mod device_icon;
pub mod envelope;
pub mod gateway;
pub mod history_view;
pub mod message_refs;
pub mod multiplex;
pub mod preview;
pub mod push;
pub mod qr;
pub mod store;
pub mod todos_view;
pub mod traffic;
pub mod transport;
pub mod views;
pub mod webpush;
pub mod wire;

#[cfg(test)]
mod fixtures;
