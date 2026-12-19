//! Symbol names: Rust demangling, the module path of a function, and
//! which frames mean "blocked in the kernel" rather than running.

/// A symbol as shown to the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Symbol {
    /// Readable name: demangled, without hashes or C++ argument lists'
    /// noise removed (arguments are kept for C++ overloads).
    pub function: String,
    /// The module path (`myapp::db`), when the name has one.
    pub namespace: Option<String>,
    /// The name was a Rust symbol.
    pub rust: bool,
}

/// Rust legacy symbols end in `::h` and 16 hex digits once demangled.
fn strip_legacy_hash(s: &str) -> &str {
    match s.rfind("::h") {
        Some(i) if s.len() - i == 19 && s[i + 3..].bytes().all(|b| b.is_ascii_hexdigit()) => {
            &s[..i]
        }
        _ => s,
    }
}

/// Demangle a symbol and find its module path. Rust (v0 `_R...` and
/// legacy `_ZN...E`) is demangled here; C++ and Swift names arrive already
/// demangled from the macOS tools and only get their namespace split off.
pub fn demangle(raw: &str) -> Symbol {
    let raw = raw.trim();
    // macOS prefixes C symbols with `_`; Rust v0 symbols then start `__R`.
    let candidate = raw
        .strip_prefix('_')
        .filter(|s| s.starts_with("_R") || s.starts_with("_ZN"));
    for s in [Some(raw), candidate].into_iter().flatten() {
        if let Ok(d) = rustc_demangle::try_demangle(s) {
            let function = format!("{d:#}");
            let namespace = namespace_of(&function);
            return Symbol {
                function,
                namespace,
                rust: true,
            };
        }
    }
    // Already-demangled Rust legacy names (`std::rt::lang_start::h0123...`).
    let stripped = strip_legacy_hash(raw);
    if stripped.len() != raw.len() {
        return Symbol {
            function: stripped.to_string(),
            namespace: namespace_of(stripped),
            rust: true,
        };
    }
    Symbol {
        function: raw.to_string(),
        namespace: if raw.contains("::") {
            namespace_impl(raw, false)
        } else {
            objc_class(raw)
        },
        rust: false,
    }
}

/// `-[NSString length]` → `NSString`.
fn objc_class(s: &str) -> Option<String> {
    let body = s.strip_prefix("-[").or_else(|| s.strip_prefix("+["))?;
    let class = body.split([' ', '(']).next()?;
    (!class.is_empty()).then(|| class.to_string())
}

/// Split a path at top-level `::` (not inside `<...>`, `(...)`, `[...]`).
fn segments(path: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut start = 0;
    let b = path.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'<' | b'(' | b'[' | b'{' => depth += 1,
            b'>' | b')' | b']' | b'}' => depth -= 1,
            b':' if depth == 0 && b.get(i + 1) == Some(&b':') => {
                out.push(&path[start..i]);
                i += 2;
                start = i;
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    out.push(&path[start..]);
    out
}

/// Remove `<...>` generic arguments.
fn strip_generics(s: &str) -> String {
    let mut out = String::new();
    let mut depth = 0i32;
    for c in s.chars() {
        match c {
            '<' => depth += 1,
            '>' => depth -= 1,
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    out
}

/// Remove a trailing C++ argument list: `ns::f(int, char*) const` → `ns::f`.
fn strip_args(s: &str) -> &str {
    let mut depth = 0i32;
    for (i, c) in s.char_indices() {
        match c {
            '<' => depth += 1,
            '>' => depth -= 1,
            '(' if depth == 0 && i > 0 => return &s[..i],
            _ => {}
        }
    }
    s
}

/// The module path a function lives in.
///
/// - `myapp::db::query` → `myapp::db`
/// - `myapp::main::{closure#0}` → `myapp`
/// - `<core::slice::iter::Iter<u8> as core::iter::Iterator>::next` →
///   `core::slice::iter` (the module of the type the method is on)
/// - `alloc::vec::Vec<u8>::push`, `<alloc::vec::Vec<u8>>::push` → `alloc::vec`
/// - `dyld::ThreadLocalVariables::addTermFunc(void*)` →
///   `dyld::ThreadLocalVariables`
pub fn namespace_of(function: &str) -> Option<String> {
    namespace_impl(function, true)
}

/// `rust`: a trailing capitalised segment is a type to drop (Rust
/// inherent methods); for C++ it is the class and is kept.
fn namespace_impl(function: &str, rust: bool) -> Option<String> {
    let f = strip_args(function.trim());
    // Methods: take the type the method is defined on.
    if let Some(rest) = f.strip_prefix('<') {
        let mut depth = 1i32;
        let mut end = None;
        for (i, c) in rest.char_indices() {
            match c {
                '<' => depth += 1,
                '>' => {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(i);
                        break;
                    }
                }
                _ => {}
            }
        }
        let inner = &rest[..end?];
        // `<T as Trait>`: T's module; `<T>`: T's. A primitive T (`<u8 as
        // alloc::vec::SpecFromElem>`) has none: use the trait's.
        let (self_ty, trait_path) = split_as(inner);
        let self_ty = self_ty
            .trim_start_matches(['&', '*'])
            .trim_start_matches("mut ")
            .trim_start_matches("const ");
        return type_module(self_ty).or_else(|| trait_path.and_then(type_module));
    }
    let mut segs: Vec<String> = segments(f)
        .into_iter()
        .map(strip_generics)
        // A turbofish (`f::<T>`) is not a path segment.
        .filter(|s| !s.is_empty() && !s.starts_with('<'))
        .collect();
    // Closures and shims belong to the function that contains them.
    while segs.last().is_some_and(|s| s.starts_with('{')) {
        segs.pop();
    }
    if segs.len() < 2 {
        return None;
    }
    segs.pop();
    // `alloc::vec::Vec::push`: drop the type, keep its module.
    if rust
        && segs.len() >= 2
        && segs
            .last()
            .is_some_and(|s| s.starts_with(|c: char| c.is_ascii_uppercase()))
        && looks_rust(&segs)
    {
        segs.pop();
    }
    let ns = segs.join("::");
    (!ns.is_empty()).then_some(ns)
}

/// Rust paths start with a lowercase crate name; C++ namespaces and
/// classes keep their type segments.
fn looks_rust(segs: &[String]) -> bool {
    segs.first()
        .is_some_and(|s| s.starts_with(|c: char| c.is_ascii_lowercase()) && !s.contains(' '))
}

/// `T as Trait` → (`T`, Some(`Trait`)); `T` → (`T`, None).
fn split_as(inner: &str) -> (&str, Option<&str>) {
    let mut depth = 0i32;
    for (i, b) in inner.bytes().enumerate() {
        match b {
            b'<' | b'(' | b'[' => depth += 1,
            b'>' | b')' | b']' => depth -= 1,
            b' ' if depth == 0 && inner[i..].starts_with(" as ") => {
                return (&inner[..i], Some(&inner[i + 4..]));
            }
            _ => {}
        }
    }
    (inner, None)
}

/// Module of a type path: `core::slice::iter::Iter<u8>` → `core::slice::iter`.
fn type_module(ty: &str) -> Option<String> {
    let mut segs: Vec<String> = segments(ty).into_iter().map(strip_generics).collect();
    if segs.len() < 2 {
        // A primitive or a type with no path (`[T]`, `u8`).
        return None;
    }
    segs.pop();
    Some(segs.join("::"))
}

/// The crate (first path segment) of a namespace.
pub fn crate_of(namespace: &str) -> &str {
    namespace.split("::").next().unwrap_or(namespace)
}

/// Kernel calls a thread blocks in. A sample whose top frame is one of
/// these means the thread was waiting, not using CPU.
const WAITING: &[&str] = &[
    "__semwait_signal",
    "__semwait_signal_nocancel",
    "semaphore_wait_trap",
    "semaphore_timedwait_trap",
    "mach_msg_trap",
    "mach_msg2_trap",
    "mach_msg_overwrite_trap",
    "__psynch_cvwait",
    "__psynch_mutexwait",
    "__psynch_rw_rdlock",
    "__psynch_rw_wrlock",
    "__ulock_wait",
    "__ulock_wait2",
    "__workq_kernreturn",
    "__accept",
    "__accept_nocancel",
    "__select",
    "__select_nocancel",
    "__pselect",
    "__pselect_nocancel",
    "poll",
    "__poll_nocancel",
    "kevent",
    "kevent64",
    "kevent_qos",
    "kevent_id",
    "read",
    "__read_nocancel",
    "__recvfrom",
    "__recvfrom_nocancel",
    "__recvmsg",
    "__recvmsg_nocancel",
    "__wait4",
    "__wait4_nocancel",
    "__sigsuspend",
    "__sigsuspend_nocancel",
    "__sigwait",
    "__connect",
    "__connect_nocancel",
    "swtch_pri",
    "thread_switch",
    "__disable_threadsignal",
    "nanosleep",
];

/// Whether a top-of-stack frame means the thread was blocked.
pub fn is_waiting(module: &str, function: &str) -> bool {
    let kernel = module == "libsystem_kernel.dylib" || module == "libsystem_c.dylib";
    (kernel && WAITING.contains(&function))
        // V8's idle marker and Python's interpreter waiting.
        || function == "(idle)"
}

/// Frames that are the allocator rather than the code asking for memory:
/// malloc itself, C++ `operator new`, Rust's `alloc`/`core` internals.
pub fn is_allocator(module: &str, function: &str, namespace: Option<&str>) -> bool {
    if module == "libsystem_malloc.dylib" || module == "libc++abi.dylib" {
        return true;
    }
    const FNS: [&str; 12] = [
        "malloc",
        "calloc",
        "realloc",
        "valloc",
        "free",
        "posix_memalign",
        "aligned_alloc",
        "malloc_zone_malloc",
        "__rust_alloc",
        "__rust_alloc_zeroed",
        "__rust_realloc",
        "__rdl_alloc",
    ];
    if FNS.contains(&function)
        || function.starts_with("__rust_")
        || function.starts_with("__rdl_")
        || function.starts_with("__rg_")
        || function.starts_with("operator new")
        || function.starts_with("_malloc")
    {
        return true;
    }
    match namespace {
        Some(ns) => {
            let c = crate_of(ns);
            c == "alloc"
                || c == "core"
                || ns.starts_with("std::alloc")
                || ns.starts_with("hashbrown::raw")
        }
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rust_v0_symbols_from_sample() {
        let s = demangle("_RNvNtCs8h4AymoQutA_14profile_target4work13slow_checksum");
        assert_eq!(s.function, "profile_target::work::slow_checksum");
        assert_eq!(s.namespace.as_deref(), Some("profile_target::work"));
        assert!(s.rust);

        let s = demangle(
            "_RNvXs2J_NtNtCsjSAAZcmtVt9_4core5slice4iterINtB6_4IterhENtNtNtNtBa_4iter6traits8iterator8Iterator4nextCs8h4AymoQutA_14profile_target",
        );
        assert_eq!(
            s.function,
            "<core::slice::iter::Iter<u8> as core::iter::traits::iterator::Iterator>::next"
        );
        assert_eq!(s.namespace.as_deref(), Some("core::slice::iter"));

        // The instantiating crate suffix (gimli) is not part of the name.
        let s = demangle(
            "_RNvMs8_NtCs6eGy9mWPo3p_5alloc7raw_vecNtB5_11RawVecInner15try_allocate_inCsjuB2z1tOIVV_5gimli",
        );
        assert_eq!(s.function, "<alloc::raw_vec::RawVecInner>::try_allocate_in");
        assert_eq!(s.namespace.as_deref(), Some("alloc::raw_vec"));

        let s = demangle("_RNCNvCs8h4AymoQutA_14profile_target4mains1_0B3_");
        assert!(
            s.function.starts_with("profile_target::main::{closure#"),
            "{}",
            s.function
        );
        assert_eq!(s.namespace.as_deref(), Some("profile_target"));

        let s = demangle("_RNvCs8h4AymoQutA_14profile_target4main");
        assert_eq!(s.function, "profile_target::main");
        assert_eq!(s.namespace.as_deref(), Some("profile_target"));
    }

    #[test]
    fn rust_legacy_symbols() {
        let s = demangle("_ZN3std2rt10lang_start17h0123456789abcdefE");
        assert_eq!(s.function, "std::rt::lang_start");
        assert_eq!(s.namespace.as_deref(), Some("std::rt"));
        // With the macOS leading underscore.
        let s = demangle("__ZN5myapp2db5query17h0123456789abcdefE");
        assert_eq!(s.function, "myapp::db::query");
        // Already demangled by the tool, hash still on.
        let s = demangle("myapp::db::query::h0123456789abcdef");
        assert_eq!(s.function, "myapp::db::query");
        assert_eq!(s.namespace.as_deref(), Some("myapp::db"));
        assert!(s.rust);
    }

    #[test]
    fn c_cpp_objc_names() {
        let s = demangle("__semwait_signal");
        assert_eq!(
            (s.function.as_str(), s.namespace),
            ("__semwait_signal", None)
        );
        let s = demangle("dyld::ThreadLocalVariables::addTermFunc(void (*)(void*), void*)");
        assert_eq!(s.namespace.as_deref(), Some("dyld::ThreadLocalVariables"));
        assert!(!s.rust);
        let s = demangle("-[NSObject(NSKeyValueCoding) valueForKey:]");
        assert_eq!(s.namespace.as_deref(), Some("NSObject"));
        let s = demangle("???");
        assert_eq!(s.namespace, None);
    }

    #[test]
    fn namespaces_of_methods() {
        assert_eq!(
            namespace_of("<alloc::vec::Vec<u8>>::resize").as_deref(),
            Some("alloc::vec")
        );
        assert_eq!(
            namespace_of("alloc::vec::Vec<u8>::resize").as_deref(),
            Some("alloc::vec")
        );
        assert_eq!(
            namespace_of(
                "std::sys::backtrace::__rust_begin_short_backtrace::<profile_target::main::{closure#3}, ()>"
            )
            .as_deref(),
            Some("std::sys::backtrace")
        );
        assert_eq!(
            namespace_of("core::ptr::drop_in_place::<alloc::vec::Vec<u8>>").as_deref(),
            Some("core::ptr")
        );
        assert_eq!(
            namespace_of("<&mut [u8] as std::io::Write>::write").as_deref(),
            Some("std::io")
        );
        assert_eq!(
            namespace_of("<u8 as alloc::vec::spec_from_elem::SpecFromElem>::from_elem::<alloc::alloc::Global>")
                .as_deref(),
            Some("alloc::vec::spec_from_elem")
        );
        assert_eq!(namespace_of("main"), None);
        assert_eq!(crate_of("myapp::db"), "myapp");
    }

    #[test]
    fn waiting_and_allocator_frames() {
        assert!(is_waiting("libsystem_kernel.dylib", "__semwait_signal"));
        assert!(is_waiting("libsystem_kernel.dylib", "__accept"));
        assert!(!is_waiting("libsystem_kernel.dylib", "write"));
        assert!(!is_waiting("myapp", "__accept"));
        assert!(is_waiting("", "(idle)"));
        assert!(is_allocator(
            "libsystem_malloc.dylib",
            "_malloc_zone_malloc_instrumented_or_legacy",
            None
        ));
        assert!(is_allocator(
            "myapp",
            "<alloc::raw_vec::RawVecInner>::try_allocate_in",
            Some("alloc::raw_vec")
        ));
        assert!(!is_allocator(
            "myapp",
            "profile_target::work::grow_buffer",
            Some("profile_target::work")
        ));
    }
}
