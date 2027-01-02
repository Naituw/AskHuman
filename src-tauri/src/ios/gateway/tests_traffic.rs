use super::testkit::*;
use super::traffic::TRAFFIC_MIN_INTERVAL_MS;
use crate::ios::{crypto, store::Traffic, traffic::TrafficRecord, wire};
use std::time::Duration;

/// A hello of a phone that takes part in the usage ledger.
fn traffic_hello() -> wire::Hello {
    wire::Hello {
        platform: None,
        bg_mqtt_push: false,
        defer_sync: false,
        displayed_request_ids: Vec::new(),
        displayed_overflow: false,
        foreground: None,
        device_kind: None,
        receive_paused: false,
        mac_request_deflate: false,
        mac_full_view: false,
        held_request_ids: Vec::new(),
        traffic_usage: true,
        traffic_sync: false,
        nonce: crypto::new_msg_id(),
        proto: wire::PROTO,
        app_ver: "1".into(),
        device_name: "phone".into(),
        device_icon: None,
        lifecycle_results: false,
        lean_watch: false,
        lean_agents: false,
        compression: false,
        binary: false,
        inline_snapshot: false,
        inline_assets: false,
        message_refs: false,
        agent_refs: false,
        session_marks: false,
    }
}

/// A live phone that has said a ledger-capable hello and received the ledger that goes with the first one.
async fn phone_with_ledger(fx: &Fixture) -> TestPhone {
    let mut phone = fx.pair_phone().await;
    phone.set_presence(true, true).await;
    phone.send(&traffic_hello()).await;
    let _ack: wire::HelloAck = phone.recv_body(wire::t::HELLO_ACK).await;
    let _first: wire::TrafficSync = phone.recv_body("traffic.usage").await;
    phone
}

#[tokio::test(start_paused = true)]
async fn a_capable_phone_merges_owners_and_keeps_the_ledger_after_revocation_and_restart() {
    let fx = Fixture::new().await;
    let mut phone = fx.pair_phone().await;
    phone.set_presence(true, true).await;
    phone
        .send(&wire::Hello {
            platform: None,
            bg_mqtt_push: false,
            defer_sync: false,
            displayed_request_ids: Vec::new(),
            displayed_overflow: false,
            foreground: None,
            device_kind: None,
            receive_paused: false,
            mac_request_deflate: false,
            mac_full_view: false,
            held_request_ids: Vec::new(),
            traffic_usage: true,
            traffic_sync: false,
            nonce: "traffic-test".into(),
            proto: wire::PROTO,
            app_ver: "1".into(),
            device_name: "phone".into(),
            device_icon: None,
            lifecycle_results: false,
            lean_watch: false,
            lean_agents: false,
            compression: false,
            binary: false,
            inline_snapshot: false,
            inline_assets: false,
            message_refs: false,
            agent_refs: false,
            session_marks: false,
        })
        .await;
    let ack: wire::HelloAck = phone.recv_body(wire::t::HELLO_ACK).await;
    assert!(ack.caps.traffic_usage);
    let first: wire::TrafficSync = phone.recv_body("traffic.usage").await;
    let own = first.records.first().unwrap();
    let remote_id = crypto::new_id();
    let remote = TrafficRecord {
        device_kind: crate::ios::traffic::DeviceKind::Mac,
        recorded_from: None,
        uncertain: false,
        broker: own.broker.clone(),
        mac_id: remote_id.clone(),
        mac_name: Some("Other Mac".into()),
        updated_at: own.updated_at,
        counters: Traffic {
            month: own.counters.month.clone(),
            bytes_out: 500,
            ..Traffic::default()
        },
    };
    phone
        .send(&wire::TrafficSync {
            records: vec![remote.clone(), remote.clone()],
            want: false,
        })
        .await;
    fx.settle().await;
    let state = fx.gateway.state().await.unwrap();
    assert_eq!(state.traffic_records.len(), 2);
    assert_eq!(
        state
            .traffic_records
            .iter()
            .find(|r| r.mac_id == remote_id)
            .unwrap()
            .counters
            .bytes_out,
        500
    );
    assert!(fx.gateway.revoke(&phone.phone_id).await);
    let fx = fx.restart().await;
    let state = fx.gateway.state().await.unwrap();
    assert_eq!(
        state
            .traffic_records
            .iter()
            .find(|r| r.mac_id == remote_id)
            .unwrap(),
        &remote
    );
    fx.gateway.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn legacy_hello_does_not_receive_traffic_messages() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    assert!(
        !phone
            .gets("traffic.usage", Duration::from_millis(500))
            .await
    );
    // Not even when it asks: the ledger is for phones that took part in the handshake.
    phone
        .send(&wire::TrafficSync {
            records: vec![],
            want: true,
        })
        .await;
    assert!(
        !phone
            .gets("traffic.usage", Duration::from_millis(500))
            .await
    );
    fx.gateway.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn a_hello_brings_the_ledger_only_when_the_phone_has_not_had_it_for_a_while() {
    let fx = Fixture::new().await;
    let mut phone = phone_with_ledger(&fx).await;

    // Sessions inside the interval do not repeat it.
    for _ in 0..3 {
        phone.clear_queue();
        phone.send(&traffic_hello()).await;
        let _ack: wire::HelloAck = phone.recv_body(wire::t::HELLO_ACK).await;
        assert!(
            !phone.gets("traffic.usage", Duration::from_secs(2)).await,
            "a second session within the interval is not sent the ledger again"
        );
    }

    // What they left pending goes out once the interval has passed, while the phone is live.
    phone.clear_queue();
    tokio::time::sleep(Duration::from_millis(TRAFFIC_MIN_INTERVAL_MS as u64)).await;
    assert!(
        phone.gets("traffic.usage", Duration::from_secs(2)).await,
        "the update that was waiting is sent when the interval is over"
    );

    // A session after a long absence gets it with the hello again.
    phone.clear_queue();
    tokio::time::sleep(Duration::from_millis(
        TRAFFIC_MIN_INTERVAL_MS as u64 + 1_000,
    ))
    .await;
    phone.clear_queue();
    phone.send(&traffic_hello()).await;
    let _ack: wire::HelloAck = phone.recv_body(wire::t::HELLO_ACK).await;
    assert!(
        phone.gets("traffic.usage", Duration::from_secs(2)).await,
        "a hello after the interval brings the ledger"
    );
    fx.gateway.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn a_phone_that_asks_is_answered_at_once_and_the_answer_does_not_ask_back() {
    let fx = Fixture::new().await;
    let mut phone = phone_with_ledger(&fx).await;
    phone.clear_queue();

    // Inside the interval a plain update is not answered.
    phone
        .send(&wire::TrafficSync {
            records: vec![],
            want: false,
        })
        .await;
    assert!(!phone.gets("traffic.usage", Duration::from_secs(2)).await);

    // A request is, with this Mac's own record in it.
    phone
        .send(&wire::TrafficSync {
            records: vec![],
            want: true,
        })
        .await;
    let reply: wire::TrafficSync = phone.recv_body("traffic.usage").await;
    assert!(!reply.want, "an answer does not ask in turn");
    assert!(
        reply
            .records
            .iter()
            .any(|record| record.device_kind == crate::ios::traffic::DeviceKind::Mac),
        "the Mac's own record is in the answer"
    );
    assert!(
        !phone.gets("traffic.usage", Duration::from_secs(30)).await,
        "nothing more follows by itself"
    );

    // The answer counts as the update of this interval: the next hello does not repeat it.
    phone.clear_queue();
    phone.send(&traffic_hello()).await;
    let _ack: wire::HelloAck = phone.recv_body(wire::t::HELLO_ACK).await;
    assert!(!phone.gets("traffic.usage", Duration::from_secs(2)).await);
    fx.gateway.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn a_request_that_arrives_before_a_hello_is_ignored() {
    let fx = Fixture::new().await;
    let mut phone = fx.pair_phone().await;
    phone.set_presence(true, true).await;
    phone
        .send(&wire::TrafficSync {
            records: vec![],
            want: true,
        })
        .await;
    assert!(!phone.gets("traffic.usage", Duration::from_secs(2)).await);
    fx.gateway.shutdown().await;
}
