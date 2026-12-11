//! The Git tab's key tables: the one source of its help - the `?`
//! modal's Here section and categories, the chat's key reference and
//! `docs/guides/keys.md` (`Tab::help_tables` / `Tab::here_table`).
//! One table per pane, view, popup or prompt, each written against its
//! handler; a key that also works in another pane is repeated in that
//! pane's table, so Here is complete wherever the keys go.

use super::*;

/// Every Git table, in reference order: the panes (Status first, the
/// default focus), the review, then the popups and prompts.
pub(crate) const GIT_TABLES: &[&HelpTable] = &[
    &STATUS,
    &BRANCHES,
    &LOG,
    &BISECT,
    &REFLOG,
    &STASHES,
    &PRS,
    &PREVIEW,
    &REVIEW_LIST,
    &REVIEW_DIFF,
    &CONFLICTS,
    &MESSAGE,
    &FORM,
    &CONFIRM,
    &ERROR,
    &SHIP,
    &SHIP_OUTPUT,
    &PR_LIST,
    &PR_DETAIL,
    &PR_THREADS,
    &STASH_POPUP,
    &REBASE,
    &BLAME,
    &TAGS,
    &WORKTREES,
    &SUBMODULES,
    &CUSTOM,
    &CUSTOM_OUT,
    &REPOS,
    &NO_REPO,
];

const MOVE_PANES: HereKey = (
    "h / l / Left / Right",
    "panes",
    "Move between the columns and the Preview: under 180 columns any pane goes to the Preview and h comes back; from 180 columns Branches / Log <-> Status / Stashes / PRs <-> Preview",
);
const COMMIT: HereKey = (
    "c",
    "commit",
    "Commit what is staged: the message editor opens empty and the agent's draft fills it when one answers; :wq commits, :q! aborts",
);
const STAGE_ALL: HereKey = (
    "+ / U",
    "stage / unstage all",
    "Stage everything (git add -A) / unstage everything",
);
const PUSH_PULL: HereKey = (
    "P / p",
    "push / pull",
    "Push popup (push, --force-with-lease after typing the branch name, -u for a branch with no upstream) / pull popup (ff-only, rebase, merge, then merge or rebase onto the base branch when HEAD is another branch); conflicts open the conflicts review",
);
const PUSH_ONLY: HereKey = (
    "P",
    "push",
    "Push popup (push, --force-with-lease after typing the branch name, -u for a branch with no upstream); p pops the stash here",
);
const SHIP_KEY: HereKey = (
    "W",
    "ship",
    "Ship pipeline over the changed files: tests, format, pre-commit, stage, commit, push, PR, stopping before each write",
);
const PRS_STASHES: HereKey = (
    "H / T",
    "PRs / stashes",
    "PR popup (list, create, approve, comment, threads) / stash popup",
);
const CONFLICTS_KEY: HereKey = (
    "M",
    "conflicts",
    "Open the conflicts review on the conflicted (U/U) file under the Status cursor, else on the first one",
);
const CONTINUE_ABORT: HereKey = (
    "Y / N",
    "continue / abort",
    "Continue / abort the rebase, merge, cherry-pick or revert in progress (the header says which)",
);
const LAST_ERROR: HereKey = (
    "ge",
    "last error",
    "Reopen the last git error (its whole output)",
);

/// The Status pane (the default focus; its head is the modal's "most
/// used").
pub(crate) const STATUS: HelpTable = HelpTable {
    title: "Git - Status pane",
    here: "Here: Status pane",
    keys: &[
        (
            "j / k / Down / Up",
            "move",
            "Cursor down / up; past the last / first file, the pane below / above (Status > Branches > Log > Stashes > PRs; with three columns, within the column). The Preview shows the file",
        ),
        (
            "Enter",
            "review",
            "Review the file's changes in the review view; on a conflicted (U/U) file, the conflicts review",
        ),
        (
            "s / u",
            "stage / unstage",
            "Stage / unstage the file; while files are marked, the marked files",
        ),
        (
            "d",
            "discard",
            "Discard the file's changes after y/N (an untracked file is deleted); while files are marked, every marked file in one y/N",
        ),
        STAGE_ALL,
        COMMIT,
        (
            "a",
            "amend",
            "Amend HEAD with what is staged, editing its message (asks first when HEAD is already pushed)",
        ),
        (
            "A",
            "amend, keep message",
            "Amend HEAD with what is staged, keeping its message (--no-edit)",
        ),
        ("m", "mark", "Mark / unmark the file, then step down"),
        (
            "*",
            "mark all",
            "Mark every file; again with every file marked, clear the marks",
        ),
        ("Esc", "clear marks", "Clear the marks"),
        PUSH_PULL,
        SHIP_KEY,
        CONFLICTS_KEY,
        CONTINUE_ABORT,
        MOVE_PANES,
        (
            "B / L / D / O / Z",
            "focus a pane",
            "Focus Branches / Log / Preview / PRs / Stashes",
        ),
        PRS_STASHES,
        ("y", "copy path", "Copy the file's path"),
        ("o", "open", "Open the file in the Editor tab"),
        (
            "r / R",
            "repo / refresh",
            "Repo dropdown / refresh status, branches, log and PRs",
        ),
        LAST_ERROR,
    ],
};

/// The Branches pane.
pub(crate) const BRANCHES: HelpTable = HelpTable {
    title: "Git - Branches pane",
    here: "Here: Branches pane",
    keys: &[
        (
            "j / k / Down / Up",
            "move",
            "Cursor down / up; past the edge, the pane below / above",
        ),
        (
            "Enter",
            "check out",
            "Check out the branch (a remote one as a tracking branch; asks first when the work tree is dirty); on `remotes/`, open / close the fold",
        ),
        (
            "n",
            "new branch",
            "New branch from the cursor branch (name prompt), checked out",
        ),
        (
            "d",
            "delete",
            "Delete the branch (-d) after y/N; not the checked-out one or a remote one",
        ),
        (
            "D",
            "force delete",
            "Force delete (-D): type the branch name to confirm",
        ),
        (
            "R",
            "rename",
            "Rename the local branch (prompt); R does not refresh in this pane",
        ),
        (
            "m",
            "merge",
            "Merge the branch into HEAD (prompt with a --no-ff toggle)",
        ),
        ("b", "rebase onto", "Rebase HEAD onto the branch, after y/N"),
        (
            "f",
            "fetch",
            "Fetch every remote, pruning deleted branches (git fetch --all --prune)",
        ),
        ("u", "set upstream", "Make the branch HEAD's upstream"),
        ("y", "copy name", "Copy the branch name"),
        (
            "w",
            "worktrees",
            "Worktree popup: list, add, remove, switch the tab's repo to one",
        ),
        (
            "M",
            "submodules",
            "Submodule popup: list, update --init, open one as the tab's repo",
        ),
        COMMIT,
        STAGE_ALL,
        PUSH_PULL,
        SHIP_KEY,
        PRS_STASHES,
        CONTINUE_ABORT,
        MOVE_PANES,
        (
            "S / L / D / O / Z",
            "focus a pane",
            "Focus Status / Log / Preview / PRs / Stashes",
        ),
        ("r", "repo", "Repo dropdown"),
        LAST_ERROR,
    ],
};

/// The Log pane.
pub(crate) const LOG: HelpTable = HelpTable {
    title: "Git - Log pane",
    here: "Here: Log pane",
    keys: &[
        (
            "j / k / Down / Up",
            "move",
            "Cursor down / up; past the last commit the next 200 load; past the top, the pane above",
        ),
        ("Enter", "review", "Review the commit"),
        (
            "Home / G / End",
            "top / bottom",
            "First commit / last loaded commit (G and End load 200 more)",
        ),
        (
            "C",
            "cherry-pick",
            "Cherry-pick the commit onto HEAD (with a V range, the range, oldest first); conflicts open the conflicts review",
        ),
        (
            "V",
            "range",
            "Mark a range from here: move, then C picks it; V again clears it",
        ),
        ("Esc", "clear range", "Clear the V range"),
        ("v", "revert", "Revert the commit (--no-edit), after y/N"),
        (
            "g",
            "reset",
            "Reset HEAD to the commit: soft / mixed / hard popup (hard: type `hard`)",
        ),
        (
            "r",
            "reword",
            "Reword the commit in the message editor (HEAD: amend; older: rebase -i)",
        ),
        (
            "I",
            "interactive rebase",
            "The interactive-rebase planner, with the cursor commit as the base",
        ),
        (
            "c",
            "check out",
            "Check out the commit (detached HEAD), after y/N",
        ),
        (
            "t",
            "tag",
            "Tag the commit: name and an optional message (a message makes it annotated)",
        ),
        ("T", "tags", "Tag popup: list, delete, push"),
        ("Z", "reflog", "The reflog in this pane's place (the undo)"),
        (
            "B",
            "bisect",
            "Start a bisect: the commit is bad, a prompt asks for a good one",
        ),
        (
            "/",
            "search",
            "Search the log: text = message, s/text = -S, a/name = author (empty clears)",
        ),
        (
            "f",
            "file history",
            "Filter by a path, following renames (empty clears)",
        ),
        ("M", "merges", "Show / hide merge commits"),
        ("y", "copy SHA", "Copy the short SHA"),
        (
            "Y",
            "copy full SHA / continue",
            "Copy the full SHA; while a rebase, merge, cherry-pick or revert is in progress, continue it",
        ),
        (
            "N",
            "abort",
            "Abort the rebase, merge, cherry-pick or revert in progress",
        ),
        STAGE_ALL,
        PUSH_PULL,
        SHIP_KEY,
        (
            "H",
            "PRs",
            "PR popup (list, create, approve, comment, threads)",
        ),
        MOVE_PANES,
        (
            "S / D / O",
            "focus a pane",
            "Focus Status / Preview / PRs (B is bisect and Z the reflog here)",
        ),
        ("R", "refresh", "Refresh status, branches, log and PRs"),
    ],
};

/// The Log pane while a bisect runs.
pub(crate) const BISECT: HelpTable = HelpTable {
    title: "Git - bisect (B in Log)",
    here: "Here: Log pane (bisecting)",
    keys: &[
        ("g", "good", "Mark the commit under test good"),
        ("b", "bad", "Mark the commit under test bad"),
        ("s", "skip", "Skip the commit under test"),
        ("R", "reset", "Bisect reset: back where you started"),
        (
            "Enter",
            "review",
            "Review the commit under the cursor (after each step it jumps to the one under test)",
        ),
        ("j / k / Down / Up", "move", "Cursor down / up"),
        (
            "Home / G / End",
            "top / bottom",
            "First commit / last loaded commit",
        ),
        ("y / Y", "copy SHA", "Copy the short / full SHA"),
    ],
};

/// The reflog (`Z` in Log), in the Log pane's place.
pub(crate) const REFLOG: HelpTable = HelpTable {
    title: "Git - reflog (Z in Log)",
    here: "Here: reflog",
    keys: &[
        (
            "j / k / Down / Up",
            "move",
            "Entry down / up (HEAD@{n}, action, subject; newest first)",
        ),
        ("Enter", "review", "Review the commit HEAD was at"),
        (
            "g",
            "reset to it",
            "Reset to it: soft / mixed / hard popup (hard: type `hard`) - the undo",
        ),
        ("y", "copy SHA", "Copy the entry's short SHA"),
        ("Home / G / End", "top / bottom", "First / last entry"),
        ("PgUp / PgDn", "page", "A page up / down"),
        ("Z / Esc", "back", "Back to the log"),
        MOVE_PANES,
        (
            "B / S / D / O",
            "focus a pane",
            "Focus Branches / Status / Preview / PRs",
        ),
        PUSH_PULL,
        ("H", "PRs", "PR popup"),
        ("r / R", "repo / refresh", "Repo dropdown / refresh"),
    ],
};

/// The Stashes pane.
pub(crate) const STASHES: HelpTable = HelpTable {
    title: "Git - Stashes pane",
    here: "Here: Stashes pane",
    keys: &[
        (
            "j / k / Down / Up",
            "move",
            "Stash down / up; past the edge, the pane below / above",
        ),
        ("Enter", "review", "Review the stash"),
        ("a", "apply", "Apply the stash"),
        ("p", "pop", "Pop the stash"),
        ("d", "drop", "Drop the stash, after y/N"),
        (
            "n",
            "stash push",
            "Stash push: a message, --keep-index, --include-untracked, --staged",
        ),
        (
            "r",
            "rename",
            "Rename the stash (git drops and stores it, so it becomes stash@{0})",
        ),
        ("T", "stash popup", "Stash popup"),
        COMMIT,
        STAGE_ALL,
        PUSH_ONLY,
        SHIP_KEY,
        (
            "H",
            "PRs",
            "PR popup (list, create, approve, comment, threads)",
        ),
        CONFLICTS_KEY,
        CONTINUE_ABORT,
        MOVE_PANES,
        (
            "B / S / L / D / O",
            "focus a pane",
            "Focus Branches / Status / Log / Preview / PRs",
        ),
        ("R", "refresh", "Refresh status, branches, log and PRs"),
        LAST_ERROR,
    ],
};

/// The PRs pane.
pub(crate) const PRS: HelpTable = HelpTable {
    title: "Git - PRs pane",
    here: "Here: PRs pane",
    keys: &[
        (
            "j / k / Down / Up",
            "move",
            "PR down / up; past the top, the pane above",
        ),
        (
            "Enter",
            "review",
            "Review the PR (merge base..head; fetches pull/<n>/head when it is not local)",
        ),
        (
            "n",
            "create a PR",
            "Create a PR: the review of this branch against its base opens; p there writes it",
        ),
        (
            "c",
            "check out",
            "Check out the PR's branch (gh pr checkout)",
        ),
        (
            "m",
            "merge",
            "Merge the PR: merge / squash / rebase popup, then type its number",
        ),
        ("o", "open in browser", "Open the PR in the browser"),
        (
            "H",
            "PR popup",
            "PR popup (list, create, approve, comment, threads)",
        ),
        ("R", "refresh", "Refresh, the PR list included (gh pr list)"),
        STAGE_ALL,
        PUSH_PULL,
        SHIP_KEY,
        ("T", "stash popup", "Stash popup"),
        CONFLICTS_KEY,
        CONTINUE_ABORT,
        MOVE_PANES,
        (
            "B / S / L / D / Z",
            "focus a pane",
            "Focus Branches / Status / Log / Preview / Stashes",
        ),
        ("r", "repo", "Repo dropdown"),
        LAST_ERROR,
    ],
};

/// The Preview: a read-only vim viewer over the diff, with git keys.
pub(crate) const PREVIEW: HelpTable = HelpTable {
    title: "Git - Preview pane",
    here: "Here: Preview pane",
    keys: &[
        (
            "h j k l w b e W B E 0 ^ $ gg G { } % PgUp PgDn zz",
            "move",
            "Vim motions over the diff, read-only (counts: 3j); B is the WORD motion here, not Branches",
        ),
        (
            "] / [",
            "next / previous hunk",
            "Next / previous hunk, unfolding it",
        ),
        (
            "s / u",
            "stage / unstage hunk",
            "Stage / unstage the hunk under the cursor",
        ),
        (
            "d",
            "discard hunk",
            "Discard the hunk from the work tree after y/N (an unstaged diff from Status; the index is untouched)",
        ),
        (
            "V then d",
            "discard lines",
            "Discard just the selected lines",
        ),
        (
            "v / V",
            "select",
            "Select characters / lines; Esc drops the selection",
        ),
        (
            "y / yy / Y",
            "copy",
            "Copy the selection / the line / the whole diff",
        ),
        (
            "/ ? n N",
            "search",
            "Search the diff forward / back; next / previous match",
        ),
        ("o", "open", "Open the file in the Editor at this line"),
        (
            "za / zo / zc",
            "fold",
            "Toggle / open / close the fold under the cursor",
        ),
        (
            "zM / zR",
            "fold all / none",
            "Fold everything / unfold everything",
        ),
        ("gb", "blame", "Blame popup for the file under the cursor"),
        LAST_ERROR,
        (
            "h / Left (column 0)",
            "left pane",
            "Back to the left pane you were last in",
        ),
        (
            "S / L / O / Z",
            "focus a pane",
            "Focus Status / Log / PRs / Stashes",
        ),
        ("r / R", "repo / refresh", "Repo dropdown / refresh"),
    ],
};

/// The review's table for its state: the conflicts review, the file
/// list or the diff. The Here section and the review's footer both read
/// it.
pub(crate) fn review_table(ui: &review::ReviewUi) -> &'static HelpTable {
    if ui.target == ReviewTarget::Conflicts {
        &CONFLICTS
    } else if ui.focus == review::Focus::List {
        &REVIEW_LIST
    } else {
        &REVIEW_DIFF
    }
}

/// The review view's file list.
pub(crate) const REVIEW_LIST: HelpTable = HelpTable {
    title: "Git - review: file list",
    here: "Here: review file list",
    keys: &[
        ("j / k / Down / Up", "move", "File down / up"),
        (
            "Enter / l / Right",
            "open file",
            "Jump to the file's diff, expanded",
        ),
        ("g / Home, G / End", "first / last", "First / last file"),
        ("m / v", "viewed", "Mark / unmark the file viewed"),
        ("c", "collapse", "Collapse / expand the file's diff"),
        (
            "s / u",
            "stage / unstage file",
            "Stage / unstage the whole file (work-tree reviews)",
        ),
        (
            "+ / U",
            "stage / unstage all",
            "Stage / unstage everything (work-tree reviews)",
        ),
        (
            "t",
            "unified / split",
            "Toggle unified / side-by-side (split needs a 120-column diff pane; kept for this session)",
        ),
        (
            "A / R / C (PR review)",
            "submit review",
            "Submit the review: approve / request changes / comment, with the draft comments",
        ),
        (
            "p (new PR)",
            "write the PR",
            "In the review of a PR to create: the title / body editor, then gh pr create (its URL copied)",
        ),
        (
            "R",
            "reload",
            "Re-list and re-diff, each file keeping its fold state (in a PR review R requests changes)",
        ),
        ("q / Esc", "close", "Close the review"),
    ],
};

/// The review view's diff column.
pub(crate) const REVIEW_DIFF: HelpTable = HelpTable {
    title: "Git - review: diff",
    here: "Here: review diff",
    keys: &[
        ("j / k", "move", "Row down / up (counts: 3j)"),
        (
            "J / K",
            "next / previous hunk",
            "Next / previous hunk (collapsed files are skipped)",
        ),
        (
            "] f / [ f",
            "next / previous file",
            "Next / previous file, expanded (the file list follows)",
        ),
        (
            "m",
            "viewed, next",
            "Mark the file viewed and jump to the next unviewed one, expanded",
        ),
        (
            "s / u",
            "stage / unstage",
            "Stage / unstage the hunk, or the selected lines (work-tree reviews; u in the staged review)",
        ),
        (
            "d",
            "discard",
            "Discard the hunk, or the selected lines, from the work tree after y/N (the unstaged review; the index is untouched)",
        ),
        (
            "+ / U",
            "stage / unstage all",
            "Stage / unstage everything (work-tree reviews)",
        ),
        ("o", "open", "Open the file in the Editor at this line"),
        (
            "v / V",
            "select",
            "Select characters / rows (the same key again drops it)",
        ),
        (
            "y / yy / Y",
            "copy",
            "Copy the selection / the line / the whole review",
        ),
        (
            "/ ? n N",
            "search",
            "Search the diff forward / back; next / previous match",
        ),
        (
            "h j k l w b e W B E 0 ^ $ { } %",
            "motions",
            "Vim motions over the diff, read-only, with a column cursor",
        ),
        ("gg / G, Home / End", "top / bottom", "First / last row"),
        (
            "PgUp / PgDn, zz",
            "page, centre",
            "Page up / down; centre the cursor row",
        ),
        (
            "zc / zo / za",
            "fold file",
            "Collapse / expand / toggle the current file",
        ),
        ("zM / zR", "fold all", "Collapse / expand every file"),
        (
            "x",
            "more context",
            "On a `... unchanged lines` row: show 20 more lines above and below",
        ),
        ("X", "no folds", "Expand every fold in the current file"),
        ("h (column 0)", "file list", "Back to the file list"),
        (
            "h / l (split)",
            "scroll halves",
            "Scroll both halves left / right; h at the left edge goes to the file list",
        ),
        (
            "t",
            "unified / split",
            "Toggle unified / side-by-side (split needs a 120-column diff pane)",
        ),
        (
            "c / s (PR review)",
            "comment / suggest",
            "New inline comment / suggestion on this line or the V selection: a draft until A / R / C (`send: now` posts it alone)",
        ),
        (
            "d (PR review)",
            "drop draft",
            "Drop the draft comment on this line",
        ),
        (
            "A / R / C (PR review)",
            "submit review",
            "Submit the review: approve / request changes / comment, with the draft comments",
        ),
        (
            "p (new PR)",
            "write the PR",
            "In the review of a PR to create: the title / body editor, then gh pr create (its URL copied)",
        ),
        (
            "R",
            "reload",
            "Re-list and re-diff, each file keeping its fold state (in a PR review R requests changes)",
        ),
        (
            "Esc",
            "drop selection / close",
            "Drop the selection, else close the review",
        ),
        ("q", "close", "Close the review"),
    ],
};

/// The conflicts review (`M`, `Enter` on a U/U file, a stop on
/// conflicts).
pub(crate) const CONFLICTS: HelpTable = HelpTable {
    title: "Git - conflicts review (M)",
    here: "Here: conflicts review",
    keys: &[
        (
            "r o / r t / r b",
            "ours / theirs / both",
            "Resolve the conflict block(s) of the hunk under the cursor as ours / theirs / both; from the file list, a header or a fold row: the whole file. Rewrites the work-tree file, stages nothing",
        ),
        (
            "r u",
            "undo",
            "Put the file's conflict markers back (git checkout -m)",
        ),
        (
            "s",
            "mark resolved",
            "Mark the file resolved (git add) once no block is left; it leaves the list and the last one closes the review",
        ),
        ("J / K", "next / previous hunk", "Next / previous hunk"),
        ("j / k", "move", "File (list) or row (diff) down / up"),
        (
            "Enter / l, h",
            "diff / list",
            "Jump to the file's diff / back to the file list (h at column 0)",
        ),
        ("o", "open", "Open the file in the Editor at this line"),
        ("R", "reload", "Re-list and re-diff"),
        (
            "q / Esc",
            "close",
            "Close the review; then Y / N in a pane continue / abort the merge, rebase, cherry-pick or revert",
        ),
    ],
};

/// The message editor (commit, amend, reword, PR title / body, approve,
/// comment, reply): a full vim buffer.
pub(crate) const MESSAGE: HelpTable = HelpTable {
    title: "Git - message editor (commit, amend, reword, PR)",
    here: "Here: message editor",
    keys: &[
        (
            "i / a / o",
            "insert",
            "Insert mode (a full vim buffer: every motion, operator and text object works)",
        ),
        ("Esc", "normal", "Back to normal mode"),
        (
            ":wq / ZZ",
            "finish",
            "Save and finish: commit / amend / reword, or create / approve / comment / reply on the PR",
        ),
        (":q! / ZQ", "abort", "Abort: nothing is committed or posted"),
    ],
};

/// A prompt or choice popup (push, pull, new branch, reset, ...).
pub(crate) const FORM: HelpTable = HelpTable {
    title: "Git - prompts (push, pull, new branch, ...)",
    here: "Here: prompt",
    keys: &[
        ("Enter", "submit", "Submit the prompt"),
        ("Esc", "cancel", "Cancel"),
        (
            "Tab / Down, S-Tab / Up",
            "next / previous field",
            "Next / previous field",
        ),
        (
            "t / Left / Right",
            "flip / cycle",
            "On a toggle: flip it; on a choice: cycle it (Left goes back)",
        ),
        ("y / n", "toggle on / off", "On a toggle: set it on / off"),
        (
            "Left / Right / Home / End",
            "move in text",
            "In a text field: move the cursor",
        ),
        (
            "Backspace / Delete",
            "delete",
            "In a text field: delete before / under the cursor",
        ),
    ],
};

/// A y/N question on the tab's bottom row.
pub(crate) const CONFIRM: HelpTable = HelpTable {
    title: "Git - y/N confirm",
    here: "Here: confirm",
    keys: &[
        ("y", "yes", "Yes: go ahead (Y too)"),
        ("n / Esc", "no", "No: cancel (any key but y cancels)"),
    ],
};

/// The error view: a failure's whole output.
pub(crate) const ERROR: HelpTable = HelpTable {
    title: "Git - error view (ge)",
    here: "Here: git error",
    keys: &[
        (
            "j k gg G PgUp PgDn zz",
            "move",
            "Move through the output, read-only (h l w b e 0 $ and counts too)",
        ),
        ("/ ? n N", "search", "Search the output"),
        (
            "v / V, y / yy / Y",
            "select, copy",
            "Select; copy the selection / the line / the whole output",
        ),
        (
            "Esc",
            "drop selection / close",
            "Drop the selection, else close",
        ),
        ("q", "close", "Close (ge in a pane reopens it)"),
    ],
};

/// The ship pipeline's step list (`W`, `!ship --commit / --pr`).
pub(crate) const SHIP: HelpTable = HelpTable {
    title: "Git - ship pipeline (W)",
    here: "Here: ship pipeline",
    keys: &[
        (
            "Enter",
            "next step",
            "Run the next step (a writing step stops first)",
        ),
        (
            "a",
            "run all",
            "Run every step, stopping at stage / commit / push / PR and on a failure",
        ),
        ("y (at a stop)", "yes", "Yes: stage / push as shown"),
        (
            "n / Esc (at a stop)",
            "no",
            "No: stop here (Enter asks again)",
        ),
        ("r", "re-run", "Re-run the failed step"),
        (
            "f",
            "fix",
            "Hand the failing step's output to the chat agent to fix",
        ),
        ("s", "skip", "Skip the next step"),
        (
            "j / k",
            "select step",
            "Select a step (its output shows on the right)",
        ),
        (
            "g / G / Home / End",
            "first / last step",
            "First / last step",
        ),
        (
            "l / Right / Tab",
            "output",
            "Into the step's output (a read-only vim viewer)",
        ),
        ("y", "copy PR URL", "Copy the PR's URL"),
        (
            "Esc / q",
            "leave",
            "Leave the pipeline; it keeps its state and W reopens it",
        ),
    ],
};

/// The ship pipeline's output viewer.
pub(crate) const SHIP_OUTPUT: HelpTable = HelpTable {
    title: "Git - ship pipeline output",
    here: "Here: ship step output",
    keys: &[
        (
            "h j k l w b e 0 $ gg G PgUp PgDn",
            "move",
            "Vim motions over the step's output, read-only",
        ),
        ("/ ? n N", "search", "Search the output"),
        (
            "v / V, y / yy / Y",
            "select, copy",
            "Select; copy the selection / the line / the whole output",
        ),
        ("h / Left (column 0), Esc", "steps", "Back to the step list"),
        ("q", "leave", "Leave the pipeline (W reopens it)"),
    ],
};

/// The PR popup's list (`H`; needs `gh`).
pub(crate) const PR_LIST: HelpTable = HelpTable {
    title: "Git - PR popup: list (H)",
    here: "Here: PR list",
    keys: &[
        ("j / k / Down / Up", "select", "Select a PR (wraps around)"),
        ("Enter / l", "detail", "The PR's detail: body and comments"),
        (
            "n",
            "create a PR",
            "Create a PR: the review of the branch against its base opens; p there opens the title / body editor (`# Merging into:` / `# From branch:` retarget it), then gh pr create copies the new URL",
        ),
        ("o", "open in browser", "Open the PR in the browser"),
        ("R", "refresh", "Run gh pr list again"),
        ("q / Esc", "close", "Close the popup"),
    ],
};

/// The PR popup's detail.
pub(crate) const PR_DETAIL: HelpTable = HelpTable {
    title: "Git - PR popup: detail",
    here: "Here: PR detail",
    keys: &[
        (
            "a",
            "approve",
            "Approve: the message editor for the review body",
        ),
        ("c", "comment", "Comment: the message editor for the body"),
        ("t", "threads", "The PR's review threads"),
        (
            "D / d",
            "diff",
            "The PR's full diff in the Preview (the popup closes)",
        ),
        ("o", "open in browser", "Open the PR in the browser"),
        ("h / Backspace / Esc", "back", "Back to the list"),
        ("q", "close", "Close the popup"),
    ],
};

/// The PR popup's review threads.
pub(crate) const PR_THREADS: HelpTable = HelpTable {
    title: "Git - PR popup: threads",
    here: "Here: PR threads",
    keys: &[
        (
            "j / k / Down / Up",
            "select",
            "Select a thread (wraps around)",
        ),
        (
            "r / Enter",
            "reply",
            "Reply to the thread in the message editor",
        ),
        (
            "x",
            "resolve",
            "Resolve / unresolve the thread (resolved ones are dimmed)",
        ),
        ("o", "open in browser", "Open the PR in the browser"),
        ("h / Backspace / Esc", "back", "Back to the PR's detail"),
        ("q", "close", "Close the popup"),
    ],
};

/// The stash popup (`T`).
pub(crate) const STASH_POPUP: HelpTable = HelpTable {
    title: "Git - stash popup (T)",
    here: "Here: stash popup",
    keys: &[
        (
            "j / k / Down / Up",
            "select",
            "Select a stash (wraps around)",
        ),
        (
            "Enter / l / D",
            "diff",
            "The stash's diff in the Preview (the popup closes)",
        ),
        (
            "a / p",
            "apply / pop",
            "Apply / pop the stash (the popup closes)",
        ),
        ("d", "drop", "Drop the stash, after y/N"),
        (
            "n",
            "stash push",
            "Stash push: a message, --keep-index, --include-untracked, --staged",
        ),
        (
            "r",
            "rename",
            "Rename the stash (git drops and stores it, so it becomes stash@{0})",
        ),
        ("R", "refresh", "Reload the list"),
        ("q / Esc", "close", "Close the popup"),
    ],
};

/// The interactive-rebase planner (`I` in Log).
pub(crate) const REBASE: HelpTable = HelpTable {
    title: "Git - interactive rebase (I in Log)",
    here: "Here: interactive rebase",
    keys: &[
        ("j / k / Down / Up", "row", "Row down / up (wraps around)"),
        ("g / G / Home / End", "first / last", "First / last row"),
        ("J / K", "move row", "Move the row down / up"),
        (
            "p / s / f / d",
            "pick / squash / fixup / drop",
            "Set the row's action, then step down (d on an exec line removes it)",
        ),
        (
            "e",
            "edit",
            "Stop after the commit to amend it; Y in a pane continues the rebase",
        ),
        (
            "x",
            "exec",
            "Add an `exec <command>` line after the row (prompt; a failure stops the rebase)",
        ),
        (
            "Enter",
            "run",
            "Run git rebase -i with this todo; a stop (conflicts, e) is continued / aborted with Y / N from a pane",
        ),
        ("q / Esc", "cancel", "Cancel: no rebase is started"),
    ],
};

/// The blame popup (`gb` in the Preview).
pub(crate) const BLAME: HelpTable = HelpTable {
    title: "Git - blame popup (gb in Preview)",
    here: "Here: blame",
    keys: &[
        ("j / k / Down / Up", "line", "Line down / up"),
        ("g / Home, G / End", "top / bottom", "First / last line"),
        ("PgUp / PgDn", "page", "Ten lines up / down"),
        ("q / Esc", "close", "Close the popup"),
    ],
};

/// The tag popup (`T` in Log).
pub(crate) const TAGS: HelpTable = HelpTable {
    title: "Git - tags (T in Log)",
    here: "Here: tags",
    keys: &[
        ("j / k / Down / Up", "select", "Select a tag (newest first)"),
        ("d", "delete", "Delete the tag locally, after y/N"),
        (
            "p",
            "push",
            "Push the tag to the remote (origin, else the first)",
        ),
        ("y", "copy name", "Copy the tag name"),
        ("R", "reload", "Reload the list"),
        ("q / Esc", "close", "Close the popup"),
    ],
};

/// The worktree popup (`w` in Branches).
pub(crate) const WORKTREES: HelpTable = HelpTable {
    title: "Git - worktrees (w in Branches)",
    here: "Here: worktrees",
    keys: &[
        ("j / k / Down / Up", "select", "Select a worktree"),
        ("Enter", "switch", "Switch the tab's repo to the worktree"),
        (
            "a",
            "add",
            "Add one: a branch (created when it doesn't exist) and a path (empty: ../<repo>-<branch>)",
        ),
        (
            "d",
            "remove",
            "Remove the worktree after y/N (not the main one)",
        ),
        ("R", "reload", "Reload the list"),
        ("q / Esc", "close", "Close the popup"),
    ],
};

/// The submodule popup (`M` in Branches).
pub(crate) const SUBMODULES: HelpTable = HelpTable {
    title: "Git - submodules (M in Branches)",
    here: "Here: submodules",
    keys: &[
        ("j / k / Down / Up", "select", "Select a submodule"),
        ("Enter", "open", "Open the submodule as the tab's repo"),
        ("u", "update", "git submodule update --init on it"),
        ("R", "reload", "Reload the list"),
        ("q / Esc", "close", "Close the popup"),
    ],
};

/// The `[git] commands` (the user's own commands are added to this
/// section, and to their panes' Here, at run time).
pub(crate) const CUSTOM: HelpTable = HelpTable {
    title: "Git - custom commands ([git] commands)",
    here: "Here: custom commands",
    keys: &[(
        "[git] commands",
        "your keys",
        "{ key, name, command, confirm } entries: a plain key runs `command` (sh -c) with {sha} / {branch} / {file} from the Log / Branches / Status cursors, live in those panes (in every list pane without placeholders); the output opens in a viewer popup. A key taken by a built-in is reported and skipped",
    )],
};

/// A custom command's output viewer (a read-only vim buffer).
pub(crate) const CUSTOM_OUT: HelpTable = HelpTable {
    title: "Git - custom command output",
    here: "Here: custom command output",
    keys: &[
        (
            "h j k l w b e 0 $ gg G PgUp PgDn",
            "move",
            "Vim motions over the output, read-only",
        ),
        (
            "v / V, y / yy / Y",
            "select, copy",
            "Select; copy the selection / the line / all of it",
        ),
        ("/ ? n N", "search", "Search the output"),
        ("q / Esc", "close", "Close the viewer"),
    ],
};

/// The repo dropdown (`r`).
pub(crate) const REPOS: HelpTable = HelpTable {
    title: "Git - repo dropdown (r)",
    here: "Here: repo dropdown",
    keys: &[
        (
            "j / k / Down / Up",
            "select",
            "Select a repo (wraps around)",
        ),
        ("Enter", "open", "Open the repo (kept for this session)"),
        ("Esc", "cancel", "Close the dropdown"),
    ],
};

/// No repo found under `[git] repos`.
pub(crate) const NO_REPO: HelpTable = HelpTable {
    title: "Git - no repo",
    here: "Here: no repo",
    keys: &[(
        "r",
        "rescan",
        "Scan `[git] repos` again after editing the config",
    )],
};

impl GitTab {
    /// The table of what has the keys now: the order `handle_event`
    /// hands a key down (the message editor, the error view, a prompt, a
    /// confirm, the pipeline, the review, the popups, then the pane).
    pub(crate) fn here(&self) -> &'static HelpTable {
        if self.body_modal.is_some() {
            return &MESSAGE;
        }
        if self.error_ui.is_some() {
            return &ERROR;
        }
        if self.form.is_some() {
            return &FORM;
        }
        if self.pending_confirm.is_some() {
            return &CONFIRM;
        }
        if self.ship_open {
            return match self.ship.as_ref() {
                Some(p) if p.stop.is_none() && p.focus == ship::Focus::Output => &SHIP_OUTPUT,
                _ => &SHIP,
            };
        }
        if let Some(ui) = self.review.as_ref() {
            return review_table(ui);
        }
        if let Some(ui) = self.prs.as_ref() {
            return match ui.mode {
                PrMode::List | PrMode::Loading => &PR_LIST,
                PrMode::Detail | PrMode::DetailLoading(_) => &PR_DETAIL,
                PrMode::Threads(_) | PrMode::ThreadsLoading(_) => &PR_THREADS,
            };
        }
        if self.stashes.is_some() {
            return &STASH_POPUP;
        }
        if self.blame.is_some() {
            return &BLAME;
        }
        if self.rebase.is_some() {
            return &REBASE;
        }
        if self.custom_out.is_some() {
            return &CUSTOM_OUT;
        }
        if let Some(l) = &self.list_popup {
            return match l.kind {
                views::ListKind::Tags => &TAGS,
                views::ListKind::Worktrees => &WORKTREES,
                views::ListKind::Submodules => &SUBMODULES,
            };
        }
        if self.dropdown_open {
            return &REPOS;
        }
        if self.error.is_some() {
            return &NO_REPO;
        }
        match self.focus {
            Pane::Status => &STATUS,
            Pane::Branches => &BRANCHES,
            Pane::Log if self.reflog.is_some() => &REFLOG,
            Pane::Log if self.bisect.is_some() => &BISECT,
            Pane::Log => &LOG,
            Pane::Prs => &PRS,
            Pane::Stashes => &STASHES,
            Pane::Diff => &PREVIEW,
        }
    }

    /// Whether the focused pane's Here also lists the live `[git]
    /// commands` (a pane has the keys, not a popup or the reflog).
    pub(crate) fn here_takes_customs(&self) -> bool {
        let t = self.here();
        [&STATUS, &BRANCHES, &LOG, &BISECT, &STASHES, &PRS]
            .iter()
            .any(|p| std::ptr::eq(*p, t))
    }
}
