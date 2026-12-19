//! Regenerate the embedded AWS IP range snapshot from AWS's
//! `ip-ranges.json`:
//!
//!     curl -sSfo /tmp/ip-ranges.json https://ip-ranges.amazonaws.com/ip-ranges.json
//!     cargo run -p earwig-core --example aws_ranges -- /tmp/ip-ranges.json \
//!         > crates/earwig-core/data/aws-ip-ranges.txt

fn main() {
    let Some(path) = std::env::args().nth(1) else {
        eprintln!("usage: aws_ranges <ip-ranges.json>");
        std::process::exit(2);
    };
    let json = match std::fs::read_to_string(&path) {
        Ok(j) => j,
        Err(e) => {
            eprintln!("{path}: {e}");
            std::process::exit(1);
        }
    };
    match earwig_core::aws_ranges::compact_from_json(&json) {
        Ok(text) => print!("{text}"),
        Err(e) => {
            eprintln!("{path}: {e}");
            std::process::exit(1);
        }
    }
}
