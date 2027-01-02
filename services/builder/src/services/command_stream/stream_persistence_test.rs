use super::*;
use crate::{
    models::CommandStreamError,
    repositories::{command_inbox::CommandInboxDb, command_log::CommandLogDb},
    services::command_stream::{LogConfig, StreamConfig},
    testing::command_stream::{ChatLog, TestInbox, TestLog, TestStreamId},
};
use shine_game::replica::{fold_chain_hash, ChatState, StreamId};
use shine_test::test;

async fn fixture() -> (TestInbox, TestLog) {
    (TestInbox::from_env().await, TestLog::from_env().await)
}

/// Nothing is spawned: the persistence is driven straight from the test.
fn persistence(
    stream_id: StreamId,
    inbox: &TestInbox,
    log: &TestLog,
    config: StreamConfig,
) -> StreamPersistence<ChatState, impl CommandInboxDb + 'static, impl CommandLogDb + 'static> {
    StreamPersistence::new(
        stream_id,
        StreamLogService::new(inbox.db.clone(), log.db.clone(), config),
    )
}

#[test]
async fn loading_takes_the_latest_snapshot_and_tail() {
    let (inbox, log) = fixture().await;
    let (stream_id, room) = log.seed_chat_log_and_snapshots(10, &[4, 7]).await;

    let loaded = persistence(stream_id, &inbox, &log, StreamConfig::default())
        .reload("the stream is starting")
        .await;

    let PersistResult::Reloaded { snapshot, tail, .. } = loaded else {
        panic!("expected the log to be read");
    };
    assert_eq!(snapshot.as_ref().map(|snapshot| snapshot.version), Some(7));
    assert_eq!(
        tail.iter().map(|command| command.version).collect::<Vec<_>>(),
        vec![8, 9, 10]
    );
    assert_eq!(&*tail, &room.commands[7..]);
}

// The chain only folds the stored hashes, so a row whose data was replaced still replays, unless the
// data is hashed again when it is read.
#[test]
async fn a_command_whose_data_does_not_match_its_stored_hash_is_corrupt_on_load() {
    let (inbox, log) = fixture().await;
    let id = TestStreamId::new_chat();
    log.db.ensure_stream(&id).await.unwrap();
    let mut commands = ChatLog::new("a", 3).commands;
    // The hash of the third command is not the hash of its data, and the chain is folded from that
    // hash, so every chain check passes.
    let parent_chain_hash = commands[1].chain_hash;
    let forged = &mut commands[2];
    forged.command_hash ^= 1;
    forged.chain_hash = fold_chain_hash(
        parent_chain_hash,
        forged.version,
        forged.command_id,
        forged.user_id,
        forged.command_hash,
        forged.entropy,
    );
    log.db.append(&id, &commands, 0).await.unwrap();

    let loaded = persistence(id, &inbox, &log, StreamConfig::default())
        .reload("the stream is starting")
        .await;

    assert!(
        matches!(
            &loaded,
            PersistResult::Failed {
                error: CommandStreamError::Corrupt(_)
            }
        ),
        "{loaded:?}"
    );
}

#[test]
async fn a_snapshot_whose_state_does_not_match_its_stored_hash_is_corrupt_on_load() {
    let (inbox, log) = fixture().await;
    let (id, room) = log.seeded_chat_log(6).await;
    let mut snapshot = room.snapshot_at(4);
    snapshot.hash ^= 1;
    log.db.try_store_snapshot(&id, &snapshot).await.unwrap();

    let loaded = persistence(id, &inbox, &log, StreamConfig::default())
        .reload("the stream is starting")
        .await;

    assert!(
        matches!(
            &loaded,
            PersistResult::Failed {
                error: CommandStreamError::Corrupt(_)
            }
        ),
        "{loaded:?}"
    );
}

#[test]
async fn persistence_appends_replays_and_returns_a_snapshot() {
    let (inbox, log) = fixture().await;
    let stream_id = TestStreamId::new_chat();
    let room = ChatLog::new("persist", 4);
    let config = StreamConfig {
        log: LogConfig {
            snapshot_every: 2,
            ..LogConfig::default()
        },
        ..StreamConfig::default()
    };
    let mut persistence = persistence(stream_id.clone(), &inbox, &log, config);
    persistence.reload("the stream is starting").await;

    let result = persistence.persist_commands(0, 0, room.commands.clone().into()).await;

    let PersistResult::Advanced {
        canonical,
        snapshot,
        checkpoint,
    } = result
    else {
        panic!("expected an advanced result");
    };
    assert_eq!(&*canonical, room.commands);
    assert_eq!(snapshot.as_ref().map(|value| value.version), Some(4));
    assert_eq!(checkpoint.map(|value| value.version), Some(4));
    assert_eq!(log.all_commands(&stream_id).await, room.commands);
    assert_eq!(
        log.db
            .latest_snapshot(&stream_id, 4)
            .await
            .unwrap()
            .map(|value| value.version),
        Some(4)
    );
}

#[test]
async fn concurrent_instances_converge_on_the_same_canonical_batch() {
    let (inbox, log) = fixture().await;
    let stream_id = TestStreamId::new_chat();
    let room = ChatLog::new("shared", 6);
    let mut first = persistence(stream_id.clone(), &inbox, &log, StreamConfig::default());
    let mut second = persistence(stream_id.clone(), &inbox, &log, StreamConfig::default());
    first.reload("the stream is starting").await;
    second.reload("the stream is starting").await;

    let commands = || room.commands.clone().into();
    let (first_result, second_result) = tokio::join!(
        first.persist_commands(0, 0, commands()),
        second.persist_commands(0, 0, commands())
    );

    for result in [first_result, second_result] {
        let PersistResult::Advanced { canonical, .. } = result else {
            panic!("both instances must converge without a reload");
        };
        assert_eq!(&*canonical, room.commands);
    }
    assert_eq!(log.all_commands(&stream_id).await, room.commands);
}

#[test]
async fn reconciliation_reloads_only_when_the_durable_head_changed() {
    let (inbox, log) = fixture().await;
    let stream_id = TestStreamId::new_chat();
    let mut watcher = persistence(stream_id.clone(), &inbox, &log, StreamConfig::default());
    let mut peer = persistence(stream_id.clone(), &inbox, &log, StreamConfig::default());
    watcher.reload("the stream is starting").await;
    peer.reload("the stream is starting").await;

    assert!(matches!(watcher.reconcile(0, 0).await, PersistResult::Current));

    let room = ChatLog::new("peer", 2);
    let result = peer.persist_commands(0, 0, room.commands.clone().into()).await;
    assert!(matches!(result, PersistResult::Advanced { .. }));

    let PersistResult::Reloaded { tail, .. } = watcher.reconcile(0, 0).await else {
        panic!("the changed durable head must reload the canonical history");
    };
    assert_eq!(&*tail, room.commands);
}
