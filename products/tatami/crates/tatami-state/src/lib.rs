//! What survives a restart: the layout of every workspace on every monitor,
//! as a readable JSON file, plus named profiles of the same shape and
//! one layout per desk (set of monitors, `desk.rs`). The
//! conversion between this schema and the live tree lives in the reactor;
//! this crate only knows the file, the paths and the matching score that
//! puts a reappearing window back into its slot.

pub mod auto;
pub mod desk;
pub mod matcher;
pub mod monitor_names;
pub mod named;
pub mod paths;
pub mod schema;
pub mod store;

pub use auto::{auto_label, is_auto, list_auto, prune_auto, save_auto};
pub use desk::{DeskInfo, desk_id_of, desk_name, list_desks, prune_desks};
pub use matcher::{MatchInput, score};
pub use monitor_names::{load_monitor_names, monitor_names_path, save_monitor_names};
pub use paths::{
    desk_path, desks_dir, legacy_checkpoints_dir, log_path, profile_path, profiles_dir, state_dir,
    state_path,
};
pub use schema::{
    STATE_VERSION, SavedFloating, SavedMonitor, SavedNode, SavedState, SavedWindow, SavedWorkspace,
};
pub use store::{StoreError, is_set_aside, list_profiles, load, read, save};
