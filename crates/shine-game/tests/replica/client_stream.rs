use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
use shine_game::replica::{
    encode_snapshot, ApplyResult, ClientStream, CommandEnvelope, PixelMapCommand, PixelMapState, Replica, StreamId,
    StreamKind, StreamStatus, SubmitError, PIXEL_MAP_WIDTH,
};
use shine_test::test;
use uuid::Uuid;

const ME: u128 = 100;
const OTHER: u128 = 200;

fn id(n: u128) -> Uuid {
    Uuid::from_u128(n)
}

fn paint(x: u8, y: u8, color: u8) -> PixelMapCommand {
    PixelMapCommand::Paint { x, y, color }
}

fn at(state: &PixelMapState, x: usize, y: usize) -> u8 {
    state.pixels[y * PIXEL_MAP_WIDTH + x]
}

/// The server side of the protocol: a real replica that makes genuine frames.
struct Server {
    replica: Replica<PixelMapState>,
    entries: Vec<Value>,
}

impl Server {
    fn new() -> Self {
        Self {
            replica: Replica::new(),
            entries: Vec::new(),
        }
    }

    fn append(&mut self, command_id: u128, user: u128, command: PixelMapCommand) {
        let envelope = CommandEnvelope::new(
            self.replica.version() + 1,
            id(command_id),
            id(user),
            self.replica.chain_hash(),
            command.clone(),
            0,
        );
        self.replica.apply_next(&envelope).unwrap();
        self.entries.push(json!({
            "version": envelope.header.version, "commandId": id(command_id), "userId": id(user),
            "command": STANDARD.encode(postcard::to_allocvec(&command).unwrap())
        }));
    }

    fn snapshot(&self) -> Value {
        let checkpoint = self.replica.checkpoint();
        json!({
            "version": checkpoint.version,
            "chainHash": format!("{:016x}", checkpoint.chain_hash),
            "stateHash": format!("{:016x}", checkpoint.state_hash),
            "data": STANDARD.encode(encode_snapshot(self.replica.state()).unwrap()),
        })
    }

    fn sync(&self, snapshot: Option<Value>, tail_from: usize) -> String {
        json!({"type": "streamSync", "streamId": "pixel-map:s", "snapshot": snapshot, "commands": self.entries[tail_from..]})
            .to_string()
    }

    fn commands(&self, from: usize) -> String {
        json!({"type": "streamCommands", "streamId": "pixel-map:s", "commands": self.entries[from..]}).to_string()
    }

    fn checkpoint(&self) -> String {
        let checkpoint = self.replica.checkpoint();
        json!({
            "type": "streamCheckpoint", "streamId": "pixel-map:s", "version": checkpoint.version,
            "stateHash": format!("{:016x}", checkpoint.state_hash)
        })
        .to_string()
    }
}

fn client() -> ClientStream<PixelMapState> {
    ClientStream::new(StreamId::new(StreamKind::PixelMap, "s").unwrap(), id(ME))
}

fn live_client(server: &Server) -> ClientStream<PixelMapState> {
    let mut client = client();
    client.apply_message(&server.sync(None, 0));
    assert_eq!(client.status(), StreamStatus::Live);
    client
}

fn nack(command: u128, reason: &str) -> String {
    json!({"type": "streamNack", "streamId": "pixel-map:s", "commandId": id(command), "reason": reason}).to_string()
}

fn frame_type(frame: &str) -> String {
    serde_json::from_str::<Value>(frame).unwrap()["type"]
        .as_str()
        .unwrap()
        .to_string()
}

#[test]
fn the_subscribe_frame_names_the_stream() {
    let frame: Value = serde_json::from_str(&client().subscribe_frame()).unwrap();

    assert_eq!(frame, json!({"type": "streamSubscribe", "streamId": "pixel-map:s"}));
}

#[test]
fn waiting_until_the_first_sync_then_live() {
    let mut server = Server::new();
    server.append(1, OTHER, paint(1, 1, 5));
    let mut client = client();

    assert_eq!(client.status(), StreamStatus::Waiting);
    assert_eq!(client.submit(id(1), paint(0, 0, 1)), Err(SubmitError::NotLive));

    client.apply_message(&server.sync(None, 0));

    assert_eq!(client.status(), StreamStatus::Live);
    assert_eq!(client.version(), 1);
    assert_eq!(at(&client.view(), 1, 1), 5);
}

#[test]
fn a_sync_with_a_snapshot_and_a_tail_rebuilds_the_state() {
    let mut server = Server::new();
    server.append(1, OTHER, paint(1, 1, 5));
    server.append(2, OTHER, paint(2, 2, 6));
    let snapshot = server.snapshot();
    server.append(3, OTHER, paint(3, 3, 7));
    let mut client = client();

    client.apply_message(&server.sync(Some(snapshot), 2));

    assert_eq!(client.status(), StreamStatus::Live);
    assert_eq!(client.version(), 3);
    assert_eq!(client.view(), *server.replica.state());
}

#[test]
fn a_snapshot_that_does_not_match_its_hash_leaves_the_stream_desynced() {
    let mut server = Server::new();
    server.append(1, OTHER, paint(1, 1, 5));
    let mut snapshot = server.snapshot();
    snapshot["stateHash"] = json!("0000000000000001");
    let mut client = client();

    let out = client.apply_message(&server.sync(Some(snapshot), 1));

    assert_eq!(client.status(), StreamStatus::Desynced);
    assert_eq!(out, ApplyResult::Applied);
}

#[test]
fn a_second_sync_replaces_the_state_and_moves_the_revision() {
    let mut server = Server::new();
    server.append(1, OTHER, paint(1, 1, 5));
    let mut client = live_client(&server);
    let before = client.revision();
    server.append(2, OTHER, paint(2, 2, 6));

    client.apply_message(&server.sync(None, 0));

    assert_eq!(client.version(), 2);
    assert_ne!(client.revision(), before);
}

#[test]
fn a_local_command_is_shown_at_once_and_stays_pending() {
    let server = Server::new();
    let mut client = live_client(&server);

    let frame = client.submit(id(1), paint(4, 5, 9)).unwrap();

    let sent: Value = serde_json::from_str(&frame).unwrap();
    assert_eq!(sent["type"], "streamCommand");
    assert_eq!(sent["streamId"], "pixel-map:s");
    assert_eq!(sent["commandId"], json!(id(1)));
    // Variant 0, then the fields: `Paint { x: 4, y: 5, color: 9 }`.
    assert_eq!(
        STANDARD.decode(sent["command"].as_str().unwrap()).unwrap(),
        [0, 4, 5, 9]
    );
    assert_eq!(at(&client.view(), 4, 5), 9);
    assert_eq!(client.pending_count(), 1);
    assert_eq!(client.version(), 0);
    assert_eq!(at(client.confirmed(), 4, 5), 0);
}

#[test]
fn a_confirmed_command_clears_its_pending() {
    let mut server = Server::new();
    let mut client = live_client(&server);
    client.submit(id(1), paint(4, 5, 9)).unwrap();
    server.append(1, ME, paint(4, 5, 9));

    client.apply_message(&server.commands(0));

    assert_eq!(client.pending_count(), 0);
    assert_eq!(client.version(), 1);
    assert_eq!(at(client.confirmed(), 4, 5), 9);
    assert_eq!(client.view(), *client.confirmed());
}

#[test]
fn a_foreign_command_on_the_same_cell_does_not_hide_a_pending_one() {
    let mut server = Server::new();
    let mut client = live_client(&server);
    client.submit(id(1), paint(2, 2, 9)).unwrap();
    server.append(2, OTHER, paint(2, 2, 3));

    client.apply_message(&server.commands(0));

    assert_eq!(at(client.confirmed(), 2, 2), 3);
    assert_eq!(at(&client.view(), 2, 2), 9);

    server.append(1, ME, paint(2, 2, 9));
    client.apply_message(&server.commands(1));

    assert_eq!(client.pending_count(), 0);
    assert_eq!(at(client.confirmed(), 2, 2), 9);
}

#[test]
fn a_nack_drops_the_pending_and_the_view_reverts() {
    let server = Server::new();
    let mut client = live_client(&server);
    client.submit(id(1), paint(4, 5, 9)).unwrap();
    let before = client.revision();

    client.apply_message(&nack(1, "invalid"));

    assert_eq!(client.pending_count(), 0);
    assert_eq!(at(&client.view(), 4, 5), 0);
    assert_ne!(client.revision(), before);
}

#[test]
fn a_nack_of_an_unknown_command_changes_nothing() {
    let server = Server::new();
    let mut client = live_client(&server);
    client.submit(id(1), paint(4, 5, 9)).unwrap();
    let before = client.revision();

    client.apply_message(&nack(9, "failed"));

    assert_eq!(client.pending_count(), 1);
    assert_eq!(client.revision(), before);
}

#[test]
fn nacks_for_not_being_subscribed_ask_for_one_sync_not_one_for_each_command() {
    let server = Server::new();
    let mut client = live_client(&server);
    for n in 1..=3 {
        client.submit(id(n), paint(n as u8, 0, 1)).unwrap();
    }

    let out = (1..=3)
        .filter(|n| client.apply_message(&nack(*n, "notSubscribed")) == ApplyResult::Resubscribe)
        .count();

    assert_eq!(out, 1);
    assert_eq!(client.pending_count(), 0);
}

#[test]
fn a_rate_limited_command_is_dropped_and_not_sent_again() {
    let server = Server::new();
    let mut client = live_client(&server);
    client.submit(id(1), paint(4, 5, 9)).unwrap();

    let out = client.apply_message(&nack(1, "rateLimited"));

    assert_eq!(out, ApplyResult::Applied);
    assert_eq!(client.pending_count(), 0);
    assert_eq!(client.status(), StreamStatus::Live);
}

#[test]
fn a_rate_limited_subscribe_leaves_the_stream_desynced() {
    let server = Server::new();
    let mut client = live_client(&server);
    let failed = json!({"type": "streamSubscribeFailed", "streamId": "pixel-map:s", "reason": "rateLimited"});

    let out = client.apply_message(&failed.to_string());

    assert_eq!(out, ApplyResult::Applied);
    assert_eq!(client.status(), StreamStatus::Desynced);
}

#[test]
fn an_unauthorized_subscribe_is_not_retryable_until_resync() {
    let server = Server::new();
    let mut client = live_client(&server);
    let failed = |reason: &str| {
        json!({"type": "streamSubscribeFailed", "streamId": "pixel-map:s", "reason": reason}).to_string()
    };

    client.apply_message(&failed("rateLimited"));
    assert!(client.is_retryable());

    client.apply_message(&failed("unauthorized"));
    assert!(!client.is_retryable());

    client.resync();
    assert!(client.is_retryable());
}

#[test]
fn a_nack_for_not_being_subscribed_subscribes_again() {
    let server = Server::new();
    let mut client = live_client(&server);
    client.submit(id(1), paint(4, 5, 9)).unwrap();

    let out = client.apply_message(&nack(1, "notSubscribed"));

    assert_eq!(out, ApplyResult::Resubscribe);
    assert_eq!(client.status(), StreamStatus::Waiting);
}

#[test]
fn a_sync_drops_the_pending_commands_it_does_not_contain_and_counts_them() {
    let mut server = Server::new();
    let mut client = live_client(&server);
    client.submit(id(1), paint(1, 1, 1)).unwrap();
    client.submit(id(2), paint(2, 2, 2)).unwrap();
    client.submit(id(3), paint(3, 3, 3)).unwrap();
    server.append(1, ME, paint(1, 1, 1));

    let out = client.apply_message(&server.sync(None, 0));

    assert_eq!(out, ApplyResult::Applied);
    assert_eq!(client.pending_count(), 0);
    assert_eq!(client.dropped_count(), 2);
    assert_eq!(at(&client.view(), 1, 1), 1);
    assert_eq!(at(&client.view(), 2, 2), 0);
}

#[test]
fn a_reset_waits_for_the_next_sync_and_keeps_the_view() {
    let mut server = Server::new();
    server.append(1, OTHER, paint(1, 1, 5));
    let mut client = live_client(&server);
    client.submit(id(1), paint(2, 2, 6)).unwrap();

    client.apply_message(&json!({"type": "streamReset", "streamId": "pixel-map:s"}).to_string());

    assert_eq!(client.status(), StreamStatus::Waiting);
    assert_eq!(at(&client.view(), 1, 1), 5);
    assert_eq!(at(&client.view(), 2, 2), 6);
    assert_eq!(client.submit(id(2), paint(0, 0, 1)), Err(SubmitError::NotLive));

    client.apply_message(&server.sync(None, 0));
    assert_eq!(client.status(), StreamStatus::Live);
}

#[test]
fn desynced_stops_submits_and_the_next_sync_drops_the_pending() {
    let server = Server::new();
    let mut client = live_client(&server);
    client.submit(id(1), paint(2, 2, 6)).unwrap();

    client.apply_message(&json!({"type": "streamDesynced", "streamId": "pixel-map:s"}).to_string());

    assert_eq!(client.status(), StreamStatus::Desynced);
    assert_eq!(client.submit(id(2), paint(0, 0, 1)), Err(SubmitError::NotLive));
    assert_eq!(client.pending_count(), 1);

    let out = client.apply_message(&server.sync(None, 0));
    assert_eq!(client.status(), StreamStatus::Live);
    assert_eq!(out, ApplyResult::Applied);
    assert_eq!(client.pending_count(), 0);
    assert_eq!(client.dropped_count(), 1);
}

#[test]
fn a_subscribe_failure_leaves_the_stream_desynced() {
    let mut client = client();

    client.apply_message(
        &json!({"type": "streamSubscribeFailed", "streamId": "pixel-map:s", "reason": "kindMismatch"}).to_string(),
    );

    assert_eq!(client.status(), StreamStatus::Desynced);
}

#[test]
fn a_matching_checkpoint_is_silent() {
    let mut server = Server::new();
    let mut client = live_client(&server);
    server.append(1, OTHER, paint(1, 1, 5));
    client.apply_message(&server.commands(0));
    let before = client.revision();

    let result = client.apply_message(&server.checkpoint());

    assert_eq!(result, ApplyResult::Applied);
    assert_eq!(client.status(), StreamStatus::Live);
    assert_eq!(client.revision(), before);
}

#[test]
fn a_checkpoint_behind_the_client_is_still_checked() {
    let mut server = Server::new();
    let mut client = live_client(&server);
    server.append(1, OTHER, paint(1, 1, 5));
    let checkpoint = server.checkpoint();
    server.append(2, OTHER, paint(2, 2, 6));
    client.apply_message(&server.commands(0));
    let mut bad: Value = serde_json::from_str(&checkpoint).unwrap();
    bad["stateHash"] = json!("0000000000000001");

    let result = client.apply_message(&bad.to_string());

    assert_eq!(result, ApplyResult::Diverged);
    assert_eq!(client.status(), StreamStatus::Desynced);
}

#[test]
fn a_checkpoint_of_a_version_the_client_does_not_know_is_ignored() {
    let mut server = Server::new();
    let mut client = live_client(&server);
    server.append(1, OTHER, paint(1, 1, 5));

    let result = client.apply_message(&server.checkpoint());

    assert_eq!(result, ApplyResult::Applied);
    assert_eq!(client.status(), StreamStatus::Live);
}

#[test]
fn a_gap_in_the_commands_subscribes_again_instead_of_applying() {
    let mut server = Server::new();
    server.append(1, OTHER, paint(1, 1, 5));
    server.append(2, OTHER, paint(2, 2, 6));
    let mut client = live_client(&Server::new());

    let out = client.apply_message(&server.commands(1));

    assert_eq!(out, ApplyResult::Resubscribe);
    assert_eq!(client.status(), StreamStatus::Waiting);
    assert_eq!(client.version(), 0);
}

#[test]
fn repeated_commands_are_skipped() {
    let mut server = Server::new();
    server.append(1, OTHER, paint(1, 1, 5));
    let mut client = live_client(&server);
    let before = client.revision();

    let out = client.apply_message(&server.commands(0));

    assert_eq!(out, ApplyResult::Applied);
    assert_eq!(client.status(), StreamStatus::Live);
    assert_eq!(client.revision(), before);
}

#[test]
fn garbage_and_foreign_streams_are_ignored() {
    let server = Server::new();
    let mut client = live_client(&server);
    client.submit(id(1), paint(1, 1, 1)).unwrap();
    let before = client.revision();

    for text in [
        "{not json".to_string(),
        json!({"type": "nope"}).to_string(),
        json!({"type": "streamReset", "streamId": "pixel-map:other"}).to_string(),
        json!({"type": "streamCommands", "streamId": "not-a-stream-id", "commands": []}).to_string(),
    ] {
        assert_eq!(client.apply_message(&text), ApplyResult::Applied);
    }

    assert_eq!(client.status(), StreamStatus::Live);
    assert_eq!(client.pending_count(), 1);
    assert_eq!(client.revision(), before);
}

#[test]
fn the_pending_commands_are_listed_in_the_order_they_were_submitted() {
    let server = Server::new();
    let mut client = live_client(&server);
    client.submit(id(1), paint(1, 1, 1)).unwrap();
    client.submit(id(2), paint(2, 2, 2)).unwrap();

    let pending: Vec<_> = client.pending_commands().cloned().collect();

    assert_eq!(pending, vec![paint(1, 1, 1), paint(2, 2, 2)]);
}

#[test]
fn a_resync_waits_for_a_new_sync_and_keeps_the_view_and_the_pending_until_it_arrives() {
    let mut server = Server::new();
    server.append(9, OTHER, paint(1, 1, 5));
    let mut client = live_client(&server);
    client.submit(id(1), paint(2, 2, 6)).unwrap();

    let frame = client.resync();

    assert_eq!(frame_type(&frame), "streamSubscribe");
    assert_eq!(client.status(), StreamStatus::Waiting);
    assert_eq!(at(&client.view(), 1, 1), 5);
    assert_eq!(client.pending_count(), 1);

    let out = client.apply_message(&server.sync(None, 0));

    assert_eq!(client.status(), StreamStatus::Live);
    assert_eq!(out, ApplyResult::Applied);
    assert_eq!(client.pending_count(), 0);
    assert_eq!(client.dropped_count(), 1);
}
