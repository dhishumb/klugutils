//! Python: detection only.
//!
//! `py-spy` would give Python-level function names, but on macOS it needs
//! root to read another process's memory, and earwig never runs sudo. So
//! earwig detects Python targets and `py-spy`, reports through
//! [`crate::capabilities`] why the Python view is not available, and
//! profiles Python processes with `sample` (interpreter C frames such as
//! `_PyEval_EvalFrameDefault`, not Python functions). Running `py-spy`
//! when earwig itself runs as root is not supported yet.

use crate::model::ProcessInfo;

/// What earwig knows about profiling Python here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PySpy {
    /// `py-spy` on `PATH`.
    pub path: Option<String>,
    /// earwig runs as root (py-spy's requirement on macOS).
    pub root: bool,
}

/// Whether a process is a Python interpreter.
pub fn is_python(p: &ProcessInfo) -> bool {
    let exe = p
        .path
        .as_deref()
        .and_then(|x| x.rsplit('/').next())
        .unwrap_or(&p.name)
        .to_ascii_lowercase();
    let name = p.name.to_ascii_lowercase();
    [exe.as_str(), name.as_str()]
        .iter()
        .any(|n| n.starts_with("python") || n == &"pypy" || n.starts_with("pypy3"))
}

/// Look for `py-spy` on `PATH`.
pub fn detect() -> PySpy {
    let path = std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|d| d.join("py-spy"))
            .find(|p| p.is_file())
            .map(|p| p.to_string_lossy().into_owned())
    });
    // SAFETY: geteuid has no preconditions.
    let root = unsafe { libc::geteuid() } == 0;
    PySpy { path, root }
}

/// The warning attached to a native profile of a Python process.
pub fn native_only_warning(spy: &PySpy) -> String {
    match &spy.path {
        Some(p) => format!(
            "Python process: these are interpreter (C) frames from `sample`. py-spy ({p}) would show Python functions, \
             but it needs root on macOS and earwig does not run sudo; Python-level profiling is not supported yet."
        ),
        None => "Python process: these are interpreter (C) frames from `sample`; Python-level profiling \
                 (py-spy) is not supported yet."
            .into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_python() {
        let p = |name: &str, path: Option<&str>| ProcessInfo {
            pid: 1,
            name: name.into(),
            command: String::new(),
            path: path.map(str::to_string),
        };
        assert!(is_python(&p("python3.13", None)));
        assert!(is_python(&p("Python", Some("/usr/bin/python3"))));
        assert!(!is_python(&p("node", Some("/usr/local/bin/node"))));
        let w = native_only_warning(&PySpy {
            path: Some("/x/py-spy".into()),
            root: false,
        });
        assert!(w.contains("needs root") && w.contains("not supported yet"));
    }
}
