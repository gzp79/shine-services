use shine_game::replica::{
    stable_hash_of, ChatCommand, ChatMessage, ChatState, Command, ReplayState, CHAT_MAX_TEXT_BYTES,
};
use shine_test::test;
use uuid::Uuid;

#[test]
fn is_well_formed_add_text() {
    let add_text = |text: &str| ChatCommand::Add { text: text.to_string() };
    assert!(ChatState::is_well_formed(&add_text("hi")));
    assert!(!ChatState::is_well_formed(&add_text("")));
    assert!(!ChatState::is_well_formed(&add_text("  \n ")));
    assert!(ChatState::is_well_formed(&add_text(&"a".repeat(CHAT_MAX_TEXT_BYTES))));
    assert!(!ChatState::is_well_formed(&add_text(
        &"a".repeat(CHAT_MAX_TEXT_BYTES + 1)
    )));
    assert!(ChatState::is_well_formed(&ChatCommand::Remove { id: Uuid::nil() }));
}

#[test]
fn is_well_formed_replace_text() {
    let replace_text = |text: &str| ChatCommand::Replace {
        id: Uuid::nil(),
        text: text.to_string(),
    };
    assert!(ChatState::is_well_formed(&replace_text("fine")));
    assert!(!ChatState::is_well_formed(&replace_text(" ")));
    assert!(!ChatState::is_well_formed(&replace_text(
        &"a".repeat(CHAT_MAX_TEXT_BYTES + 1)
    )));
}

#[test]
fn chat_commands_has_stable_content_hash() {
    let id = Uuid::from_u128(9);

    assert_eq!(
        ChatCommand::Add { text: "hi".into() }.content_hash(),
        10797997847401506418
    );
    assert_eq!(ChatCommand::Remove { id }.content_hash(), 18384557926827126903);
    assert_eq!(
        ChatCommand::Replace { id, text: "new".into() }.content_hash(),
        8713239335255959125
    );
}

#[test]
fn chat_state_has_stable_hash() {
    let mut state = ChatState::default();
    state.messages.push_back(ChatMessage {
        id: Uuid::from_u128(1),
        user_id: Uuid::from_u128(7),
        text: "hi".into(),
        edited: false,
    });

    assert_eq!(stable_hash_of(&state), 2305080924836433373);
}

/// The vectors shared with the TypeScript tests (`client/web/src/engine/net/chat-replay.test.ts`): one file, checked by both
/// languages, so they cannot drift apart. Change a rule of the replay and this file with it.
fn golden() -> serde_json::Value {
    serde_json::from_str(include_str!("fixtures/chat-golden.json")).unwrap()
}

fn golden_uuid(value: &serde_json::Value) -> Uuid {
    Uuid::parse_str(value.as_str().unwrap()).unwrap()
}

fn golden_command(value: &serde_json::Value) -> ChatCommand {
    let text = || value["text"].as_str().unwrap().to_string();
    match value["kind"].as_str().unwrap() {
        "add" => ChatCommand::Add { text: text() },
        "remove" => ChatCommand::Remove { id: golden_uuid(&value["id"]) },
        "replace" => ChatCommand::Replace {
            id: golden_uuid(&value["id"]),
            text: text(),
        },
        kind => panic!("unknown command kind {kind}"),
    }
}

#[test]
fn golden_replay_hashes() {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use shine_game::replica::{encode_snapshot, CommandEnvelope, Replica};

    let golden = golden();
    let mut replica = Replica::<ChatState>::new();
    for (index, entry) in golden["log"].as_array().unwrap().iter().enumerate() {
        let envelope = CommandEnvelope::new(
            index as i64 + 1,
            golden_uuid(&entry["commandId"]),
            golden_uuid(&entry["userId"]),
            replica.chain_hash(),
            golden_command(&entry["command"]),
            0,
        );
        replica.apply_next(&envelope).unwrap();
        let hashes = (
            envelope.command_hash.to_string(),
            replica.chain_hash().to_string(),
            replica.hash().to_string(),
        );
        let expected = |key: &str| entry[key].as_str().unwrap().to_string();
        assert_eq!(
            hashes,
            (expected("commandHash"), expected("chainHash"), expected("stateHash")),
            "version {}",
            index + 1
        );
    }
    assert_eq!(
        STANDARD.encode(encode_snapshot(replica.state()).unwrap()),
        golden["finalSnapshot"].as_str().unwrap()
    );
}

#[test]
fn golden_command_bytes() {
    use shine_game::replica::encode_command;

    for entry in golden()["commandBytes"].as_array().unwrap() {
        let expected: Vec<u8> = entry["bytes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| b.as_u64().unwrap() as u8)
            .collect();
        let command = golden_command(&entry["command"]);
        assert_eq!(
            encode_command::<ChatState>(&command).unwrap(),
            expected,
            "{}",
            entry["name"]
        );
    }
}
