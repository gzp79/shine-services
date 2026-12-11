use crate::models::messages::{PingEvent, StreamEvent, StreamMessage};
use shine_infra::session::SessionKey;
use std::sync::Arc;
use uuid::Uuid;

/// High level filter for messages sent to the hub bus.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TopicKey {
    Hub,
    Stream,
    Ping,
}

pub trait ToTopic {
    fn topic(&self) -> TopicKey;
}

/// Why a connection ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DisconnectReason {
    /// The client went away; not a drop.
    Client,
    /// The same user connected again.
    Replaced,
    /// Another instance took the user over.
    RegistryInactive,
    /// The registry row expired or was replaced, found by the heartbeat.
    HeartbeatInactive,
    /// The session expired or was compromised.
    SessionInvalid,
    /// The egress channel was full.
    SlowConsumer,
    /// The egress channel was closed without a disconnect.
    DeadChannel,
    /// The client kept sending more frames than its budget allows.
    RateLimited,
    /// The client kept sending more subscribes than its budget allows.
    SubscribeRateLimited,
    /// The client kept sending frames that are not requests (not valid text, or binary).
    InvalidFrames,
    /// The hub is shutting down.
    Shutdown,
}

impl DisconnectReason {
    /// Stable name used for metric labels, logs and the ws close reason.
    pub fn as_str(self) -> &'static str {
        match self {
            DisconnectReason::Client => "client",
            DisconnectReason::Replaced => "replaced",
            DisconnectReason::RegistryInactive => "registry_inactive",
            DisconnectReason::HeartbeatInactive => "heartbeat_inactive",
            DisconnectReason::SessionInvalid => "session_invalid",
            DisconnectReason::SlowConsumer => "slow_consumer",
            DisconnectReason::DeadChannel => "dead_channel",
            DisconnectReason::RateLimited => "rate_limited",
            DisconnectReason::SubscribeRateLimited => "subscribe_rate_limited",
            DisconnectReason::InvalidFrames => "invalid_frames",
            DisconnectReason::Shutdown => "shutdown",
        }
    }

    /// Return if the disconnect reason represents a drop rather than a client-initiated disconnect.
    pub fn is_drop(self) -> bool {
        self != DisconnectReason::Client
    }
}

impl std::fmt::Display for DisconnectReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// An event of the hub level: a lifecycle event, or a notice of one connection that is not published.
#[derive(Clone, Debug)]
pub enum HubEvent {
    UserConnected {
        user_id: Uuid,
        connection_id: Uuid,
        session_key: SessionKey,
    },
    UserDisconnected {
        user_id: Uuid,
        connection_id: Uuid,
        reason: DisconnectReason,
    },
    Shutdown,
    RateLimitWarning,
}

impl ToTopic for HubEvent {
    fn topic(&self) -> TopicKey {
        TopicKey::Hub
    }
}

/// A message carried on the hub bus: a hub lifecycle event or a domain payload.
#[derive(Clone, Debug)]
pub enum HubMessage {
    /// Connection lifecycle events.
    Hub(HubEvent),
    /// A ping message used for internal keep-alive checks.
    Ping(PingEvent),
    /// A change of stream subscriptions.
    StreamEvent(StreamEvent),
    /// A message of a stream worker to one connection.
    StreamMessage(Arc<StreamMessage>),
}

impl ToTopic for HubMessage {
    fn topic(&self) -> TopicKey {
        match self {
            HubMessage::Hub(event) => event.topic(),
            HubMessage::Ping(event) => event.topic(),
            HubMessage::StreamEvent(event) => event.topic(),
            HubMessage::StreamMessage(message) => message.topic(),
        }
    }
}
