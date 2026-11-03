//! The phishing checks (`ermine_core::safety`): the ClickFix command detector, skeletons
//! and look-alike checks, the block list parser and the lists' cache decoder.
//!
//! Input: any bytes. As text it is a clipboard write, a domain, a list; as bytes a cache
//! file. Invariants: nothing panics; a skeleton is stable (the skeleton of a skeleton is
//! itself); a target is never its own look-alike; the detector does not depend on
//! surrounding white space; a parsed list survives the cache round trip; `decode` takes
//! only what `encode` writes back the same.

#![no_main]

use ermine_core::safety::clickfix::trap;
use ermine_core::safety::lists::{self, Lists};
use ermine_core::safety::lookalike::{self, Targets, skeleton};
use ermine_core::safety::signin::Signals;
use libfuzzer_sys::fuzz_target;
use std::sync::LazyLock;

static TARGETS: LazyLock<Targets> = LazyLock::new(Targets::common);

fuzz_target!(|data: &[u8]| {
    if let Some(decoded) = Lists::decode(data) {
        assert_eq!(decoded.encode(), data);
    }
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let verdict = trap(text);
    assert_eq!(trap(&format!("  {text}\n")), verdict, "{text:?}");

    let s = skeleton(text);
    assert_eq!(skeleton(&s), s, "{text:?}");
    let _ = lookalike::mixed_script(text);
    let first = text.split_whitespace().next().unwrap_or("");
    if let Some(m) = TARGETS.check(first) {
        assert!(!TARGETS.contains(first), "{first:?} is a target: {m:?}");
    }
    let mut own = Targets::default();
    own.add(first, true);
    assert_eq!(own.check(first), None, "{first:?}");

    let list = lists::parse("fuzz", text, 1);
    let all = Lists::new(vec![list]);
    assert_eq!(Lists::decode(&all.encode()), Some(all.clone()));
    let _ = all.url(text);
    let _ = all.host(first);

    let signals = Signals::parse(text);
    assert_eq!(Signals::parse(&signals.names()), signals);
});
