//! RFC 8291 / RFC 8188 (`aes128gcm`) Web Push encryption and SSRF-hardened direct HTTP delivery
//! for UnifiedPush endpoints (ntfy, Sunup / Mozilla Autopush, NextPush, UP-FCM, etc.).
//!
//! AskHuman never forwards user-supplied UnifiedPush URLs through the public push relay (D9).
//! The paired Mac sends directly to the endpoint registered over the authenticated E2EE link,
//! wrapping AskHuman's already-authenticated inner `ah` envelope inside standard RFC 8291
//! `aes128gcm` encryption so strict Web Push servers accept the payload while keeping the push
//! server completely blind to both metadata and content.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use hkdf::Hkdf;
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_128_GCM};
use ring::agreement::{agree_ephemeral, EphemeralPrivateKey, UnparsedPublicKey, ECDH_P256};
use ring::rand::{SecureRandom, SystemRandom};
use sha2::{Digest, Sha256};

use super::crypto;
use super::envelope::Envelope;
use super::push::PushOutcome;

/// Maximum plaintext length that fits in a single RFC 8291 record within Web Push's 4096-byte body cap:
/// 4096 - 16 (salt) - 4 (rs) - 1 (idlen) - 65 (as_public) - 1 (0x02 delimiter) - 16 (GCM tag).
pub const MAX_WEBPUSH_PLAINTEXT_BYTES: usize = 3993;

const RECORD_SIZE: u32 = 4096;
const P256_UNCOMPRESSED_LEN: usize = 65;
const AUTH_SECRET_LEN: usize = 16;
const SALT_LEN: usize = 16;
const CEK_LEN: usize = 16;
const NONCE_LEN: usize = 12;

/// Direct UnifiedPush delivery request built by the Mac gateway.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnifiedPushDelivery {
    pub endpoint: String,
    pub p256dh: String,
    pub auth: String,
    pub ttl_secs: u32,
    pub urgency: String,
    /// Optional RFC 8030 `Topic` seed (omitted for probes so retries are never collapsed).
    pub topic: Option<String>,
    pub collapse_id: String,
    pub ah: Envelope,
}

/// Validates an unpadded base64url-encoded uncompressed P-256 public key (65 bytes starting with 0x04).
pub fn validate_p256dh(b64u: &str) -> Result<[u8; P256_UNCOMPRESSED_LEN], String> {
    let bytes =
        crypto::b64u_decode(b64u.trim()).ok_or_else(|| "invalid p256dh encoding".to_string())?;
    let arr: [u8; P256_UNCOMPRESSED_LEN] = bytes
        .try_into()
        .map_err(|_| "p256dh must be 65 bytes".to_string())?;
    if arr[0] != 0x04 {
        return Err("p256dh must be an uncompressed P-256 point".to_string());
    }
    Ok(arr)
}

/// Validates an unpadded base64url-encoded 16-byte Web Push authentication secret.
pub fn validate_auth(b64u: &str) -> Result<[u8; AUTH_SECRET_LEN], String> {
    let bytes =
        crypto::b64u_decode(b64u.trim()).ok_or_else(|| "invalid auth encoding".to_string())?;
    bytes
        .try_into()
        .map_err(|_| "auth secret must be 16 bytes".to_string())
}

/// Encrypts `plaintext` using RFC 8291 (`aes128gcm`) for the receiver's `p256dh` public key and `auth` secret.
pub fn encrypt_aes128gcm(
    ua_public: &[u8; P256_UNCOMPRESSED_LEN],
    auth_secret: &[u8; AUTH_SECRET_LEN],
    plaintext: &[u8],
) -> Result<Vec<u8>, String> {
    if plaintext.len() > MAX_WEBPUSH_PLAINTEXT_BYTES {
        return Err("Web Push payload exceeds 4096-byte limit".to_string());
    }
    let rng = SystemRandom::new();
    let mut salt = [0u8; SALT_LEN];
    rng.fill(&mut salt)
        .map_err(|_| "failed to generate Web Push salt".to_string())?;

    let as_private = EphemeralPrivateKey::generate(&ECDH_P256, &rng)
        .map_err(|_| "failed to generate ephemeral P-256 key".to_string())?;
    let as_public_bytes = as_private
        .compute_public_key()
        .map_err(|_| "failed to compute ephemeral P-256 public key".to_string())?;
    let as_public: [u8; P256_UNCOMPRESSED_LEN] = as_public_bytes
        .as_ref()
        .try_into()
        .map_err(|_| "unexpected P-256 public key size".to_string())?;

    let peer = UnparsedPublicKey::new(&ECDH_P256, ua_public);
    let ecdh_secret = agree_ephemeral(as_private, &peer, |shared| {
        let arr: Result<[u8; 32], _> = shared.try_into();
        arr.map_err(|_| "unexpected ECDH secret length".to_string())
    })
    .map_err(|_| "invalid receiver P-256 public key".to_string())??;

    seal_rfc8291(
        &ecdh_secret,
        ua_public,
        &as_public,
        auth_secret,
        &salt,
        RECORD_SIZE,
        plaintext,
    )
}

/// Deterministic RFC 8291 §3.3 / §3.4 key derivation and single-record `aes128gcm` sealing.
fn seal_rfc8291(
    ecdh_secret: &[u8; 32],
    ua_public: &[u8; P256_UNCOMPRESSED_LEN],
    as_public: &[u8; P256_UNCOMPRESSED_LEN],
    auth_secret: &[u8; AUTH_SECRET_LEN],
    salt: &[u8; SALT_LEN],
    record_size: u32,
    plaintext: &[u8],
) -> Result<Vec<u8>, String> {
    // 1. IKM = HKDF-SHA-256(salt = auth_secret, ikm = ecdh_secret, info = "WebPush: info\0" || ua_public || as_public, L = 32)
    let mut key_info = Vec::with_capacity(14 + P256_UNCOMPRESSED_LEN * 2);
    key_info.extend_from_slice(b"WebPush: info\0");
    key_info.extend_from_slice(ua_public);
    key_info.extend_from_slice(as_public);

    let hk_ikm = Hkdf::<Sha256>::new(Some(auth_secret), ecdh_secret);
    let mut ikm = [0u8; 32];
    hk_ikm
        .expand(&key_info, &mut ikm)
        .map_err(|_| "HKDF IKM derivation failed".to_string())?;

    // 2. CEK (16 bytes) and NONCE (12 bytes) from HKDF-SHA-256(salt, ikm)
    let hk_content = Hkdf::<Sha256>::new(Some(salt), &ikm);
    let mut cek = [0u8; CEK_LEN];
    hk_content
        .expand(b"Content-Encoding: aes128gcm\0", &mut cek)
        .map_err(|_| "HKDF CEK derivation failed".to_string())?;
    let mut nonce_bytes = [0u8; NONCE_LEN];
    hk_content
        .expand(b"Content-Encoding: nonce\0", &mut nonce_bytes)
        .map_err(|_| "HKDF nonce derivation failed".to_string())?;

    // 3. Single final record: plaintext || 0x02, sealed with AES-128-GCM (no AAD).
    let mut in_out = Vec::with_capacity(plaintext.len() + 1 + 16);
    in_out.extend_from_slice(plaintext);
    in_out.push(0x02);

    let unbound = UnboundKey::new(&AES_128_GCM, &cek)
        .map_err(|_| "AES-128-GCM key initialization failed".to_string())?;
    let key = LessSafeKey::new(unbound);
    let nonce = Nonce::assume_unique_for_key(nonce_bytes);
    key.seal_in_place_append_tag(nonce, Aad::empty(), &mut in_out)
        .map_err(|_| "AES-128-GCM encryption failed".to_string())?;

    // 4. Content-Coding header: salt(16) || rs(4, BE) || idlen(1, 65) || as_public(65) || ciphertext.
    let mut body = Vec::with_capacity(SALT_LEN + 4 + 1 + P256_UNCOMPRESSED_LEN + in_out.len());
    body.extend_from_slice(salt);
    body.extend_from_slice(&record_size.to_be_bytes());
    body.push(P256_UNCOMPRESSED_LEN as u8);
    body.extend_from_slice(as_public);
    body.extend_from_slice(&in_out);
    Ok(body)
}

/// Formats an RFC 8030 §5.4 `Topic` header value (1..=32 chars of `[A-Za-z0-9_-]`).
pub fn webpush_topic(collapse_id: &str) -> Option<String> {
    let trimmed = collapse_id.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.len() <= 32
        && trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Some(trimmed.to_string());
    }
    let digest = Sha256::digest(trimmed.as_bytes());
    Some(crypto::b64u(&digest[..18]))
}

/// Returns true if an IPv4 address is within RFC 1918 private LAN or RFC 6598 CGNAT/Tailscale ranges.
fn is_private_lan_or_tailnet_v4(ip: Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    a == 10
        || (a == 172 && (16..=31).contains(&b))
        || (a == 192 && b == 168)
        || (a == 100 && (64..=127).contains(&b))
}

/// Returns true if an IPv6 address is Unique Local (RFC 4193 `fc00::/7`) or an IPv4-mapped LAN/Tailnet IP.
fn is_private_lan_or_tailnet_v6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_private_lan_or_tailnet_v4(v4);
    }
    (ip.segments()[0] & 0xfe00) == 0xfc00
}

/// Returns true if an IP address must never be targeted by direct Mac pushes (SSRF defense).
fn is_blocked_ssrf_ip(ip: IpAddr, allow_loopback: bool) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            if v4.is_loopback() {
                return !allow_loopback;
            }
            v4.is_unspecified()
                || v4.is_link_local()
                || v4.is_multicast()
                || v4.is_broadcast()
                || v4.octets()[0] == 0
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_blocked_ssrf_ip(IpAddr::V4(v4), allow_loopback);
            }
            if v6.is_loopback() {
                return !allow_loopback;
            }
            v6.is_unspecified() || v6.is_unicast_link_local() || v6.is_multicast()
        }
    }
}

/// Checks whether a resolved target IP is allowed for the given URL scheme.
pub(crate) fn is_allowed_target_ip(ip: IpAddr, is_https: bool, allow_loopback: bool) -> bool {
    if is_blocked_ssrf_ip(ip, allow_loopback) {
        return false;
    }
    if is_https {
        return true;
    }
    if allow_loopback && ip.is_loopback() {
        return true;
    }
    match ip {
        IpAddr::V4(v4) => is_private_lan_or_tailnet_v4(v4),
        IpAddr::V6(v6) => is_private_lan_or_tailnet_v6(v6),
    }
}

/// Syntax-level SSRF validation for UnifiedPush endpoint URLs (used both at registration and before send).
///
/// Allows `https://` endpoints and private LAN/Tailnet `http://` endpoints; rejects loopback
/// (`localhost`, `127.0.0.0/8`, `::1`), link-local/cloud metadata (`169.254.0.0/16`, `fe80::/10`),
/// public plaintext `http://` IP literals, userinfo credentials, and non-HTTP(S) schemes.
pub fn validate_unifiedpush_url(raw: &str) -> Result<reqwest::Url, String> {
    validate_unifiedpush_url_inner(raw, cfg!(test))
}

fn validate_unifiedpush_url_inner(raw: &str, allow_loopback: bool) -> Result<reqwest::Url, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 2048 {
        return Err("UnifiedPush endpoint URL is empty or too long".to_string());
    }
    let url = reqwest::Url::parse(trimmed)
        .map_err(|_| "UnifiedPush endpoint is not a valid URL".to_string())?;
    let is_https = match url.scheme() {
        "https" => true,
        "http" => false,
        _ => return Err("UnifiedPush endpoint must use https:// or local http://".to_string()),
    };
    if !url.username().is_empty() || url.password().is_some() {
        return Err("UnifiedPush endpoint must not contain embedded credentials".to_string());
    }
    let host = url
        .host_str()
        .ok_or_else(|| "UnifiedPush endpoint is missing a host".to_string())?;
    let host_lower = host.trim_end_matches('.').to_ascii_lowercase();
    if !allow_loopback && (host_lower == "localhost" || host_lower.ends_with(".localhost")) {
        return Err("UnifiedPush endpoint cannot target localhost".to_string());
    }
    if let Ok(ip) = host.trim_matches(['[', ']']).parse::<IpAddr>() {
        if !is_allowed_target_ip(ip, is_https, allow_loopback) {
            return Err(if is_https {
                "UnifiedPush endpoint targets a blocked local or link-local address".to_string()
            } else {
                "Plaintext http:// UnifiedPush endpoints are only allowed on private LAN or Tailnet addresses"
                    .to_string()
            });
        }
    }
    Ok(url)
}

/// Resolves DNS and validates every returned IP before connecting, preventing DNS rebinding and
/// public plaintext `http://` hostname bypasses.
async fn resolve_and_validate(
    url: &reqwest::Url,
    allow_loopback: bool,
) -> Result<(String, Vec<SocketAddr>), String> {
    let host = url
        .host_str()
        .ok_or_else(|| "UnifiedPush endpoint is missing a host".to_string())?;
    let port = url
        .port_or_known_default()
        .ok_or_else(|| "UnifiedPush endpoint has no port".to_string())?;
    let is_https = url.scheme() == "https";

    if let Ok(ip) = host.trim_matches(['[', ']']).parse::<IpAddr>() {
        if !is_allowed_target_ip(ip, is_https, allow_loopback) {
            return Err("UnifiedPush endpoint IP is blocked by security policy".to_string());
        }
        return Ok((host.to_string(), vec![SocketAddr::new(ip, port)]));
    }

    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host, port))
        .await
        .map_err(|_| "failed to resolve UnifiedPush endpoint host".to_string())?
        .collect();
    if addrs.is_empty() {
        return Err("UnifiedPush endpoint host resolved to no addresses".to_string());
    }
    for addr in &addrs {
        if !is_allowed_target_ip(addr.ip(), is_https, allow_loopback) {
            return Err(if is_https {
                "UnifiedPush endpoint resolved to a blocked local or metadata address".to_string()
            } else {
                "Plaintext http:// UnifiedPush endpoint must resolve to a private LAN or Tailnet address"
                    .to_string()
            });
        }
    }
    Ok((host.to_string(), addrs))
}

/// Sends a single RFC 8291 encrypted UnifiedPush POST directly from the Mac to the endpoint.
pub async fn send_direct(delivery: &UnifiedPushDelivery) -> PushOutcome {
    send_direct_inner(delivery, cfg!(test)).await
}

async fn send_direct_inner(delivery: &UnifiedPushDelivery, allow_loopback: bool) -> PushOutcome {
    let url = match validate_unifiedpush_url_inner(&delivery.endpoint, allow_loopback) {
        Ok(u) => u,
        Err(reason) => return PushOutcome::Failed(reason),
    };
    let ua_public = match validate_p256dh(&delivery.p256dh) {
        Ok(k) => k,
        Err(reason) => return PushOutcome::Failed(reason),
    };
    let auth_secret = match validate_auth(&delivery.auth) {
        Ok(a) => a,
        Err(reason) => return PushOutcome::Failed(reason),
    };

    let inner = serde_json::json!({
        "ah": delivery.ah,
        "collapseId": delivery.collapse_id,
    });
    let plaintext = match serde_json::to_vec(&inner) {
        Ok(bytes) => bytes,
        Err(_) => return PushOutcome::Failed("failed to encode push envelope".to_string()),
    };
    let encrypted = match encrypt_aes128gcm(&ua_public, &auth_secret, &plaintext) {
        Ok(body) => body,
        Err(reason) => return PushOutcome::Failed(reason),
    };

    let (host, addrs) = match resolve_and_validate(&url, allow_loopback).await {
        Ok(resolved) => resolved,
        Err(reason) => return PushOutcome::Failed(reason),
    };

    let client = match reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(10))
        .resolve_to_addrs(&host, &addrs)
        .build()
    {
        Ok(c) => c,
        Err(_) => return PushOutcome::Failed("failed to initialize HTTP client".to_string()),
    };

    let topic = delivery.topic.as_deref().and_then(webpush_topic);
    let mut attempt = post_once(&client, &url, delivery, topic.as_deref(), &encrypted).await;
    if attempt.is_err() {
        tokio::time::sleep(Duration::from_millis(500)).await;
        attempt = post_once(&client, &url, delivery, topic.as_deref(), &encrypted).await;
    }
    attempt.unwrap_or_else(PushOutcome::Failed)
}

async fn post_once(
    client: &reqwest::Client,
    url: &reqwest::Url,
    delivery: &UnifiedPushDelivery,
    topic: Option<&str>,
    encrypted: &[u8],
) -> Result<PushOutcome, String> {
    let mut req = client
        .post(url.clone())
        .header("Content-Type", "application/octet-stream")
        .header("Content-Encoding", "aes128gcm")
        .header("TTL", delivery.ttl_secs.to_string())
        .header("Urgency", delivery.urgency.as_str())
        .body(encrypted.to_vec());
    if let Some(t) = topic {
        req = req.header("Topic", t);
    }
    let response = req.send().await.map_err(sanitize_error)?;
    let status = response.status().as_u16();
    Ok(match status {
        200..=299 => PushOutcome::Accepted,
        // RFC 8030 §5: 404 / 410 (and 401 token revocation) indicate the subscription is dead.
        401 | 404 | 410 => PushOutcome::Gone,
        300..=399 => PushOutcome::Failed("endpoint redirect refused".to_string()),
        500..=599 => return Err(format!("endpoint returned {status}")),
        other => PushOutcome::Failed(format!("endpoint returned {other}")),
    })
}

fn sanitize_error(error: reqwest::Error) -> String {
    if error.is_timeout() {
        return "UnifiedPush endpoint did not answer in time".to_string();
    }
    let error = error.without_url();
    let mut text = error.to_string();
    let mut source = std::error::Error::source(&error);
    while let Some(cause) = source {
        text.push_str(": ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Decrypts a single-record RFC 8291 `aes128gcm` message using a known ECDH shared secret.
    fn open_rfc8291_with_shared(
        ecdh_secret: &[u8; 32],
        ua_public: &[u8; P256_UNCOMPRESSED_LEN],
        auth_secret: &[u8; AUTH_SECRET_LEN],
        body: &[u8],
    ) -> Result<Vec<u8>, String> {
        if body.len() < SALT_LEN + 4 + 1 + P256_UNCOMPRESSED_LEN + 1 + 16 {
            return Err("truncated aes128gcm body".into());
        }
        let salt: [u8; SALT_LEN] = body[0..16].try_into().unwrap();
        let _rs = u32::from_be_bytes(body[16..20].try_into().unwrap());
        let idlen = body[20] as usize;
        if idlen != P256_UNCOMPRESSED_LEN {
            return Err("unexpected keyid length".into());
        }
        let as_public: [u8; P256_UNCOMPRESSED_LEN] = body[21..86].try_into().unwrap();
        let mut ciphertext = body[86..].to_vec();

        let mut key_info = Vec::with_capacity(14 + P256_UNCOMPRESSED_LEN * 2);
        key_info.extend_from_slice(b"WebPush: info\0");
        key_info.extend_from_slice(ua_public);
        key_info.extend_from_slice(&as_public);

        let hk_ikm = Hkdf::<Sha256>::new(Some(auth_secret), ecdh_secret);
        let mut ikm = [0u8; 32];
        hk_ikm.expand(&key_info, &mut ikm).unwrap();

        let hk_content = Hkdf::<Sha256>::new(Some(&salt), &ikm);
        let mut cek = [0u8; CEK_LEN];
        hk_content
            .expand(b"Content-Encoding: aes128gcm\0", &mut cek)
            .unwrap();
        let mut nonce_bytes = [0u8; NONCE_LEN];
        hk_content
            .expand(b"Content-Encoding: nonce\0", &mut nonce_bytes)
            .unwrap();

        let key = LessSafeKey::new(UnboundKey::new(&AES_128_GCM, &cek).unwrap());
        let plain_padded = key
            .open_in_place(
                Nonce::assume_unique_for_key(nonce_bytes),
                Aad::empty(),
                &mut ciphertext,
            )
            .map_err(|_| "AES-128-GCM decryption failed".to_string())?;
        let end = plain_padded
            .iter()
            .rposition(|&b| b != 0)
            .ok_or_else(|| "missing record delimiter".to_string())?;
        if plain_padded[end] != 0x02 {
            return Err("invalid final record delimiter".into());
        }
        Ok(plain_padded[..end].to_vec())
    }

    #[test]
    fn matches_official_rfc8291_appendix_a_test_vector() {
        // Official IETF RFC 8291 §5 test vector: "When I grow up, I want to be a watermelon"
        let ua_public = validate_p256dh(
            "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4",
        )
        .unwrap();
        let as_public = validate_p256dh(
            "BP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A8",
        )
        .unwrap();
        let auth_secret = validate_auth("BTBZMqHH6r4Tts7J_aSIgg").unwrap();
        let salt: [u8; 16] = crypto::b64u_decode("DGv6ra1nlYgDCS1FRnbzlw")
            .unwrap()
            .try_into()
            .unwrap();
        // Known ECDH(as_private, ua_public) from RFC 8291 §5:
        let ecdh_secret: [u8; 32] =
            crypto::b64u_decode("kyrL1jIIOHEzg3sM2ZWRHDRB62YACZhhSlknJ672kSs")
                .unwrap()
                .try_into()
                .unwrap();
        let plaintext = b"When I grow up, I want to be a watermelon";

        let actual = seal_rfc8291(
            &ecdh_secret,
            &ua_public,
            &as_public,
            &auth_secret,
            &salt,
            4096,
            plaintext,
        )
        .unwrap();
        let expected = crypto::b64u_decode(
            "DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A_yl95bQpu6cVPTpK4Mqgkf1CXztLVBSt2Ks3oZwbuwXPXLWyouBWLVWGNWQexSgSxsj_Qulcy4a-fN",
        )
        .unwrap();
        assert_eq!(actual, expected);

        let opened =
            open_rfc8291_with_shared(&ecdh_secret, &ua_public, &auth_secret, &actual).unwrap();
        assert_eq!(opened, plaintext);
    }

    #[test]
    fn url_and_ip_policy_blocks_ssrf_and_allows_https_and_private_lan_http() {
        // Production policy (allow_loopback = false)
        assert!(validate_unifiedpush_url_inner("https://ntfy.example.com/up_token", false).is_ok());
        assert!(validate_unifiedpush_url_inner(
            "https://updates.push.services.mozilla.com/wpush/v2/abc",
            false
        )
        .is_ok());
        for private_ip in [
            Ipv4Addr::new(192, 168, 1, 50),
            Ipv4Addr::new(10, 0, 0, 12),
            Ipv4Addr::new(172, 16, 4, 2),
            Ipv4Addr::new(100, 100, 10, 2),
        ] {
            let candidate = format!("http://{private_ip}:8080/up_token");
            assert!(
                validate_unifiedpush_url_inner(&candidate, false).is_ok(),
                "expected private address {candidate} to be allowed"
            );
        }
        assert!(
            validate_unifiedpush_url_inner("http://[fd7a:115c:a1e0::1]:8080/up_token", false)
                .is_ok()
        );

        // Blocked SSRF & plaintext public targets
        for bad in [
            "http://127.0.0.1:8080/up",
            "https://127.0.0.1/up",
            "https://localhost/up",
            "http://sub.localhost:9000/up",
            "https://[::1]/up",
            "http://169.254.169.254/latest/meta-data/",
            "https://169.254.169.254/up",
            "http://[fe80::1]/up",
            "http://0.0.0.0/up",
            "http://198.51.100.10/up",
            "ftp://ntfy.example.com/up",
            "https://user:pass@ntfy.example.com/up",
        ] {
            assert!(
                validate_unifiedpush_url_inner(bad, false).is_err(),
                "expected {bad} to be rejected"
            );
        }

        // IPv4-mapped IPv6 bypass attempts
        let mapped_loopback: IpAddr = "::ffff:127.0.0.1".parse().unwrap();
        let mapped_metadata: IpAddr = "::ffff:169.254.169.254".parse().unwrap();
        let mapped_lan = IpAddr::V6(Ipv4Addr::new(192, 168, 1, 5).to_ipv6_mapped());
        assert!(!is_allowed_target_ip(mapped_loopback, true, false));
        assert!(!is_allowed_target_ip(mapped_metadata, true, false));
        assert!(is_allowed_target_ip(mapped_lan, false, false));
    }

    #[test]
    fn webpush_topic_obeys_rfc8030_length_and_charset() {
        assert_eq!(webpush_topic("rq-abc_123").as_deref(), Some("rq-abc_123"));
        let long = webpush_topic("rq-00000000-1111-2222-3333-444455556666-extra").unwrap();
        assert!(long.len() <= 32);
        assert!(long
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'));
        assert_eq!(webpush_topic("   "), None);
    }

    #[tokio::test]
    async fn direct_post_sends_rfc8291_body_headers_and_refuses_redirects() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let rng = SystemRandom::new();
        let ua_private = EphemeralPrivateKey::generate(&ECDH_P256, &rng).unwrap();
        let ua_public: [u8; 65] = ua_private
            .compute_public_key()
            .unwrap()
            .as_ref()
            .try_into()
            .unwrap();
        let auth_secret = [0x5Au8; 16];

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/up_test_topic", listener.local_addr().unwrap());

        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 8192];
            let n = socket.read(&mut buf).await.unwrap();
            let req = buf[..n].to_vec();
            let resp = b"HTTP/1.1 201 Created\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            socket.write_all(resp).await.unwrap();
            socket.shutdown().await.unwrap();
            req
        });

        let delivery = UnifiedPushDelivery {
            endpoint: endpoint.clone(),
            p256dh: crypto::b64u(&ua_public),
            auth: crypto::b64u(&auth_secret),
            ttl_secs: 86400,
            urgency: "high".into(),
            topic: Some("rq-123".into()),
            collapse_id: "rq-123".into(),
            ah: Envelope {
                v: 1,
                f: "mac123".into(),
                k: 1,
                n: "nonce".into(),
                c: "cipher".into(),
                z: None,
            },
        };

        let outcome = send_direct(&delivery).await;
        assert_eq!(outcome, PushOutcome::Accepted);

        let raw_req = server.await.unwrap();
        let split = raw_req
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .expect("HTTP header separator");
        let headers = String::from_utf8_lossy(&raw_req[..split]).to_ascii_lowercase();
        let body = &raw_req[split + 4..];

        assert!(headers.starts_with("post /up_test_topic http/1.1"));
        assert!(headers.contains("content-encoding: aes128gcm"));
        assert!(headers.contains("ttl: 86400"));
        assert!(headers.contains("urgency: high"));
        assert!(headers.contains("topic: rq-123"));

        // Verify the receiver can actually ECDH-decrypt the live HTTP POST body!
        let as_public = &body[21..86];
        let shared: [u8; 32] = agree_ephemeral(
            ua_private,
            &UnparsedPublicKey::new(&ECDH_P256, as_public),
            |s| s.try_into().unwrap(),
        )
        .unwrap();
        let decrypted = open_rfc8291_with_shared(&shared, &ua_public, &auth_secret, body).unwrap();
        let json: serde_json::Value = serde_json::from_slice(&decrypted).unwrap();
        assert_eq!(json["collapseId"], "rq-123");
        assert_eq!(json["ah"]["f"], "mac123");
        assert_eq!(json["ah"]["c"], "cipher");

        // Verify 302 redirect is strictly refused (never followed) and 410 maps to Gone.
        for (status, expected) in [
            (
                "302 Found\r\nLocation: http://127.0.0.1:9999/secret",
                PushOutcome::Failed("endpoint redirect refused".into()),
            ),
            ("410 Gone", PushOutcome::Gone),
            ("404 Not Found", PushOutcome::Gone),
        ] {
            let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let ep = format!("http://{}/up", l.local_addr().unwrap());
            tokio::spawn(async move {
                let (mut s, _) = l.accept().await.unwrap();
                let mut b = [0u8; 4096];
                let _ = s.read(&mut b).await;
                let r =
                    format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                let _ = s.write_all(r.as_bytes()).await;
                let _ = s.shutdown().await;
            });
            let mut d = delivery.clone();
            d.endpoint = ep;
            assert_eq!(send_direct(&d).await, expected, "{status}");
        }
    }
}
