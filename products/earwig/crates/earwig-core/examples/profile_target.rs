//! A small program to point earwig's profiler at: it listens on a port,
//! spends most of its time in one deliberately slow function, and
//! allocates steadily (and leaks a little on purpose).
//!
//!     cargo run -p earwig-core --example profile_target
//!     earwig profile <pid> --for 3 --heap
//!     earwig run --malloc-stacks --profile -- target/debug/examples/profile_target
//!
//! Prints `listening on 127.0.0.1:PORT pid PID` and runs until killed (or
//! for `--secs N`).

use std::io::{Read, Write};
use std::net::TcpListener;
use std::time::{Duration, Instant};

mod work {
    /// The slow function: a pointless checksum loop the profiler should
    /// find on top of the stack most of the time.
    #[inline(never)]
    pub fn slow_checksum(data: &[u8], rounds: u32) -> u64 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for _ in 0..rounds {
            for b in data {
                h ^= u64::from(*b);
                h = h.wrapping_mul(0x0100_0000_01b3);
            }
        }
        std::hint::black_box(h)
    }

    /// The allocation site: a buffer that is kept, so the heap grows.
    #[inline(never)]
    pub fn grow_buffer(len: usize) -> Vec<u8> {
        let mut v = Vec::with_capacity(len);
        v.resize(len, 7u8);
        std::hint::black_box(v)
    }

    /// Leak a small allocation on purpose, for `leaks`.
    #[inline(never)]
    pub fn leak_some(len: usize) {
        let v = vec![1u8; len];
        std::mem::forget(std::hint::black_box(v));
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let secs: Option<u64> = args
        .iter()
        .position(|a| a == "--secs")
        .and_then(|i| args.get(i + 1))
        .and_then(|s| s.parse().ok());
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = listener.local_addr().expect("addr");
    println!("listening on {addr} pid {}", std::process::id());
    std::thread::spawn(move || {
        for mut s in listener.incoming().flatten() {
            let mut buf = [0u8; 1024];
            let _ = s.read(&mut buf);
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
        }
    });

    let start = Instant::now();
    let data = vec![3u8; 64 * 1024];
    let mut kept: Vec<Vec<u8>> = Vec::new();
    let mut tick = 0u64;
    loop {
        work::slow_checksum(&data, 40);
        if tick.is_multiple_of(5) {
            // ~64 KiB kept every few ms: steady growth, capped at ~1 GiB.
            if kept.len() < 16_000 {
                kept.push(work::grow_buffer(64 * 1024));
            }
            work::leak_some(256);
        }
        tick += 1;
        if tick.is_multiple_of(200) {
            println!("INFO tick {tick} kept {} buffers", kept.len());
        }
        std::thread::sleep(Duration::from_millis(1));
        if secs.is_some_and(|s| start.elapsed() >= Duration::from_secs(s)) {
            break;
        }
    }
}
