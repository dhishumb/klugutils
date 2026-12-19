//! A consumer of the SDK with no UI, using the whole surface: capabilities,
//! listeners, a session's events (connections, traffic, logs, profile,
//! heap, leaks, allocation sites), queries, export and reload.
//!
//!     cargo run -p earwig-core --example consumer            # first listener
//!     cargo run -p earwig-core --example consumer -- 8000    # by port
//!     cargo run -p earwig-core --example consumer -- --pid 4242
//!     cargo run -p earwig-core --example consumer -- --run cargo run --example profile_target
//!
//! With `--run`, the command is launched with MallocStackLogging, so
//! allocation sites are available too.

use std::time::{Duration, Instant};

use earwig_core::table::{human_bytes, human_us};
use earwig_core::{
    ConnColumn, Event, FlowColumn, FuncColumn, LogColumn, ProfileOptions, ProfileRequest, Query,
    Session, SessionOptions, SortDir, capabilities, list_listeners,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();

    // What works on this machine, and how to get what does not.
    let caps = capabilities();
    println!("{}", caps.summary);
    for f in caps.features.iter().filter(|f| !f.available) {
        println!("  no {}: {}", f.feature.label(), f.detail);
    }

    let session = if args.first().map(String::as_str) == Some("--run") {
        let opts = SessionOptions {
            profile: ProfileOptions {
                malloc_stacks: true,
                node_inspect: true,
                ..Default::default()
            },
            ..Default::default()
        };
        Session::launch_with(&args[1..], opts)?
    } else {
        let listeners = list_listeners()?;
        println!("{} listening processes:", listeners.len());
        for l in &listeners {
            println!(
                "  :{:<5} pid {:<6} {:<16} {}",
                l.port, l.pid, l.name, l.command
            );
        }
        let pid = match args.as_slice() {
            [flag, pid] if flag == "--pid" => pid.parse()?,
            [port] => {
                let port: u16 = port.parse()?;
                listeners
                    .iter()
                    .find(|l| l.port == port)
                    .ok_or(format!("nothing listens on {port}"))?
                    .pid
            }
            _ => match listeners.first() {
                Some(l) => l.pid,
                None => return Ok(()),
            },
        };
        Session::attach(pid)?
    };
    println!("\nattached: {}", session.capabilities().summary);

    // Profiling is on demand: one 3 s window, heap every 2 s, then leaks.
    let events = session.subscribe();
    session.start_profile(ProfileRequest {
        duration: Duration::from_secs(3),
        ..Default::default()
    })?;
    session.start_heap_polling(Duration::from_secs(2))?;
    let mut asked_for_leaks = false;

    let until = Instant::now() + Duration::from_secs(15);
    while Instant::now() < until {
        let Ok(env) = events.recv_timeout(Duration::from_millis(200)) else {
            continue;
        };
        match env.event {
            Event::Started(info) => {
                println!("watching {} ({})", info.process.name, info.process.pid)
            }
            Event::Connection(c) => println!(
                "conn  {:<12} {}:{} {} in={} out={}",
                c.state.as_str(),
                c.host_or_ip(),
                c.remote.port(),
                c.service.map(|s| s.label()).unwrap_or_default(),
                c.bytes_in.map(human_bytes).unwrap_or_default(),
                c.bytes_out.map(human_bytes).unwrap_or_default(),
            ),
            Event::Flow(f) => println!("flow  {} {}", f.kind.as_str(), f.summary()),
            Event::Log(l) => println!(
                "log   {:<6} {} {}",
                l.level.as_str(),
                l.source_label(),
                l.message
            ),
            Event::ProfileSample(p) => {
                println!(
                    "profile  {} samples every {} ({}), {} warnings",
                    p.sample_count,
                    human_us(p.interval_us),
                    p.source.as_str(),
                    p.warnings.len()
                );
                for f in p.functions.iter().filter(|f| !f.waiting).take(5) {
                    println!(
                        "  {:5.1}% self {:5.1}% total  {}  [{}]",
                        f.self_pct(),
                        f.total_pct(),
                        f.function,
                        f.namespace.as_deref().unwrap_or(&f.module)
                    );
                }
                if !asked_for_leaks {
                    asked_for_leaks = true;
                    session.check_leaks()?;
                    if session.profile_status().malloc_stacks {
                        session.collect_alloc_sites()?;
                    }
                }
            }
            Event::HeapSnapshot(h) => println!(
                "heap  footprint {} malloc {}",
                h.physical_footprint.map(human_bytes).unwrap_or_default(),
                h.malloc_bytes.map(human_bytes).unwrap_or_default()
            ),
            Event::Leaks(l) => println!(
                "leaks {} in {} blocks",
                human_bytes(l.leaked_bytes),
                l.leak_count
            ),
            Event::AllocSites(a) => {
                if let Some(top) = a.sites.iter().max_by_key(|s| s.bytes) {
                    println!(
                        "alloc most live memory from {} ({})",
                        top.function,
                        human_bytes(top.bytes)
                    );
                }
            }
            Event::Notice(n) => println!("note  {}", n.message),
            Event::Exited(_) => {
                println!("process exited");
                break;
            }
            _ => {}
        }
    }
    session.stop_heap_polling();

    // The same data, queried.
    let busiest = session.connections(&Query::default().sorted(ConnColumn::BytesIn, SortDir::Desc));
    let biggest = session.flows(&Query::default().sorted(FlowColumn::BytesIn, SortDir::Desc));
    let worst = session.logs(&Query::default().sorted(LogColumn::Level, SortDir::Desc));
    let hottest = session.functions(&Query::default().sorted(FuncColumn::SelfTime, SortDir::Desc));
    let growth = session.heap_growth();
    println!(
        "\n{} connections, {} flows, {} log lines, {} functions; heap trend {}",
        busiest.len(),
        biggest.len(),
        worst.len(),
        hottest.len(),
        growth
            .bytes_per_sec
            .map(|b| format!("{b:.0} B/s"))
            .unwrap_or_else(|| "n/a".into())
    );

    // Everything in one file, and back.
    let path = std::env::temp_dir().join(session.export().file_name());
    session.export_to(&path)?;
    let reopened = Session::load(&path)?;
    println!(
        "exported to {} and reloaded: {} profiles, {} heap snapshots",
        path.display(),
        reopened.profiles().len(),
        reopened.heap_snapshots().len()
    );
    Ok(())
}
