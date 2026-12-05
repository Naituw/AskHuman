use super::{invite::*, wire::*};
use crate::ios::{
    crypto,
    envelope::{self, Format, Opened, Plain, Scope},
    wire::{Msg, CLOCK_SKEW_MS, KID_PAIR},
};
use serde_json::{json, Value};
use std::collections::BTreeSet;

#[test]
fn crypto_and_invite_vectors() {
    let f: Value = serde_json::from_str(include_str!(
        "../../../../ios/Fixtures/multiplex-v1/crypto.json"
    ))
    .unwrap();
    let text = |name: &str| f[name].as_str().unwrap();
    let code: InviteCode = serde_json::from_value(f["invite"].clone()).unwrap();
    assert_eq!(InviteCode::decode(text("code")).unwrap(), code);
    assert_eq!(code.encode(), text("code"));
    let bf = broker_fingerprint("  BROKER.Test ", 8883, " u1");
    code.validate(&bf, 1_800_000_000_000).unwrap();
    assert!(code.validate(&bf, code.x * 1000).is_err());
    assert!(code
        .validate(
            &broker_fingerprint("broker.test", 1883, "u1"),
            1_800_000_000_000
        )
        .is_err());
    assert!(code
        .validate(
            &broker_fingerprint("broker.test", 8883, "U1"),
            1_800_000_000_000
        )
        .is_err());
    let pair = |name| crypto::KeyPair::from_secret_bytes(key_bytes(text(name)).unwrap());
    let h = pair("inviterPrivate");
    let o = pair("joinerPrivate");
    assert_eq!(crypto::b64u(&h.public), code.ek);
    assert_eq!(crypto::b64u(&o.public), text("joinerPublic"));
    let shared = h.diffie_hellman(&o.public).unwrap();
    assert_eq!(Some(shared), o.diffie_hellman(&h.public));
    assert_eq!(crypto::b64u(&shared), text("shared"));
    assert_eq!(claim_id(text("joinerId"), &o.public), text("claimId"));
    let keys = crypto::derive_multiplex_keys(
        &key_bytes(&code.ts).unwrap(),
        &code.m,
        text("joinerId"),
        &code.t,
        &h.public,
        &o.public,
        &shared,
    );
    let actual = [
        keys.inviter_host_m2p,
        keys.inviter_host_p2m,
        keys.joiner_host_m2p,
        keys.joiner_host_p2m,
        keys.sas_key,
    ]
    .map(|k| crypto::b64u(&k));
    assert_eq!(json!(actual), f["keys"]);
    assert_eq!(keys.sas, text("sas"));
    assert!(!format!("{code:?}{keys:?}").contains(&code.ts));
}

#[test]
fn mac_message_catalog_round_trips() {
    let f: serde_json::Map<String, Value> = serde_json::from_str(include_str!(
        "../../../../ios/Fixtures/multiplex-v1/messages.json"
    ))
    .unwrap();
    assert_eq!(
        f.keys().map(String::as_str).collect::<BTreeSet<_>>(),
        MULTIPLEX_TYPES.iter().copied().collect()
    );
    fn check<M: Msg + serde::de::DeserializeOwned>(f: &serde_json::Map<String, Value>) {
        let body = &f[M::TYPE];
        assert_eq!(
            serde_json::from_value::<M>(body.clone())
                .unwrap()
                .to_value(),
            *body
        );
    }
    check::<PeerRequest>(&f);
    check::<PeerAccept>(&f);
    check::<PeerReject>(&f);
    check::<PeerDone>(&f);
    check::<PeerActivity>(&f);
    check::<RequestBodyGet>(&f);
    check::<RequestBodyChunk>(&f);
    check::<TranscriptGet>(&f);
    check::<TranscriptPage>(&f);
    check::<RequestOutcomeGet>(&f);
    check::<RequestOutcomeReply>(&f);
}

#[test]
fn topics_and_window_boundaries() {
    let ticket = crypto::new_id();
    let claim = claim_id("mac", &[7; 32]);
    for phase in [MacPairPhase::Req, MacPairPhase::Res, MacPairPhase::Done] {
        let topic = topic_mac_pair("u1", &ticket, phase, &claim);
        assert_eq!(
            parse_mac_pair_topic("u1", &topic),
            Some((ticket.clone(), phase, claim.clone()))
        );
        assert!(parse_mac_pair_topic("u2", &topic).is_none());
        assert!(parse_mac_pair_topic("u1", &format!("{topic}/more")).is_none());
    }
    assert!(parse_mac_pair_topic("u1", &crate::ios::wire::topic_pair("u1", &ticket)).is_none());
    let (start, now, end) = (10000000, 20000000, 30000000);
    for ts in [start - CLOCK_SKEW_MS, start, now + CLOCK_SKEW_MS] {
        assert!(in_pairing_window(ts, start, end, now));
    }
    assert!(!in_pairing_window(
        start - CLOCK_SKEW_MS - 1,
        start,
        end,
        now
    ));
    assert!(!in_pairing_window(now + CLOCK_SKEW_MS + 1, start, end, now));
    assert!(!in_pairing_window(
        end + CLOCK_SKEW_MS + 1,
        start,
        end,
        end + 100
    ));
}

#[test]
fn downlink_negotiates_deflate_and_opens_binary_blobs() {
    let id = crypto::new_id();
    let key = [17; 32];
    let topic = "ah/u1/d/destination";
    let scope = Scope::Topic(topic);
    let plain = Plain::new("request.new", json!({"body":"abcd".repeat(4000)}), 123);
    for format in [Format::Json, Format::Binary] {
        let bytes = envelope::seal_plain_as(&key, scope, &id, KID_PAIR, &plain, true, format);
        let frame = envelope::parse_frame(&bytes).unwrap();
        assert!(frame.compressed);
        assert!(envelope::open_downlink(&key, topic, &frame, false).is_err());
        assert!(envelope::parse_frame_from_phone(&bytes).is_err());
        assert_eq!(
            envelope::open_downlink(&key, topic, &frame, true).unwrap(),
            Opened::Message(plain.clone())
        );
    }
    let head = Plain::new("asset.chunk", json!({"index":0}), 123);
    let bytes = envelope::seal_blob(&key, scope, &id, KID_PAIR, &head, b"chunk").unwrap();
    let frame = envelope::parse_frame(&bytes).unwrap();
    assert_eq!(
        envelope::open_downlink(&key, topic, &frame, false).unwrap(),
        Opened::Blob {
            head,
            bytes: b"chunk".to_vec()
        }
    );
}
