use crate::replica::{decode_command, encode_snapshot, ChatState, CommandEnvelope, ReplayState, Replica};
use uuid::Uuid;
use wasm_bindgen::prelude::*;

fn parse_uuid(text: &str) -> Result<Uuid, JsError> {
    Uuid::parse_str(text).map_err(|_| JsError::new("not a uuid"))
}

#[wasm_bindgen(js_name = "ChatReplay")]
#[derive(Default)]
pub struct WasmChatReplay {
    replica: Replica<ChatState>,
}

#[wasm_bindgen(js_class = "ChatReplay")]
impl WasmChatReplay {
    #[wasm_bindgen(constructor)]
    pub fn new() -> WasmChatReplay {
        Self::default()
    }

    /// Appends a command to the log. Throws when the bytes are not a canonical, well-formed command: the server
    /// refuses those at ingest, so they never reach the log.
    pub fn apply(&mut self, command_id: &str, user_id: &str, command: &[u8]) -> Result<(), JsError> {
        let command = decode_command::<ChatState>(command).map_err(|err| JsError::new(&err.to_string()))?;
        if !ChatState::is_well_formed(&command) {
            return Err(JsError::new("command is not well formed"));
        }
        let envelope = CommandEnvelope::new(
            self.replica.version() + 1,
            parse_uuid(command_id)?,
            parse_uuid(user_id)?,
            self.replica.chain_hash(),
            command,
            0,
        );
        self.replica
            .apply_next(&envelope)
            .map(|_| ())
            .map_err(|err| JsError::new(&err.to_string()))
    }

    pub fn version(&self) -> f64 {
        self.replica.version() as f64
    }

    /// The hashes are `u64`: decimal strings, as in `chat-golden.json`.
    pub fn state_hash(&self) -> String {
        self.replica.hash().to_string()
    }

    pub fn chain_hash(&self) -> String {
        self.replica.chain_hash().to_string()
    }

    /// The postcard bytes of the state, as the server stores it in a snapshot.
    pub fn snapshot(&self) -> Result<Vec<u8>, JsError> {
        encode_snapshot(self.replica.state()).map_err(|err| JsError::new(&err.to_string()))
    }
}
