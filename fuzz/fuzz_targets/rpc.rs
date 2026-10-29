//! The RPC socket's line parser (`ermine_rpc::Message::parse`), which reads every line a
//! client sends, and what the shell does with a request before dispatching it.
//!
//! Invariants: nothing panics; a parsed message written back with `ermine_rpc::line`
//! is one line that parses again as the same kind of message.

#![no_main]

use ermine_rpc::{Message, messages_of};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    for line in text.lines() {
        let Ok(msg) = Message::parse(line.trim()) else {
            continue;
        };
        let written = match &msg {
            Message::Request(r) => {
                let _ = r.params();
                let _ = r.is_notification();
                ermine_rpc::line(r)
            }
            Message::Response(r) => {
                if let Ok(v) = r.clone().into_result() {
                    let _ = messages_of(&v);
                }
                ermine_rpc::line(r)
            }
        };
        assert_eq!(written.matches('\n').count(), 1, "{written:?}");
        let again = Message::parse(written.trim_end()).expect("a written message must parse");
        assert_eq!(
            std::mem::discriminant(&again),
            std::mem::discriminant(&msg),
            "{line:?} -> {written:?}"
        );
    }
});
