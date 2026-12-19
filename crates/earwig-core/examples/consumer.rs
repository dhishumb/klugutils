//! A consumer of the SDK with no UI: list listeners, attach to one, print
//! events.
//!
//!     cargo run -p earwig-core --example consumer            # first listener
//!     cargo run -p earwig-core --example consumer -- 8000    # by port
//!     cargo run -p earwig-core --example consumer -- --pid 4242

use std::time::{Duration, Instant};

use earwig_core::{
    ConnColumn, Event, LogColumn, Query, Session, SortDir, list_listeners, table::human_bytes,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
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

    let session = Session::attach(pid)?;
    println!("\nattached: {}", session.capabilities().summary);
    let events = session.subscribe();
    let until = Instant::now() + Duration::from_secs(10);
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
            Event::Log(l) => println!(
                "log   {:<6} {} {}",
                l.level.as_str(),
                l.source_label(),
                l.message
            ),
            Event::Notice(n) => println!("note  {}", n.message),
            Event::Exited(_) => {
                println!("process exited");
                break;
            }
            _ => {}
        }
    }

    // The same data, queried.
    let busiest = session.connections(&Query::default().sorted(ConnColumn::BytesIn, SortDir::Desc));
    let worst = session.logs(&Query::default().sorted(LogColumn::Level, SortDir::Desc));
    println!(
        "\n{} connections (busiest first), {} log lines (most severe first)",
        busiest.len(),
        worst.len()
    );
    Ok(())
}
