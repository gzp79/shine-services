//! The names of the stream enums on the JS side, shared by the wasm streams.
use crate::replica::{ApplyResult, StreamStatus};
use wasm_bindgen::prelude::*;

#[wasm_bindgen(typescript_custom_section)]
const TS_WASM_STREAM_NAMES: &str = r#"
export type ReplicaStreamStatus = "waiting" | "live" | "desynced";

export type ReplicaApplyResult = "applied" | "resubscribe" | "diverged";
"#;

pub fn status_name(status: StreamStatus) -> &'static str {
    match status {
        StreamStatus::Waiting => "waiting",
        StreamStatus::Live => "live",
        StreamStatus::Desynced => "desynced",
    }
}

pub fn apply_result_name(result: ApplyResult) -> &'static str {
    match result {
        ApplyResult::Applied => "applied",
        ApplyResult::Resubscribe => "resubscribe",
        ApplyResult::Diverged => "diverged",
    }
}
