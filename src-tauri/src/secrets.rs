//! OS keychain wrapper for channel secrets.
//!
//! Channel secrets (DingTalk/Feishu AppSecret, Telegram bot token, Slack bot + app tokens, the iOS
//! broker password; see the `ACCOUNT_*` constants below for the authoritative list) are stored in the platform secret
//! store — macOS login keychain / Windows Credential Manager / Linux Secret Service — instead of
//! plaintext in `config.json`. Each secret is a generic password keyed by a fixed service +
//! account.
//!
//! All operations are best-effort. When the store is unreachable (e.g. a headless Linux box with
//! no Secret Service), callers fall back to plaintext config (see `config.rs`). This module is a
//! thin wrapper; the resolve/migrate/fallback policy lives in `config.rs`.

use keyring::{Entry, Error};

/// Keychain service name (matches the app bundle identifier in `tauri.conf.json`).
const SERVICE: &str = "com.naituw.humaninloop";

/// Account keys for each stored secret (stable; used as the keychain item account name).
pub const ACCOUNT_DINGTALK_SECRET: &str = "channels.dingding.clientSecret";
pub const ACCOUNT_FEISHU_SECRET: &str = "channels.feishu.appSecret";
pub const ACCOUNT_TELEGRAM_TOKEN: &str = "channels.telegram.botToken";
/// Slack Bot Token (`xoxb-…`, Web API) and App-Level Token (`xapp-…`, Socket Mode).
pub const ACCOUNT_SLACK_BOT_TOKEN: &str = "channels.slack.botToken";
pub const ACCOUNT_SLACK_APP_TOKEN: &str = "channels.slack.appToken";
/// Shared MQTT broker password of the iOS channel (pairing keys use `ios.pairing.<phoneId>`).
/// Like every channel secret, the account is the dotted JSON path of the config field
/// (`channels.ios.password`), which the CLI relies on to redact and look up plaintext fallbacks.
pub const ACCOUNT_IOS_BROKER_PASSWORD: &str = "channels.ios.password";
/// Keychain account of one phone pairing's direction keys (`ios::store`).
pub fn ios_pairing_account(phone_id: &str) -> String {
    format!("ios.pairing.{phone_id}")
}

pub fn ios_mesh_peer_account(id: &str) -> String {
    format!("ios.mesh.peer.{id}")
}
pub fn ios_mesh_host_account(id: &str) -> String {
    format!("ios.mesh.host.{id}")
}
pub fn ios_mesh_ticket_account(id: &str) -> String {
    format!("ios.mesh.ticket.{id}")
}

/// The secret store could not be reached (e.g. no Secret Service on a headless Linux box).
/// Callers treat this as "use the plaintext config fallback".
#[derive(Debug, Clone, Copy)]
pub struct Unavailable;

/// Test/CI escape hatch: when `ASKHUMAN_NO_KEYCHAIN` is set (non-empty, != "0"), behave as if the
/// secret store were unreachable — reads report `Unavailable`, writes/deletes no-op as `Unavailable`.
/// Callers then fall back to plaintext config (see `config.rs`) without ever touching the real OS
/// keychain (which is NOT isolated by `$HOME`). This keeps isolated runs — e.g. the perf harness
/// under a throwaway `$HOME` — from reading or clobbering the user's real channel secrets.
///
/// Also forced on for Dev Instance mode (`ASKHUMAN_HOME` set): instance configs must never read
/// or migrate into the user's main keychain (see `docs/specs/dev-instance-parallel.md`).
fn disabled() -> bool {
    if crate::dev_instance::is_dev_instance() || crate::development::routing::is_fixture() {
        return true;
    }
    std::env::var("ASKHUMAN_NO_KEYCHAIN")
        .map(|v| !v.is_empty() && v != "0")
        .unwrap_or(false)
}

fn entry(account: &str) -> Result<Entry, Unavailable> {
    Entry::new(SERVICE, account).map_err(|_| Unavailable)
}

/// Read a secret. `Ok(None)` means "not set"; `Err(Unavailable)` means the store is unreachable.
pub fn get(account: &str) -> Result<Option<String>, Unavailable> {
    if disabled() {
        return Err(Unavailable);
    }
    match entry(account)?.get_password() {
        Ok(v) => Ok(Some(v)),
        Err(Error::NoEntry) => Ok(None),
        Err(_) => Err(Unavailable),
    }
}

pub(crate) fn writes_disabled() -> bool {
    disabled() || crate::development::routing::legacy_system()
}

/// Create or overwrite a secret.
pub fn set(account: &str, value: &str) -> Result<(), Unavailable> {
    if writes_disabled() {
        return Err(Unavailable);
    }
    entry(account)?.set_password(value).map_err(|_| Unavailable)
}

/// Delete a secret. A missing entry counts as success.
pub fn delete(account: &str) -> Result<(), Unavailable> {
    if writes_disabled() {
        return Err(Unavailable);
    }
    match entry(account)?.delete_credential() {
        Ok(()) | Err(Error::NoEntry) => Ok(()),
        Err(_) => Err(Unavailable),
    }
}

/// Whether a secret is currently stored (for the settings "Saved" indicator).
/// Returns false when unset or when the store is unreachable.
pub fn has(account: &str) -> bool {
    matches!(get(account), Ok(Some(_)))
}
