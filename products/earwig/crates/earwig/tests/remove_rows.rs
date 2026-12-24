//! Removing Traffic rows for good (reported 2026-12-21: the Clear button
//! only hides rows). `dd` removes the selected row, `dD` every row; their
//! stored data is let go in the window and the session, the other rows
//! stay, and an export has what is left. Clear still only hides.

mod support;

use earwig_core::Session;
use earwig_ui::keys::{Action, Outcome};
use earwig_ui::{SessionView, Tab};

fn view() -> SessionView {
    let mut v = SessionView::new(Session::open_export(support::api_session()));
    v.tab = Tab::Traffic;
    for _ in 0..5 {
        v.pump();
    }
    v
}

fn said(o: Outcome) -> String {
    match o {
        Outcome::Say(s) => s,
        o => panic!("{o:?}"),
    }
}

#[test]
fn dd_removes_the_selected_row_and_lets_its_data_go() {
    let mut v = view();
    let rows: Vec<u64> = v
        .traffic_table_mut()
        .visible()
        .iter()
        .map(|f| f.id)
        .collect();
    assert!(rows.len() >= 3, "{rows:?}");
    let (n, bytes) = (v.traffic_table_mut().len(), v.traffic_table_mut().bytes());
    let held = v.session().flow_count();
    let gone = rows[1];
    v.traffic_table_mut().select(Some(gone));
    assert_eq!(
        said(v.table_key(Action::RemoveRow)),
        "row removed (dD removes every row)"
    );
    // Gone from the window and the session; the bytes with it.
    let t = v.traffic_table_mut();
    assert_eq!(t.len(), n - 1);
    assert!(t.bytes() < bytes, "{} < {bytes}", t.bytes());
    assert!(!t.visible().iter().any(|f| f.id == gone));
    assert_eq!(v.session().flow_count(), held - 1);
    // The selection moves on to the next row.
    assert_eq!(v.traffic_table_mut().selected(), Some(rows[2]));
    // An export has the rest, not it.
    let e = v.session().export();
    assert_eq!(e.flows.len(), held - 1);
    assert!(!e.flows.iter().any(|f| f.id == gone));
    assert!(e.flows.iter().any(|f| f.id == rows[0]));
    // Nothing selected: says so, removes nothing.
    v.traffic_table_mut().select(None);
    assert!(said(v.table_key(Action::RemoveRow)).starts_with("no row selected"));
    assert_eq!(v.session().flow_count(), held - 1);
}

#[test]
fn d_capital_d_removes_every_row_and_an_export_has_none() {
    let mut v = view();
    let n = v.traffic_table_mut().len();
    assert!(n > 0);
    // Clear hides; Show cleared would bring them back: nothing let go.
    v.traffic_table_mut().clear_view();
    assert_eq!(v.session().flow_count(), n);
    assert_eq!(
        said(v.table_key(Action::RemoveAll)),
        format!("removed every row ({n}); an export now has none of them")
    );
    assert_eq!(v.traffic_table_mut().len(), 0);
    assert_eq!(v.traffic_table_mut().bytes(), 0);
    assert_eq!(v.session().flow_count(), 0);
    assert!(v.session().export().flows.is_empty());
    // Other tabs keep their rows; there the keys say where they work.
    v.tab = Tab::Logs;
    let logs = v.session().log_count();
    assert!(said(v.table_key(Action::RemoveAll)).contains("dd and dD remove Traffic and AWS rows"));
    assert_eq!(v.session().log_count(), logs);
}

/// The same on the AWS tab: the selected call goes from AWS, Traffic and
/// the session; `dD` there removes every row of the session.
#[test]
fn dd_and_d_capital_d_work_on_the_aws_tab() {
    let mut v = SessionView::new(Session::open_export(support::aws_session()));
    v.tab = Tab::Aws;
    for _ in 0..5 {
        v.pump();
    }
    let rows: Vec<u64> = v
        .aws_table_mut()
        .visible()
        .iter()
        .map(|r| r.flow.id)
        .collect();
    assert!(rows.len() >= 3, "{rows:?}");
    let held = v.session().flow_count();
    let n = v.aws_table_mut().len();
    let gone = rows[1];
    v.aws_table_mut().select(Some(gone));
    assert_eq!(
        said(v.table_key(Action::RemoveRow)),
        "row removed (dD removes every row)"
    );
    assert_eq!(v.aws_table_mut().len(), n - 1);
    assert!(
        !v.aws_table_mut()
            .visible()
            .iter()
            .any(|r| r.flow.id == gone)
    );
    assert!(!v.traffic_table_mut().visible().iter().any(|f| f.id == gone));
    assert_eq!(v.session().flow_count(), held - 1);
    assert!(!v.session().export().flows.iter().any(|f| f.id == gone));
    assert_eq!(v.aws_table_mut().selected(), Some(rows[2]));

    let left = v.session().flow_count();
    assert_eq!(
        said(v.table_key(Action::RemoveAll)),
        format!("removed every row ({left}); an export now has none of them")
    );
    assert_eq!(v.aws_table_mut().len(), 0);
    assert_eq!(v.traffic_table_mut().len(), 0);
    assert!(v.session().export().flows.is_empty());
}
