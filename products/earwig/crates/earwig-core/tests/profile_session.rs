//! Profiling through a Session, and session export → load.

#[cfg(target_os = "macos")]
use std::sync::Arc;
#[cfg(target_os = "macos")]
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
#[cfg(target_os = "macos")]
use std::time::Instant;

use earwig_core::profile::{heap, sample};
use earwig_core::*;

const SAMPLE_RUST: &str = include_str!("fixtures/profile/sample_rust.txt");
const HEAP: &str = include_str!("fixtures/profile/heap.txt");
const VMMAP: &str = include_str!("fixtures/profile/vmmap_summary.txt");
const LEAKS_MSL: &str = include_str!("fixtures/profile/leaks_msl.txt");
const MH: &str = include_str!("fixtures/profile/malloc_history_calltree.txt");

fn populated_export() -> SessionExport {
    let s = Session::open_export(SessionExport {
        format: EXPORT_FORMAT.into(),
        schema: SCHEMA_VERSION,
        exported_ms: 1,
        info: SessionInfo {
            session: "81189-1".into(),
            process: ProcessInfo {
                pid: 81189,
                name: "profile_target".into(),
                command: "profile_target".into(),
                path: None,
            },
            launched: true,
            capabilities: capabilities(),
            earwig_version: "0.1.0".into(),
        },
        connections: vec![],
        flows: vec![],
        logs: vec![LogRecord {
            id: 1,
            pid: 81189,
            ts_ms: 5,
            level: Level::Info,
            source: LogSource::Stdout,
            target: None,
            message: "tick 200".into(),
            fields: Default::default(),
            format: LineFormat::Text,
            raw: "INFO tick 200".into(),
            access: None,
        }],
        notices: vec![],
        profiles: vec![{
            let mut p = sample::profile_from_sample(SAMPLE_RUST, 81189, 1000, 10, 2000).unwrap();
            p.id = 2;
            p
        }],
        heap: (0..3)
            .map(|i| {
                let mut h = heap::snapshot_from_reports(
                    81189,
                    1000 * i,
                    Some(&heap::parse_heap(HEAP)),
                    Some(&heap::parse_vmmap(VMMAP)),
                );
                h.malloc_bytes = h.malloc_bytes.map(|b| b + i * 65536);
                h.id = 3 + i;
                h
            })
            .collect(),
        leaks: Some(heap::parse_leaks(LEAKS_MSL, 81189, 20)),
        alloc_sites: Some(heap::alloc_sites_from_malloc_history(MH, 81189, 21).unwrap()),
        exit: Some(ExitInfo {
            code: Some(0),
            signal: None,
        }),
        proxy: None,
        overview: None,
        tap: None,
        in_process: None,
        resources: Vec::new(),
    });
    s.export()
}

#[test]
fn export_save_load_round_trip() {
    let export = populated_export();
    assert_eq!(export.profiles.len(), 1);
    assert_eq!(export.heap.len(), 3);
    let dir = std::env::temp_dir().join(format!("earwig-export-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(export.file_name());
    assert!(
        path.to_string_lossy()
            .contains("earwig-profile_target-81189-")
    );
    export.save(&path).unwrap();
    let loaded = SessionExport::load(&path).unwrap();
    assert_eq!(loaded, export);

    // Reopened: queries and the event stream give the same data.
    let s = Session::load(&path).unwrap();
    assert!(!s.is_running());
    assert_eq!(s.profiles(), export.profiles);
    assert_eq!(s.heap_snapshots(), export.heap);
    assert_eq!(s.leaks(), export.leaks);
    assert_eq!(s.alloc_sites(), export.alloc_sites);
    assert_eq!(s.log_count(), 1);
    let g = s.heap_growth();
    assert_eq!(g.malloc_delta, Some(2 * 65536));
    let top = s.functions(&Query::default().sorted(FuncColumn::TotalTime, SortDir::Desc));
    assert!(
        top.iter()
            .any(|f| f.function == "profile_target::work::slow_checksum")
    );
    let rx = s.subscribe();
    let events: Vec<Envelope> = rx.try_iter().collect();
    assert!(matches!(events[0].event, Event::Started(_)));
    assert!(matches!(events.last().unwrap().event, Event::Exited(_)));
    assert!(
        events
            .iter()
            .any(|e| matches!(e.event, Event::ProfileSample(_)))
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e.event, Event::AllocSites(_)))
    );
    // Live actions are refused.
    assert!(matches!(
        s.start_profile(ProfileRequest::default()),
        Err(Error::Unavailable(_))
    ));
    // Exporting the reopened session gives the same content.
    let again = s.export();
    assert_eq!(again.profiles, export.profiles);
    assert_eq!(again.exit, export.exit);
    let rec = s.recorded().expect("a reopened export says so");
    assert_eq!(
        (rec.exported_ms, rec.exit),
        (export.exported_ms, export.exit.clone())
    );

    // Exported while the process ran: the reopened session still ends
    // with `exited` (for consumers that wait for it), but says the
    // process had not ended, and exporting it again keeps no exit.
    let mut running = export.clone();
    running.exit = None;
    let s = Session::open_export(running);
    assert!(!s.is_running());
    assert_eq!(s.recorded().and_then(|r| r.exit), None);
    let events: Vec<Envelope> = s.subscribe().try_iter().collect();
    assert!(matches!(events.last().unwrap().event, Event::Exited(_)));
    assert_eq!(s.export().exit, None);

    // Not an export, or from the future.
    assert!(matches!(
        SessionExport::from_json("{}"),
        Err(Error::Format(_))
    ));
    let future = export
        .to_json()
        .replace(&format!("\"schema\":{SCHEMA_VERSION}"), "\"schema\":99");
    assert!(matches!(
        SessionExport::from_json(&future),
        Err(Error::Format(_))
    ));
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(target_os = "macos")]
#[inline(never)]
fn burn_cpu_for_earwig_test(stop: &AtomicBool) -> u64 {
    let mut x = 1u64;
    while !stop.load(Ordering::Relaxed) {
        for i in 0..10_000u64 {
            x = std::hint::black_box(x.wrapping_mul(6364136223846793005).wrapping_add(i));
        }
    }
    x
}

/// The live tests look at this process's helper tools: run them one at a
/// time.
#[cfg(target_os = "macos")]
static LIVE: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Helper tools (`sample`, `heap`, ...) running as children of this
/// process.
#[cfg(target_os = "macos")]
fn helper_children() -> Vec<String> {
    platform::descendants(std::process::id())
        .into_iter()
        .filter_map(platform::process_info)
        .map(|p| p.name)
        .filter(|n| ["sample", "heap", "vmmap", "leaks", "malloc_history"].contains(&n.as_str()))
        .collect()
}

#[test]
#[cfg(target_os = "macos")]
fn profiles_and_polls_heap_of_a_live_process() {
    let _one = LIVE.lock().unwrap_or_else(|e| e.into_inner());
    let stop = Arc::new(AtomicBool::new(false));
    let s2 = Arc::clone(&stop);
    let burner = std::thread::spawn(move || burn_cpu_for_earwig_test(&s2));

    let opts = SessionOptions {
        connections: false,
        logs: false,
        ..Default::default()
    };
    let s = Session::attach_with(std::process::id(), opts).unwrap();
    let rx = s.subscribe();
    s.start_profile(ProfileRequest {
        duration: Duration::from_secs(1),
        ..Default::default()
    })
    .unwrap();
    s.start_heap_polling(Duration::from_secs(1)).unwrap();
    assert!(s.profile_status().sampling && s.profile_status().heap_polling);

    let deadline = Instant::now() + Duration::from_secs(90);
    let mut profile = None;
    let mut heaps = 0;
    while Instant::now() < deadline && (profile.is_none() || heaps < 2) {
        if let Ok(env) = rx.recv_timeout(Duration::from_millis(200)) {
            match env.event {
                Event::ProfileSample(p) => profile = Some(p),
                Event::HeapSnapshot(_) => heaps += 1,
                _ => {}
            }
        }
    }
    s.stop_heap_polling();
    stop.store(true, Ordering::Relaxed);
    burner.join().unwrap();

    let p = profile.expect("a profile window");
    assert_eq!(p.source, ProfileSource::Sample);
    assert!(p.sample_count > 100, "{}", p.sample_count);
    let burn = p
        .functions
        .iter()
        .find(|f| f.function.ends_with("burn_cpu_for_earwig_test"))
        .unwrap_or_else(|| {
            panic!(
                "burner not sampled: {:?}",
                &p.functions[..5.min(p.functions.len())]
            )
        });
    assert!(burn.total_samples > 100, "{burn:?}");
    assert_eq!(burn.namespace.as_deref(), Some("profile_session"));
    assert!(heaps >= 2);
    let snaps = s.heap_snapshots();
    assert!(
        snaps
            .iter()
            .all(|h| h.malloc_bytes.is_some() && h.physical_footprint.is_some())
    );
    assert_eq!(s.heap_growth().points.len(), snaps.len());
    // One-window profiling ends by itself.
    let t = Instant::now();
    while s.profile_status().sampling && t.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!s.profile_status().sampling);

    // Without MallocStackLogging, allocation sites explain how to get them.
    s.collect_alloc_sites().unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut notice = None;
    while Instant::now() < deadline && notice.is_none() {
        if let Ok(env) = rx.recv_timeout(Duration::from_millis(200))
            && let Event::Notice(n) = env.event
            && n.message.contains("--malloc-stacks")
        {
            notice = Some(n);
        }
    }
    assert!(notice.is_some());
    drop(s);
    let t = Instant::now();
    while !helper_children().is_empty() && t.elapsed() < Duration::from_secs(3) {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(helper_children().is_empty(), "{:?}", helper_children());
}

#[test]
#[cfg(target_os = "macos")]
fn stopping_kills_running_helpers() {
    let _one = LIVE.lock().unwrap_or_else(|e| e.into_inner());
    // Helpers of the other live test are gone once its session drops.
    let t = Instant::now();
    while !helper_children().is_empty() && t.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(50));
    }
    let s = Session::attach_with(
        std::process::id(),
        SessionOptions {
            connections: false,
            logs: false,
            ..Default::default()
        },
    )
    .unwrap();
    // A long window: `sample` is still running when we stop.
    s.start_profile(ProfileRequest {
        duration: Duration::from_secs(30),
        ..Default::default()
    })
    .unwrap();
    let t = Instant::now();
    while helper_children().is_empty() && t.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(helper_children(), vec!["sample".to_string()]);
    s.stop_profile();
    let t = Instant::now();
    while !helper_children().is_empty() && t.elapsed() < Duration::from_secs(3) {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(helper_children().is_empty(), "{:?}", helper_children());

    // And dropping the session kills them too.
    s.start_profile(ProfileRequest {
        duration: Duration::from_secs(30),
        ..Default::default()
    })
    .unwrap();
    let t = Instant::now();
    while helper_children().is_empty() && t.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!helper_children().is_empty());
    drop(s);
    let t = Instant::now();
    while !helper_children().is_empty() && t.elapsed() < Duration::from_secs(3) {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(helper_children().is_empty(), "{:?}", helper_children());
}

#[test]
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn stop_kills_a_launched_process_at_once() {
    let s = Session::launch_with(
        &["/bin/sleep", "30"],
        SessionOptions {
            connections: false,
            ..Default::default()
        },
    )
    .unwrap();
    let pid = s.pid();
    std::thread::sleep(Duration::from_millis(100));
    s.stop();
    // Killed by `stop` itself: dead (a zombie until the wait thread reaps
    // it, or already gone) within a few ms, whatever the wait thread does.
    std::thread::sleep(Duration::from_millis(20));
    let stat = std::process::Command::new("/bin/ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    let stat = String::from_utf8_lossy(&stat.stdout).trim().to_string();
    assert!(stat.is_empty() || stat.starts_with('Z'), "{stat:?}");
}

/// Reopening an export reads its flows again: AWS calls are recognised
/// in exports written before earwig knew them, and a launched command
/// that exec'd (`cargo run`: rustup's proxy, then the program) is named
/// after the program its overview saw.
#[test]
fn reopened_export_reads_aws_calls_and_the_exec_name() {
    let req = HttpMessage {
        is_request: true,
        method: Some("POST".into()),
        path: Some("/".into()),
        headers: vec![
            ("Host".into(), "dynamodb.eu-west-1.amazonaws.com".into()),
            ("X-Amz-Target".into(), "DynamoDB_20120810.GetItem".into()),
        ],
        body_preview: Some(r#"{"TableName":"Orders","Key":{"id":{"S":"1"}}}"#.into()),
        ..HttpMessage::default()
    };
    let flow = Flow {
        id: 1,
        kind: FlowKind::Http,
        host: Some("dynamodb.eu-west-1.amazonaws.com".into()),
        http: Some(req),
        ..Flow::default()
    };
    let mut overview = earwig_core::overview::ProcessOverview::default();
    overview.process.pid = 4100;
    overview.process.name = "flowsmith-server".into();
    overview.process.executable = Some("/src/cfaas/target/debug/flowsmith-server".into());
    let s = Session::open_export(SessionExport {
        format: EXPORT_FORMAT.into(),
        schema: SCHEMA_VERSION,
        exported_ms: 1,
        info: SessionInfo {
            session: "4100-1".into(),
            process: ProcessInfo {
                pid: 4100,
                name: "rustup".into(),
                command: "cargo run -p flowsmith-server".into(),
                path: Some("/Users/dev/.cargo/bin/rustup".into()),
            },
            launched: true,
            capabilities: capabilities(),
            earwig_version: "0.1.0".into(),
        },
        connections: vec![],
        flows: vec![flow],
        logs: vec![],
        notices: vec![],
        profiles: vec![],
        heap: vec![],
        leaks: None,
        alloc_sites: None,
        exit: None,
        proxy: None,
        overview: Some(overview),
        tap: None,
        in_process: None,
        resources: Vec::new(),
    });
    let info = s.info();
    assert_eq!(info.process.name, "flowsmith-server");
    assert_eq!(info.process.command, "cargo run -p flowsmith-server");
    let flows = s.flows(&Query::default());
    let aws = flows[0].aws.as_deref().expect("read as an AWS call");
    assert_eq!(
        (
            aws.service.as_str(),
            aws.operation.as_deref(),
            aws.resource.as_deref()
        ),
        ("DynamoDB", Some("GetItem"), Some("Orders"))
    );
    assert_eq!(s.export().flows[0].aws.as_deref(), Some(aws));
}
