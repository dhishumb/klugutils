//! The native half of the mixed debug proof: one function with a few
//! locals worth reading. `dap_proof.py` breaks on the line marked
//! `BREAK-RUST` (found by the marker, so the line number may move) and
//! expects, for `add_scaled([1, 2, 3], 5)`: k = 5, factor = 10, total = 60.
//!
//! `describe` and `crunch` are the Kludge check's (`real-kludge.sh`):
//! `describe` holds a `String` and two `Vec`s to read through rustc's
//! LLDB formatters (the line with the marker comment); `crunch` spends a while in
//! Rust with the GIL released, so a pause can land on either side.

use pyo3::prelude::*;

/// Sum of `x * k * 2` over `xs`.
#[pyfunction]
fn add_scaled(xs: Vec<i64>, k: i64) -> i64 {
    let factor = k * 2;
    let mut total = 0;
    for x in xs.iter() {
        total += x * factor;
    }
    let result = total; // BREAK-RUST
    result
}

/// `"<label>: <n> items, doubled <doubled:?>"`.
#[pyfunction]
fn describe(label: String, xs: Vec<i64>) -> String {
    let doubled: Vec<i64> = xs.iter().map(|x| x * 2).collect();
    let greeting = format!("{label}: {} items", xs.len());
    let text = format!("{greeting}, doubled {doubled:?}"); // BREAK-RUST-KLUDGE
    text
}

/// About `ms` milliseconds in Rust, the GIL released (as a real
/// extension doing work does): debugpy cannot stop Python meanwhile.
#[pyfunction]
fn crunch(py: Python<'_>, ms: u64) -> u64 {
    py.allow_threads(|| {
        let until = std::time::Instant::now() + std::time::Duration::from_millis(ms);
        let mut spins: u64 = 0;
        while std::time::Instant::now() < until {
            spins = spins.wrapping_add(1);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        spins
    })
}

#[pymodule]
fn nativedemo(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(add_scaled, m)?)?;
    m.add_function(wrap_pyfunction!(describe, m)?)?;
    m.add_function(wrap_pyfunction!(crunch, m)?)?;
    Ok(())
}
