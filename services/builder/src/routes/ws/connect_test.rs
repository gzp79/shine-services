//! The ws socket of a hub connection: the frames sent to the client, and the hub state its lifecycle
//! leaves behind. The socket is driven through in-memory channels instead of a network connection.

use super::*;
use crate::{
    models::messages::{DisconnectReason, HubEvent},
    routes::ws::ws_config::SocketLimits,
    services::StreamConfig,
    testing::{
        command_stream::TestStreamId,
        hub::{HubEvents, Lifecycle, TestHub, TestHubOptions, TestSession},
        TestMessage,
    },
};
use base64::{engine::general_purpose::STANDARD, Engine};
use futures::channel::mpsc as socket;
use serde::Deserialize;
use shine_infra::sync::RateLimit;
use shine_test::{
    test,
    toxiproxy::{Stream, Toxic, Toxiproxy},
};
use std::{collections::BTreeMap, convert::Infallible};
use tokio::{
    task::JoinHandle,
    time::{timeout, Duration},
};

const WAIT_TIMEOUT: Duration = Duration::from_secs(30);

fn close(code: u16, reason: &'static str) -> WsMessage {
    WsMessage::Close(Some(CloseFrame { code, reason: reason.into() }))
}

fn text_json(frame: &WsMessage) -> serde_json::Value {
    let WsMessage::Text(text) = frame else {
        panic!("expected a text frame, got {frame:?}");
    };
    serde_json::from_str(text.as_str()).unwrap()
}

/// The ids and texts of a chat frame.
fn ping_frame(frame: &WsMessage) -> PingEvent {
    let WsMessage::Text(text) = frame else {
        panic!("expected a text frame, got {frame:?}");
    };

    #[derive(Deserialize)]
    struct WsMessagePing {
        r#type: String,
        id: String,
    }
    let json: WsMessagePing = serde_json::from_str(text.as_str()).unwrap();
    match json.r#type.as_str() {
        "ping" => PingEvent { id: json.id },
        _ => panic!("expected a ping response, got: {text}"),
    }
}

/// Runs [`forward_egress`] over the given hub messages, with the connection ended for `closed`, and returns the
/// frames it sent.
async fn forwarded(messages: Vec<HubMessage>, closed: Option<DisconnectReason>) -> Vec<WsMessage> {
    let (tx, egress) = socket_channel(messages.len().max(1));
    for message in messages {
        tx.try_send(message).unwrap();
    }
    if let Some(reason) = closed {
        tx.close(reason);
    }
    drop(tx);
    let (frames_tx, frames_rx) = socket::unbounded();
    forward_egress(egress, frames_tx, Uuid::nil(), Uuid::nil(), SocketTimeouts::default()).await;
    frames_rx.collect().await
}

#[test]
async fn a_close_reason_ends_the_socket_with_it() {
    let frames = forwarded(
        vec![TestMessage::new_ping("1-0"), HubMessage::Hub(HubEvent::Shutdown)],
        Some(DisconnectReason::Replaced),
    )
    .await;

    // The close beats the queued data.
    assert_eq!(frames, [close(CLOSE_CODE_REPLACED, "replaced")]);
}

#[test]
async fn hub_events_are_not_forwarded() {
    let frames = forwarded(
        vec![
            TestMessage::new_ping("1-0"),
            HubMessage::Hub(HubEvent::Shutdown),
            TestMessage::new_ping("2-0"),
        ],
        None,
    )
    .await;

    // Only the end of the queue without a reason is left to close the socket.
    assert_eq!(frames.len(), 3, "{frames:?}");
    assert_eq!(ping_frame(&frames[0]), PingEvent { id: "1-0".into() });
    assert_eq!(ping_frame(&frames[1]), PingEvent { id: "2-0".into() });
    assert_eq!(frames[2], WsMessage::Close(None));
}

#[test]
async fn the_close_reason_is_not_lost_when_the_queue_is_full() {
    // A slow consumer has a full queue by definition: the reason does not need room in it.
    let (tx, egress) = socket_channel(1);
    tx.try_send(TestMessage::new_ping("1-0")).unwrap();
    assert!(tx.try_send(TestMessage::new_ping("2-0")).is_err());
    assert!(tx.close(DisconnectReason::SlowConsumer));
    drop(tx);

    let (frames_tx, frames_rx) = socket::unbounded();
    forward_egress(egress, frames_tx, Uuid::nil(), Uuid::nil(), SocketTimeouts::default()).await;

    assert_eq!(
        frames_rx.collect::<Vec<_>>().await,
        [close(CLOSE_CODE_TRANSIENT, "slow_consumer")]
    );
}

#[test]
async fn a_socket_ends_its_own_connection_without_the_hub_loop() {
    // The receive task of a socket over its budget ends the connection itself: the hub is not involved.
    let (tx, egress) = socket_channel(1);
    tx.try_send(TestMessage::new_ping("1-0")).unwrap();
    let replies = tx.downgrade();
    end_connection(&replies, DisconnectReason::RateLimited);
    // The hub's own close for the same drop finds the reason set.
    assert!(!tx.close(DisconnectReason::RateLimited));
    drop(tx);

    let (frames_tx, frames_rx) = socket::unbounded();
    forward_egress(egress, frames_tx, Uuid::nil(), Uuid::nil(), SocketTimeouts::default()).await;

    assert_eq!(
        frames_rx.collect::<Vec<_>>().await,
        [close(close_code::POLICY, "rate_limited")]
    );
}

#[test]
async fn every_reason_maps_to_its_close_code() {
    for (reason, code) in [
        (DisconnectReason::Client, close_code::NORMAL),
        (DisconnectReason::Shutdown, close_code::AWAY),
        (DisconnectReason::RateLimited, close_code::POLICY),
        (DisconnectReason::SubscribeRateLimited, close_code::POLICY),
        (DisconnectReason::InvalidFrames, close_code::POLICY),
        (DisconnectReason::Replaced, 4001),
        (DisconnectReason::RegistryInactive, 4001),
        (DisconnectReason::SessionInvalid, 4002),
        (DisconnectReason::HeartbeatInactive, 4000),
        (DisconnectReason::SlowConsumer, 4000),
        (DisconnectReason::DeadChannel, 4000),
    ] {
        assert_eq!(
            forwarded(vec![], Some(reason)).await,
            [close(code, reason.as_str())],
            "{reason}"
        );
    }
}

#[test]
async fn a_queue_ending_without_a_reason_closes_without_a_code() {
    // The queued messages are still sent first.
    let frames = forwarded(vec![TestMessage::new_ping("1-0")], None).await;
    assert_eq!(frames.len(), 2, "{frames:?}");
    assert_eq!(ping_frame(&frames[0]), PingEvent { id: "1-0".into() });
    assert_eq!(frames[1], WsMessage::Close(None));
}

// --- Sockets on a hub ---------------------------------------------------------------------------

struct Client {
    connection_id: Uuid,
    to_server: Option<socket::UnboundedSender<Result<WsMessage, Infallible>>>,
    from_server: socket::UnboundedReceiver<WsMessage>,
    server: JoinHandle<()>,
}

impl Client {
    /// Opens a socket and waits until the hub has registered it.
    async fn open(test: &mut TestHub, user_id: Uuid) -> Self {
        Self::open_with(test, user_id, SocketTimeouts::default(), SocketLimits::default()).await
    }

    async fn open_limited(test: &mut TestHub, user_id: Uuid, limits: SocketLimits) -> Self {
        Self::open_with(test, user_id, SocketTimeouts::default(), limits).await
    }

    async fn open_with(test: &mut TestHub, user_id: Uuid, timeouts: SocketTimeouts, limits: SocketLimits) -> Self {
        let (to_server, server_rx) = socket::unbounded();
        let (server_tx, from_server) = socket::unbounded();
        let server = tokio::spawn(serve_socket(
            server_tx,
            server_rx,
            user_id,
            TestSession::new_random_key(),
            test.hub.clone(),
            SpanContext::empty_context(),
            timeouts,
            limits,
        ));
        let seen = test
            .wait_event(
                None,
                |event| matches!(event, HubEvent::UserConnected { user_id: connected, .. } if *connected == user_id),
            )
            .await
            .expect("the socket was not registered");
        let mut client = Self {
            connection_id: connection_of(&seen, user_id),
            to_server: Some(to_server),
            from_server,
            server,
        };
        let connected = text_json(&client.next_frame().await);
        assert_eq!(connected, serde_json::json!({"type": "connected", "userId": user_id}));
        client
    }

    fn send(&self, text: &str) {
        self.send_frame(WsMessage::Text(text.into()));
    }

    fn send_frame(&self, frame: WsMessage) {
        self.to_server.as_ref().unwrap().unbounded_send(Ok(frame)).unwrap();
    }

    /// The client goes away: its side of the socket ends.
    fn leave(&mut self) {
        self.to_server = None;
    }

    /// Waits until the server side has finished, and returns every frame it sent.
    async fn finished(self) -> Vec<WsMessage> {
        timeout(WAIT_TIMEOUT, self.server)
            .await
            .expect("the server side did not finish")
            .unwrap();
        self.from_server.collect().await
    }

    async fn next_frame(&mut self) -> WsMessage {
        timeout(WAIT_TIMEOUT, self.from_server.next())
            .await
            .expect("no frame from the server")
            .expect("the socket was closed")
    }
}

/// The connection id of the user's socket, from its connect event.
fn connection_of(events: &HubEvents, user_id: Uuid) -> Uuid {
    match events.lifecycle_of(user_id).as_slice() {
        [.., Lifecycle::Connected(connection_id)] => *connection_id,
        other => panic!("no connection of {user_id}: {other:?}"),
    }
}

#[test(serial = "hub-service")]
async fn connected_is_sent_only_after_the_hub_registers_the_socket() {
    const LATENCY_MS: u64 = 150;
    let toxiproxy = Toxiproxy::from_env();
    let _reset = toxiproxy.reset_guard().await;
    let mut test = TestHub::default_from_env().await;
    let proxy = toxiproxy.proxy("redis").await;
    proxy
        .add_toxic(&Toxic::latency("slow", Stream::Downstream, LATENCY_MS))
        .await;

    let user_id = Uuid::new_v4();
    let (to_server, server_rx) = socket::unbounded::<Result<WsMessage, Infallible>>();
    let (server_tx, mut from_server) = socket::unbounded();
    let server = tokio::spawn(serve_socket(
        server_tx,
        server_rx,
        user_id,
        TestSession::new_random_key(),
        test.hub.clone(),
        SpanContext::empty_context(),
        SocketTimeouts::default(),
        SocketLimits::default(),
    ));

    assert!(timeout(Duration::from_millis(75), from_server.next()).await.is_err());
    let seen = test
        .wait_event(
            None,
            |event| matches!(event, HubEvent::UserConnected { user_id: connected, .. } if *connected == user_id),
        )
        .await
        .expect("the hub registers the connection");
    assert_eq!(
        text_json(&from_server.next().await.unwrap()),
        serde_json::json!({"type": "connected", "userId": user_id})
    );
    assert_eq!(seen.lifecycle_of(user_id).len(), 1);

    proxy.remove_toxic("slow").await;
    drop(to_server);
    timeout(WAIT_TIMEOUT, server).await.unwrap().unwrap();
}

#[test(serial = "hub-service")]
async fn a_replaced_socket_is_closed_with_the_reason() {
    let mut test = TestHub::default_from_env().await;
    let user = Uuid::new_v4();

    let first = Client::open(&mut test, user).await;
    let mut second = Client::open(&mut test, user).await;

    assert_eq!(first.finished().await, [close(CLOSE_CODE_REPLACED, "replaced")]);
    test.broadcast(TestMessage::new_ping("1-0")).await.unwrap();
    assert_eq!(ping_frame(&second.next_frame().await), PingEvent { id: "1-0".into() });

    second.leave();
    let second_id = second.connection_id;
    assert_eq!(second.finished().await, [close(close_code::NORMAL, "client")]);
    let seen = test.wait_all_commands().await;
    assert_eq!(seen.lifecycle_of(user), [Lifecycle::Disconnected(second_id)]);
}

#[test(serial = "hub-service")]
async fn a_forced_drop_and_a_shutdown_close_the_sockets_with_their_reason() {
    let mut test = TestHub::default_from_env().await;
    let (dropped_user, other_user) = (Uuid::new_v4(), Uuid::new_v4());

    let dropped_client = Client::open(&mut test, dropped_user).await;
    let other = Client::open(&mut test, other_user).await;

    test.hub
        .request_disconnect(
            dropped_user,
            dropped_client.connection_id,
            DisconnectReason::SessionInvalid,
        )
        .unwrap();
    assert_eq!(
        dropped_client.finished().await,
        [close(CLOSE_CODE_SESSION_INVALID, "session_invalid")]
    );

    test.hub.shutdown().await.unwrap();
    assert_eq!(other.finished().await, [close(close_code::AWAY, "shutdown")]);

    // Once the hub is gone a new socket cannot register, and is closed right away.
    let (to_server, server_rx) = socket::unbounded::<Result<WsMessage, Infallible>>();
    let (server_tx, from_server) = socket::unbounded();
    serve_socket(
        server_tx,
        server_rx,
        Uuid::new_v4(),
        TestSession::new_random_key(),
        test.hub.clone(),
        SpanContext::empty_context(),
        SocketTimeouts::default(),
        SocketLimits::default(),
    )
    .await;
    drop(to_server);
    assert_eq!(from_server.collect::<Vec<_>>().await, []);
}

#[test(serial = "hub-service")]
async fn a_client_leaving_under_traffic_is_not_counted_as_a_drop() {
    let mut test = TestHub::default_from_env().await;

    // Directed sends race the client leaving: the socket must keep its channel until the hub has
    // removed it, or the sends would find it closed and count a dead channel.
    for _ in 0..20 {
        let user = Uuid::new_v4();
        let mut client = Client::open(&mut test, user).await;
        let connection_id = client.connection_id;

        let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
        let sender = {
            let hub = test.hub.clone();
            tokio::spawn(async move {
                let mut seq = 0;
                while !*stop_rx.borrow() {
                    hub.send_to_connection(connection_id, TestMessage::new_ping(format!("{seq}-0")))
                        .await
                        .unwrap();
                    seq += 1;
                    // Paced, so the egress never fills and gets the socket dropped as slow.
                    tokio::time::sleep(Duration::from_micros(200)).await;
                }
            })
        };
        tokio::time::sleep(Duration::from_millis(5)).await;
        client.leave();
        let frames = client.finished().await;
        let _ = stop_tx.send(true);
        sender.await.unwrap();

        assert_eq!(
            frames.last(),
            Some(&close(close_code::NORMAL, "client")),
            "{:?}",
            frames.last()
        );
        let seen = test.wait_all_commands().await;
        assert_eq!(seen.lifecycle_of(user), [Lifecycle::Disconnected(connection_id)]);
        assert!(seen.drops().is_empty());
    }
    assert_eq!(test.hub.stats().await.connections, 0);
}

#[test(serial = "hub-service")]
async fn client_ping_is_broadcast_when_no_target_is_set() {
    let mut test = TestHub::default_from_env().await;
    let user = Uuid::new_v4();
    let mut client = Client::open(&mut test, user).await;

    // Invalid frames are ignored; a ping without a target is broadcast back to every socket.
    client.send("not json");
    client.send(r#"{"type":"unknown"}"#);
    client.send(r#"{"type":"ping","id":"hi"}"#);
    assert_eq!(ping_frame(&client.next_frame().await), PingEvent { id: "hi".into() });

    client.leave();
    assert_eq!(client.finished().await, [close(close_code::NORMAL, "client")]);
    let seen = test.wait_all_commands().await;
    assert!(seen.drops().is_empty());
}

// --- Frame budget ---------------------------------------------------------------------------------

/// Limits whose buckets do not refill within a test.
fn limits(frames: u32, subscribes: u32, violation_limit: u32) -> SocketLimits {
    SocketLimits {
        frames: RateLimit::new(frames, 0.001),
        subscribes: RateLimit::new(subscribes, 0.001),
        warn_at: 0.8,
        violation_limit,
    }
}

fn command_frame(command_id: Uuid) -> String {
    serde_json::json!({
        "type": "streamCommand", "streamId": "chat:s", "commandId": command_id, "command": "AA=="
    })
    .to_string()
}

fn nack(command_id: Uuid, reason: &str) -> serde_json::Value {
    serde_json::json!({"type": "streamNack", "streamId": "chat:s", "commandId": command_id, "reason": reason})
}

/// A frame as json: the content of a text frame, `{"close": [code, reason]}` for a close frame.
fn frame_summary(frame: &WsMessage) -> serde_json::Value {
    match frame {
        WsMessage::Close(Some(frame)) => close_summary(frame.code, frame.reason.as_str()),
        frame => text_json(frame),
    }
}

fn close_summary(code: u16, reason: &str) -> serde_json::Value {
    serde_json::json!({"close": [code, reason]})
}

#[test(serial = "hub-service")]
async fn a_command_over_the_budget_closes_the_socket_without_a_nack_and_a_neighbour_is_untouched() {
    let mut test = TestHub::default_from_env().await;
    let mut neighbour = Client::open(&mut test, Uuid::new_v4()).await;
    let flooder = Client::open_limited(&mut test, Uuid::new_v4(), limits(2, 10, 20)).await;
    let flooder_user = flooder.connection_id;
    let ids: Vec<Uuid> = (0..5).map(|_| Uuid::new_v4()).collect();

    // Two commands pass (the hub has no streams, so it refuses them). The third finds the bucket empty and ends the
    // socket: it gets no answer, and what comes after it is not read. The answers to the first two are not
    // guaranteed to be written before the close.
    for id in &ids {
        flooder.send(&command_frame(*id));
    }
    let frames: Vec<_> = flooder.finished().await.iter().map(frame_summary).collect();
    assert_eq!(frames.last(), Some(&close_summary(close_code::POLICY, "rate_limited")));
    let nacks: Vec<_> = frames.iter().filter(|frame| frame["type"] == "streamNack").collect();
    assert!(
        nacks.len() <= 2 && !nacks.contains(&&nack(ids[2], "rateLimited")),
        "{frames:?}"
    );

    let seen = test.wait_all_commands().await;
    assert_eq!(seen.drops(), BTreeMap::from([(DisconnectReason::RateLimited, 1)]));
    assert_eq!(test.hub.stats().await.connections, 1, "{flooder_user}");
    test.broadcast(TestMessage::new_ping("1-0")).await.unwrap();
    assert_eq!(
        ping_frame(&neighbour.next_frame().await),
        PingEvent { id: "1-0".into() }
    );
}

#[test(serial = "hub-service")]
async fn a_client_is_warned_once_before_its_budget_is_used_up() {
    let mut test = TestHub::default_from_env().await;
    let client = Client::open_limited(&mut test, Uuid::new_v4(), limits(10, 10, 20)).await;

    // Ten commands pass, the eleventh finds the bucket empty. The warning comes with the eighth or ninth, which
    // is still handled.
    for _ in 0..11 {
        client.send(&command_frame(Uuid::new_v4()));
    }
    let frames = client.finished().await;

    // The close beats what is still queued, so the warning is not guaranteed to be written before it.
    let summaries: Vec<_> = frames.iter().map(frame_summary).collect();
    let warning = serde_json::json!({"type": "warning", "reason": "rateLimit"});
    assert!(
        summaries.iter().filter(|frame| **frame == warning).count() <= 1,
        "{summaries:?}"
    );
    assert_eq!(
        summaries.last(),
        Some(&close_summary(close_code::POLICY, "rate_limited"))
    );
}

#[test(serial = "hub-service")]
async fn a_subscribe_over_the_budget_closes_the_socket_with_its_own_reason() {
    let mut test = TestHub::default_from_env().await;
    let client = Client::open_limited(&mut test, Uuid::new_v4(), limits(100, 1, 20)).await;

    // The first subscribe passes (and fails in the hub, which has no streams), the second ends the socket.
    for _ in 0..3 {
        client.send(r#"{"type":"streamSubscribe","streamId":"chat:s"}"#);
    }
    let frames = client.finished().await;
    // The close beats the queued answer, so the failure of the first subscribe is not guaranteed to be written.
    let frames: Vec<_> = frames.iter().map(frame_summary).collect();
    assert_eq!(
        frames.last(),
        Some(&close_summary(close_code::POLICY, "subscribe_rate_limited"))
    );
    assert!(frames.len() <= 2, "{frames:?}");

    let seen = test.wait_all_commands().await;
    assert_eq!(
        seen.drops(),
        BTreeMap::from([(DisconnectReason::SubscribeRateLimited, 1)])
    );
}

#[test(serial = "hub-service")]
async fn frames_that_are_not_requests_close_the_socket_at_the_violation_limit_without_answers() {
    let mut test = TestHub::default_from_env().await;
    let client = Client::open_limited(&mut test, Uuid::new_v4(), limits(100, 10, 3)).await;

    client.send("not json");
    client.send_frame(WsMessage::Binary(Default::default()));
    client.send(r#"{"type":"unknown"}"#);
    client.send("not json");

    assert_eq!(client.finished().await, [close(close_code::POLICY, "invalid_frames")]);
    let seen = test.wait_all_commands().await;
    assert_eq!(seen.drops(), BTreeMap::from([(DisconnectReason::InvalidFrames, 1)]));
}

#[test(serial = "hub-service")]
async fn a_valid_request_between_the_invalid_frames_keeps_the_socket_open() {
    let mut test = TestHub::default_from_env().await;
    let mut client = Client::open_limited(&mut test, Uuid::new_v4(), limits(1000, 10, 3)).await;

    for _ in 0..20 {
        client.send("not json");
        client.send(&command_frame(Uuid::new_v4()));
    }
    for _ in 0..20 {
        assert_eq!(text_json(&client.next_frame().await)["type"], "streamNack");
    }
    assert!(!client.server.is_finished());
}

#[test(serial = "hub-service")]
async fn ping_and_pong_frames_are_not_charged() {
    let mut test = TestHub::default_from_env().await;
    let mut client = Client::open_limited(&mut test, Uuid::new_v4(), limits(1, 10, 2)).await;
    let command_id = Uuid::new_v4();

    for _ in 0..10 {
        client.send_frame(WsMessage::Ping(Default::default()));
        client.send_frame(WsMessage::Pong(Default::default()));
    }
    // The one frame token is still there; using it up is a warning, and the frame is handled.
    client.send(&command_frame(command_id));
    assert_eq!(
        text_json(&client.next_frame().await),
        serde_json::json!({"type": "warning", "reason": "rateLimit"})
    );
    assert_eq!(text_json(&client.next_frame().await), nack(command_id, "notSubscribed"));
    assert!(!client.server.is_finished());
}

#[test(serial = "hub-service")]
async fn frames_that_are_not_valid_requests_are_ignored_without_an_answer() {
    let mut test = TestHub::default_from_env().await;
    let mut client = Client::open(&mut test, Uuid::new_v4()).await;
    let command = |stream_id: &str, command: &str| {
        serde_json::json!({
            "type": "streamCommand", "streamId": stream_id, "commandId": Uuid::new_v4(), "command": command
        })
        .to_string()
    };
    let over_the_size_of_a_command = STANDARD.encode(vec![0u8; MAX_COMMAND_BYTES + 1]);

    for frame in [
        serde_json::json!({"type": "streamSubscribe", "streamId": "has spaces"}).to_string(),
        serde_json::json!({"type": "streamSubscribe", "streamId": ""}).to_string(),
        serde_json::json!({"type": "streamUnsubscribe", "streamId": "has spaces"}).to_string(),
        serde_json::json!({"type": "streamSubscribe"}).to_string(),
        serde_json::json!({"type": "streamCommand", "streamId": "chat:s"}).to_string(),
        serde_json::json!({"type": "unknown"}).to_string(),
        command("has spaces", "AA=="),
        command("chat:s", "!!not base64!!"),
        command("chat:s", &over_the_size_of_a_command),
    ] {
        client.send(&frame);
    }
    client.send_frame(WsMessage::Binary(Default::default()));
    client.send(r#"{"type":"ping","id":"after"}"#);

    // The frames of a socket are handled in order: an answer to one of the above would come before this.
    assert_eq!(ping_frame(&client.next_frame().await), PingEvent { id: "after".into() });
    assert!(!client.server.is_finished(), "the socket was ended");
}

#[test(serial = "hub-service")]
async fn a_command_the_kind_does_not_accept_is_ignored_without_an_answer() {
    let mut test = TestHub::from_env(TestHubOptions {
        with_streams: Some(StreamConfig::test_default()),
        ..TestHubOptions::default()
    })
    .await;
    let mut client = Client::open(&mut test, Uuid::new_v4()).await;
    // A stream of its own: the log is shared between the runs of the tests.
    let stream_id = TestStreamId::new_pixel_map().to_string();
    let paint = |x: u8, y: u8, color: u8| {
        serde_json::json!({
            "type": "streamCommand", "streamId": stream_id, "commandId": Uuid::new_v4(),
            "command": STANDARD.encode(TestMessage::new_paint_command(x, y, color))
        })
        .to_string()
    };
    client.send(&serde_json::json!({"type": "streamSubscribe", "streamId": stream_id}).to_string());
    assert_eq!(text_json(&client.next_frame().await)["type"], "streamSync");

    // A paint off the map and one with a color outside the palette, then a good one.
    client.send(&paint(99, 0, 1));
    client.send(&paint(0, 0, 200));
    client.send(&paint(1, 1, 1));

    // The ignored commands used no version, and no answer came before the delivery of the good one.
    let delivered = text_json(&client.next_frame().await);
    assert_eq!(delivered["type"], "streamCommands");
    assert_eq!(delivered["commands"][0]["version"], 1);
}

// --- Stuck and silent peers ----------------------------------------------------------------------

/// Short limits, so a stuck socket ends in a blink.
fn quick_timeouts() -> SocketTimeouts {
    SocketTimeouts {
        write: Duration::from_millis(100),
        ping_interval: Duration::from_millis(40),
        idle: Duration::from_millis(250),
        send_drain: Duration::from_secs(1),
    }
}

/// A socket of a peer that does not read: no write ever completes.
struct StuckSink;

impl Sink<WsMessage> for StuckSink {
    type Error = Infallible;

    fn poll_ready(
        self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), Infallible>> {
        std::task::Poll::Pending
    }

    fn start_send(self: std::pin::Pin<&mut Self>, _: WsMessage) -> Result<(), Infallible> {
        Ok(())
    }

    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), Infallible>> {
        std::task::Poll::Pending
    }

    fn poll_close(
        self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), Infallible>> {
        std::task::Poll::Pending
    }
}

#[test]
async fn a_peer_that_does_not_read_ends_the_egress_at_the_write_timeout() {
    let (tx, rx) = socket_channel(4);
    tx.try_send(TestMessage::new_ping("1-0")).unwrap();

    // The hub still holds its sender: only the write timeout can end the task.
    timeout(
        WAIT_TIMEOUT,
        forward_egress(rx, StuckSink, Uuid::nil(), Uuid::nil(), quick_timeouts()),
    )
    .await
    .expect("a write that never completes kept the egress alive");
    drop(tx);
}

#[test]
async fn a_peer_that_does_not_read_the_pings_ends_the_egress_too() {
    let (tx, rx) = socket_channel(4);

    timeout(
        WAIT_TIMEOUT,
        forward_egress(rx, StuckSink, Uuid::nil(), Uuid::nil(), quick_timeouts()),
    )
    .await
    .expect("an unanswered ping write kept the egress alive");
    drop(tx);
}

#[test(serial = "hub-service")]
async fn a_silent_peer_is_pinged_and_then_closed_as_idle() {
    let mut test = TestHub::default_from_env().await;
    let user = Uuid::new_v4();
    let client = Client::open_with(&mut test, user, quick_timeouts(), SocketLimits::default()).await;
    let connection_id = client.connection_id;

    let frames = client.finished().await;
    let (last, pings) = frames.split_last().expect("no frames");
    assert_eq!(last, &close(close_code::NORMAL, "client"), "{frames:?}");
    assert!(!pings.is_empty(), "no ping before the socket was closed: {frames:?}");
    assert!(
        pings.iter().all(|frame| matches!(frame, WsMessage::Ping(_))),
        "{frames:?}"
    );

    let seen = test.wait_all_commands().await;
    assert_eq!(seen.lifecycle_of(user), [Lifecycle::Disconnected(connection_id)]);
    assert!(seen.drops().is_empty());
}

#[test(serial = "hub-service")]
async fn a_peer_that_answers_the_pings_is_not_idle() {
    let mut test = TestHub::default_from_env().await;
    let user = Uuid::new_v4();
    let mut client = Client::open_with(&mut test, user, quick_timeouts(), SocketLimits::default()).await;

    // Three times the idle limit, with a pong every 40 ms.
    for _ in 0..19 {
        client
            .to_server
            .as_ref()
            .unwrap()
            .unbounded_send(Ok(WsMessage::Pong(Default::default())))
            .unwrap();
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    assert!(!client.server.is_finished(), "a live peer was closed as idle");

    client.leave();
    let frames = client.finished().await;
    assert_eq!(frames.last(), Some(&close(close_code::NORMAL, "client")), "{frames:?}");
}

// --- Refused connects ------------------------------------------------------------------------------

/// Refuses a socket for `refusal` and returns the frames it sent; the peer answers with its close.
async fn refused(refusal: AdmissionError) -> Vec<WsMessage> {
    let (to_server, server_rx) = socket::unbounded::<Result<WsMessage, Infallible>>();
    let (server_tx, from_server) = socket::unbounded::<WsMessage>();
    to_server.unbounded_send(Ok(WsMessage::Close(None))).unwrap();
    refuse_socket(server_tx, server_rx, Uuid::nil(), &refusal, SocketTimeouts::default()).await;
    from_server.collect().await
}

#[test]
async fn a_connect_over_the_rate_is_refused_with_policy_violation() {
    assert_eq!(
        refused(AdmissionError::RateLimited {
            retry_after: Duration::from_secs(10)
        })
        .await,
        [close(close_code::POLICY, "connect_rate_limited")]
    );
}

#[test]
async fn a_connect_with_no_place_left_is_refused_with_try_again_later() {
    assert_eq!(refused(AdmissionError::Full).await, [close(close_code::AGAIN, "full")]);
}

#[test]
async fn a_refused_socket_gets_the_close_frame_and_ends_when_the_peer_answers() {
    let (to_server, server_rx) = socket::unbounded::<Result<WsMessage, Infallible>>();
    let (server_tx, mut from_server) = socket::unbounded::<WsMessage>();
    let server = tokio::spawn(refuse_socket(
        server_tx,
        server_rx,
        Uuid::nil(),
        &AdmissionError::Full,
        SocketTimeouts::default(),
    ));

    assert_eq!(
        timeout(WAIT_TIMEOUT, from_server.next()).await.unwrap(),
        Some(close(close_code::AGAIN, "full"))
    );
    to_server.unbounded_send(Ok(WsMessage::Close(None))).unwrap();
    timeout(WAIT_TIMEOUT, server)
        .await
        .expect("the socket was not ended")
        .unwrap();
}

#[test]
async fn a_refused_socket_ends_when_the_peer_is_gone() {
    let (to_server, server_rx) = socket::unbounded::<Result<WsMessage, Infallible>>();
    let (server_tx, from_server) = socket::unbounded::<WsMessage>();
    drop(to_server);
    refuse_socket(
        server_tx,
        server_rx,
        Uuid::nil(),
        &AdmissionError::Full,
        SocketTimeouts::default(),
    )
    .await;
    assert_eq!(
        from_server.collect::<Vec<_>>().await,
        [close(close_code::AGAIN, "full")]
    );
}

#[test]
async fn a_refused_socket_does_not_wait_for_a_silent_peer_for_long() {
    // The peer keeps its side open and never answers.
    let (_to_server, server_rx) = socket::unbounded::<Result<WsMessage, Infallible>>();
    let (server_tx, _from_server) = socket::unbounded::<WsMessage>();
    let timeouts = SocketTimeouts {
        send_drain: Duration::from_millis(50),
        ..SocketTimeouts::default()
    };
    timeout(
        WAIT_TIMEOUT,
        refuse_socket(server_tx, server_rx, Uuid::nil(), &AdmissionError::Full, timeouts),
    )
    .await
    .expect("the refused socket held on to a silent peer");
}
