use crate::{
    app_config::AppConfigEx,
    app_state::AppState,
    models::messages::{CommandFailure, DisconnectReason, HubEvent, HubMessage, PingEvent, StreamMessage, TopicKey},
    routes::ws::{
        message::{decode_wire_command, stream_message_to_wire, PingRequest, WSMessageRequest, WSMessageResponse},
        socket_budget::{BudgetKind, SocketBudget, Verdict},
        ws_config::{SocketLimits, SocketTimeouts},
        ws_metrics::ws_metrics,
    },
    services::{
        hub_metrics, socket_channel, stream_metrics, HubService, SocketMessage, SocketReceiver, SocketSender,
        WeakSocketSender, MAX_COMMAND_BYTES,
    },
};
use axum::{
    extract::{
        ws::{close_code, CloseFrame, Message as WsMessage, WebSocket, WebSocketUpgrade},
        State,
    },
    response::IntoResponse,
    Extension,
};
use futures::{Sink, SinkExt, Stream, StreamExt};
use opentelemetry::trace::SpanContext;
use shine_game::replica::StreamId;
use shine_infra::{
    session::{CheckedCurrentUser, CurrentUser, SessionKey},
    sync::{AdmissionError, AdmissionPermit},
    telemetry::{current_span_context, link_span},
    web::{
        extracts::{Origin, TargetHost},
        responses::{IntoProblemResponse, Problem, ProblemConfig, ProblemResponse},
    },
};
use std::{fmt::Debug, future::ready, sync::Arc, time::Duration};
use tokio::time::MissedTickBehavior;
use tracing::{
    field::{display, Empty},
    info_span, instrument, Instrument, Span,
};
use uuid::Uuid;
use validator::Validate;

/// Per-WS-client egress buffer capacity. A client that lets this many broadcast messages queue
/// without draining them is considered too slow, and the hub drops its subscription — closing the
/// receiver and thus the socket. Internal hub consumers are unbounded and unaffected.
const WS_CLIENT_CHANNEL_CAPACITY: usize = 1000;

/// Close code of a drop the client may retry after a back-off; the frame's reason carries the drop reason.
const CLOSE_CODE_TRANSIENT: u16 = 4000;
/// Close code of a connection that a newer one took over. The client must not reconnect on its own: two tabs
/// would replace each other forever.
const CLOSE_CODE_REPLACED: u16 = 4001;
/// Close code of a connection whose session is not valid any more. The client must sign in again.
const CLOSE_CODE_SESSION_INVALID: u16 = 4002;

/// Close code of the reason a connection ended with. Besides these, 1000 tells that the client left, 1001 (going
/// away) that the hub stops, 1008 (policy violation) that the client has to back off and 1013 (try again later)
/// that the instance is full.
fn close_code(reason: DisconnectReason) -> u16 {
    match reason {
        DisconnectReason::Client => close_code::NORMAL,
        DisconnectReason::Shutdown => close_code::AWAY,
        DisconnectReason::RateLimited | DisconnectReason::SubscribeRateLimited | DisconnectReason::InvalidFrames => {
            close_code::POLICY
        }
        DisconnectReason::Replaced | DisconnectReason::RegistryInactive => CLOSE_CODE_REPLACED,
        DisconnectReason::SessionInvalid => CLOSE_CODE_SESSION_INVALID,
        DisconnectReason::HeartbeatInactive | DisconnectReason::SlowConsumer | DisconnectReason::DeadChannel => {
            CLOSE_CODE_TRANSIENT
        }
    }
}

/// Max size of a message and of a frame received from a client. The largest request is a stream command,
/// capped at `MAX_COMMAND_BYTES` plus a small envelope. A larger message ends the socket.
const MAX_WS_MESSAGE_BYTES: usize = 2 * MAX_COMMAND_BYTES;

#[utoipa::path(
    get,
    path = "/api/connect",
    tag = "builder",
    params (),
    responses(
        (status = OK)
    )
)]
pub async fn connect(
    State(state): State<AppState>,
    Extension(problem_config): Extension<ProblemConfig>,
    TargetHost(target_host): TargetHost,
    Origin(origin): Origin,
    user: CheckedCurrentUser,
    ws: WebSocketUpgrade,
) -> Result<impl IntoResponse, ProblemResponse> {
    let config = state.config();
    if !config.is_allowed_host(target_host.as_str()) {
        hub_metrics().connect_rejected("host");
        return Err(Problem::forbidden()
            .with_detail("host is not allowed")
            .with_sensitive_str(target_host)
            .into_response(&problem_config));
    }

    if !config.is_allowed_origin(origin.as_str()) {
        hub_metrics().connect_rejected("origin");
        return Err(Problem::forbidden()
            .with_detail("origin is not allowed")
            .with_sensitive_str(origin)
            .into_response(&problem_config));
    }

    let user = user.into_user();
    tracing::debug!("[{}] Requesting a connection", user.user_id);

    let hub_service = state.hub_service().clone();
    let permit = match hub_service.admit(user.user_id) {
        Ok(permit) => permit,
        Err(reason) => {
            hub_metrics().connect_rejected(reason.as_str());
            // A browser sees nothing of a refused handshake but a failure, so the refusal is a close frame.
            let timeouts = config.ws_config().timeouts;
            let user_id = user.user_id;
            return Ok(ws.on_upgrade(move |socket| async move {
                let (ws_sender, ws_receiver) = socket.split();
                refuse_socket(ws_sender, ws_receiver, user_id, &reason, timeouts).await
            }));
        }
    };
    let span_context = current_span_context();
    let ws = ws
        .max_message_size(MAX_WS_MESSAGE_BYTES)
        .max_frame_size(MAX_WS_MESSAGE_BYTES);
    let ws_config = config.ws_config();
    let (timeouts, limits) = (ws_config.timeouts, ws_config.limits);
    Ok(ws.on_upgrade(move |socket| handle_socket(socket, user, hub_service, span_context, timeouts, limits, permit)))
}

/// Ends a socket whose connect attempt is refused, with a close frame that says why.
/// No budget or timer, just a fast refusal with a close frame.
async fn refuse_socket<S, R, E>(
    mut ws_sender: S,
    ws_receiver: R,
    user_id: Uuid,
    refusal: &AdmissionError,
    timeouts: SocketTimeouts,
) where
    S: Sink<WsMessage> + Unpin,
    S::Error: Debug,
    R: Stream<Item = Result<WsMessage, E>> + Unpin,
{
    let frame = match refusal {
        AdmissionError::RateLimited { .. } => CloseFrame {
            code: close_code::POLICY,
            reason: "connect_rate_limited".into(),
        },
        AdmissionError::Full => CloseFrame {
            code: close_code::AGAIN,
            reason: "full".into(),
        },
    };
    if !send_frame(&mut ws_sender, WsMessage::Close(Some(frame)), user_id, timeouts.write).await {
        return;
    }

    let _ = tokio::time::timeout(
        timeouts.send_drain,
        ws_receiver.any(|message| ready(matches!(message, Ok(WsMessage::Close(_)) | Err(_)))),
    )
    .await;
}

fn event_to_wire_message(message: HubMessage) -> Option<WSMessageResponse> {
    match message {
        HubMessage::StreamMessage(message) => Some(stream_message_to_wire(&message)),
        HubMessage::Ping(event) => Some(WSMessageResponse::Ping { id: event.id }),
        HubMessage::Hub(HubEvent::RateLimitWarning) => Some(WSMessageResponse::Warning { reason: "rateLimit" }),
        HubMessage::Hub(_) | HubMessage::StreamEvent(_) => None,
    }
}

async fn handle_socket(
    socket: WebSocket,
    user: CurrentUser,
    hub_service: HubService,
    span_context: SpanContext,
    timeouts: SocketTimeouts,
    limits: SocketLimits,
    // Held until the socket ends.
    _permit: AdmissionPermit,
) {
    let (ws_sender, ws_receiver) = socket.split();
    serve_socket(
        ws_sender,
        ws_receiver,
        user.user_id,
        user.key,
        hub_service,
        span_context,
        timeouts,
        limits,
    )
    .await
}

/// Runs a client socket as a hub connection until either side ends it.
async fn serve_socket<S, R, E>(
    mut ws_sender: S,
    mut ws_receiver: R,
    current_user_id: Uuid,
    session_key: SessionKey,
    hub_service: HubService,
    span_context: SpanContext,
    timeouts: SocketTimeouts,
    limits: SocketLimits,
) where
    S: Sink<WsMessage> + Unpin + Send + 'static,
    S::Error: Debug,
    R: Stream<Item = Result<WsMessage, E>> + Unpin + Send + 'static,
    E: Send + 'static,
{
    let (socket_sender, egress) = socket_channel(WS_CLIENT_CHANNEL_CAPACITY);
    // To answer its own client and to end its own connection. Weak, so that it does not keep the endpoint open:
    // the hub ends the socket by dropping its sender.
    let replies = socket_sender.downgrade();
    let connection_close = socket_sender.clone();

    let connection_id = match open_connection(span_context, &hub_service, current_user_id, session_key, socket_sender)
        .await
    {
        Ok(connection_id) => connection_id,
        Err(Some(reason)) => {
            connection_close.close(reason);
            send_frame(
                &mut ws_sender,
                WsMessage::Close(Some(CloseFrame {
                    code: close_code(reason),
                    reason: reason.as_str().into(),
                })),
                current_user_id,
                timeouts.write,
            )
            .await;
            return;
        }
        Err(None) => {
            if let Err(err) = ws_sender.close().await {
                tracing::debug!("[{current_user_id}] Failed to close websocket after failed registration: {err:#?}");
            }
            return;
        }
    };

    let connected = serde_json::to_string(&WSMessageResponse::Connected { user_id: current_user_id })
        .expect("Connected response is serializable");
    if let Err(err) = ws_sender.send(WsMessage::Text(connected.into())).await {
        tracing::debug!("[{current_user_id}] Failed to send Connected message: {err:#?}");
        close_connection(&hub_service, current_user_id, connection_id);
        return;
    }

    tracing::info!("[{current_user_id}] [{connection_id}] Connected to the hub");

    let mut recv_task = {
        let hub_service = hub_service.clone();
        let replies = replies.clone();
        tokio::spawn(async move {
            let mut budget = SocketBudget::new(&limits);
            loop {
                // Any frame counts as a sign of life, a `Pong` answering the server's `Ping` included.
                let message = match tokio::time::timeout(timeouts.idle, ws_receiver.next()).await {
                    Ok(Some(Ok(message))) => message,
                    Ok(_) => break,
                    Err(_) => {
                        tracing::info!("[{current_user_id}] [{connection_id}] Socket idle, closing");
                        ws_metrics().socket_timed_out("idle");
                        break;
                    }
                };
                tracing::debug!("[{current_user_id}] WsMessage received");
                let text = match message {
                    WsMessage::Text(text) => Some(text),
                    WsMessage::Binary(_) => None,
                    // The ping, pong and close frames are the socket's own business, they cost nothing.
                    _ => continue,
                };
                let request = text
                    .as_deref()
                    .and_then(|text| serde_json::from_str::<WSMessageRequest>(text).ok());

                let kind = request
                    .as_ref()
                    .map_or(BudgetKind::Invalid, WSMessageRequest::budget_kind);
                match budget.check(kind) {
                    Verdict::Allow => {}
                    Verdict::Warn => {
                        send_hub_message(&replies, HubMessage::Hub(HubEvent::RateLimitWarning));
                    }
                    Verdict::Close(reason) => {
                        tracing::info!(
                            "[{current_user_id}] [{connection_id}] Socket over its budget, dropping: {reason}"
                        );
                        ws_metrics().message_received(
                            request.as_ref().map_or("unknown", WSMessageRequest::metric_kind),
                            "rate_limited",
                        );
                        // The socket ends its own connection: the close frame must not wait for the hub loop, which
                        // may be stalled. The hub's own close for the drop finds the reason set.
                        end_connection(&replies, reason);
                        if let Err(err) = hub_service.request_disconnect(current_user_id, connection_id, reason) {
                            tracing::info!("[{current_user_id}] Failed to drop the socket (hub stopped): {err:#?}");
                        }
                        break;
                    }
                }

                match (request, text) {
                    (Some(request), _) => {
                        let span = info_span!(
                            parent: None,
                            "ws message",
                            enduser.id = %current_user_id,
                            ws.connection_id = %connection_id,
                            ws.message.kind = "stream"
                        );
                        handle_stream_request(request, &hub_service, &replies, current_user_id, connection_id)
                            .instrument(span)
                            .await;
                    }
                    (None, Some(text)) => {
                        ws_metrics().message_received("unknown", "invalid");
                        tracing::trace!("[{current_user_id}] Received invalid message: {text}");
                    }
                    // Binary frames are ignored.
                    (None, None) => {}
                }
            }
        })
    };

    let mut send_task = tokio::spawn(forward_egress(
        egress,
        ws_sender,
        current_user_id,
        connection_id,
        timeouts,
    ));

    let send_exited = tokio::select! {
        rv_a = (&mut send_task) => {
            if let Err(err) = rv_a {
                tracing::error!("[{current_user_id}] Send task failed: {err:#?}");
            }
            true
        },
        rv_b = (&mut recv_task) => {
            if let Err(err) = rv_b {
                tracing::error!("[{current_user_id}] Receive task failed: {err:#?}");
            }
            false
        }
    };

    if send_exited {
        tracing::info!("[{current_user_id}] [{connection_id}] Disconnecting from hub: send task exited");
    } else {
        tracing::info!("[{current_user_id}] [{connection_id}] Disconnecting from hub: receive task exited");
    }

    if !send_exited {
        // The receive task ended on its own (the client left, or the socket was idle or sent too much): that is
        // the end of the connection, unless a reason was set already.
        end_connection(&replies, DisconnectReason::Client);
    }
    close_connection(&hub_service, current_user_id, connection_id);
    if send_exited {
        recv_task.abort();
    } else {
        // The send task writes the close frame and ends; a peer that does not read must not hold it for long.
        if tokio::time::timeout(timeouts.send_drain, &mut send_task).await.is_err() {
            send_task.abort();
        }
    }
}

fn send_hub_message(replies: &WeakSocketSender, message: HubMessage) {
    // A channel that is gone, or full, means the client is going away or is too slow: no answer is needed.
    if let Some(socket_sender) = replies.upgrade() {
        let _ = socket_sender.try_send(message);
    }
}

/// Ends the connection of this socket with the reason, unless it already ended. The hub removes the connection
/// from its registry afterwards.
fn end_connection(replies: &WeakSocketSender, reason: DisconnectReason) {
    if let Some(socket_sender) = replies.upgrade() {
        socket_sender.close(reason);
    }
}

fn parse_stream_id(user_id: Uuid, stream_id: &str) -> Option<StreamId> {
    match StreamId::parse(stream_id) {
        Ok(stream_id) => Some(stream_id),
        Err(_) => {
            tracing::trace!("[{user_id}] Invalid stream id: {stream_id}");
            None
        }
    }
}

/// Handles a request about streams, sent by the client.
async fn handle_stream_request(
    request: WSMessageRequest,
    hub_service: &HubService,
    replies: &WeakSocketSender,
    user_id: Uuid,
    connection_id: Uuid,
) {
    let (kind, outcome) = match request {
        WSMessageRequest::StreamSubscribe { stream_id } => {
            let Some(stream_id) = parse_stream_id(user_id, &stream_id) else {
                return;
            };
            match hub_service
                .subscribe_stream(connection_id, user_id, stream_id.clone())
                .await
            {
                Ok(()) => ("stream_subscribe", "ok"),
                Err(reason) => {
                    send_hub_message(
                        replies,
                        HubMessage::StreamMessage(Arc::new(StreamMessage::SubscribeFailed { stream_id, reason })),
                    );
                    ("stream_subscribe", "refused")
                }
            }
        }
        WSMessageRequest::StreamUnsubscribe { stream_id } => {
            let Some(stream_id) = parse_stream_id(user_id, &stream_id) else {
                return;
            };
            let outcome = match hub_service.unsubscribe_stream(connection_id, stream_id) {
                Ok(()) => "ok",
                Err(_) => "failed",
            };
            ("stream_unsubscribe", outcome)
        }
        WSMessageRequest::StreamCommand { stream_id, command_id, command } => {
            let Some(stream_id) = parse_stream_id(user_id, &stream_id) else {
                return;
            };
            let sent = match decode_wire_command(&command) {
                Some(command) => {
                    hub_service
                        .send_stream_command(connection_id, user_id, &stream_id, command_id, &command)
                        .await
                }
                None => {
                    stream_metrics().command_refused(stream_id.kind(), CommandFailure::Invalid);
                    Err(CommandFailure::Invalid)
                }
            };
            match sent {
                Ok(()) => ("stream_command", "ok"),
                // Like any other malformed frame, an invalid command is dropped without an answer.
                Err(CommandFailure::Invalid) => {
                    tracing::trace!("[{user_id}] Invalid command for {stream_id}");
                    ("stream_command", "invalid")
                }
                Err(reason) => {
                    send_hub_message(
                        replies,
                        HubMessage::StreamMessage(Arc::new(StreamMessage::CommandFailed {
                            stream_id,
                            command_id,
                            reason,
                        })),
                    );
                    ("stream_command", "refused")
                }
            }
        }
        WSMessageRequest::Ping(ping) => {
            let outcome = if !hub_service.ping_enabled() {
                "disabled"
            } else {
                if let Err(errors) = ping.validate() {
                    tracing::trace!("[{user_id}] Validation errors: {errors:#?}");
                    return;
                }
                let PingRequest { id, user_id } = ping;
                let message = HubMessage::Ping(PingEvent { id });
                match match user_id {
                    Some(user_id) => hub_service.send_to_user(user_id, message).await,
                    None => hub_service.broadcast(message).await,
                } {
                    Ok(()) => "ok",
                    Err(_) => "failed",
                }
            };
            ("ping", outcome)
        }
    };
    ws_metrics().message_received(kind, outcome);
}

/// Writes a frame within the write timeout. `false` when the socket is not writable any more (the write failed
/// or timed out): the peer is gone or does not read, and nothing more can be sent to it.
async fn send_frame<S>(ws_sender: &mut S, frame: WsMessage, user_id: Uuid, write_timeout: Duration) -> bool
where
    S: Sink<WsMessage> + Unpin,
    S::Error: Debug,
{
    match tokio::time::timeout(write_timeout, ws_sender.send(frame)).await {
        Ok(Ok(())) => true,
        Ok(Err(err)) => {
            tracing::debug!("[{user_id}] Failed to send message to the user: {err:#?}");
            false
        }
        Err(_) => {
            tracing::info!("[{user_id}] Write to the socket timed out, closing");
            ws_metrics().socket_timed_out("write");
            false
        }
    }
}

/// Forwards the hub's messages to the socket, and closes it once the connection ends.
/// Also pings the peer periodically, which keeps the receiving side of the socket from going idle while the
/// peer is alive, and ends when a frame cannot be written within the write timeout.
async fn forward_egress<S>(
    mut egress: SocketReceiver,
    mut ws_sender: S,
    user_id: Uuid,
    connection_id: Uuid,
    timeouts: SocketTimeouts,
) where
    S: Sink<WsMessage> + Unpin,
    S::Error: Debug,
{
    let mut ping = tokio::time::interval_at(
        tokio::time::Instant::now() + timeouts.ping_interval,
        timeouts.ping_interval,
    );
    ping.set_missed_tick_behavior(MissedTickBehavior::Delay);

    let close_frame = loop {
        let event = tokio::select! {
            event = egress.next() => event,
            _ = ping.tick() => {
                if !send_frame(&mut ws_sender, WsMessage::Ping(Default::default()), user_id, timeouts.write).await {
                    return;
                }
                continue;
            }
        };
        match event {
            SocketMessage::Data(message) => {
                tracing::debug!("[{user_id}] Bus message received");
                let Some(msg) = event_to_wire_message(message) else {
                    continue;
                };
                let data = match serde_json::to_string(&msg) {
                    Ok(data) => data,
                    Err(err) => {
                        tracing::error!("[{user_id}] Failed to serialize message: {err:#?}");
                        tracing::trace!("[{user_id}] Unserializable message: {msg:#?}");
                        continue;
                    }
                };
                if !send_frame(&mut ws_sender, WsMessage::Text(data.into()), user_id, timeouts.write).await {
                    return;
                }
            }
            SocketMessage::Close(reason) => {
                tracing::info!("[{user_id}] [{connection_id}] ws-close: {reason}");
                break Some(CloseFrame {
                    code: close_code(reason),
                    reason: reason.as_str().into(),
                });
            }
            SocketMessage::Gone => {
                tracing::warn!("[{user_id}] [{connection_id}] The connection ended without a reason");
                break None;
            }
        }
    };

    send_frame(&mut ws_sender, WsMessage::Close(close_frame), user_id, timeouts.write).await;
}

/// Registers the connection in the hub, now that the upgrade has completed.
/// Linked to the upgrade request, not parented, so the request span ends with the 101 response.
#[instrument(
    name = "ws open",
    parent = None,
    skip_all,
    fields(enduser.id = %user_id, ws.connection_id = Empty)
)]
async fn open_connection(
    span_context: SpanContext,
    hub_service: &HubService,
    user_id: Uuid,
    session_key: SessionKey,
    socket_sender: SocketSender,
) -> Result<Uuid, Option<DisconnectReason>> {
    link_span(&Span::current(), span_context);
    let pending = match hub_service.request_connect(user_id, session_key, socket_sender, vec![TopicKey::Ping]) {
        Ok(pending) => pending,
        Err(err) => {
            tracing::warn!("[{user_id}] Failed to enqueue connection registration: {err:#?}");
            hub_metrics().connect_rejected("hub_stopped");
            return Err(None);
        }
    };
    match pending.wait_until_registered().await {
        Ok(connection_id) => {
            Span::current().record("ws.connection_id", display(connection_id));
            Ok(connection_id)
        }
        Err(err) => {
            tracing::warn!("[{user_id}] Connection registration failed: {err:#?}");
            hub_metrics().connect_rejected("registration_failed");
            Err(Some(DisconnectReason::DeadChannel))
        }
    }
}

/// Removes the connection from the hub.
#[instrument(
    name = "ws close",
    parent = None,
    skip_all,
    fields(enduser.id = %user_id, ws.connection_id = %connection_id)
)]
fn close_connection(hub_service: &HubService, user_id: Uuid, connection_id: Uuid) {
    if let Err(err) = hub_service.request_disconnect(user_id, connection_id, DisconnectReason::Client) {
        tracing::info!("[{user_id}] Failed to send disconnect command (hub stopped): {err:#?}");
    }
}

#[cfg(test)]
#[path = "connect_test.rs"]
mod connect_test;
