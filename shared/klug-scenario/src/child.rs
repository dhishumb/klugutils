//! A scenario whose program is the test binary itself: a GUI driven
//! headless in the test's own process (Pluck's panel, frame by frame)
//! reads `HOME`, `PATH` and its own variables from the process
//! environment, which one test process shared by many scenarios cannot
//! give each of them. So the scenario's test runs twice:
//!
//! 1. in the test process, it makes the scratch folder ([`Scratch`]) and
//!    starts the test binary again as a child running only that test
//!    ([`Scratch::run_test_in_child`]), with the folder's environment as
//!    its whole environment plus `<env_prefix>_CHILD=<folder>`;
//! 2. in that child, [`child_dir`] names the folder, and the test runs its
//!    body there.
//!
//! The parent judges the child by its exit and its "1 passed", keeps its
//! output for the failure, and then stops what is left as for any
//! scenario (`Scratch::finish`).

use std::path::PathBuf;
use std::process::Output;
use std::time::Duration;

use crate::Scratch;

/// `<env_prefix>_CHILD`: set in the child only, to the scratch folder.
pub fn child_var(env_prefix: &str) -> String {
    format!("{env_prefix}_CHILD")
}

/// In the child a scenario started (see the module docs): its scratch
/// folder. None in the test process itself.
pub fn child_dir(env_prefix: &str) -> Option<PathBuf> {
    std::env::var_os(child_var(env_prefix))
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// What the child did.
#[derive(Debug)]
pub struct ChildRun {
    /// Exit 0 with exactly one test passed.
    pub passed: bool,
    pub output: Output,
}

impl ChildRun {
    /// Its stdout and stderr, for a failure message.
    pub fn text(&self) -> String {
        format!(
            "{}{}",
            String::from_utf8_lossy(&self.output.stdout),
            String::from_utf8_lossy(&self.output.stderr)
        )
    }
}

impl Scratch {
    /// Run test `test` (its whole path in the test binary, e.g.
    /// `scenarios::make::runs_here`) of this very test binary in a child
    /// process: only that test (`--exact`, ignored or not), one thread,
    /// output not captured, in `<dir>/home`, with this folder's
    /// environment and `<env_prefix>_CHILD=<dir>`; killed after
    /// `timeout`.
    pub fn run_test_in_child(&self, test: &str, timeout: Duration) -> ChildRun {
        let exe = std::env::current_exe().expect("the test binary's path");
        let mut child = self.clone_env_with(&child_var(self.env_prefix()), &self.dir);
        child.push(("RUST_BACKTRACE".into(), "1".into()));
        let args = [
            test,
            "--exact",
            "--nocapture",
            "--test-threads=1",
            "--include-ignored",
        ];
        let output = self.run_with_env(&exe, &args, &child, timeout);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let passed = output.status.success() && stdout.contains("test result: ok. 1 passed");
        ChildRun { passed, output }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ScratchOptions;

    const OPTS: ScratchOptions = ScratchOptions {
        prefix: "kscc",
        env_prefix: "KLUG_SCENARIO_CHILDTEST",
        longest_socket: "run/x/sock",
    };

    /// The child runs this same test with the scratch environment: it
    /// sees its folder and its `HOME`, and none of this process's own
    /// variables.
    #[test]
    fn a_test_runs_again_in_a_child_with_only_the_scratch_environment() {
        if let Some(dir) = child_dir(OPTS.env_prefix) {
            assert_eq!(
                std::env::var("HOME").unwrap(),
                dir.join("home").display().to_string()
            );
            assert!(std::env::var_os("KLUG_SCENARIO_CHILD_PROBE").is_none());
            std::fs::write(dir.join("ran"), "yes").unwrap();
            return;
        }
        // SAFETY: a variable only this test reads, set before its child.
        unsafe { std::env::set_var("KLUG_SCENARIO_CHILD_PROBE", "leak") };
        let s = Scratch::new(&OPTS, "child");
        let run = s.run_test_in_child(
            "child::tests::a_test_runs_again_in_a_child_with_only_the_scratch_environment",
            Duration::from_secs(60),
        );
        assert!(run.passed, "{}", run.text());
        assert_eq!(std::fs::read_to_string(s.path("ran")).unwrap(), "yes");
        // A name that matches no test is no pass.
        let none = s.run_test_in_child("child::tests::no_such_test", Duration::from_secs(60));
        assert!(!none.passed, "{}", none.text());
        s.finish();
    }
}
