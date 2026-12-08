//! Unit tests of the batched session checks of the checker.

use super::*;
use ring::rand::SystemRandom;
use shine_test::test;
use std::sync::Mutex;

fn connections(count: usize) -> Vec<(Uuid, Uuid, SessionKey)> {
    let random = SystemRandom::new();
    (0..count)
        .map(|_| (Uuid::new_v4(), Uuid::new_v4(), SessionKey::new_random(&random).unwrap()))
        .collect()
}

#[test]
async fn checks_are_batched_and_bounded() {
    let batches = Mutex::new(Vec::new());

    let outcome = check_sessions(connections(10), 4, |sessions| {
        batches.lock().unwrap().push(sessions.len());
        async move { Ok(vec![true; sessions.len()]) }
    })
    .await;

    assert_eq!(*batches.lock().unwrap(), vec![4, 4, 2]);
    assert!(outcome.invalid.is_empty());
    assert_eq!(outcome.skipped, 0);
}

#[test]
async fn every_connection_gets_its_own_verdict() {
    let all = connections(10);
    let expired: Vec<Uuid> = all.iter().step_by(3).map(|(user_id, _, _)| *user_id).collect();

    let outcome = check_sessions(all.clone(), 4, |sessions| {
        let expired = expired.clone();
        async move { Ok(sessions.iter().map(|(user_id, _)| !expired.contains(user_id)).collect()) }
    })
    .await;

    assert_eq!(outcome.invalid.len(), expired.len());
    for (user_id, connection_id) in outcome.invalid {
        let (_, expected_connection, _) = all.iter().find(|(u, _, _)| *u == user_id).unwrap();
        assert_eq!(connection_id, *expected_connection);
        assert!(expired.contains(&user_id), "{user_id}");
    }
}

#[test]
async fn a_failed_batch_skips_only_its_connections() {
    let calls = Mutex::new(0usize);

    let outcome = check_sessions(connections(6), 3, |sessions| {
        let call = {
            let mut calls = calls.lock().unwrap();
            *calls += 1;
            *calls
        };
        async move {
            if call == 1 {
                Err(UserSessionError::Unauthenticated)
            } else {
                Ok(vec![false; sessions.len()])
            }
        }
    })
    .await;

    assert_eq!(outcome.skipped, 3);
    assert!(outcome.first_skipped.is_some());
    assert_eq!(outcome.invalid.len(), 3);
}

#[test]
async fn a_reply_of_the_wrong_length_skips_the_batch() {
    let outcome = check_sessions(connections(4), 4, |_| async { Ok(vec![false; 3]) }).await;

    assert_eq!(outcome.skipped, 4);
    assert!(outcome.invalid.is_empty());
}
