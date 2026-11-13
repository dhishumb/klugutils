//! `index_queue` tests: the queue's order, one run at a time, the opens'
//! once-per-server rule, the watchers' lifecycle and the batch filter.
//! No real embedder (a fake runner, or `HashEmbedder`); every wait is on
//! a channel or on state the test controls (deadlines are hang-catchers).

use super::*;
use std::sync::atomic::AtomicUsize;
use std::time::Instant;

const HANG: Duration = Duration::from_secs(60);

/// A queue over a fake runner: records each spec and the most runs in
/// flight at once; gated, each run says which root it entered and waits
/// for one release.
struct Rig {
    queue: Arc<IndexQueue>,
    specs: Arc<Mutex<Vec<RunSpec>>>,
    max: Arc<AtomicUsize>,
    entered: mpsc::Receiver<PathBuf>,
    release: mpsc::Sender<()>,
}

fn rig(gated: bool) -> Rig {
    let (etx, entered) = mpsc::channel();
    let (release, rrx) = mpsc::channel::<()>();
    let (etx, rrx) = (Mutex::new(etx), Mutex::new(rrx));
    let specs = Arc::new(Mutex::new(Vec::new()));
    let max = Arc::new(AtomicUsize::new(0));
    let active = Arc::new(AtomicUsize::new(0));
    let (s, m) = (specs.clone(), max.clone());
    let runner: Runner = Arc::new(move |spec: &RunSpec, _: &dyn Fn(IndexProgress)| {
        let now = active.fetch_add(1, Ordering::SeqCst) + 1;
        m.fetch_max(now, Ordering::SeqCst);
        s.lock().unwrap().push(spec.clone());
        if gated {
            let _ = etx.lock().unwrap().send(spec.root.clone());
            rrx.lock()
                .unwrap()
                .recv_timeout(HANG)
                .expect("the test released the run");
        }
        active.fetch_sub(1, Ordering::SeqCst);
        Ok(IndexStats::default())
    });
    Rig {
        queue: IndexQueue::new(runner),
        specs,
        max,
        entered,
        release,
    }
}

fn p(s: &str) -> PathBuf {
    PathBuf::from(s)
}

fn p_(s: &str) -> PathBuf {
    p(s)
}

fn req(root: &str, source: Source) -> Request {
    Request::new(p(root), source)
}

fn roots(specs: &Mutex<Vec<RunSpec>>) -> Vec<PathBuf> {
    specs
        .lock()
        .unwrap()
        .iter()
        .map(|s| s.root.clone())
        .collect()
}

fn idle(q: &IndexQueue) {
    let deadline = Instant::now() + HANG;
    while q.busy() {
        assert!(Instant::now() < deadline, "the queue never drained");
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// First in, first out; an Editor open goes to the front (the newest open
/// first) and moves its root's queued job there; a root already queued is
/// merged, never queued twice; the root in flight takes a plain request
/// on as its own.
#[test]
fn fifo_an_open_jumps_the_queue_and_a_queued_root_is_merged() {
    let r = rig(true);
    let (a, b, c, d) = ("/kq/o/a", "/kq/o/b", "/kq/o/c", "/kq/o/d");
    assert_eq!(r.queue.push(req(a, Source::Manual)), Placed::Queued);
    assert_eq!(r.entered.recv_timeout(HANG).unwrap(), p(a), "a runs");
    assert_eq!(r.queue.push(req(b, Source::Manual)), Placed::Queued);
    assert_eq!(r.queue.push(req(c, Source::Upgrade)), Placed::Queued);
    assert_eq!(r.queue.push(req(b, Source::Cli)), Placed::Merged);
    assert_eq!(r.queue.push(req(d, Source::Open)), Placed::Front);
    assert_eq!(r.queue.queued_roots(), vec![p(d), p(b), p(c)]);
    assert_eq!(r.queue.push(req(c, Source::Open)), Placed::Merged);
    assert_eq!(
        r.queue.queued_roots(),
        vec![p(c), p(d), p(b)],
        "the newest open first"
    );
    let (tx, attached) = mpsc::channel();
    assert_eq!(
        r.queue.push(req(a, Source::Open).with_done(tx)),
        Placed::Attached,
        "the run in flight is that open's"
    );
    assert_eq!(r.queue.notice().as_deref(), Some("index: a (3 queued)"));
    let (tx, last) = mpsc::channel();
    r.queue.push(req(b, Source::Manual).with_done(tx));
    for _ in 0..4 {
        r.release.send(()).unwrap();
    }
    assert!(attached.recv_timeout(HANG).unwrap().is_ok());
    assert!(last.recv_timeout(HANG).unwrap().is_ok());
    assert_eq!(roots(&r.specs), vec![p(a), p(c), p(d), p(b)]);
    assert_eq!(r.specs.lock().unwrap()[1].source, Source::Open);
    idle(&r.queue);
    assert_eq!(r.queue.runs(), 4);
}

/// A root running when a batch of changes comes is queued once more (the
/// run may have read the files before the save); batches merge their
/// paths; a whole-root request swallows them.
#[test]
fn a_running_root_is_queued_again_only_for_changes() {
    let r = rig(true);
    let a = "/kq/c/a";
    r.queue.push(req(a, Source::Open));
    assert_eq!(r.entered.recv_timeout(HANG).unwrap(), p(a));
    let batch = |f: &str| req(a, Source::Watch).with_paths(vec![p(f)], false);
    assert_eq!(
        r.queue.push(batch("x.py")),
        Placed::Queued,
        "changes are queued again"
    );
    assert_eq!(r.queue.push(batch("y.py")), Placed::Merged);
    r.release.send(()).unwrap();
    assert_eq!(r.entered.recv_timeout(HANG).unwrap(), p(a));
    assert_eq!(
        r.specs.lock().unwrap()[1].paths,
        Some(vec![p("x.py"), p("y.py")])
    );
    // The batch's run is in flight: an open of the root is not covered by
    // it, a git move is a change - both queue one job, whole.
    assert_eq!(r.queue.push(req(a, Source::Open)), Placed::Front);
    assert_eq!(
        r.queue.push(req(a, Source::Upgrade).changed()),
        Placed::Merged
    );
    assert_eq!(r.queue.push(batch("z.py")), Placed::Merged);
    r.release.send(()).unwrap();
    assert_eq!(r.entered.recv_timeout(HANG).unwrap(), p(a));
    r.release.send(()).unwrap();
    idle(&r.queue);
    let specs = r.specs.lock().unwrap();
    assert_eq!(specs.len(), 3);
    assert_eq!(specs[2].paths, None, "whole");
}

/// Six roots asked for from six threads at once: six runs, never two in
/// flight together.
#[test]
fn one_run_at_a_time() {
    let r = rig(true);
    for _ in 0..6 {
        r.release.send(()).unwrap();
    }
    let dones: Vec<_> = (0..6)
        .map(|i| {
            let q = r.queue.clone();
            std::thread::spawn(move || {
                q.run_blocking(Request::new(
                    PathBuf::from(format!("/kq/one/{i}")),
                    Source::Cli,
                ))
            })
        })
        .collect();
    for d in dones {
        assert!(d.join().unwrap().is_ok());
    }
    assert_eq!(r.queue.runs(), 6);
    assert_eq!(r.max.load(Ordering::SeqCst), 1, "never two runs at once");
}

/// Opening the editor thirty times in one repo costs one queued pass.
#[test]
fn thirty_opens_of_one_root_give_one_run() {
    let r = rig(false);
    let s = crate::app::test_support::test_services();
    let root = crate::search::test_dir("q-opens");
    let mut pane = s.chat.lock().unwrap_or_else(|e| e.into_inner());
    pane.set_index_queue(r.queue.clone());
    for _ in 0..30 {
        pane.start_background_index(root.clone());
    }
    idle(&r.queue);
    for _ in 0..30 {
        pane.start_background_index(root.clone());
    }
    idle(&r.queue);
    let specs = r.specs.lock().unwrap();
    assert_eq!(specs.len(), 1, "{specs:?}");
    assert_eq!(specs[0].source, Source::Open);
    assert_eq!(specs[0].paths, None);
}

/// A runner that panics leaves the queue working (and says so).
#[test]
fn a_panicking_run_does_not_stop_the_queue() {
    let n = Arc::new(AtomicUsize::new(0));
    let c = n.clone();
    let q = IndexQueue::new(Arc::new(move |_: &RunSpec, _: &dyn Fn(IndexProgress)| {
        if c.fetch_add(1, Ordering::SeqCst) == 0 {
            panic!("boom");
        }
        Ok(IndexStats::default())
    }));
    let first = q.run_blocking(req("/kq/p/a", Source::Cli));
    assert_eq!(first.unwrap_err(), "the index run panicked");
    assert!(q.run_blocking(req("/kq/p/b", Source::Cli)).is_ok());
}

/// Counts starts; each handle counts its stop when dropped.
fn counting_starter() -> (Starter, Arc<AtomicUsize>, Arc<AtomicUsize>) {
    struct OnStop(Arc<AtomicUsize>);
    impl Drop for OnStop {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
    let starts = Arc::new(AtomicUsize::new(0));
    let stops = Arc::new(AtomicUsize::new(0));
    let (a, b) = (starts.clone(), stops.clone());
    let start: Starter = Arc::new(move |_: &Path| {
        a.fetch_add(1, Ordering::SeqCst);
        Some(Box::new(OnStop(b.clone())) as WatchHandle)
    });
    (start, starts, stops)
}

/// Session A opens root X (watcher on), B opens X (still one watcher), A
/// leaves (on), B leaves (off). A root nobody asked to index is not
/// watched until it is; a project switch moves the watcher.
#[test]
fn a_watcher_runs_while_some_session_holds_its_root() {
    let (start, starts, stops) = counting_starter();
    let w = RootWatchers::new(start);
    let x = canonical_root(&crate::search::test_dir("q-watch-x"));
    let y = canonical_root(&crate::search::test_dir("q-watch-y"));
    let mut a = w.hold();
    let mut b = w.hold();
    a.set(Some(x.clone()));
    assert!(w.watched().is_empty(), "not asked to be indexed yet");
    w.mark_indexable(&x);
    assert_eq!(w.watched(), vec![x.clone()]);
    b.set(Some(x.clone()));
    b.set(Some(x.clone()));
    assert_eq!(
        starts.load(Ordering::SeqCst),
        1,
        "one watcher for two sessions"
    );
    drop(a);
    assert_eq!(w.watched(), vec![x.clone()], "B still holds it");
    assert_eq!(stops.load(Ordering::SeqCst), 0);
    // B switches project: X stops, Y (asked for) starts.
    w.mark_indexable(&y);
    b.set(Some(y.clone()));
    assert_eq!(w.watched(), vec![y.clone()]);
    assert_eq!(stops.load(Ordering::SeqCst), 1);
    drop(b);
    assert!(w.watched().is_empty());
    assert_eq!(
        (starts.load(Ordering::SeqCst), stops.load(Ordering::SeqCst)),
        (2, 2)
    );
}

/// The same through two real sessions: each opens a file of a repo in its
/// Editor (`IndexProject`, then the loop's hold), one watcher; ending the
/// sessions stops it.
#[test]
fn two_sessions_share_one_watcher_and_the_last_to_leave_stops_it() {
    use crate::frontend::{Frontend, OpOutcome};
    use crossterm::event::Event;
    struct NoTty;
    impl Frontend for NoTty {
        fn draw(&mut self, _: &mut crate::app::App) -> std::io::Result<()> {
            Ok(())
        }
        fn next_event(&mut self, _: Duration) -> std::io::Result<Option<Event>> {
            Ok(None)
        }
        fn run_op(&mut self, _: kludge_ipc::ClientOp) -> std::io::Result<OpOutcome> {
            Ok(Default::default())
        }
    }
    let (start, starts, stops) = counting_starter();
    let s = crate::app::test_support::test_services_with_watch_starter(start);
    let repo = canonical_root(&crate::search::test_dir("q-sessions"));
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    std::fs::write(repo.join("a.py"), "def a():\n    return 1\n").unwrap();
    let session = || {
        let mut app = crate::app::test_support::test_app(s.clone(), repo.clone());
        app.activate_named("Editor");
        app.perform_action(
            kludge_tab_api::TabAction::OpenInEditorTab(repo.join("a.py")),
            &mut NoTty,
        )
        .unwrap();
        app.perform_pending_actions(&mut NoTty).unwrap();
        app.poll_async();
        app
    };
    let a = session();
    assert_eq!(s.watchers.watched(), vec![repo.clone()]);
    let b = session();
    assert_eq!(starts.load(Ordering::SeqCst), 1);
    drop(a);
    assert_eq!(s.watchers.watched(), vec![repo.clone()]);
    drop(b);
    assert!(s.watchers.watched().is_empty());
    assert_eq!(stops.load(Ordering::SeqCst), 1);
    idle(&s.index_queue);
}

fn filter_index(tag: &str) -> Arc<Index> {
    let store = Arc::new(
        kludge_storage::SqliteStore::open(crate::search::test_dir(tag).join("kludge.db")).unwrap(),
    );
    let ix = Index::new(
        store.clone(),
        store,
        Arc::new(kludge_kg::HashEmbedder),
        Default::default(),
    );
    ix.set_search_exclude(&["gen/".into()]);
    Arc::new(ix)
}

/// A batch keeps only what a run would look at: not `.git/`, an ignored
/// file (the root's and a nested `.gitignore`, `.git/info/exclude`),
/// `[coder.index] exclude`, `[search] exclude`, a secret file or a path
/// outside the root; a deleted file is kept (its chunks go). A batch
/// nothing survives queues nothing.
#[test]
fn a_watcher_batch_queues_only_the_changed_paths_a_run_reads() {
    let root = canonical_root(&crate::search::test_dir("q-batch"));
    for d in [".git/info", "src", "sub/tmp", "build", "gen", "logs"] {
        std::fs::create_dir_all(root.join(d)).unwrap();
    }
    std::fs::write(root.join(".gitignore"), "*.log\n!keep.log\n").unwrap();
    std::fs::write(root.join(".git/info/exclude"), "scratch.py\n").unwrap();
    std::fs::write(root.join("sub/.gitignore"), "tmp/\n").unwrap();
    for f in [
        "src/a.py",
        "sub/s.py",
        "sub/tmp/t.py",
        "app.log",
        "keep.log",
        "scratch.py",
    ] {
        std::fs::write(root.join(f), "x = 1\n").unwrap();
    }
    let ix = filter_index("q-batch-store");
    let events: Vec<PathBuf> = [
        "src/a.py",
        "src/gone.py",
        "sub/s.py",
        "sub/tmp/t.py",
        "app.log",
        "keep.log",
        "scratch.py",
        "build/out.py",
        "gen/g.py",
        ".git/index",
        ".env",
        "src/a.py",
    ]
    .iter()
    .map(|f| root.join(f))
    .chain([PathBuf::from("/elsewhere/x.py")])
    .collect();
    let req = batch_request(&root, &events, &ix).expect("something changed");
    assert_eq!(req.source, Source::Watch);
    assert!(req.changed && !req.manifest);
    assert_eq!(
        req.paths,
        ["keep.log", "src/a.py", "src/gone.py", "sub/s.py"]
            .iter()
            .map(PathBuf::from)
            .collect::<Vec<_>>()
    );
    // A rebuild under ignored directories queues nothing.
    let noise: Vec<PathBuf> = ["build/out.py", ".git/HEAD", "app.log", "sub/tmp/t.py"]
        .iter()
        .map(|f| root.join(f))
        .collect();
    assert!(batch_request(&root, &noise, &ix).is_none());
    // A manifest says so (the hub notes follow).
    std::fs::write(root.join("pyproject.toml"), "[project]\nname = \"q\"\n").unwrap();
    assert!(
        batch_request(&root, &[root.join("pyproject.toml")], &ix)
            .unwrap()
            .manifest
    );
    // Queued as one job with exactly those paths.
    let r = rig(false);
    r.queue.push(req);
    idle(&r.queue);
    assert_eq!(
        r.specs.lock().unwrap()[0].paths.as_ref().map(Vec::len),
        Some(4)
    );
}

/// The real watcher: a save under the root reaches the queue as its path;
/// writes under an ignored directory never do.
#[test]
fn the_notify_watcher_queues_a_save_and_not_a_build() {
    let root = canonical_root(&crate::search::test_dir("q-notify"));
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::create_dir_all(root.join("build")).unwrap();
    let ix = filter_index("q-notify-store");
    let r = rig(false);
    let start = notify_starter(ix, r.queue.clone());
    let handle = start(&root).expect("the watcher starts");
    // The watcher is live once a write is seen; the first write may land
    // before it is, so write until a run arrives (a hang-catcher bounds it).
    let deadline = Instant::now() + HANG;
    let mut n = 0;
    while r.specs.lock().unwrap().is_empty() {
        assert!(Instant::now() < deadline, "no run for the save");
        std::fs::write(root.join("build/out.py"), format!("x = {n}\n")).unwrap();
        std::fs::write(root.join("src/a.py"), format!("x = {n}\n")).unwrap();
        n += 1;
        std::thread::sleep(Duration::from_millis(50));
    }
    drop(handle);
    idle(&r.queue);
    let specs = r.specs.lock().unwrap();
    for spec in specs.iter() {
        assert_eq!(spec.source, Source::Watch);
        let paths = spec.paths.clone().unwrap_or_default();
        assert!(paths.iter().all(|p| !p.starts_with("build")), "{paths:?}");
    }
    assert!(
        specs.iter().any(|s| s
            .paths
            .as_ref()
            .is_some_and(|p| p.contains(&p_("src/a.py")))),
        "{specs:?}"
    );
}

/// A store keyed with the test key outright: a release build of the
/// probe has no test key provider.
fn probe_store(tag: &str) -> kludge_storage::SqliteStore {
    kludge_storage::SqliteStore::open_keyed(
        crate::search::test_dir(tag).join("kludge.db"),
        &kludge_storage::DbKey::test_key(),
    )
    .unwrap()
}

/// PROBE (`cargo test -p kludge-core --release index_queue::tests::probe_
/// -- --ignored --nocapture`): (1) five small repos opened one after the
/// other - before (one run per open, all at once, as 8.2 did) vs after
/// (the queue) - total time, peak embeds in flight, and when the last
/// opened repo is ready; the embedder is one shared model (a mutex around
/// a fixed amount of hashing per chunk). (2) a 3,000-file repo: a save
/// burst of 10 source files and a rebuild writing 10 files under
/// `build/` - the work the watcher does before (a full root pass per
/// batch) vs after (the filter, then the pass only for paths a run reads).
#[test]
#[ignore]
fn probe_index_queue() {
    struct Shared {
        model: Mutex<()>,
        in_flight: AtomicUsize,
        peak: AtomicUsize,
        calls: AtomicUsize,
    }
    impl kludge_kg::Embedder for Shared {
        fn embed(&self, text: &str) -> Result<Vec<f32>, String> {
            let now = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            self.peak.fetch_max(now, Ordering::SeqCst);
            self.calls.fetch_add(1, Ordering::SeqCst);
            let v = {
                let _m = self.model.lock().unwrap();
                // ~1 ms of work standing in for one model call.
                let mut h = 0u64;
                for i in 0..400_000u64 {
                    h = h.wrapping_mul(31).wrapping_add(i ^ text.len() as u64);
                }
                std::hint::black_box(h);
                kludge_kg::HashEmbedder.embed(text)
            };
            self.in_flight.fetch_sub(1, Ordering::SeqCst);
            v
        }
        fn embed_if_resident(&self, text: &str) -> Result<Vec<f32>, String> {
            self.embed(text)
        }
        fn is_resident(&self) -> bool {
            true
        }
        fn unavailable_reason(&self) -> Option<String> {
            None
        }
    }
    let shared = || {
        Arc::new(Shared {
            model: Mutex::new(()),
            in_flight: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
            calls: AtomicUsize::new(0),
        })
    };
    let index_with = |tag: &str, e: Arc<Shared>| {
        let store = Arc::new(probe_store(tag));
        Arc::new(Index::new(store.clone(), store, e, Default::default()))
    };
    let small_repos = |tag: &str| -> Vec<PathBuf> {
        (0..5)
            .map(|r| {
                let d = canonical_root(&crate::search::test_dir(&format!("{tag}-{r}")));
                for f in 0..40 {
                    std::fs::write(
                        d.join(format!("m{f}.py")),
                        format!("def f_{r}_{f}(x):\n    return x + {f}\n\nclass C{f}:\n    def m(self):\n        return {f}\n"),
                    )
                    .unwrap();
                }
                d
            })
            .collect()
    };

    // (1) Before: five runs at once.
    let e = shared();
    let ix = index_with("qp-before", e.clone());
    let repos = small_repos("qp-b");
    let t = Instant::now();
    let handles: Vec<_> = repos
        .iter()
        .cloned()
        .map(|r| {
            let ix = ix.clone();
            std::thread::spawn(move || {
                ix.index_repo(&r).unwrap();
                t.elapsed()
            })
        })
        .collect();
    let done: Vec<Duration> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    println!(
        "PROBE five opens, before (one run each, at once): total {} ms, last opened ready at {} ms, peak embeds in flight {}, {} embeds",
        t.elapsed().as_millis(),
        done[4].as_millis(),
        e.peak.load(Ordering::SeqCst),
        e.calls.load(Ordering::SeqCst)
    );
    // After: the queue, each an Editor open.
    let e = shared();
    let ix = index_with("qp-after", e.clone());
    let repos = small_repos("qp-a");
    let q = IndexQueue::for_index(ix.clone(), None);
    let t = Instant::now();
    let rxs: Vec<_> = repos
        .iter()
        .map(|r| {
            let (tx, rx) = mpsc::channel();
            q.push(Request::new(r.clone(), Source::Open).with_done(tx));
            rx
        })
        .collect();
    let mut ready = Vec::new();
    for rx in rxs.iter().rev() {
        rx.recv_timeout(HANG).unwrap().unwrap();
        ready.push(t.elapsed());
    }
    idle(&q);
    println!(
        "PROBE five opens, after (the queue): total {} ms, last opened ready at {} ms, peak embeds in flight {}, {} embeds",
        t.elapsed().as_millis(),
        ready[0].as_millis(),
        e.peak.load(Ordering::SeqCst),
        e.calls.load(Ordering::SeqCst)
    );

    // (2) A 3,000-file repo, HashEmbedder.
    let big = canonical_root(&crate::search::test_dir("qp-big"));
    for d in 0..30 {
        std::fs::create_dir_all(big.join(format!("pkg{d}"))).unwrap();
        for f in 0..100 {
            std::fs::write(
                big.join(format!("pkg{d}/m{f}.py")),
                format!("def g_{d}_{f}(x):\n    return x * {f}\n"),
            )
            .unwrap();
        }
    }
    std::fs::create_dir_all(big.join("build")).unwrap();
    let store = Arc::new(probe_store("qp-big-store"));
    let ix = Arc::new(Index::new(
        store.clone(),
        store,
        Arc::new(kludge_kg::HashEmbedder),
        Default::default(),
    ));
    let t = Instant::now();
    ix.index_repo(&big).unwrap();
    println!(
        "PROBE 3000 files: first index {} ms",
        t.elapsed().as_millis()
    );
    let t = Instant::now();
    let st = ix.index_repo(&big).unwrap();
    println!(
        "PROBE 3000 files: a pass with nothing changed {} ms ({} files walked)",
        t.elapsed().as_millis(),
        st.files_walked
    );
    let bump = |rel: &str, n: usize| {
        let f = big.join(rel);
        std::fs::write(&f, format!("def changed_{n}(x):\n    return x\n")).unwrap();
        let t = std::fs::metadata(&f).unwrap().modified().unwrap() + Duration::from_secs(2);
        std::fs::File::options()
            .write(true)
            .open(&f)
            .unwrap()
            .set_modified(t)
            .unwrap();
    };
    for (label, rels) in [
        (
            "10 saved sources",
            (0..10).map(|i| format!("pkg{i}/m0.py")).collect::<Vec<_>>(),
        ),
        (
            "10 files written under build/",
            (0..10)
                .map(|i| format!("build/o{i}.py"))
                .collect::<Vec<_>>(),
        ),
    ] {
        for (n, r) in rels.iter().enumerate() {
            bump(r, n);
        }
        let events: Vec<PathBuf> = rels.iter().map(|r| big.join(r)).collect();
        // Before: the batch was a full root pass, whatever it held.
        let t = Instant::now();
        let st = ix.index_repo(&big).unwrap();
        let before = t.elapsed();
        for (n, r) in rels.iter().enumerate() {
            bump(r, n + 100);
        }
        // After: the filter, then the pass only when a run reads a path.
        let t = Instant::now();
        let req = batch_request(&big, &events, &ix);
        let filtered = t.elapsed();
        let after = match &req {
            Some(_) => {
                let st2 = ix.index_repo(&big).unwrap();
                format!(
                    "{} ms ({} files walked, {} re-cut)",
                    t.elapsed().as_millis(),
                    st2.files_walked,
                    st2.files_indexed
                )
            }
            None => "no run".into(),
        };
        println!(
            "PROBE 3000 files, {label}: before {} ms ({} walked, {} re-cut); after: filter {} us, {} path(s) kept, {after}",
            before.as_millis(),
            st.files_walked,
            st.files_indexed,
            filtered.as_micros(),
            req.as_ref().map(|r| r.paths.len()).unwrap_or(0)
        );
    }
}
