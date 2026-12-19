//! The clipboard helper leaves no copy of the text in freed memory, nor
//! does a locked vault leave its entries' secrets: every heap block freed
//! meanwhile is scanned for the text (a global allocator that looks before
//! it frees), and none may hold it. One test in this binary, so no other
//! test's blocks are scanned.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;
use yoink_core::Result;
use yoink_core::model::{CardFields, Category, Entry, Vault};
use yoink_desktop::clipboard::{self, Board, Ended};
use yoink_desktop::clock::FakeClock;
use zeroize::Zeroizing;

/// A fixture marker, not a real secret: what the scan looks for.
const MARK: &[u8] = b"fixture-marker-7Qv2-not-a-secret";

static WATCH: AtomicBool = AtomicBool::new(false);
static FOUND: AtomicUsize = AtomicUsize::new(0);

struct Scan;

unsafe impl GlobalAlloc for Scan {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if WATCH.load(Ordering::SeqCst) && layout.size() >= MARK.len() {
            // SAFETY: the block is still ours until System frees it.
            let block = unsafe { std::slice::from_raw_parts(ptr, layout.size()) };
            if block.windows(MARK.len()).any(|w| w == MARK) {
                FOUND.fetch_add(1, Ordering::SeqCst);
            }
        }
        unsafe { System.dealloc(ptr, layout) }
    }
    // `realloc` is GlobalAlloc's own: alloc, copy, then `dealloc` above,
    // so a block a buffer outgrows is scanned too.
}

#[global_allocator]
static A: Scan = Scan;

/// A clipboard that keeps its copy as the helper must: zeroed when let go.
struct Mem {
    text: Option<Zeroizing<String>>,
    stamp: u64,
}

impl Board for Mem {
    fn put(&mut self, text: &str) -> Result<u64> {
        let mut t = Zeroizing::new(String::with_capacity(text.len()));
        t.push_str(text);
        self.text = Some(t);
        self.stamp += 1;
        Ok(self.stamp)
    }
    fn stamp(&mut self) -> Option<u64> {
        Some(self.stamp)
    }
    fn holds(&mut self, text: &str) -> bool {
        self.text.as_ref().is_some_and(|t| t.as_str() == text)
    }
    fn clear(&mut self) {
        self.text = None;
        self.stamp += 1;
    }
}

/// Stdin as the helper has it: a pipe, which gives the text in pieces and
/// says nothing of its length (a `&[u8]` would let `read_to_end` reserve
/// it all at once and hide any growth).
struct Pipe<'a>(&'a [u8]);

impl std::io::Read for Pipe<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = buf.len().min(self.0.len()).min(100);
        buf[..n].copy_from_slice(&self.0[..n]);
        self.0 = &self.0[n..];
        Ok(n)
    }
}

#[test]
fn no_freed_block_holds_a_copied_text_or_a_locked_entrys_secret() {
    // A long text (many times the first buffer) makes any growth by
    // reallocation show.
    let mut input = Vec::new();
    for _ in 0..200 {
        input.extend_from_slice(MARK);
    }
    let input = Zeroizing::new(input);

    WATCH.store(true, Ordering::SeqCst);
    {
        let text = clipboard::read_secret(Pipe(&input), clipboard::MAX_TEXT).unwrap();
        assert_eq!(text.len(), input.len());
        let mut board = Mem {
            text: None,
            stamp: 0,
        };
        let mut out = Vec::new();
        let ended = clipboard::serve_on(
            &mut board,
            &FakeClock::new(),
            &text,
            Duration::from_secs(15),
            &mut out,
        )
        .unwrap();
        assert_eq!(ended, Ended::Cleared);
        assert!(board.text.is_none());
    }
    WATCH.store(false, Ordering::SeqCst);
    assert_eq!(
        FOUND.load(Ordering::SeqCst),
        0,
        "freed heap blocks still holding the copied text"
    );

    // The TUI locking: the open vault is replaced, its entries let go.
    let mark = std::str::from_utf8(MARK).unwrap();
    let secret = |extra: &str| {
        let mut s = String::with_capacity(MARK.len() + extra.len());
        s.push_str(mark);
        s.push_str(extra);
        s
    };
    let mut vault = Vault::new();
    let mut login = Entry::new(Category::Login, "github");
    login.password = secret("");
    login.notes = Some(secret("-notes"));
    vault.add(login);
    let mut card = Entry::new(Category::CreditCard, "amex");
    card.card = Some(CardFields {
        holder: None,
        number: Some(secret("-number")),
        expiry: None,
        cvv: Some(secret("-cvv")),
    });
    vault.add(card);
    WATCH.store(true, Ordering::SeqCst);
    vault = Vault::new();
    WATCH.store(false, Ordering::SeqCst);
    assert!(vault.entries.is_empty());
    assert_eq!(
        FOUND.load(Ordering::SeqCst),
        0,
        "freed heap blocks still holding an entry's secret after a lock"
    );
}
