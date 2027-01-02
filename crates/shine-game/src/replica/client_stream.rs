use crate::replica::{
    decode_command, decode_snapshot, parse_server_message, ClientMessage, CommandEnvelope, CommandHeader, ReplayState,
    Replica, ServerMessage, StreamId, WireCommand,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use std::collections::VecDeque;
use uuid::Uuid;

/// How many applied versions keep their state hash, to check the checkpoints of the server against. A checkpoint
/// can lag the log by the server's pending limit (512 by default), so the history must be longer than that.
const HASH_HISTORY: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamStatus {
    /// Subscribed or about to be, no state from the server yet (or it asked for a new one).
    Waiting,
    /// The state follows the server.
    Live,
    /// The server cannot serve the stream or its state cannot be trusted; subscribe again later.
    Desynced,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SubmitError {
    #[error("the stream is not live")]
    NotLive,
}

/// What the host has to do after the stream applied a frame of the server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApplyResult {
    /// The frame was applied.
    Applied,
    /// The stream lost track of the server's log and needs to resubscribe.
    Resubscribe,
    /// A checkpoint contradicted the state, the stream is `Desynced`.
    Diverged,
}

struct Pending<C> {
    command_id: Uuid,
    command: C,
}

/// The state of a stream as one client sees it: the confirmed `Replica` of the server's log, plus the
/// commands of this client that the log does not hold yet. `view` shows both.
pub struct ClientStream<S: ReplayState> {
    stream_id: StreamId,
    user_id: Uuid,
    replica: Replica<S>,
    pending: Vec<Pending<S::Command>>,
    /// `(version, state hash)` of the latest applied versions.
    hashes: VecDeque<(i64, u64)>,
    status: StreamStatus,
    denied: bool,
    revision: u32,
    dropped: u64,
}

fn parse_hash(text: &str) -> Option<u64> {
    u64::from_str_radix(text, 16).ok()
}

impl<S: ReplayState> ClientStream<S> {
    pub fn new(stream_id: StreamId, user_id: Uuid) -> Self {
        Self {
            stream_id,
            user_id,
            replica: Replica::new(),
            pending: Vec::new(),
            hashes: VecDeque::new(),
            status: StreamStatus::Waiting,
            denied: false,
            revision: 0,
            dropped: 0,
        }
    }

    pub fn status(&self) -> StreamStatus {
        self.status
    }

    /// False when subscribing again cannot help: the server refused the stream as unauthorized.
    pub fn is_retryable(&self) -> bool {
        !self.denied
    }

    /// The version of the confirmed state.
    pub fn version(&self) -> i64 {
        self.replica.version()
    }

    /// The state the server confirmed.
    pub fn confirmed(&self) -> &S {
        self.replica.state()
    }

    /// How many pending commands were dropped by syncs since the start: a sync leaves the commands that it does
    /// not list unconfirmed and gone, they are not sent again.
    pub fn dropped_count(&self) -> u64 {
        self.dropped
    }

    pub fn pending_count(&self) -> usize {
        self.pending.len()
    }

    /// The commands of this client that the server has not confirmed, oldest first.
    pub fn pending_commands(&self) -> impl Iterator<Item = &S::Command> {
        self.pending.iter().map(|pending| &pending.command)
    }

    /// Changes whenever what `view` shows changes. Status changes do not count.
    pub fn revision(&self) -> u32 {
        self.revision
    }

    /// The confirmed state with the pending commands applied on top.
    pub fn view(&self) -> S {
        let mut state = self.replica.state().clone();
        for (offset, pending) in self.pending.iter().enumerate() {
            let header = CommandHeader {
                version: self.replica.version() + 1 + offset as i64,
                command_id: pending.command_id,
                user_id: self.user_id,
                entropy: 0,
                chain_hash: 0,
            };
            state.apply(&header, &pending.command);
        }
        state
    }

    /// The frame that subscribes to the stream, or asks for it to be synced again.
    pub fn subscribe_frame(&self) -> String {
        frame(&ClientMessage::StreamSubscribe {
            stream_id: self.stream_id.to_string(),
        })
    }

    /// Asks the server for the state again, as after a connect: waits for the sync (the view stays), and
    /// the pending commands that it does not list are dropped. Returns the frame to send.
    pub fn resync(&mut self) -> String {
        self.status = StreamStatus::Waiting;
        self.denied = false;
        self.subscribe_frame()
    }

    /// Takes a command of this client: it shows in the view at once and is pending until the log holds
    /// it. Returns the frame to send. `command_id` is the client's own and must be unique.
    pub fn submit(&mut self, command_id: Uuid, command: S::Command) -> Result<String, SubmitError> {
        if self.status != StreamStatus::Live {
            return Err(SubmitError::NotLive);
        }
        let message = command_frame(&self.stream_id, command_id, &command);
        self.pending.push(Pending { command_id, command });
        self.revision = self.revision.wrapping_add(1);
        Ok(message)
    }

    /// Applies a frame of the server and tells the host what to do next. Frames that are not
    /// understood or belong to another stream are ignored.
    pub fn apply_message(&mut self, text: &str) -> ApplyResult {
        let Some(message) = parse_server_message(text) else {
            return ApplyResult::Applied;
        };
        if let ServerMessage::StreamCheckpoint { stream_id, version, state_hash } = &message {
            if self.is_mine(stream_id) {
                return if self.on_checkpoint(*version, state_hash) {
                    ApplyResult::Diverged
                } else {
                    ApplyResult::Applied
                };
            }
        }
        if self.handle_stream_message(message) {
            ApplyResult::Resubscribe
        } else {
            ApplyResult::Applied
        }
    }

    fn handle_stream_message(&mut self, message: ServerMessage) -> bool {
        match message {
            ServerMessage::StreamSync { stream_id, snapshot, commands } if self.is_mine(&stream_id) => {
                self.on_sync(snapshot, commands)
            }
            ServerMessage::StreamCommands { stream_id, commands } if self.is_mine(&stream_id) => {
                self.on_commands(commands)
            }
            ServerMessage::StreamReset { stream_id } if self.is_mine(&stream_id) => {
                self.status = StreamStatus::Waiting;
                false
            }
            ServerMessage::StreamDesynced { stream_id } if self.is_mine(&stream_id) => {
                self.status = StreamStatus::Desynced;
                false
            }
            ServerMessage::StreamSubscribeFailed { stream_id, reason } if self.is_mine(&stream_id) => {
                self.status = StreamStatus::Desynced;
                self.denied = reason == "unauthorized";
                false
            }
            ServerMessage::StreamNack { stream_id, command_id, reason } if self.is_mine(&stream_id) => {
                self.on_nack(command_id, &reason)
            }
            _ => false,
        }
    }

    fn is_mine(&self, stream_id: &str) -> bool {
        StreamId::parse(stream_id).is_ok_and(|id| id == self.stream_id)
    }

    /// The server's state cannot be followed: wait for a new one. Returns true, the host asks for it.
    fn resubscribe(&mut self) -> bool {
        self.status = StreamStatus::Waiting;
        true
    }

    fn on_sync(&mut self, snapshot: Option<crate::replica::WireSnapshot>, commands: Vec<WireCommand>) -> bool {
        let mut replica = Replica::new();
        if let Some(snapshot) = snapshot {
            let Some(restored) = restore::<S>(&snapshot) else {
                self.status = StreamStatus::Desynced;
                return false;
            };
            replica = restored;
        }
        let mut hashes = VecDeque::new();
        hashes.push_back((replica.version(), replica.hash()));
        for wire in &commands {
            if !apply_wire(&mut replica, &mut hashes, wire) {
                self.status = StreamStatus::Desynced;
                return false;
            }
        }

        self.replica = replica;
        self.hashes = hashes;
        self.pending
            .retain(|pending| !commands.iter().any(|wire| wire.command_id == pending.command_id));
        // The client cannot tell which of its pending commands the server took before the snapshot, so none is
        // sent again: what the sync shows is the truth, and the rest is lost.
        self.dropped += self.pending.len() as u64;
        self.pending.clear();
        self.status = StreamStatus::Live;
        self.denied = false;
        self.revision = self.revision.wrapping_add(1);
        false
    }

    fn on_commands(&mut self, commands: Vec<WireCommand>) -> bool {
        if self.status != StreamStatus::Live {
            return false;
        }
        if commands
            .first()
            .is_some_and(|first| first.version > self.replica.version() + 1)
        {
            return self.resubscribe();
        }
        let mut changed = false;
        for wire in &commands {
            if wire.version <= self.replica.version() {
                continue;
            }
            if !apply_wire(&mut self.replica, &mut self.hashes, wire) {
                return self.resubscribe();
            }
            self.pending.retain(|pending| pending.command_id != wire.command_id);
            changed = true;
        }
        if changed {
            self.revision = self.revision.wrapping_add(1);
        }
        false
    }

    /// True when the checkpoint contradicts the state; the stream is then desynced until it is synced again.
    fn on_checkpoint(&mut self, version: i64, state_hash: &str) -> bool {
        if self.status != StreamStatus::Live {
            return false;
        }
        let ours = self
            .hashes
            .iter()
            .find(|(known, _)| *known == version)
            .map(|(_, hash)| *hash);
        match (ours, parse_hash(state_hash)) {
            (Some(ours), Some(theirs)) if ours != theirs => {
                tracing::warn!(version, "checkpoint hash differs from the state, resync needed");
                tracing::trace!(version, ours, theirs, "checkpoint hash mismatch");
                self.revision = self.revision.wrapping_add(1);
                self.status = StreamStatus::Desynced;
                true
            }
            _ => false,
        }
    }

    fn on_nack(&mut self, command_id: Uuid, reason: &str) -> bool {
        let before = self.pending.len();
        self.pending.retain(|pending| pending.command_id != command_id);
        if self.pending.len() != before {
            self.revision = self.revision.wrapping_add(1);
        }
        // The server lost the subscription: the next sync brings the state back. One request is enough, the
        // nacks of the other pending commands arrive while the client already waits for it.
        if reason == "notSubscribed" && self.status != StreamStatus::Waiting {
            return self.resubscribe();
        }
        false
    }
}

fn frame(message: &ClientMessage) -> String {
    serde_json::to_string(message).expect("a client message is always valid JSON")
}

fn command_frame<C: serde::Serialize>(stream_id: &StreamId, command_id: Uuid, command: &C) -> String {
    let bytes = postcard::to_allocvec(command).expect("a command is always encodable");
    frame(&ClientMessage::StreamCommand {
        stream_id: stream_id.to_string(),
        command_id,
        command: STANDARD.encode(bytes),
    })
}

/// The replica a snapshot describes, if the snapshot is sound and its state matches its hash.
fn restore<S: ReplayState>(snapshot: &crate::replica::WireSnapshot) -> Option<Replica<S>> {
    let data = STANDARD.decode(&snapshot.data).ok()?;
    let state: S = decode_snapshot(&data).ok()?;
    let replica = Replica::from_snapshot(snapshot.version, state, parse_hash(&snapshot.chain_hash)?);
    (replica.hash() == parse_hash(&snapshot.state_hash)?).then_some(replica)
}

/// Applies a command of the log to the replica; false if it cannot be applied.
fn apply_wire<S: ReplayState>(replica: &mut Replica<S>, hashes: &mut VecDeque<(i64, u64)>, wire: &WireCommand) -> bool {
    let Ok(bytes) = STANDARD.decode(&wire.command) else {
        return false;
    };
    let Ok(command) = decode_command::<S>(&bytes) else {
        return false;
    };
    // The wire carries no chain hash: the replica continues its own chain, the state hashes of the
    // checkpoints are what is compared with the server.
    let envelope = CommandEnvelope::new(
        wire.version,
        wire.command_id,
        wire.user_id,
        replica.chain_hash(),
        command,
        wire.entropy,
    );
    if replica.apply_next(&envelope).is_err() {
        return false;
    }
    hashes.push_back((wire.version, replica.hash()));
    if hashes.len() > HASH_HISTORY {
        hashes.pop_front();
    }
    true
}
