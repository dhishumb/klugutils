//! A debug set through the shell (8.0): `ClientMsg::OpenTab`'s
//! `debug-set:<json>` target opens it in the Editor; `<leader> d d` and
//! `<leader> w N` reach it as keys through `App::handle_event`, twice in a
//! row, from the empty workspace (the explorer alone) as from a buffer.
//! Nothing listens on the ports: every app waits, no session attaches.
use super::test_support::*;
use super::*;

const NONE: KeyModifiers = KeyModifiers::NONE;

fn keys(app: &mut App, s: &str) {
    for c in s.chars() {
        press(app, KeyCode::Char(c), NONE);
        app.poll_async();
    }
}

fn row(app: &mut App, y: u16) -> String {
    let buf = snapshot(app, 120, 30);
    (0..buf.area.width)
        .map(|x| buf[(x, y)].symbol().to_string())
        .collect()
}

fn status_line(app: &mut App) -> String {
    let buf = snapshot(app, 120, 30);
    (0..buf.area.height)
        .map(|y| {
            (0..buf.area.width)
                .map(|x| buf[(x, y)].symbol().to_string())
                .collect::<String>()
        })
        // The status row is the last one naming the set (8.15: the empty
        // state above it names it too).
        .rfind(|l| l.contains("debug set"))
        .unwrap_or_default()
}

#[test]
fn the_set_opens_and_its_keys_work_through_the_shell() {
    let dir = std::env::temp_dir().join(format!("kludge-app-dset-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for app in ["api", "web"] {
        std::fs::create_dir_all(dir.join(app)).unwrap();
        std::fs::write(dir.join(app).join("app.py"), "a = 1\n").unwrap();
    }
    let dir = dir.canonicalize().unwrap();
    let closed = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let services = test_services_with(Config::default());
    let mut app = test_app(services, dir.clone());
    let open = format!(
        r#"{}{{"name":"demo","apps":[{{"app":"api","root":"{}","port":{closed},"adapter":"debugpy"}},{{"app":"web","root":"{}","port":{closed},"adapter":"debugpy"}}]}}"#,
        kludge_tab_api::TARGET_DEBUG_SET,
        dir.join("api").display(),
        dir.join("web").display(),
    );
    app.open_tab_with("editor", &[open]);
    app.poll_async();
    assert!(
        row(&mut app, 0).starts_with("1 api [waiting]  2 web [waiting]"),
        "{}",
        row(&mut app, 0)
    );
    // Twice off and on, from the explorer-only workspace.
    keys(&mut app, " dd");
    assert!(
        row(&mut app, 0).starts_with("1 api [off]"),
        "{}",
        row(&mut app, 0)
    );
    keys(&mut app, " dd");
    assert!(
        row(&mut app, 0).starts_with("1 api [waiting]"),
        "{}",
        row(&mut app, 0)
    );
    assert!(status_line(&mut app).contains("debug set: api attaching to 127.0.0.1:"));
    keys(&mut app, " dd");
    assert!(
        row(&mut app, 0).starts_with("1 api [off]"),
        "{}",
        row(&mut app, 0)
    );
    // `<leader> w 2`, then back.
    keys(&mut app, " w2");
    assert!(
        status_line(&mut app).contains("debug set demo: web"),
        "{}",
        status_line(&mut app)
    );
    keys(&mut app, " w1");
    assert!(
        status_line(&mut app).contains("debug set demo: api"),
        "{}",
        status_line(&mut app)
    );
    keys(&mut app, " dd");
    assert!(
        row(&mut app, 0).starts_with("1 api [waiting]"),
        "{}",
        row(&mut app, 0)
    );
    let _ = std::fs::remove_dir_all(&dir);
}
