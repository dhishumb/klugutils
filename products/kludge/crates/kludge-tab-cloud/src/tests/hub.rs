//! The server-wide `CloudHub`: two sessions' tabs over one hub share the
//! login, the Valkey connection and the bucket list; a logout voids the
//! login for both; each keeps its own view state.

use std::sync::atomic::{AtomicU64, Ordering};

use super::*;
use crate::hub::CloudHub;
use crate::valkey::{RealValkey, fake};

static GEN: AtomicU64 = AtomicU64::new(0);

fn generation() -> u64 {
    GEN.load(Ordering::SeqCst)
}

fn session(hub: &CloudHub, env: CloudEnv) -> CloudTab {
    let ctx = SessionCtx::new(std::env::temp_dir(), "sh".into());
    let mut t = CloudTab::over_hub(
        rt(),
        &ctx,
        hub,
        Box::new(MemClip(Arc::new(Mutex::new(String::new())))),
    );
    t.install_for_tests(hub.backends(), env);
    t
}

/// One login for two sessions (the command runs once), one bucket list;
/// a logout (the stored row gone, the generation moved) voids it for
/// both, and the next login is again one for the two.
#[test]
fn two_sessions_share_the_login_and_a_logout_voids_it_for_both() {
    let mocks = Mocks::sample();
    let kv = crate::mock::MemStore::handle();
    let (script, n) = login_script("hub", "0.2", 0);
    let env = login_env("work", &script, "55");
    let creds = Arc::new(
        CredCache::new()
            .with_store(CredStore::new(kv.clone()))
            .with_generation(generation),
    );
    let hub = CloudHub::with_parts(creds.clone(), mocks.backends());
    let mut a = session(&hub, env.clone());
    let mut b = session(&hub, env.clone());
    switch(&mut a, '2');
    switch(&mut b, '2');
    // Both poll while the login runs: one command for the two.
    a.poll();
    b.poll();
    let sa = wait_status(&mut a, "creds:token ");
    let sb = wait_status(&mut b, "creds:token ");
    assert!(
        sa.contains("54m left") && sb.contains("54m left"),
        "{sa} / {sb}"
    );
    settle(&mut a);
    settle(&mut b);
    assert_eq!(runs(&n), 1, "one login for both sessions");
    assert!(screen(&mut a).contains("buckets  2") && screen(&mut b).contains("buckets  2"));
    // Both listed as soon as the login landed (at the same time, so
    // possibly twice); a third session now reads the shared list.
    let listed = calls(&mocks.s3.calls).len();
    assert!((1..=2).contains(&listed), "{:?}", calls(&mocks.s3.calls));
    let mut c = session(&hub, env.clone());
    switch(&mut c, '2');
    wait_status(&mut c, "creds:token ");
    settle(&mut c);
    assert!(screen(&mut c).contains("buckets  2"));
    assert_eq!(calls(&mocks.s3.calls).len(), listed, "the cached list");
    assert_eq!(runs(&n), 1, "and no login of its own");
    // `R` in one session reads the list again (for both).
    press(&mut b, KeyCode::Char('R'));
    settle(&mut b);
    assert_eq!(calls(&mocks.s3.calls).len(), listed + 1);

    // A logout: the row removed, the generation moved.
    CredStore::new(kv.clone()).remove("work").unwrap();
    GEN.fetch_add(1, Ordering::SeqCst);
    let print = CredCache::print(
        &env,
        &*crate::auth::source_in(&env, std::path::Path::new("/")).unwrap(),
    );
    assert!(
        creds.resident("work", &print).is_none(),
        "void for every session"
    );
    a.poll();
    b.poll();
    wait_status(&mut a, "creds:token ");
    wait_status(&mut b, "creds:token ");
    assert_eq!(runs(&n), 2, "one new login, again shared");
    let _ = std::fs::remove_dir_all(script.parent().unwrap());
}

/// Two sessions on the same Valkey connection use one pool entry: the
/// fake sees one connection for both key lists, and one more once a
/// detail is read (the detail's own); each session keeps its own cursor,
/// filter and open key.
#[test]
fn two_sessions_share_the_valkey_pool_but_not_their_views() {
    let f = rt().block_on(fake::serve_with(fake::sample(), Duration::ZERO));
    let mocks = Mocks::sample();
    let pool = Arc::new(RealValkey::default());
    let hub = CloudHub::with_pool(Arc::new(CredCache::new()), mocks.backends(), pool.clone());
    let env = CloudEnv::new(
        "dev",
        vec![("VALKEY_URL".into(), format!("redis://127.0.0.1:{}", f.port))],
        vec![],
    );
    let mut a = session(&hub, env.clone());
    let mut b = session(&hub, env.clone());
    settle(&mut a);
    settle(&mut b);
    all_keys(&mut a);
    all_keys(&mut b);
    assert!(screen(&mut a).contains("zset board"));
    assert!(screen(&mut b).contains("zset board"));
    assert_eq!(f.accepts(), 1, "one connection for both key lists");
    assert_eq!((pool.connects(), pool.entries()), (1, 1));
    let scans = f.log().iter().filter(|c| c.starts_with("SCAN")).count();
    assert!(scans >= 2, "each session listed: {:?}", f.log());

    // Session a: a filter and a detail; b untouched.
    typ(&mut a, "/user\n");
    settle(&mut a);
    a.valkey.base.mid.home(false);
    press(&mut a, KeyCode::Enter);
    settle(&mut a);
    assert_eq!(f.accepts(), 2, "the detail's own connection");
    assert!(a.valkey.base.detail.is_some());
    assert!(b.valkey.base.detail.is_none(), "b's detail untouched");
    assert!(b.valkey.base.mid.filter.is_empty(), "b's filter untouched");
    assert_eq!(b.valkey.pattern, "*");
    // b reads a detail too: the same pool, no new connection.
    b.valkey.base.mid.home(false);
    press(&mut b, KeyCode::Enter);
    settle(&mut b);
    assert_eq!(f.accepts(), 2, "the shared detail connection");
    assert_eq!(pool.entries(), 1);
}
