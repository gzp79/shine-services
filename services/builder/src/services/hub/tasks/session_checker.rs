use crate::{
    models::messages::DisconnectReason,
    services::hub::{
        control_command::ControlCommand,
        hub_gateway::HubGateway,
        tasks::{BackgroundTask, ConnectionTracker},
    },
};
use shine_infra::session::{SessionKey, SessionStore, UserSessionError};
use std::{future::Future, sync::Arc};
use uuid::Uuid;

/// Sessions checked per Redis round trip. The scripts run without interruption, the bound keeps them short.
const CHECK_BATCH_SIZE: usize = 256;

/// Periodic consumer that validates each locally-tracked connection's session and requests a
/// targeted disconnect on expiry.
pub struct SessionChecker {
    session_service: Arc<SessionStore>,
    gateway: HubGateway,
}

impl SessionChecker {
    pub fn new(session_service: Arc<SessionStore>, gateway: HubGateway) -> Self {
        Self { session_service, gateway }
    }
}

impl BackgroundTask for SessionChecker {
    #[tracing::instrument(level = "debug", name = "hub session check", skip_all)]
    async fn on_tick(&mut self, tracker: &ConnectionTracker) {
        let connections: Vec<_> = tracker
            .connections()
            .iter()
            .map(|(user_id, (connection_id, session_key))| (*user_id, *connection_id, *session_key))
            .collect();

        let session_service = &self.session_service;
        let outcome = check_sessions(connections, CHECK_BATCH_SIZE, |sessions| async move {
            session_service.are_sessions_valid(&sessions).await
        })
        .await;

        for (user_id, connection_id) in outcome.invalid {
            tracing::info!("[{user_id}] session-invalid; requesting hub disconnect");
            // Target the exact connection we validated. If the user reconnected with a new
            // connection meanwhile, the hub ignores this stale id and keeps the fresh session.
            let command = ControlCommand::DisconnectUser {
                user_id,
                connection_id,
                reason: DisconnectReason::SessionInvalid,
            };
            if let Err(err) = self.gateway.send_control(command) {
                tracing::error!("[{user_id}] Failed to send expiry disconnect command: {err:#?}");
            }
        }
        // Transient/infrastructure errors (Redis unavailable, pool exhausted, ...): skip, the next tick
        // checks again. Reported once per tick, an outage would otherwise log once per connection.
        if let Some(err) = outcome.first_skipped {
            tracing::warn!(
                "session check skipped for {} connections due to transient errors, first: {err:#?}",
                outcome.skipped
            );
        }
    }
}

/// Result of checking the sessions of the tracked connections.
#[derive(Default)]
struct CheckOutcome {
    /// Connections whose session is gone or expired: (user, connection).
    invalid: Vec<(Uuid, Uuid)>,
    /// Number of connections that could not be checked because of a transient error.
    skipped: usize,
    first_skipped: Option<UserSessionError>,
}

impl CheckOutcome {
    fn skip(&mut self, count: usize, err: UserSessionError) {
        self.skipped += count;
        self.first_skipped.get_or_insert(err);
    }
}

/// Checks the sessions of the connections, `batch_size` of them per lookup.
async fn check_sessions<F, Fut>(
    connections: Vec<(Uuid, Uuid, SessionKey)>,
    batch_size: usize,
    lookup: F,
) -> CheckOutcome
where
    F: Fn(Vec<(Uuid, SessionKey)>) -> Fut,
    Fut: Future<Output = Result<Vec<bool>, UserSessionError>>,
{
    let mut outcome = CheckOutcome::default();
    for batch in connections.chunks(batch_size.max(1)) {
        let sessions = batch.iter().map(|&(user_id, _, key)| (user_id, key)).collect();
        match lookup(sessions).await {
            Ok(valid) if valid.len() == batch.len() => {
                for (&(user_id, connection_id, _), valid) in batch.iter().zip(valid) {
                    if !valid {
                        outcome.invalid.push((user_id, connection_id));
                    }
                }
            }
            Ok(valid) => {
                let err = UserSessionError::RedisError(redis::RedisError::from((
                    redis::ErrorKind::UnexpectedReturnType,
                    "session check result count mismatch",
                    format!("expected {}, got {}", batch.len(), valid.len()),
                )));
                outcome.skip(batch.len(), err);
            }
            Err(err) => outcome.skip(batch.len(), err),
        }
    }
    outcome
}

#[cfg(test)]
#[path = "session_checker_test.rs"]
mod session_checker_test;
