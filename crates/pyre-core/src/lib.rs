// Cross-cutting low-level pieces shared by the client and daemon.
//
// Phase 2 onward, PTY ownership lives in pyre-daemon; pyre-core is now the
// home for input translation (key/mouse -> PTY bytes), used by the GUI client.

pub mod input;
