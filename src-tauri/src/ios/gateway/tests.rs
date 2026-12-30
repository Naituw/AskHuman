use std::time::Duration;

use super::testkit::*;
use super::*;
use crate::ios::wire::{self, t};

const SECOND: Duration = Duration::from_secs(1);

// ---------------------------------------------------------------- pairing

#[tokio::test(start_paused = true)]
async fn pairing_activates_the_phone_after_the_user_allows() {
    let fx = Fixture::new().await;
    let phone = fx.pair_phone().await;

    let state = fx.gateway.state().await.unwrap();
    assert_eq!(state.phones.len(), 1);
    assert_eq!(state.phones[0].phone_id, phone.phone_id);
    assert_eq!(state.phones[0].state, "active");
    assert_eq!(state.phones[0].name, "Test iPhone");
    assert_eq!(state.phones[0].push.as_deref(), Some("ok"));
    assert!(state.pairing.is_none(), "ticket is consumed");
    assert!(fx.gateway.is_ready());
}

#[tokio::test(start_paused = true)]
async fn a_failed_key_write_never_sends_pair_accept() {
    let fx = Fixture::new().await;
    let mut phone = TestPhone::connect(&fx).await;
    let info = fx.gateway.pair_start().await.unwrap();
    phone.knock(&info.code).await;
    phone.recv_pair(t::PAIR_PENDING).await;
    std::fs::create_dir(fx.dir.path().join("keys.json")).unwrap();

    let error = fx
        .gateway
        .pair_decision(&info.ticket_id, true)
        .await
        .unwrap_err();
    assert!(error.contains("Could not save phone pairing keys"));
    assert!(!phone.gets(t::PAIR_ACCEPT, SECOND).await);
    let state = fx.gateway.state().await.unwrap();
    assert!(state.phones.is_empty());
    assert_eq!(state.pairing.unwrap().stage, "pending");
}

#[tokio::test(start_paused = true)]
async fn a_failed_replacement_at_pair_done_keeps_the_working_pairing() {
    let fx = Fixture::new().await;
    let mut phone = fx.pair_phone().await;
    let original = phone.keys.clone();
    let info = fx.gateway.pair_start().await.unwrap();
    phone.knock(&info.code).await;
    phone.recv_pair(t::PAIR_PENDING).await;
    let account = crate::secrets::ios_pairing_account(&phone.phone_id);
    fx.gateway
        .cmd
        .send(Cmd::Run(Box::new(move |actor| {
            actor.store.fail_writing_account = Some(account);
        })))
        .unwrap();
    fx.gateway
        .pair_decision(&info.ticket_id, true)
        .await
        .unwrap();
    phone.finish_pairing().await;

    let state = fx.gateway.state().await.unwrap();
    assert!(state
        .last_error
        .unwrap()
        .contains("Could not save phone pairing keys"));
    assert_ne!(state.last_paired_ticket, Some(info.ticket_id));
    assert!(state.pairing.is_none());
    assert_eq!(state.phones[0].key_backend.as_deref(), Some("file"));
    phone.keys = original;
    phone.hello().await;
}

#[tokio::test(start_paused = true)]
async fn android_pairing_keeps_its_identity_without_a_name_or_a_registration() {
    let fx = Fixture::new().await;
    let mut phone = TestPhone::connect(&fx).await;
    phone.name = "  ".into();
    phone.platform = Some("android".into());
    phone.pair(&fx).await;
    let paired = fx.gateway.state().await.unwrap();
    assert_eq!(paired.last_paired_phone_name.as_deref(), Some("Android"));
    let fx = fx.restart().await;
    let state = fx.gateway.state().await.unwrap();
    let phone = &state.phones[0];
    assert_eq!(phone.platform.as_deref(), Some("android"));
    assert_eq!(phone.name, "Android");
    assert!(phone.push.is_none());
    assert_eq!(phone.push_transport.as_deref(), Some("none"));
    assert_eq!(sanitize_name(" ", None), "iPhone");
}

#[tokio::test(start_paused = true)]
async fn pairing_rejection_forgets_everything() {
    let fx = Fixture::new().await;
    let mut phone = TestPhone::connect(&fx).await;
    let info = fx.gateway.pair_start().await.unwrap();
    phone.knock(&info.code).await;
    phone.recv_pair(t::PAIR_PENDING).await;

    fx.gateway
        .pair_decision(&info.ticket_id, false)
        .await
        .unwrap();
    let reject = phone.recv_pair(t::PAIR_REJECT).await;
    assert_eq!(reject.b["reason"], "rejected");
    fx.settle().await;

    let state = fx.gateway.state().await.unwrap();
    assert!(state.phones.is_empty());
    assert!(state.pairing.is_none());
    assert!(!fx.gateway.is_ready());
}

#[tokio::test(start_paused = true)]
async fn a_stranger_without_the_ticket_secret_cannot_knock() {
    let fx = Fixture::new().await;
    let info = fx.gateway.pair_start().await.unwrap();

    // The attacker knows the ticket id (it is part of the topic) but not the secret.
    let mut code = wire::PairCode::decode(&info.code).unwrap();
    code.ts = crypto::b64u(&[9u8; 32]);
    let mut stranger = TestPhone::connect(&fx).await;
    stranger.knock(&code.encode()).await;
    fx.settle().await;
    tokio::time::sleep(SECOND).await;

    let state = fx.gateway.state().await.unwrap();
    assert_eq!(
        state.pairing.unwrap().stage,
        "waiting",
        "the ticket is still available"
    );

    // The real phone can still pair.
    let mut phone = TestPhone::connect(&fx).await;
    phone.knock(&info.code).await;
    phone.recv_pair(t::PAIR_PENDING).await;
}

#[tokio::test(start_paused = true)]
async fn a_ticket_serves_one_phone_only() {
    let fx = Fixture::new().await;
    let info = fx.gateway.pair_start().await.unwrap();
    let mut first = TestPhone::connect(&fx).await;
    first.knock(&info.code).await;
    first.recv_pair(t::PAIR_PENDING).await;

    let mut second = TestPhone::connect(&fx).await;
    second.knock(&info.code).await;
    fx.settle().await;
    let state = fx.gateway.state().await.unwrap();
    assert_eq!(
        state.pairing.unwrap().phone_name.as_deref(),
        Some("Test iPhone")
    );
    assert!(
        second
            .recv_within(t::PAIR_PENDING, Duration::from_secs(1))
            .await
            .is_none(),
        "no second pending"
    );
    // Only the first phone's decision creates a pairing.
    fx.gateway
        .pair_decision(&info.ticket_id, true)
        .await
        .unwrap();
    first.finish_pairing().await;
    fx.settle().await;
    let state = fx.gateway.state().await.unwrap();
    assert_eq!(state.phones.len(), 1);
    assert_eq!(state.phones[0].phone_id, first.phone_id);
}

#[tokio::test(start_paused = true)]
async fn an_unanswered_ticket_expires() {
    let fx = Fixture::new().await;
    fx.gateway.pair_start().await.unwrap();
    assert!(fx.gateway.state().await.unwrap().pairing.is_some());
    tokio::time::sleep(Duration::from_secs(301)).await;
    assert!(fx.gateway.state().await.unwrap().pairing.is_none());
}

#[tokio::test(start_paused = true)]
async fn an_accepted_pairing_that_never_completes_is_forgotten() {
    let fx = Fixture::new().await;
    let mut phone = TestPhone::connect(&fx).await;
    let info = fx.gateway.pair_start().await.unwrap();
    phone.knock(&info.code).await;
    phone.recv_pair(t::PAIR_PENDING).await;
    fx.gateway
        .pair_decision(&info.ticket_id, true)
        .await
        .unwrap();
    phone.recv(t::PAIR_ACCEPT).await;

    let state = fx.gateway.state().await.unwrap();
    assert_eq!(state.phones[0].state, "pendingConfirm");
    assert!(
        !fx.gateway.is_ready(),
        "a half-made pairing carries no requests"
    );

    tokio::time::sleep(Duration::from_secs(125)).await;
    let state = fx.gateway.state().await.unwrap();
    assert!(state.phones.is_empty());
    assert!(state.pairing.is_none());
}

#[tokio::test(start_paused = true)]
async fn a_half_made_pairing_cannot_use_other_messages() {
    let fx = Fixture::new().await;
    let mut phone = TestPhone::connect(&fx).await;
    let info = fx.gateway.pair_start().await.unwrap();
    phone.knock(&info.code).await;
    phone.recv_pair(t::PAIR_PENDING).await;
    fx.gateway
        .pair_decision(&info.ticket_id, true)
        .await
        .unwrap();
    phone.recv(t::PAIR_ACCEPT).await;

    // Before pair.done the phone may not do anything else.
    phone.send(&wire::Ping { t: 1 }).await;
    assert!(!phone.gets(t::PONG, SECOND).await);
}

#[tokio::test(start_paused = true)]
async fn pair_start_requires_a_configured_broker() {
    let fx = Fixture::new().await;
    // Rebuild a gateway with an empty host.
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_with(dir.path().to_path_buf(), false);
    let (transport, events) = fx.broker.connect("mac-x", None, None);
    let mut cfg = test_config();
    cfg.host = String::new();
    let gateway = IosGateway::start(GatewayDeps {
        host: fx.host.clone(),
        cfg,
        store,
        transport,
        events,
        pusher: fx.pusher.clone(),
    });
    assert!(gateway.pair_start().await.is_err());
}

// ---------------------------------------------------------------- connection and presence

#[tokio::test(start_paused = true)]
async fn the_mac_announces_itself_and_clears_it_on_shutdown() {
    let fx = Fixture::new().await;
    let topic = wire::topic_presence(USER, &fx.mac_id);
    let retained = fx.broker.retained(&topic).expect("presence retained");
    let presence: wire::Presence = serde_json::from_slice(&retained).unwrap();
    assert_eq!((presence.o, presence.r.as_str()), (1, "mac"));
    assert!(presence.e.is_some());

    fx.gateway.shutdown().await;
    let retained = fx.broker.retained(&topic).expect("offline marker");
    let presence: wire::Presence = serde_json::from_slice(&retained).unwrap();
    assert_eq!(presence.o, 0);
}

#[tokio::test(start_paused = true)]
async fn phone_presence_is_tracked() {
    let fx = Fixture::new().await;
    let phone = fx.pair_phone().await;
    let view = |state: &GatewayState| (state.phones[0].online, state.phones[0].foreground);

    assert_eq!(view(&fx.gateway.state().await.unwrap()), (false, false));
    phone.set_presence(true, false).await;
    assert_eq!(view(&fx.gateway.state().await.unwrap()), (true, false));
    phone.set_presence(true, true).await;
    assert_eq!(view(&fx.gateway.state().await.unwrap()), (true, true));
    phone.set_presence(false, false).await;
    assert_eq!(view(&fx.gateway.state().await.unwrap()), (false, false));
}

#[tokio::test(start_paused = true)]
async fn a_phone_that_was_online_before_pairing_is_online_right_after() {
    // The retained presence of a phone arrives once, while the Mac is not yet paired with it; a
    // second Mac paired with a phone that is already connected has to remember it.
    let fx = Fixture::new().await;
    let mut phone = TestPhone::connect(&fx).await;
    phone.set_presence(true, true).await;
    phone.pair(&fx).await;

    let state = fx.gateway.state().await.unwrap();
    assert_eq!(
        (state.phones[0].online, state.phones[0].foreground),
        (true, true)
    );

    // Going offline before pairing is remembered as well.
    let mut other = TestPhone::connect(&fx).await;
    other.set_presence(true, true).await;
    other.set_presence(false, false).await;
    other.pair(&fx).await;
    let state = fx.gateway.state().await.unwrap();
    let other_view = state
        .phones
        .iter()
        .find(|p| p.phone_id == other.phone_id)
        .unwrap();
    assert!(!other_view.online);
}

#[tokio::test(start_paused = true)]
async fn a_broker_outage_is_reported_and_the_gateway_recovers_by_itself() {
    let fx = Fixture::new().await;
    let mut phone = fx.pair_phone().await;
    phone.set_presence(true, true).await;
    assert!(fx.gateway.is_ready());

    fx.broker.drop_connection(&format!("mac-{}", fx.mac_id));
    fx.settle().await;
    let state = fx.gateway.state().await.unwrap();
    assert!(!state.connected);
    assert!(state.last_error.is_some());
    assert!(!fx.gateway.is_ready());
    assert!(
        !state.phones[0].online,
        "presence is unknown while disconnected"
    );

    fx.transport.reconnect();
    fx.settle().await;
    let state = fx.gateway.state().await.unwrap();
    assert!(state.connected);
    assert!(state.last_error.is_none());
    assert!(fx.gateway.is_ready());
    // Subscriptions and presence were re-established: the retained phone presence is back and
    // the phone can talk again.
    assert!(state.phones[0].online && state.phones[0].foreground);
    let retained = fx
        .broker
        .retained(&wire::topic_presence(USER, &fx.mac_id))
        .unwrap();
    let presence: wire::Presence = serde_json::from_slice(&retained).unwrap();
    assert_eq!(presence.o, 1);
    phone.send(&wire::Ping { t: 3 }).await;
    phone.recv(t::PONG).await;
}

// ---------------------------------------------------------------- hello and sync

#[tokio::test(start_paused = true)]
async fn hello_is_answered_with_the_state_of_the_mac() {
    let fx = Fixture::new().await;
    let mut phone = fx.pair_phone().await;
    phone.set_presence(true, true).await;
    let ack = phone.hello().await;

    assert_eq!(ack.mac_name, "Test Mac");
    assert_eq!(ack.epoch.len(), 16);
    assert!(ack.caps.new_task);
    assert!(ack.slot.active);
    let inbox: wire::InboxSnapshot = phone.recv_body(t::INBOX_SNAPSHOT).await;
    assert!(inbox.items.is_empty());
    assert_eq!(inbox.epoch, ack.epoch);
    let agents: wire::AgentsSnapshot = phone.recv_body(t::AGENTS_SNAPSHOT).await;
    assert_eq!(agents.epoch, ack.epoch);
    let follow: wire::FollowState = phone.recv_body(t::FOLLOW_STATE).await;
    assert!(follow.keys.is_empty());
    let slot: wire::SlotState = phone.recv_body(t::SLOT_STATE).await;
    assert!(slot.active);
}

#[tokio::test(start_paused = true)]
async fn resync_resends_one_stream() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    phone.clear_queue();
    phone
        .send(&wire::Resync {
            stream: "inbox".into(),
        })
        .await;
    phone.recv(t::INBOX_SNAPSHOT).await;
    assert!(
        !phone
            .gets(t::AGENTS_SNAPSHOT, Duration::from_millis(500))
            .await
    );
}

#[tokio::test(start_paused = true)]
async fn ping_is_answered_with_pong() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    phone.send(&wire::Ping { t: 42 }).await;
    let pong: wire::Pong = phone.recv_body(t::PONG).await;
    assert_eq!(pong.t, 42);
}

// ---------------------------------------------------------------- inbound security

#[tokio::test(start_paused = true)]
async fn garbage_unknown_senders_and_wrong_keys_are_ignored() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    phone.clear_queue();

    phone.send_raw_up(b"not json".to_vec()).await;
    phone.send_raw_up(b"{\"v\":1}".to_vec()).await;

    // Right format, wrong key.
    let topic = wire::topic_up(USER, &fx.mac_id);
    let plain = envelope::Plain::new(t::PING, serde_json::json!({"t": 1}), BASE_MS);
    let forged = envelope::seal_plain(
        &[1u8; 32],
        envelope::Scope::Topic(&topic),
        &phone.phone_id,
        1,
        &plain,
    );
    phone.send_raw_up(forged).await;

    // Unknown sender id.
    let keys = phone.keys.clone().unwrap();
    let stranger = envelope::seal_plain(
        &keys.p2m,
        envelope::Scope::Topic(&topic),
        "stranger",
        1,
        &plain,
    );
    phone.send_raw_up(stranger).await;

    assert!(!phone.gets(t::PONG, Duration::from_secs(1)).await);
    // The legitimate phone still works.
    phone.send(&wire::Ping { t: 7 }).await;
    phone.recv(t::PONG).await;
}

#[tokio::test(start_paused = true)]
async fn replayed_messages_are_processed_once() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    phone.clear_queue();

    let plain = envelope::Plain::new(t::PING, serde_json::json!({"t": 1}), BASE_MS);
    phone.send_plain(plain.clone()).await;
    phone.send_plain(plain).await;
    phone.recv(t::PONG).await;
    assert!(
        !phone.gets(t::PONG, Duration::from_secs(1)).await,
        "duplicate dropped"
    );
}

#[tokio::test(start_paused = true)]
async fn messages_outside_the_clock_window_are_refused() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    phone.clear_queue();

    let stale = envelope::Plain::new(
        t::PING,
        serde_json::json!({"t": 1}),
        BASE_MS - 20 * 60 * 1000,
    );
    phone.send_plain(stale).await;
    let error: wire::ErrorBody = phone.recv_body(t::ERROR).await;
    assert_eq!(error.code, "clock_skew");
    assert!(!phone.gets(t::PONG, Duration::from_millis(500)).await);
}

#[tokio::test(start_paused = true)]
async fn unknown_types_and_malformed_bodies_get_an_error_reply() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    phone.clear_queue();

    phone
        .send_plain(envelope::Plain::new(
            "no.such.type",
            serde_json::json!({}),
            BASE_MS,
        ))
        .await;
    let error: wire::ErrorBody = phone.recv_body(t::ERROR).await;
    assert_eq!(error.code, "unknown_type");

    phone
        .send_plain(envelope::Plain::new(
            t::PING,
            serde_json::json!({"t": "x"}),
            BASE_MS,
        ))
        .await;
    let error: wire::ErrorBody = phone.recv_body(t::ERROR).await;
    assert_eq!(error.code, "bad_request");
}

// ---------------------------------------------------------------- revoking

#[tokio::test(start_paused = true)]
async fn revoking_tells_the_phone_and_removes_the_pairing() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    assert!(fx.gateway.revoke(&phone.phone_id).await);
    phone.recv(t::UNPAIRED).await;

    let state = fx.gateway.state().await.unwrap();
    assert!(state.phones.is_empty());
    assert!(!fx.gateway.is_ready());
    // The keys are gone: anything the phone sends now is ignored.
    phone.send(&wire::Ping { t: 1 }).await;
    assert!(!phone.gets(t::PONG, SECOND).await);
    assert!(!fx.gateway.revoke("nobody").await);
}

#[tokio::test(start_paused = true)]
async fn unpair_from_the_phone_removes_the_pairing() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    phone.send(&wire::Unpair {}).await;
    assert!(fx.gateway.state().await.unwrap().phones.is_empty());
}

#[tokio::test(start_paused = true)]
async fn pairings_survive_a_gateway_restart() {
    let fx = Fixture::new().await;
    let mut phone = fx.pair_phone().await;
    let fx = fx.restart().await;

    let state = fx.gateway.state().await.unwrap();
    assert_eq!(state.phones.len(), 1);
    assert!(fx.gateway.is_ready());

    // The same keys still work and the new epoch differs from the old one.
    phone.set_presence(true, true).await;
    let ack = phone.hello().await;
    assert_eq!(ack.epoch.len(), 16);
}

#[tokio::test(start_paused = true)]
async fn renaming_a_phone_sets_the_alias() {
    let fx = Fixture::new().await;
    let phone = fx.pair_phone().await;
    fx.gateway.rename(&phone.phone_id, "  Work phone\n");
    fx.settle().await;
    let state = fx.gateway.state().await.unwrap();
    assert_eq!(state.phones[0].alias_name.as_deref(), Some("Work phone"));
    assert_eq!(state.phones[0].name, "Test iPhone");
}

#[tokio::test(start_paused = true)]
async fn push_registration_is_stored_and_acknowledged() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    phone.clear_queue();
    phone
        .send(&wire::PushRegister {
            provider: None,
            verified: None,
            handle: "new-handle".into(),
            env: "prod".into(),
            expires_at: BASE_MS / 1000 + 1000,
            p256dh: None,
            auth: None,
        })
        .await;
    let state: wire::PushState = phone.recv_body(t::PUSH_STATE).await;
    assert_eq!(state.status, "ok");
    assert_eq!(state.provider.as_deref(), Some("apns"));
    assert_eq!(state.verified, Some(true));
    assert!(state.reg_generation.is_some());
}

#[tokio::test(start_paused = true)]
async fn apns_accepts_both_handle_versions_at_pairing_and_rotation() {
    for (first, next) in [("v1.first", "v2.next"), ("v2.first", "v1.next")] {
        let fx = Fixture::new().await;
        let mut phone = TestPhone::connect(&fx).await;
        phone.push_handle = Some(first.into());
        phone.pair(&fx).await;
        assert_eq!(
            fx.gateway.state().await.unwrap().phones[0]
                .push_transport
                .as_deref(),
            Some("apns")
        );
        phone
            .send(&wire::PushRegister {
                provider: Some("apns".into()),
                verified: None,
                handle: next.into(),
                env: "prod".into(),
                expires_at: BASE_MS / 1000 + 1000,
                p256dh: None,
                auth: None,
            })
            .await;
        let state: wire::PushState = phone.recv_body(t::PUSH_STATE).await;
        assert_eq!(state.reg_generation, Some(2));
        assert_eq!(state.provider.as_deref(), Some("apns"));
        assert_eq!(state.verified, Some(true));
        assert_eq!(state.probe_status, None);
    }
}

#[tokio::test(start_paused = true)]
async fn phone_icon_syncs_and_supports_local_override_and_mac_info_broadcast() {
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
            traffic_usage: false,
            traffic_sync: false,
            nonce: crypto::new_msg_id(),
            proto: wire::PROTO,
            app_ver: "1.0".into(),
            device_name: "My iPad".into(),
            device_icon: Some("ipad".into()),
            lifecycle_results: true,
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
    let ack: wire::HelloAck = phone.recv_body(t::HELLO_ACK).await;
    assert_eq!(
        ack.mac_icon.as_deref(),
        Some(crate::ios::device_icon::detect_local())
    );
    let state = fx.gateway.state().await.unwrap();
    assert_eq!(state.phones[0].icon.as_deref(), Some("ipad"));
    assert_eq!(state.phones[0].icon_override, None);

    // Local override and reset back to reported icon.
    fx.gateway.set_phone_icon(&phone.phone_id, "iphone");
    fx.settle().await;
    let state = fx.gateway.state().await.unwrap();
    assert_eq!(state.phones[0].icon_override.as_deref(), Some("iphone"));
    fx.gateway.set_phone_icon(&phone.phone_id, "");
    fx.settle().await;
    let state = fx.gateway.state().await.unwrap();
    assert_eq!(state.phones[0].icon_override, None);
    assert_eq!(state.phones[0].icon.as_deref(), Some("ipad"));

    // Updating local Mac icon broadcasts mac.info to live phones.
    phone.clear_queue();
    fx.gateway.update_mac_identity("Studio", "mac-studio");
    let info: wire::MacInfo = phone.recv_body(t::MAC_INFO).await;
    assert_eq!(info.mac_name, "Studio");
    assert_eq!(info.mac_icon.as_deref(), Some("mac-studio"));
}

use crate::ios::crypto;
use crate::ios::envelope;
use crate::ios::store::Store;
