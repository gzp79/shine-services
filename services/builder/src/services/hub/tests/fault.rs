//! Hub behavior under Redis faults.

use crate::{
    models::messages::{DisconnectReason, TopicKey},
    services::hub::control_command::ControlCommand,
    testing::hub::{Lifecycle, TestEgress, TestHub, TestHubOptions, TestSession},
};
use shine_test::{
    test,
    toxiproxy::{Stream, Toxic, Toxiproxy},
};
use std::{collections::HashMap, time::Duration};
use uuid::Uuid;

/// Upstream bytes of a registry write on a pooled connection: the checkout PING (14), the SET (127),
/// then the PUBLISH (124). Cutting in the PUBLISH applies the SET but loses the reply; cutting before
/// the SET ends applies nothing. A fresh connection adds its handshake, so the pool is warmed first.
const CUT_AFTER_SET: u64 = 200;
const CUT_IN_SET: u64 = 60;

/// Opens idle pooled connections, so the next commands do not pay a connection handshake.

#[test(serial = "hub-service")]
async fn connect_proceeds_when_the_registry_write_landed_but_its_reply_was_lost() {
    let toxiproxy = Toxiproxy::from_env();
    let _reset = toxiproxy.reset_guard().await;

    let mut test = TestHub::default_from_env().await;

    let user = Uuid::new_v4();

    let (first, mut first_rx) = test.connect_ping(user, 8).await;
    let _ = test.wait_all_commands().await;
    test.warmup().await;

    let proxy = toxiproxy.proxy("redis").await;
    proxy
        .add_toxic(&Toxic::limit_data("cut", Stream::Upstream, CUT_AFTER_SET))
        .await;
    let (second_sender, second_receiver) = crate::services::socket_channel(8);
    let second_pending = test
        .hub
        .request_connect(user, TestSession::new_random_key(), second_sender, vec![TopicKey::Ping])
        .unwrap();
    let second = second_pending.connection_id();
    let mut second_rx = TestEgress::new(second_receiver);
    let first_end = first_rx.next().await;
    proxy.remove_toxic("cut").await;
    second_pending.wait_until_registered().await.unwrap();

    assert!(first_end.is_none(), "the old connection was released: {first_end:?}");
    assert_eq!(
        first_rx.close_reason(),
        Some(DisconnectReason::Replaced),
        "the registry already names the new connection, so it must replace the old one"
    );
    let seen = test.wait_all_commands().await;
    assert_eq!(
        seen.lifecycle_of(user),
        [Lifecycle::Disconnected(first), Lifecycle::Connected(second)]
    );
    second_rx.drain().assert_open();
    test.assert_consistent([user], &HashMap::from([(user, second)])).await;

    test.cleanup_connection(user, second).await;
}

#[test(serial = "hub-service")]
async fn cancelled_connect_waiter_causes_the_registered_socket_to_be_removed() {
    const LATENCY_MS: u64 = 150;
    let toxiproxy = Toxiproxy::from_env();
    let _reset = toxiproxy.reset_guard().await;
    let mut test = TestHub::default_from_env().await;
    let proxy = toxiproxy.proxy("redis").await;
    proxy
        .add_toxic(&Toxic::latency("slow", Stream::Downstream, LATENCY_MS))
        .await;

    let user = Uuid::new_v4();
    let (socket_sender, socket) = crate::services::socket_channel(8);
    let mut socket = TestEgress::new(socket);
    let connect = {
        let hub = test.hub.clone();
        let session = TestSession::new_random_key();
        tokio::spawn(async move {
            hub.request_connect(user, session, socket_sender, vec![TopicKey::Ping])?
                .wait_until_registered()
                .await
        })
    };
    tokio::time::sleep(Duration::from_millis(20)).await;
    connect.abort();
    let _ = connect.await;

    let seen = test
        .wait_event(
            None,
            |event| matches!(event, crate::models::messages::HubEvent::UserDisconnected { user_id, .. } if *user_id == user),
        )
        .await
        .expect("cancelled registration is removed after it completes");
    proxy.remove_toxic("slow").await;

    assert_eq!(seen.lifecycle_of(user).len(), 2);
    socket.drain().assert_closed();
    assert_eq!(test.hub.stats().await.connections, 0);
    assert_eq!(test.find_connection_by_user(user).await, None);
}

#[test(serial = "hub-service")]
async fn connect_is_rejected_when_the_registry_write_did_not_land() {
    let toxiproxy = Toxiproxy::from_env();
    let _reset = toxiproxy.reset_guard().await;

    let mut test = TestHub::default_from_env().await;
    let user = Uuid::new_v4();

    let (first, mut first_rx) = test.connect_ping(user, 8).await;
    test.wait_all_commands().await;
    test.warmup().await;

    let proxy = toxiproxy.proxy("redis").await;
    proxy
        .add_toxic(&Toxic::limit_data("cut", Stream::Upstream, CUT_IN_SET))
        .await;
    let (second_sender, second_receiver) = crate::services::socket_channel(8);
    let second_pending = test
        .hub
        .request_connect(user, TestSession::new_random_key(), second_sender, vec![TopicKey::Ping])
        .unwrap();
    let mut second_rx = TestEgress::new(second_receiver);
    let second_end = second_rx.next().await;
    proxy.remove_toxic("cut").await;
    let registration = second_pending.wait_until_registered().await;

    // The new socket is released with a retryable close; the old connection stays intact and tracked.
    assert!(
        second_end.is_none(),
        "the rejected connection must be released: {second_end:?}"
    );
    assert_eq!(second_rx.close_reason(), Some(DisconnectReason::DeadChannel));
    assert!(registration.is_err());
    let seen = test.wait_all_commands().await;
    assert_eq!(seen.lifecycle_of(user), []);
    assert!(seen.drops().is_empty());
    first_rx.drain().assert_open();
    test.assert_consistent([user], &HashMap::from([(user, first)])).await;

    test.cleanup_connection(user, first).await;
}

#[test(serial = "hub-service")]
async fn disconnect_during_an_outage_releases_the_socket_and_leaves_the_row_to_the_ttl() {
    let toxiproxy = Toxiproxy::from_env();
    let _reset = toxiproxy.reset_guard().await;

    let mut test = TestHub::default_from_env().await;
    let user = Uuid::new_v4();

    let (connection, mut rx) = test.connect_ping(user, 8).await;
    test.wait_all_commands().await;

    let proxy = toxiproxy.proxy("redis").await;
    proxy.set_enabled(false).await;
    test.hub
        .request_disconnect(user, connection, DisconnectReason::SessionInvalid)
        .unwrap();
    // No barrier while Redis is down: its sentinel connect would be rejected too.
    let seen = test
        .wait_event(None, |_| true)
        .await
        .expect("the disconnect must not wedge on Redis");
    proxy.set_enabled(true).await;

    assert_eq!(seen.lifecycle_of(user), [Lifecycle::Disconnected(connection)]);
    rx.drain()
        .assert_closed()
        .assert_disconnects(&[DisconnectReason::SessionInvalid]);

    assert_eq!(test.hub.stats().await.connections, 0);
    assert_eq!(
        test.find_connection_by_user(user).await,
        Some(connection),
        "the registry row could not be removed; its TTL cleans it up"
    );

    test.delete_connection_by_user(user).await;
}

#[test(serial = "hub-service")]
async fn an_outage_keeps_live_connections_and_rejects_new_ones() {
    let tick = Duration::from_millis(100);

    let toxiproxy = Toxiproxy::from_env();
    let _reset = toxiproxy.reset_guard().await;

    let mut test = TestHub::from_env(TestHubOptions {
        heartbeat: tick,
        session_check: tick,
        ..Default::default()
    })
    .await;
    let user = Uuid::new_v4();
    let session_key = TestSession::seed(&test.redis, user).await;

    let (connection, mut rx) = test.connect(user, 8, vec![TopicKey::Ping], Some(session_key)).await;
    test.wait_all_commands().await;

    // Heartbeats and session checks fail for many ticks: a transient error must not disconnect anybody.
    let proxy = toxiproxy.proxy("redis").await;
    proxy.set_enabled(false).await;
    let new_user = Uuid::new_v4();
    let (rejected_sender, rejected_receiver) = crate::services::socket_channel(8);
    let rejected = test
        .hub
        .request_connect(
            new_user,
            TestSession::new_random_key(),
            rejected_sender,
            vec![TopicKey::Ping],
        )
        .unwrap();
    let mut rejected_rx = TestEgress::new(rejected_receiver);
    assert!(
        rejected.wait_until_registered().await.is_err(),
        "a connect during the outage is rejected"
    );
    assert!(rejected_rx.next().await.is_none(), "the rejected socket is closed");
    let during = test.wait_event(Some(tick * 10), |_| true).await;
    assert!(during.is_none(), "nothing may change during the outage: {during:?}");
    proxy.set_enabled(true).await;

    // After the outage the ticks succeed again and the live connection is still there.
    tokio::time::sleep(tick * 5).await;
    let seen = test.wait_all_commands().await;
    assert_eq!(seen.lifecycle_of(user), []);
    rx.drain().assert_open();
    assert!(seen.drops().is_empty());
    test.assert_consistent([user, new_user], &HashMap::from([(user, connection)]))
        .await;

    test.cleanup_connection(user, connection).await;
}

/// A slow registry must not make a shutdown take as long as all the connections added up: the sockets are
/// told at once and the rows are removed side by side.
#[test(serial = "hub-service")]
async fn shutdown_with_a_slow_registry_takes_no_longer_than_one_round_of_removals() {
    const USERS: usize = 30;
    const LATENCY_MS: u64 = 300;

    let toxiproxy = Toxiproxy::from_env();
    let _reset = toxiproxy.reset_guard().await;

    let mut test = TestHub::default_from_env().await;
    let users: Vec<Uuid> = (0..USERS).map(|_| Uuid::new_v4()).collect();
    let mut receivers = Vec::with_capacity(USERS);
    for user in &users {
        receivers.push(test.connect_ping(*user, 8).await.1);
    }
    test.wait_all_commands().await;

    let proxy = toxiproxy.proxy("redis").await;
    proxy
        .add_toxic(&Toxic::latency("slow", Stream::Downstream, LATENCY_MS))
        .await;

    let started = std::time::Instant::now();
    test.hub.send_control(ControlCommand::Shutdown).unwrap();
    test.wait_for_shutdown_events().await;
    test.wait_shutdown_complete().await;
    let took = started.elapsed();
    proxy.remove_toxic("slow").await;

    assert!(
        took < Duration::from_secs(5),
        "the shutdown took {took:?}, the removals ran one after the other ({USERS} x {LATENCY_MS} ms at least)"
    );
    for rx in &mut receivers {
        rx.drain()
            .assert_closed()
            .assert_disconnects(&[DisconnectReason::Shutdown]);
    }
    for user in users {
        assert_eq!(test.find_connection_by_user(user).await, None, "a registry row is left");
    }
}
