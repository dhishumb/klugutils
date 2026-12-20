use std::collections::HashMap;
use std::sync::Arc;

use anyhow::Result;
use ply_protocol::{
    ClientMsg, Hello, PROTOCOL_VERSION, PaneId, ProtocolError, ServerMsg, SessionInfo, read_frame,
    write_frame,
};
use tokio::io::AsyncWriteExt;
use tokio::net::UnixStream;
use tokio::sync::{Mutex, broadcast};

use crate::mux::{Mux, ScreenDump, Session, SessionEvent};

/// How far one window may fall behind the session it shows, in bytes of
/// output queued for it and not yet written to its socket. Past it, what
/// is queued is dropped and the window is sent a clean re-render instead
/// (`Backlog`). A window on this machine reads as fast as plyd writes and
/// never comes near it; one behind a slow or stalled link would otherwise
/// hold everything its session printed since. 4 MiB is a few seconds of a
/// `cat` over a fast link, and on a slow one the re-render is the
/// quicker way to the current screen anyway.
pub(crate) const BACKLOG_MAX: usize = 4 * 1024 * 1024;

/// What an event costs in a backlog beyond its bytes of output: the
/// event itself, so a flood of small ones is bounded too.
const EVENT_COST: usize = 64;

/// How long one frame may take to go out before the window is dropped:
/// it has taken nothing in that long (a laptop asleep behind a bridge, a
/// window frozen), and the connection, its size counted in the session and
/// its backlog are let go. A window still there finds plyd again on its
/// own, as after any restart, and is sent the screen as it is.
pub(crate) const STALL_MAX: std::time::Duration = std::time::Duration::from_secs(5 * 60);

/// A connection's way out: its socket's write half, and the word that it
/// stalled.
pub(crate) struct Out {
    w: Mutex<tokio::net::unix::OwnedWriteHalf>,
    stalled: tokio::sync::Notify,
    stall_max: std::time::Duration,
}

impl Out {
    fn new(w: tokio::net::unix::OwnedWriteHalf) -> Arc<Self> {
        Arc::new(Self {
            w: Mutex::new(w),
            stalled: tokio::sync::Notify::new(),
            stall_max: STALL_MAX,
        })
    }
}

pub async fn handle_client(stream: UnixStream, mux: Arc<Mutex<Mux>>) -> Result<()> {
    let (mut reader, writer) = stream.into_split();
    let writer = Out::new(writer);

    // 1. Handshake.
    let hello: ClientMsg = read_frame(&mut reader).await?;
    let h = match hello {
        ClientMsg::Hello(h) => h,
        _ => {
            send(
                &writer,
                &ServerMsg::Error("expected Hello as first message".into()),
            )
            .await?;
            return Ok(());
        }
    };
    let adopted_from = mux.lock().await.image().adopted_from;
    match hello_verdict(&h, adopted_from.as_deref()) {
        Verdict::Serve => {
            send(
                &writer,
                &ServerMsg::Hello(Hello {
                    version: env!("CARGO_PKG_VERSION").into(),
                    protocol_version: PROTOCOL_VERSION,
                }),
            )
            .await?;
        }
        Verdict::StepAside => {
            let _ = send(
                &writer,
                &ServerMsg::VersionMismatch {
                    daemon: env!("CARGO_PKG_VERSION").into(),
                    client: h.version.clone(),
                },
            )
            .await;
            step_aside(&mux, &h.version).await;
            return Ok(());
        }
        Verdict::OtherProtocol => {
            // If a newer plyd is on disk, that is almost certainly what
            // this client was built with: swap onto it, and say
            // `VersionMismatch` (its variant index is older than any
            // protocol that can reach here) so the client retries.
            // Otherwise refuse, as always.
            let image = mux.lock().await.image();
            if let Some(path) = tokio::task::spawn_blocking(move || image.upgrade_available())
                .await
                .ok()
                .flatten()
            {
                let _ = send(
                    &writer,
                    &ServerMsg::VersionMismatch {
                        daemon: env!("CARGO_PKG_VERSION").into(),
                        client: h.version,
                    },
                )
                .await;
                drop(writer);
                let _ = crate::mux::hot_swap(&mux, &path).await;
                return Ok(());
            }
            send(
                &writer,
                // The release at the end: a window can't read our `Hello`,
                // but this tells it which build to follow (`ply-gui`'s
                // `follow::daemon_in_refusal`).
                &ServerMsg::Error(format!(
                    "incompatible protocol: server={} client={} (plyd {})",
                    PROTOCOL_VERSION,
                    h.protocol_version,
                    env!("CARGO_PKG_VERSION")
                )),
            )
            .await?;
            return Ok(());
        }
    }

    let mut session: Option<Arc<Mutex<Session>>> = None;
    let mut output_task: Option<tokio::task::JoinHandle<()>> = None;
    static NEXT_CONN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let conn_id = NEXT_CONN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    // Every `?` below leaves this function early. The session must stop
    // counting this window's size whichever way it ends.
    let mut counted = Counted {
        mux: mux.clone(),
        conn: conn_id,
        session: None,
    };
    // A window (a connection that attaches) hears about marks and desktop
    // notices from then on; a one-shot CLI connection never does.
    let notices = mux.lock().await.notices();
    let mut watching = Watching {
        notices: notices.clone(),
        conn: conn_id,
        task: None,
    };

    loop {
        let read = tokio::select! {
            r = read_frame(&mut reader) => r,
            () = writer.stalled.notified() => {
                tracing::warn!(
                    conn = conn_id,
                    "a window took no output for {} minutes; dropped it (its sessions keep running, and a window still there re-attaches)",
                    writer.stall_max.as_secs() / 60
                );
                break;
            }
        };
        let msg: ClientMsg = match read {
            Ok(m) => m,
            Err(ProtocolError::Closed) => break,
            Err(e) => {
                tracing::warn!(error = ?e, "read frame failed");
                break;
            }
        };

        match msg {
            ClientMsg::Attach {
                session: name,
                cols,
                rows,
            } => {
                let sess = {
                    let mut mux = mux.lock().await;
                    mux.get_or_create(&name, rows, cols)?
                };
                // Leaving another session: stop counting our size there.
                if let Some(prev) = session.take()
                    && !Arc::ptr_eq(&prev, &sess)
                {
                    let storage = mux.lock().await.storage();
                    crate::mux::detach_client(&prev, &storage, conn_id).await;
                }

                // From here the session counts our size, so from here it
                // must be dropped if the window dies before `Attached` is out.
                counted.session = Some(sess.clone());

                // Sync window geometry, snapshot replays, subscribe — under
                // the same lock so we don't miss any events between subscribe
                // and the first forwarded event.
                let (snapshot, replays, rx) = {
                    let mut s = sess.lock().await;
                    s.touch();
                    let size_changed = s.set_client_size(conn_id, cols, rows);
                    // A fresh client starts where the session last was.
                    let default = s.focused();
                    s.client_focus.entry(conn_id).or_insert(default);
                    s.apply_layout().await;
                    let rx = s.events_tx.subscribe();
                    let snap = s.snapshot_for(conn_id);
                    if size_changed {
                        // Other clients on this session must re-lay out too.
                        let _ = s.events_tx.send(SessionEvent::Layout);
                    }
                    let replays = s.screen_dumps();
                    (snap, replays, rx)
                };

                send(
                    &writer,
                    &ServerMsg::Attached {
                        session: name.clone(),
                        layout: snapshot,
                    },
                )
                .await?;
                let floor = send_replays(&writer, replays).await?;

                if let Some(t) = output_task.take() {
                    t.abort();
                }
                let writer_clone = writer.clone();
                output_task = Some(tokio::spawn(pump_events(
                    rx,
                    writer_clone,
                    sess.clone(),
                    conn_id,
                    floor,
                )));

                if watching.task.is_none() {
                    notices.window_attached(conn_id);
                    watching.task = Some(tokio::spawn(pump_notices(
                        notices.subscribe(),
                        writer.clone(),
                        notices.clone(),
                        conn_id,
                    )));
                }
                // What this window shows now has been seen, if it has
                // the focus (it says so after every attach, too).
                sess.lock().await.clear_seen(&notices);

                session = Some(sess);
            }

            ClientMsg::WindowFocus { focused } => {
                notices.set_focus(conn_id, focused);
                if focused && let Some(s) = &session {
                    s.lock().await.clear_seen(&notices);
                }
            }

            ClientMsg::SendInput { pane, bytes } => {
                if let Some(s) = &session {
                    let mut s = s.lock().await;
                    s.touch();
                    // Synchronized input fans out to every pane of the window.
                    for target in s.input_targets(pane) {
                        if let Some(p) = s.panes.get(&target)
                            && let Err(e) = p.write_input(&bytes).await
                        {
                            tracing::warn!(error = %e, "pty write failed");
                        }
                    }
                }
            }

            ClientMsg::SendReport { pane, bytes } => {
                if let Some(s) = &session {
                    let s = s.lock().await;
                    // This pane only, whatever the tab's sync says.
                    if let Some(p) = s.panes.get(&pane)
                        && let Err(e) = p.write_input(&bytes).await
                    {
                        tracing::warn!(error = %e, "pty write failed");
                    }
                }
            }

            // The window's peek shows this pane now (or closed): while
            // the window has the focus, the pane has been looked at.
            ClientMsg::Peek { pane } => {
                notices.set_peek(conn_id, pane);
                if let Some(s) = &session {
                    s.lock().await.clear_seen(&notices);
                }
            }

            ClientMsg::ResizeWindow { cols, rows } => {
                if let Some(s) = &session {
                    let storage = mux.lock().await.storage();
                    crate::mux::resize_window(s, &storage, conn_id, cols, rows).await?;
                }
            }

            ClientMsg::SplitPane {
                from,
                dir,
                cmd,
                env,
            } => {
                if let Some(s) = &session
                    && let Err(e) =
                        crate::mux::split_pane(&mux, s, from, dir, cmd, env, conn_id).await
                {
                    send(&writer, &ServerMsg::Error(format!("split failed: {e}"))).await?;
                }
            }

            ClientMsg::SendInputTo {
                session: name,
                pane,
                bytes,
            } => {
                let target = mux
                    .lock()
                    .await
                    .snapshot_handles()
                    .into_iter()
                    .find(|(n, _)| *n == name)
                    .map(|(_, s)| s);
                let reply = match target {
                    None => ServerMsg::Error(format!("no such session: {name}")),
                    Some(s) => {
                        let s = s.lock().await;
                        let pid = pane.unwrap_or(s.focused());
                        match s.panes.get(&pid) {
                            None => ServerMsg::Error(format!("no such pane: {pid}")),
                            Some(p) => match p.write_input(&bytes).await {
                                Ok(()) => ServerMsg::Ack,
                                Err(e) => ServerMsg::Error(format!("pty write failed: {e}")),
                            },
                        }
                    }
                };
                send(&writer, &reply).await?;
            }

            ClientMsg::SplitPaneIn {
                session: name,
                from,
                dir,
                cmd,
                env,
            } => {
                let target = mux
                    .lock()
                    .await
                    .snapshot_handles()
                    .into_iter()
                    .find(|(n, _)| *n == name)
                    .map(|(_, s)| s);
                let reply = match target {
                    None => ServerMsg::Error(format!("no such session: {name}")),
                    Some(s) => {
                        let from = match from {
                            Some(p) => p,
                            None => s.lock().await.focused(),
                        };
                        let r =
                            crate::mux::split_pane(&mux, &s, from, dir, Some(cmd), env, conn_id)
                                .await;
                        // This connection isn't attached: don't leave a
                        // focus entry behind for it.
                        s.lock().await.client_focus.remove(&conn_id);
                        match r {
                            Ok(_) => ServerMsg::Ack,
                            Err(e) => ServerMsg::Error(format!("split failed: {e}")),
                        }
                    }
                };
                send(&writer, &reply).await?;
            }

            ClientMsg::NewWindow => {
                if let Some(s) = &session
                    && let Err(e) = crate::mux::new_window(&mux, s, conn_id).await
                {
                    send(
                        &writer,
                        &ServerMsg::Error(format!("new window failed: {e}")),
                    )
                    .await?;
                }
            }
            ClientMsg::CloseWindow { index } => {
                if let Some(s) = &session
                    && let Err(e) = crate::mux::close_window(&mux, s, index, conn_id).await
                {
                    send(
                        &writer,
                        &ServerMsg::Error(format!("close window failed: {e}")),
                    )
                    .await?;
                }
            }
            ClientMsg::FocusWindow { index } => {
                if let Some(s) = &session {
                    let storage = mux.lock().await.storage();
                    if let Err(e) = crate::mux::focus_window(s, &storage, index, conn_id).await {
                        send(&writer, &ServerMsg::Error(e.to_string())).await?;
                    }
                }
            }
            ClientMsg::CycleWindow { delta } => {
                if let Some(s) = &session {
                    let storage = mux.lock().await.storage();
                    crate::mux::cycle_window(s, &storage, delta, conn_id).await?;
                }
            }
            ClientMsg::RenameWindow { index, name } => {
                if let Some(s) = &session {
                    let storage = mux.lock().await.storage();
                    if let Err(e) =
                        crate::mux::rename_window(s, &storage, index, name, conn_id).await
                    {
                        send(&writer, &ServerMsg::Error(e.to_string())).await?;
                    }
                }
            }
            ClientMsg::MoveWindow { index, delta } => {
                if let Some(s) = &session {
                    let storage = mux.lock().await.storage();
                    crate::mux::move_window(s, &storage, index, delta, conn_id).await?;
                }
            }
            ClientMsg::ToggleZoom { pane } => {
                if let Some(s) = &session {
                    let storage = mux.lock().await.storage();
                    if let Err(e) = crate::mux::toggle_zoom(s, &storage, pane, conn_id).await {
                        send(&writer, &ServerMsg::Error(e.to_string())).await?;
                    }
                }
            }
            ClientMsg::ToggleSync => {
                if let Some(s) = &session {
                    let storage = mux.lock().await.storage();
                    crate::mux::toggle_sync(s, &storage, conn_id).await?;
                }
            }
            ClientMsg::MovePaneTo {
                pane,
                session: target,
                window,
            } => {
                if let Some(s) = &session
                    && let Err(e) = crate::mux::move_pane_to(&mux, s, pane, &target, window).await
                {
                    send(&writer, &ServerMsg::Error(format!("move pane: {e}"))).await?;
                }
            }

            ClientMsg::BreakPane { pane } => {
                if let Some(s) = &session {
                    let storage = mux.lock().await.storage();
                    if let Err(e) = crate::mux::break_pane(s, &storage, pane, conn_id).await {
                        send(&writer, &ServerMsg::Error(e.to_string())).await?;
                    }
                }
            }

            ClientMsg::SwapPane { pane, dir } => {
                if let Some(s) = &session {
                    let storage = mux.lock().await.storage();
                    if let Err(e) = crate::mux::swap_pane(s, &storage, pane, dir, conn_id).await {
                        send(&writer, &ServerMsg::Error(e.to_string())).await?;
                    }
                }
            }

            ClientMsg::ToggleFloating => {
                if let Some(s) = &session {
                    let storage = mux.lock().await.storage();
                    crate::mux::toggle_floating(s, &storage, conn_id).await?;
                }
            }
            ClientMsg::FloatPane { pane } => {
                if let Some(s) = &session {
                    let storage = mux.lock().await.storage();
                    if let Err(e) = crate::mux::float_pane(s, &storage, pane, conn_id).await {
                        send(&writer, &ServerMsg::Error(e.to_string())).await?;
                    }
                }
            }
            ClientMsg::NewFloatingPane => {
                if let Some(s) = &session
                    && let Err(e) = crate::mux::new_floating_pane(&mux, s, conn_id).await
                {
                    send(
                        &writer,
                        &ServerMsg::Error(format!("new floating pane failed: {e}")),
                    )
                    .await?;
                }
            }
            ClientMsg::MoveFloat { pane, dx, dy } => {
                if let Some(s) = &session {
                    let storage = mux.lock().await.storage();
                    if let Err(e) = crate::mux::move_float(s, &storage, pane, dx, dy, 0, 0).await {
                        send(&writer, &ServerMsg::Error(e.to_string())).await?;
                    }
                }
            }
            ClientMsg::ResizeFloat { pane, dw, dh } => {
                if let Some(s) = &session {
                    let storage = mux.lock().await.storage();
                    if let Err(e) = crate::mux::move_float(s, &storage, pane, 0, 0, dw, dh).await {
                        send(&writer, &ServerMsg::Error(e.to_string())).await?;
                    }
                }
            }

            ClientMsg::ApplyLayout { preset } => {
                if let Some(s) = &session {
                    let storage = mux.lock().await.storage();
                    crate::mux::apply_layout_preset(s, &storage, preset, conn_id).await?;
                }
            }
            ClientMsg::PromotePane { pane } => {
                if let Some(s) = &session {
                    let storage = mux.lock().await.storage();
                    if let Err(e) = crate::mux::promote_pane(s, &storage, pane, conn_id).await {
                        send(&writer, &ServerMsg::Error(e.to_string())).await?;
                    }
                }
            }
            ClientMsg::IncMasters { delta } => {
                if let Some(s) = &session {
                    let storage = mux.lock().await.storage();
                    if let Err(e) = crate::mux::inc_masters(s, &storage, delta, conn_id).await {
                        send(&writer, &ServerMsg::Error(e.to_string())).await?;
                    }
                }
            }

            ClientMsg::StackPane { pane } => {
                if let Some(s) = &session {
                    let storage = mux.lock().await.storage();
                    if let Err(e) = crate::mux::stack_pane(s, &storage, pane, conn_id).await {
                        send(&writer, &ServerMsg::Error(e.to_string())).await?;
                    }
                }
            }
            ClientMsg::NewStackedPane => {
                if let Some(s) = &session
                    && let Err(e) = crate::mux::new_stacked_pane(&mux, s, conn_id).await
                {
                    send(&writer, &ServerMsg::Error(e.to_string())).await?;
                }
            }
            ClientMsg::StackCycle { delta } => {
                if let Some(s) = &session {
                    let storage = mux.lock().await.storage();
                    if let Err(e) = crate::mux::stack_cycle(s, &storage, delta, conn_id).await {
                        send(&writer, &ServerMsg::Error(e.to_string())).await?;
                    }
                }
            }

            ClientMsg::ClosePane { pane } => {
                if let Some(s) = &session {
                    let storage = mux.lock().await.storage();
                    crate::mux::close_pane(s, &storage, pane).await?;
                }
            }

            ClientMsg::FocusPane { pane } => {
                if let Some(s) = &session {
                    crate::mux::focus_pane(s, pane, conn_id).await?;
                }
            }

            ClientMsg::FocusMove(dir) => {
                if let Some(s) = &session {
                    crate::mux::focus_move(s, dir, conn_id).await?;
                }
            }

            ClientMsg::ResizeSplit { pane, dir, delta } => {
                if let Some(s) = &session {
                    let storage = mux.lock().await.storage();
                    crate::mux::resize_split(s, &storage, pane, dir, delta).await?;
                }
            }

            ClientMsg::RunIn {
                session: name,
                create,
                place,
                cwd,
                title,
                cmd,
                env,
            } => {
                let spec = crate::mux::RunSpec {
                    session: name.clone(),
                    create,
                    place,
                    cwd: cwd.map(std::path::PathBuf::from),
                    title,
                    cmd,
                    env,
                };
                let reply = match crate::mux::run_in(&mux, spec).await {
                    Ok((pane, window, clients)) => ServerMsg::Spawned {
                        session: name,
                        pane,
                        window: window as u32,
                        clients: clients as u32,
                    },
                    Err(e) => ServerMsg::Error(format!("run: {e}")),
                };
                send(&writer, &reply).await?;
            }

            ClientMsg::ClosePaneById {
                pane,
                session: in_session,
                name,
            } => {
                let reply = match crate::mux::close_pane_by_id(
                    &mux,
                    pane,
                    in_session.as_deref(),
                    name.as_deref(),
                )
                .await
                {
                    Ok(()) => ServerMsg::Ack,
                    Err(e) => ServerMsg::Error(e.to_string()),
                };
                send(&writer, &reply).await?;
            }

            ClientMsg::FocusPaneById {
                pane,
                session: in_session,
                name,
            } => {
                let reply = match crate::mux::focus_pane_by_id(
                    &mux,
                    pane,
                    in_session.as_deref(),
                    name.as_deref(),
                )
                .await
                {
                    Ok((session, window, clients)) => ServerMsg::Spawned {
                        session,
                        pane,
                        window: window as u32,
                        clients: clients as u32,
                    },
                    Err(e) => ServerMsg::Error(e.to_string()),
                };
                send(&writer, &reply).await?;
            }

            ClientMsg::InspectPane {
                pane,
                session: in_session,
            } => {
                let reply = match crate::mux::inspect_pane(&mux, pane, in_session.as_deref()).await
                {
                    Ok(r) => ServerMsg::PaneState(r),
                    Err(e) => ServerMsg::Error(e.to_string()),
                };
                send(&writer, &reply).await?;
            }

            ClientMsg::ReplicaState {
                req,
                pane: _,
                lines,
            } => {
                crate::mux::replica_answered(req, lines);
            }

            ClientMsg::Store(op) => {
                let storage = mux.lock().await.storage();
                // Off the runtime: an export takes a moment, and `unlock`
                // may sit on a keychain dialog until the user answers it.
                let reply = tokio::task::spawn_blocking(move || store_op(&storage, op))
                    .await
                    .unwrap_or_else(|e| Err(anyhow::anyhow!("store: {e}")));
                // Sessions a locked hot-swap adopted without their layout
                // get it back the moment the state can be read.
                let restored = crate::mux::relayout_pending(&mux).await;
                let reply = match reply {
                    Ok(ply_protocol::StoreReply::Done(line)) if restored > 0 => {
                        ServerMsg::Store(ply_protocol::StoreReply::Done(format!(
                            "{line}; put the saved layout back on {restored} session(s)"
                        )))
                    }
                    Ok(r) => ServerMsg::Store(r),
                    Err(e) => ServerMsg::Error(format!("{e:#}")),
                };
                send(&writer, &reply).await?;
            }

            ClientMsg::StopDaemon { force } => {
                let live = crate::mux::live_panes(&mux).await;
                if !force && !live.is_empty() {
                    let list: Vec<String> = live
                        .iter()
                        .map(|(s, n)| format!("{s} ({n} pane{})", if *n == 1 { "" } else { "s" }))
                        .collect();
                    send(
                        &writer,
                        &ServerMsg::Error(format!(
                            "running shells would end: {}; --force to stop anyway",
                            list.join(", ")
                        )),
                    )
                    .await?;
                } else {
                    tracing::info!(force, "plyd: asked to stop");
                    send(&writer, &ServerMsg::Ack).await?;
                    // The same clean exit as SIGTERM: the accept loop
                    // saves every session and removes the socket.
                    unsafe { libc::kill(libc::getpid(), libc::SIGTERM) };
                }
            }

            ClientMsg::QueryHistory { kind, query, limit } => {
                let items = query_history(&mux, kind, query, limit).await;
                send(&writer, &ServerMsg::History { kind, items }).await?;
            }

            ClientMsg::ClearHistory => match crate::mux::clear_history(&mux).await {
                Ok(()) => send(&writer, &ServerMsg::Ack).await?,
                Err(e) => {
                    send(&writer, &ServerMsg::Error(format!("clear history: {e}"))).await?;
                }
            },

            ClientMsg::ListSessions => {
                // Snapshot live sessions (we'll pull pane lists below) and
                // the on-disk set in parallel so we don't hold the mux lock
                // longer than needed.
                let (live, storage) = {
                    let m = mux.lock().await;
                    (m.snapshot_handles(), m.storage())
                };
                let saved = storage.list_session_names().unwrap_or_default();
                let mut infos: std::collections::BTreeMap<String, SessionInfo> =
                    std::collections::BTreeMap::new();
                for (name, sess) in &live {
                    let s = sess.lock().await;
                    infos.insert(name.clone(), live_session_info(name, &s, &notices));
                }
                // A session nobody is attached to still has a layout on
                // disk, and it is the same layout it will come back with.
                // Reporting it as zero panes and no tabs made the picker
                // say "(0 panes)" and show no tab rows for every session
                // but the live one — which reads as "the tabs are gone"
                // right up until you attach and they all reappear.
                for name in saved {
                    if infos.contains_key(&name) {
                        continue;
                    }
                    let info = match storage.load_layout(&name) {
                        Ok(Some(snap)) => saved_session_info(&name, &snap),
                        _ => SessionInfo {
                            name: name.clone(),
                            pane_count: 0,
                            attached: false,
                            panes: Vec::new(),
                            windows: Vec::new(),
                            clients: 0,
                            last_used: 0,
                            cols: 0,
                            rows: 0,
                            focused_at: 0,
                        },
                    };
                    infos.insert(name, info);
                }
                let list: Vec<SessionInfo> = infos.into_values().collect();
                send(&writer, &ServerMsg::Sessions(list)).await?;
            }

            ClientMsg::RenameSession { old, new } => {
                let result = {
                    let mut m = mux.lock().await;
                    m.rename(&old, &new).await
                };
                match result {
                    Ok(true) => {
                        send(&writer, &ServerMsg::SessionRenamed { old, new }).await?;
                    }
                    Ok(false) => {
                        send(&writer, &ServerMsg::Error("rename: nothing to do".into())).await?;
                    }
                    Err(e) => {
                        send(&writer, &ServerMsg::Error(format!("rename: {e}"))).await?;
                    }
                }
            }

            ClientMsg::RenamePane { pane, name } => {
                if let Some(s) = &session {
                    let storage = mux.lock().await.storage();
                    let (snap, sess_name) = {
                        let mut sess = s.lock().await;
                        sess.label_pane(pane, &name);
                        (
                            (!sess.layout_pending).then(|| sess.snapshot()),
                            sess.name.clone(),
                        )
                    };
                    // Persist immediately so a daemon kill within the
                    // periodic-flush window doesn't drop the user's label.
                    if let Some(snap) = snap
                        && let Err(e) = storage.save_layout(&sess_name, &snap)
                    {
                        tracing::warn!(error = ?e, "save pane rename");
                    }
                    let _ = s.lock().await.events_tx.send(SessionEvent::Layout);
                }
            }

            ClientMsg::DeleteSession { name } => {
                let result = {
                    let mut m = mux.lock().await;
                    m.delete(&name).await
                };
                match result {
                    Ok(true) => {
                        send(&writer, &ServerMsg::SessionDeleted { name }).await?;
                    }
                    Ok(false) => {
                        send(
                            &writer,
                            &ServerMsg::Error(format!("delete: no session named {name:?}")),
                        )
                        .await?;
                    }
                    Err(e) => {
                        send(&writer, &ServerMsg::Error(format!("delete: {e}"))).await?;
                    }
                }
            }

            ClientMsg::ClearAllSessions => {
                // Snapshot the attached client's session name so we can
                // hand them a fresh replacement under the same name —
                // without that, the GUI would be stranded after every
                // session it knew about disappeared.
                let attached_name = match &session {
                    Some(s) => Some(s.lock().await.name.clone()),
                    None => None,
                };
                let (cols, rows) = match &session {
                    Some(s) => {
                        let s = s.lock().await;
                        (s.cols, s.rows)
                    }
                    None => (80, 24),
                };
                let cleared = {
                    let mut m = mux.lock().await;
                    m.clear_all().await
                };
                match cleared {
                    Ok(_names) => {
                        // Build a fresh session for the still-attached
                        // client so it has somewhere to land.
                        let keep_name = attached_name.clone().unwrap_or_else(|| "default".into());
                        let sess = {
                            let mut m = mux.lock().await;
                            m.get_or_create(&keep_name, rows, cols)?
                        };
                        let (snap, replays, rx) = {
                            let mut s = sess.lock().await;
                            s.cols = cols;
                            s.rows = rows;
                            s.apply_layout().await;
                            let rx = s.events_tx.subscribe();
                            let snap = s.snapshot();
                            let replays = s.screen_dumps();
                            (snap, replays, rx)
                        };
                        send(
                            &writer,
                            &ServerMsg::SessionsCleared {
                                kept: keep_name.clone(),
                            },
                        )
                        .await?;
                        send(
                            &writer,
                            &ServerMsg::Attached {
                                session: keep_name,
                                layout: snap,
                            },
                        )
                        .await?;
                        let floor = send_replays(&writer, replays).await?;
                        if let Some(t) = output_task.take() {
                            t.abort();
                        }
                        let writer_clone = writer.clone();
                        output_task = Some(tokio::spawn(pump_events(
                            rx,
                            writer_clone,
                            sess.clone(),
                            conn_id,
                            floor,
                        )));
                        session = Some(sess);
                    }
                    Err(e) => {
                        send(&writer, &ServerMsg::Error(format!("clear: {e}"))).await?;
                    }
                }
            }

            // A tab of any session, attached to or not, running or saved
            // (the sidebar acts on the highlighted row). Unlike the
            // attached-session forms these always answer, so the sender
            // can tell a refusal from success.
            ClientMsg::RenameWindowIn {
                session: name,
                index,
                name: tab,
            } => {
                let reply = match crate::mux::rename_window_in(&mux, &name, index, tab).await {
                    Ok(()) => ServerMsg::Ack,
                    Err(e) => ServerMsg::Error(e.to_string()),
                };
                send(&writer, &reply).await?;
            }
            ClientMsg::CloseWindowIn {
                session: name,
                index,
            } => {
                let reply = match crate::mux::close_window_in(&mux, &name, index, conn_id).await {
                    Ok(()) => ServerMsg::Ack,
                    Err(e) => ServerMsg::Error(e.to_string()),
                };
                send(&writer, &reply).await?;
            }

            ClientMsg::Detach => break,

            ClientMsg::Hello(_) => {
                send(&writer, &ServerMsg::Error("unexpected Hello".into())).await?;
            }

            ClientMsg::UpgradeDaemon => {
                let image = mux.lock().await.image();
                let available = tokio::task::spawn_blocking(move || image.upgrade_available())
                    .await
                    .ok()
                    .flatten();
                match available {
                    None => {
                        send(&writer, &ServerMsg::Error("plyd is already current".into())).await?;
                    }
                    Some(path) => {
                        send(&writer, &ServerMsg::Ack).await?;
                        // On success this never returns: the process is the
                        // new build, and this connection ends with the old one.
                        let Err(e) = crate::mux::hot_swap(&mux, &path).await;
                        send(&writer, &ServerMsg::Error(format!("upgrade failed: {e:#}"))).await?;
                    }
                }
            }
        }
    }

    if let Some(t) = output_task.take() {
        t.abort();
    }
    if let Some(s) = session.take() {
        let storage = mux.lock().await.storage();
        crate::mux::detach_client(&s, &storage, conn_id).await;
    }
    counted.session = None;
    Ok(())
}

/// The session a connection's window size is counted in. Dropped with
/// the connection's handler however that ends (an error return, a
/// cancelled task), it takes the size out again. Without it a window that
/// died while attaching stayed counted for the daemon's whole life, and a
/// session shared with a small dead window stayed that small (`ply ls`:
/// "2 clients" with one window open).
struct Counted {
    mux: Arc<Mutex<Mux>>,
    conn: u64,
    session: Option<Arc<Mutex<Session>>>,
}

impl Drop for Counted {
    fn drop(&mut self) {
        let Some(session) = self.session.take() else {
            return;
        };
        let Ok(rt) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let (mux, conn) = (self.mux.clone(), self.conn);
        rt.spawn(async move {
            let storage = mux.lock().await.storage();
            crate::mux::detach_client(&session, &storage, conn).await;
        });
    }
}

/// A window's place in the notices (`crate::notices`): its forwarding
/// task, and its entry in the focus table. Dropped with the connection,
/// however that ends, so a closed window is never chosen for a desktop
/// notice nor counted as looking at anything.
struct Watching {
    notices: Arc<crate::notices::Notices>,
    conn: u64,
    task: Option<tokio::task::JoinHandle<()>>,
}

impl Drop for Watching {
    fn drop(&mut self) {
        if let Some(t) = self.task.take() {
            t.abort();
            self.notices.window_gone(self.conn);
        }
    }
}

/// Forward marks (to every window) and desktop notices (to this one when
/// it was chosen) until the connection goes. Starts with the marks as
/// they are, so a window that attaches sees what happened before it.
async fn pump_notices(
    mut rx: broadcast::Receiver<crate::notices::Push>,
    writer: Arc<Out>,
    notices: Arc<crate::notices::Notices>,
    conn_id: u64,
) {
    use crate::notices::Push;
    // A window starts with none; it hears of an empty set only when one
    // it was told of clears.
    let now = notices.marks();
    if !now.is_empty() && send(&writer, &ServerMsg::Marks(now)).await.is_err() {
        return;
    }
    loop {
        let msg = match rx.recv().await {
            // Lagged: some change was missed; the set as it is now covers
            // it. A desktop notice missed that way is not resent.
            Ok(Push::Marks) | Err(broadcast::error::RecvError::Lagged(_)) => {
                ServerMsg::Marks(notices.marks())
            }
            Ok(Push::Desktop { to, notice }) if to == conn_id => ServerMsg::Notice(notice),
            Ok(Push::Desktop { .. }) => continue,
            Err(broadcast::error::RecvError::Closed) => return,
        };
        if send(&writer, &msg).await.is_err() {
            return;
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Verdict {
    Serve,
    /// Same protocol, another release: swap onto the installed plyd, or
    /// make way for the client's (`step_aside`).
    StepAside,
    OtherProtocol,
}

/// What to do with a client's `Hello`. One exception to "another release
/// steps aside": the release this image was hot-swapped from. Its windows
/// were attached a moment ago, lost the connection to the exec, and are
/// reconnecting (the installer relaunches them on the new build right
/// after). Stepping aside for them would end every shell the swap just
/// kept alive — the protocol matches, so serve them.
fn hello_verdict(h: &Hello, adopted_from: Option<&str>) -> Verdict {
    if h.protocol_version != PROTOCOL_VERSION {
        Verdict::OtherProtocol
    } else if h.version == env!("CARGO_PKG_VERSION") || adopted_from == Some(h.version.as_str()) {
        Verdict::Serve
    } else {
        Verdict::StepAside
    }
}

/// A client from another release said hello. If a different plyd has
/// been installed since this one started, become it — every shell keeps
/// running and the client reconnects to the new code. Otherwise (nothing
/// installed: a `cargo run` client from another checkout) step aside the
/// old way: persist and exit, so the client can start its own plyd and
/// sessions come back from redb with fresh shells.
///
/// Returns only when another connection's swap is already under way:
/// that exec replaces this process anyway, and exiting now would end
/// every shell it is about to carry across. The client retries.
async fn step_aside(mux: &Arc<Mutex<Mux>>, client: &str) {
    let image = mux.lock().await.image();
    if let Some(path) = tokio::task::spawn_blocking(move || image.upgrade_available())
        .await
        .ok()
        .flatten()
    {
        tracing::info!(
            daemon = env!("CARGO_PKG_VERSION"),
            %client,
            ?path,
            "version mismatch; hot-swapping onto the installed plyd"
        );
        // Returns only if the swap didn't happen. Refused: the client
        // still needs a plyd of its own version, so fall through to the
        // cold path. Already under way: stay out of its way.
        let Err(e) = crate::mux::hot_swap(mux, &path).await;
        if e.is::<crate::mux::SwapInProgress>() {
            return;
        }
    }
    tracing::info!(
        daemon = env!("CARGO_PKG_VERSION"),
        %client,
        "version mismatch; exiting so the client can restart plyd"
    );
    crate::mux::STOPPING.store(true, std::sync::atomic::Ordering::Release);
    mux.lock().await.persist_all().await;
    std::process::exit(0);
}

/// One window's queue of its session's events, bounded in bytes
/// ([`BACKLOG_MAX`]). The session's broadcast is drained into it as fast
/// as events come, and the window's socket is written from it as fast as
/// the window takes them; only the difference is held, and never more
/// than the bound. Past it, everything a clean re-render covers (output,
/// resizes, layouts, adopted panes) is dropped and the window is resynced
/// from the daemon's screens instead; what a re-render does not say (a
/// pane exited, the session ended, a raise, an inspect) is kept.
#[derive(Default)]
struct Backlog {
    queue: std::collections::VecDeque<SessionEvent>,
    /// What `queue` costs: its output bytes plus [`EVENT_COST`] each.
    bytes: usize,
    /// Something was dropped: the next thing sent is a fresh layout and
    /// every pane's screen.
    resync: bool,
    /// Bytes dropped since the last resync, for the log.
    dropped: usize,
    /// The session's broadcast is gone: send what is queued, then stop.
    closed: bool,
    /// The bound; [`BACKLOG_MAX`] but in tests.
    max: usize,
}

/// What a writer does next.
enum Next {
    Event(SessionEvent),
    /// Send a clean re-render; this many bytes were dropped for it.
    Resync(usize),
    Wait,
    Closed,
}

fn cost(ev: &SessionEvent) -> usize {
    EVENT_COST
        + match ev {
            SessionEvent::Output { bytes, .. } => bytes.len(),
            _ => 0,
        }
}

/// What a clean re-render (a fresh layout, then every pane's screen at
/// its size) makes unnecessary to send.
fn covered_by_resync(ev: &SessionEvent) -> bool {
    matches!(
        ev,
        SessionEvent::Output { .. }
            | SessionEvent::Resized { .. }
            | SessionEvent::Layout
            | SessionEvent::PaneAdopted(_)
    )
}

impl Backlog {
    fn new(max: usize) -> Self {
        Self {
            max,
            ..Self::default()
        }
    }

    fn push(&mut self, ev: SessionEvent) {
        // The supervisor turns these into marks and desktop notices, which
        // reach windows through `pump_notices`: nothing to queue.
        if matches!(ev, SessionEvent::Notice { .. }) {
            return;
        }
        self.bytes += cost(&ev);
        self.queue.push_back(ev);
        if self.bytes > self.max {
            self.fall_behind();
        }
    }

    /// Too far behind (or the broadcast itself skipped events): drop what
    /// a resync covers, and resync.
    fn fall_behind(&mut self) {
        let before = self.bytes;
        self.queue.retain(|e| !covered_by_resync(e));
        self.bytes = self.queue.iter().map(cost).sum();
        if self.bytes > self.max {
            // Only what a resync can't say, and still too much: a
            // pathological flood of exits. The bound holds regardless.
            self.queue.clear();
            self.bytes = 0;
        }
        self.dropped += before - self.bytes;
        self.resync = true;
    }

    fn next(&mut self) -> Next {
        if std::mem::take(&mut self.resync) {
            return Next::Resync(std::mem::take(&mut self.dropped));
        }
        match self.queue.pop_front() {
            Some(ev) => {
                self.bytes -= cost(&ev);
                Next::Event(ev)
            }
            None if self.closed => Next::Closed,
            None => Next::Wait,
        }
    }
}

/// Forward a session's events to one client. `floor` is, per pane, the
/// sequence of the last dump this client was sent; events at or below it
/// are already on the client's screen and are dropped, not forwarded.
///
/// Two halves in one task: one drains the session's broadcast into this
/// window's [`Backlog`], the other writes the backlog to the socket. A
/// window that stops reading stalls only the writer; the drain goes on,
/// and the backlog, not the broadcast, is what falls behind — within its
/// bound, then resynced. (Before, the writer read the broadcast itself:
/// a stuck window held its session's whole broadcast, 1,024 events of up
/// to 256 KiB, about 256 MiB.)
async fn pump_events(
    rx: broadcast::Receiver<SessionEvent>,
    writer: Arc<Out>,
    session: Arc<Mutex<Session>>,
    conn_id: u64,
    floor: HashMap<PaneId, u64>,
) {
    pump_events_within(rx, writer, session, conn_id, floor, BACKLOG_MAX).await
}

async fn pump_events_within(
    mut rx: broadcast::Receiver<SessionEvent>,
    writer: Arc<Out>,
    session: Arc<Mutex<Session>>,
    conn_id: u64,
    mut floor: HashMap<PaneId, u64>,
    max: usize,
) {
    let backlog = std::sync::Mutex::new(Backlog::new(max));
    let lock = || backlog.lock().unwrap_or_else(|p| p.into_inner());
    let ready = tokio::sync::Notify::new();
    let drain = async {
        loop {
            let got = rx.recv().await;
            {
                let mut b = lock();
                match got {
                    Ok(ev) => b.push(ev),
                    // The broadcast itself overran this window's place in
                    // it (the drain starved): the same as falling behind.
                    Err(broadcast::error::RecvError::Lagged(skipped)) => {
                        tracing::warn!(conn = conn_id, skipped, "window lagged the session");
                        b.fall_behind();
                    }
                    Err(broadcast::error::RecvError::Closed) => b.closed = true,
                }
            }
            ready.notify_one();
            if lock().closed {
                // The writer sends what is queued, then ends the pump.
                std::future::pending::<()>().await;
            }
        }
    };
    let write = async {
        loop {
            let next = lock().next();
            let sent = match next {
                Next::Wait => {
                    ready.notified().await;
                    continue;
                }
                Next::Closed => return,
                Next::Resync(dropped) => {
                    // The client's parser is out of step with the panes
                    // (possibly mid-escape). Resend a clean render of every
                    // pane rather than let it stay garbled; a layout change
                    // may have been among what was dropped, so a fresh one
                    // first. The dumps carry the sequence they reflect;
                    // whatever is still queued at or below it is applied on
                    // the daemon's screen already and must not land on the
                    // client's a second time.
                    tracing::warn!(
                        conn = conn_id,
                        dropped,
                        "window fell behind; resyncing it from the screens"
                    );
                    let (snap, dumps) = {
                        let s = session.lock().await;
                        (s.snapshot_for(conn_id), s.screen_dumps())
                    };
                    match send(&writer, &ServerMsg::Layout(snap)).await {
                        Ok(()) => send_replays(&writer, dumps).await.map(|f| floor.extend(f)),
                        Err(e) => Err(e),
                    }
                }
                Next::Event(ev) => forward(ev, &writer, &session, conn_id, &mut floor).await,
            };
            if sent.is_err() {
                return;
            }
        }
    };
    tokio::select! {
        () = drain => {}
        () = write => {}
    }
    let _ = writer.w.lock().await.shutdown().await;
}

/// Send one of the session's events to the window, as it applies to this
/// window.
async fn forward(
    ev: SessionEvent,
    writer: &Arc<Out>,
    session: &Arc<Mutex<Session>>,
    conn_id: u64,
    floor: &mut HashMap<PaneId, u64>,
) -> Result<(), ProtocolError> {
    match ev {
        SessionEvent::Output { pane, seq, bytes } => {
            if already_replayed(floor, pane, seq) {
                return Ok(());
            }
            send(writer, &ServerMsg::PaneOutput { pane, bytes }).await
        }
        SessionEvent::Resized {
            pane,
            seq,
            rows,
            cols,
        } => {
            if already_replayed(floor, pane, seq) {
                return Ok(());
            }
            send(writer, &ServerMsg::PaneResized { pane, rows, cols }).await
        }
        SessionEvent::Layout => {
            // The broadcast carries the session default; each client
            // gets the layout from its own point of view instead.
            let snap = {
                let s = session.lock().await;
                // A pane gone from the session (exited, closed, moved
                // away) has no more events here to drop. Ids are never
                // reused, and one that comes back is re-floored by its
                // `PaneAdopted`.
                prune_floor(floor, &s.panes);
                s.snapshot_for(conn_id)
            };
            send(writer, &ServerMsg::Layout(snap)).await
        }
        SessionEvent::PaneAdopted(pane) => {
            // The pane arrives with a screenful of output already on
            // it, so send the same clean re-render an attach would.
            let dump = session.lock().await.panes.get(&pane).and_then(|p| p.dump());
            let f = send_replays(writer, dump.into_iter().collect()).await?;
            floor.extend(f);
            Ok(())
        }
        SessionEvent::PaneExit(pane, status) => {
            send(writer, &ServerMsg::PaneExit { pane, status }).await
        }
        SessionEvent::Raise => send(writer, &ServerMsg::Raise).await,
        SessionEvent::InspectReplica { pane, req } => {
            send(writer, &ServerMsg::InspectReplica { req, pane }).await
        }
        // Never queued (`Backlog::push`).
        SessionEvent::Notice { .. } => Ok(()),
        // Its last shell exited: the window closes on this. The
        // connection stays up; a hang-up would read as a daemon
        // restart, and the window would reconnect to a new session.
        SessionEvent::Ended => {
            let name = session.lock().await.name.clone();
            send(writer, &ServerMsg::SessionDeleted { name }).await
        }
    }
}

/// Write one frame, within the connection's stall bound: a window that
/// has taken nothing for that long is dropped (`Out::stalled` ends its
/// handler), and every task writing to it stops.
async fn send(writer: &Arc<Out>, msg: &ServerMsg) -> Result<(), ProtocolError> {
    let mut w = writer.w.lock().await;
    match tokio::time::timeout(writer.stall_max, write_frame(&mut *w, msg)).await {
        Ok(sent) => sent,
        Err(_) => {
            writer.stalled.notify_one();
            Err(ProtocolError::Io(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "the window took no output",
            )))
        }
    }
}

/// Send each pane's clean re-render: the size first, so the client's
/// replica is the shape the dump was rendered for (a hidden tab's split
/// pane is not the window's size), then the dump. Returns the sequence
/// each dump reflects, for `pump_events` to drop what it already covers.
async fn send_replays(
    writer: &Arc<Out>,
    dumps: Vec<ScreenDump>,
) -> Result<HashMap<PaneId, u64>, ProtocolError> {
    let mut floor = HashMap::with_capacity(dumps.len());
    for d in dumps {
        send(
            writer,
            &ServerMsg::PaneResized {
                pane: d.pane,
                rows: d.rows,
                cols: d.cols,
            },
        )
        .await?;
        send(
            writer,
            &ServerMsg::PaneReplay {
                pane: d.pane,
                bytes: d.bytes,
            },
        )
        .await?;
        floor.insert(d.pane, d.seq);
    }
    Ok(floor)
}

/// Forget the floor of every pane no longer in the session, so a window
/// attached for weeks doesn't keep one entry per pane that ever ran.
fn prune_floor<V>(floor: &mut HashMap<PaneId, u64>, panes: &HashMap<PaneId, V>) {
    floor.retain(|p, _| panes.contains_key(p));
}

/// Whether an event at `seq` is already part of the last dump this client
/// got for `pane`. Sequences are per pane and only ever grow, so the
/// first event past the floor is the first one the dump did not include.
fn already_replayed(floor: &HashMap<PaneId, u64>, pane: PaneId, seq: u64) -> bool {
    floor.get(&pane).is_some_and(|&f| seq <= f)
}

/// Describe a session from its saved layout, for the picker's session →
/// tab → pane tree. Mirrors the shape the live path builds, with two
/// differences that follow from nothing running: `attached` is false, and
/// the pane ids are the *saved* ones. Those ids are remapped when the
/// session is recreated, so acting on one is a no-op (`Session::set_focus`
/// rejects a pane it doesn't own) — the tab index alongside it is what
/// actually gets you there.
fn saved_session_info(name: &str, snap: &ply_protocol::LayoutSnapshot) -> SessionInfo {
    let summaries = |ids: &[PaneId]| -> Vec<ply_protocol::PaneSummary> {
        ids.iter()
            .enumerate()
            .map(|(i, id)| ply_protocol::PaneSummary {
                id: *id,
                title: String::new(),
                index: (i + 1) as u32,
                cwd: snap.cwds.get(id).cloned().unwrap_or_default(),
                process: String::new(),
                idle: false,
                focused: false,
                name: snap.pane_names.get(id).cloned().unwrap_or_default(),
                floating: snap
                    .windows
                    .iter()
                    .any(|w| w.floating.iter().any(|f| f.pane == *id)),
                started: 0,
            })
            .collect()
    };
    let window_panes = crate::mux::window_snapshot_panes;
    let windows: Vec<ply_protocol::WindowSummary> = snap
        .windows
        .iter()
        .enumerate()
        .map(|(wi, w)| ply_protocol::WindowSummary {
            index: wi as u32,
            name: w.name.clone(),
            active: wi == snap.active,
            panes: summaries(&window_panes(w)),
        })
        .collect();
    let mut flat: Vec<PaneId> = snap.windows.iter().flat_map(window_panes).collect();
    flat.sort_by_key(|id| id.0);
    flat.dedup();
    SessionInfo {
        name: name.to_string(),
        pane_count: flat.len() as u32,
        attached: false,
        panes: summaries(&flat),
        windows,
        clients: 0,
        last_used: 0,
        cols: 0,
        rows: 0,
        focused_at: 0,
    }
}

/// Describe a running session: its tabs and panes, and for each pane what
/// it is running and where (`ply ls --json` reads this), and when one of
/// its windows last gained the focus (`notices`: the windows' half).
fn live_session_info(name: &str, s: &Session, notices: &crate::notices::Notices) -> SessionInfo {
    let focused = s.focused();
    let summary = |i: usize, id: PaneId| {
        let (title, status) = match s.panes.get(&id) {
            Some(p) => (
                p.term
                    .lock()
                    .map(|t| t.title().to_string())
                    .unwrap_or_default(),
                Some(p.status()),
            ),
            None => (String::new(), None),
        };
        ply_protocol::PaneSummary {
            id,
            title,
            index: (i + 1) as u32,
            cwd: status
                .as_ref()
                .and_then(|st| st.cwd.as_ref())
                .map(|c| c.to_string_lossy().into_owned())
                .unwrap_or_default(),
            process: status
                .as_ref()
                .map(|st| st.process.clone())
                .unwrap_or_default(),
            idle: status.as_ref().is_some_and(|st| st.idle),
            focused: id == focused,
            name: s.pane_names.get(&id).cloned().unwrap_or_default(),
            floating: s
                .windows
                .iter()
                .any(|w| w.floating.iter().any(|f| f.pane == id)),
            started: status.and_then(|st| st.started).unwrap_or(0),
        }
    };
    let mut leaves: Vec<PaneId> = s.windows.iter().flat_map(|w| w.all_panes()).collect();
    leaves.sort_by_key(|id| id.0);
    let panes: Vec<ply_protocol::PaneSummary> = leaves
        .iter()
        .enumerate()
        .map(|(i, id)| summary(i, *id))
        .collect();
    let windows = s
        .windows
        .iter()
        .enumerate()
        .map(|(wi, w)| ply_protocol::WindowSummary {
            index: wi as u32,
            name: w.name.clone(),
            active: wi == s.active,
            panes: w
                .all_panes()
                .iter()
                .enumerate()
                .map(|(i, id)| summary(i, *id))
                .collect(),
        })
        .collect();
    SessionInfo {
        name: name.to_string(),
        pane_count: panes.len() as u32,
        attached: true,
        panes,
        windows,
        clients: s.client_sizes.len() as u32,
        last_used: s.last_used,
        cols: s.cols,
        rows: s.rows,
        focused_at: s
            .client_sizes
            .keys()
            .map(|c| notices.focused_at(*c))
            .max()
            .unwrap_or(0),
    }
}

/// `ClientMsg::QueryHistory`. What the panes finished since the last tick
/// is flushed first, so the command just run is already in the answer
/// (or, with `[shell] history = false`, dropped).
/// The query itself runs off the runtime: the directory kind stats every
/// candidate it returns.
async fn query_history(
    mux: &Arc<Mutex<Mux>>,
    kind: ply_protocol::HistoryKind,
    query: String,
    limit: u32,
) -> Vec<ply_protocol::HistoryItem> {
    // Off drains too: what ran while it was off must not be written once
    // it's back on.
    crate::mux::flush_history(mux).await;
    if !ply_config::load(&ply_config::default_path()).shell.history {
        return Vec::new();
    }
    let storage = mux.lock().await.storage();
    let limit = limit as usize;
    let started = std::time::Instant::now();
    let items = tokio::task::spawn_blocking(move || match kind {
        ply_protocol::HistoryKind::Commands => storage.query_history(&query, limit),
        ply_protocol::HistoryKind::Dirs => {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            storage.query_dirs(&query, limit, now, |d| std::path::Path::new(d).is_dir())
        }
    })
    .await
    .unwrap_or_else(|e| Err(anyhow::anyhow!("history query: {e}")));
    match items {
        Ok(items) => {
            tracing::debug!(
                ?kind,
                rows = items.len(),
                us = started.elapsed().as_micros() as u64,
                "history query"
            );
            items
        }
        Err(e) => {
            tracing::warn!(error = ?e, "history query failed");
            Vec::new()
        }
    }
}

/// `ClientMsg::Store`, carried out by the daemon: it is the only process
/// that holds the state key.
fn store_op(
    storage: &crate::storage::Storage,
    op: ply_protocol::StoreOp,
) -> anyhow::Result<ply_protocol::StoreReply> {
    use ply_protocol::{StoreOp, StoreReply};
    let path = |p: &str| -> anyhow::Result<std::path::PathBuf> {
        let p = std::path::PathBuf::from(p);
        anyhow::ensure!(p.is_absolute(), "{} isn't an absolute path", p.display());
        Ok(p)
    };
    Ok(match op {
        StoreOp::Status => StoreReply::Status(storage.status()),
        StoreOp::Unlock => StoreReply::Done(storage.unlock()?),
        StoreOp::Seal => StoreReply::Done(storage.seal()?),
        StoreOp::Export {
            path: p,
            passphrase,
        } => StoreReply::Done(storage.export(&path(&p)?, &passphrase.0)?),
        StoreOp::Import {
            path: p,
            passphrase,
            replace,
        } => StoreReply::Done(storage.import(&path(&p)?, &passphrase.0, replace)?),
        StoreOp::Recover { key } => {
            let key = crate::keystore::Key::from_bytes(&key.0)
                .ok_or_else(|| anyhow::anyhow!("that recovery key doesn't open this state"))?;
            StoreReply::Done(storage.recover(key)?)
        }
        StoreOp::Snapshot { path: p } => StoreReply::Done(storage.snapshot(&path(&p)?)?),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A window attached for weeks keeps a replay floor only for the
    /// panes still in its session: each layout prunes the rest. Before,
    /// one entry stayed per pane that ever ran while it was attached.
    #[test]
    fn the_replay_floor_keeps_only_the_sessions_panes() {
        let mut floor: HashMap<PaneId, u64> = (1..=1000).map(|n| (PaneId(n), n)).collect();
        let panes: HashMap<PaneId, ()> = [(PaneId(3), ()), (PaneId(2000), ())].into();
        prune_floor(&mut floor, &panes);
        assert_eq!(floor, HashMap::from([(PaneId(3), 3)]));
        // And what stays still filters as before.
        assert!(already_replayed(&floor, PaneId(3), 3));
        assert!(!already_replayed(&floor, PaneId(3), 4));
    }

    #[test]
    fn a_window_from_before_the_swap_is_served_not_stepped_aside_for() {
        let hello = |version: &str, protocol_version| Hello {
            version: version.into(),
            protocol_version,
        };
        let ours = env!("CARGO_PKG_VERSION");
        assert_eq!(
            hello_verdict(&hello(ours, PROTOCOL_VERSION), None),
            Verdict::Serve
        );
        assert_eq!(
            hello_verdict(&hello("0.0.1", PROTOCOL_VERSION), None),
            Verdict::StepAside
        );
        // Reconnecting after a swap from 0.0.1: served.
        assert_eq!(
            hello_verdict(&hello("0.0.1", PROTOCOL_VERSION), Some("0.0.1")),
            Verdict::Serve
        );
        // Any other release still gets the old rule.
        assert_eq!(
            hello_verdict(&hello("0.0.2", PROTOCOL_VERSION), Some("0.0.1")),
            Verdict::StepAside
        );
        // A protocol it can't speak is never served.
        assert_eq!(
            hello_verdict(&hello("0.0.1", PROTOCOL_VERSION + 1), Some("0.0.1")),
            Verdict::OtherProtocol
        );
    }

    #[test]
    fn events_at_or_below_the_dump_are_dropped_and_later_ones_pass() {
        let a = PaneId(1);
        let b = PaneId(2);
        let floor = HashMap::from([(a, 7)]);
        assert!(already_replayed(&floor, a, 6));
        assert!(already_replayed(&floor, a, 7));
        assert!(!already_replayed(&floor, a, 8));
        // A pane the client never got a dump for has nothing to drop.
        assert!(!already_replayed(&floor, b, 1));
    }

    fn output(seq: u64, n: usize) -> SessionEvent {
        SessionEvent::Output {
            pane: PaneId(1),
            seq,
            bytes: vec![b'x'; n],
        }
    }

    /// A backlog never holds more than its bound. Past it, what a resync
    /// re-renders is dropped and a resync is due; what it doesn't say (a
    /// pane exited, the session ended) is kept, in order, after it.
    #[test]
    fn a_backlog_is_bounded_and_falls_back_to_a_resync() {
        let max = 64 * 1024;
        let mut b = Backlog::new(max);
        b.push(output(1, 1000));
        b.push(SessionEvent::PaneExit(PaneId(2), Some(0)));
        b.push(SessionEvent::Notice {
            pane: PaneId(1),
            what: crate::notices::Happened::Bell,
        });
        assert_eq!(b.queue.len(), 2, "a notice is never queued");
        let mut most = 0;
        for seq in 2..1000 {
            b.push(output(seq, 4096));
            most = most.max(b.bytes);
            assert!(b.bytes <= max, "{} bytes held", b.bytes);
        }
        b.push(SessionEvent::Ended);
        assert!(most > max / 2, "never came near the bound: {most}");
        // Already behind: the resync first, with what it replaced…
        let Next::Resync(dropped) = b.next() else {
            panic!("no resync")
        };
        assert!(dropped > 999 * 4096 - max, "dropped {dropped}");
        // …then what it can't say, in order, and whatever came since.
        assert!(matches!(
            b.next(),
            Next::Event(SessionEvent::PaneExit(p, Some(0))) if p == PaneId(2)
        ));
        let mut rest = Vec::new();
        while let Next::Event(e) = b.next() {
            rest.push(e);
        }
        assert!(matches!(rest.last(), Some(SessionEvent::Ended)), "lost");
        assert_eq!(b.bytes, 0);
        assert!(matches!(b.next(), Next::Wait));
        b.closed = true;
        assert!(matches!(b.next(), Next::Closed));
    }

    /// A window's pump over a socket pair: the session's broadcast in,
    /// the window's end of the socket out, a session with nothing
    /// running (so a resync is its layout alone).
    struct Pumped {
        tx: broadcast::Sender<SessionEvent>,
        window: tokio::net::UnixStream,
        out: Arc<Out>,
        task: tokio::task::JoinHandle<()>,
    }

    fn pumped(max: usize, stall_max: std::time::Duration) -> Pumped {
        let (window, plyd) = tokio::net::UnixStream::pair().unwrap();
        let (_r, w) = plyd.into_split();
        let out = Arc::new(Out {
            w: Mutex::new(w),
            stalled: tokio::sync::Notify::new(),
            stall_max,
        });
        let (tx, rx) = broadcast::channel(SESSION_EVENT_CAPACITY_FOR_TESTS);
        let session = Arc::new(Mutex::new(crate::mux::tests::bare_session(vec![
            crate::mux::tests::tab("t", 1),
        ])));
        let task = tokio::spawn(pump_events_within(
            rx,
            out.clone(),
            session,
            7,
            HashMap::new(),
            max,
        ));
        Pumped {
            tx,
            window,
            out,
            task,
        }
    }

    const SESSION_EVENT_CAPACITY_FOR_TESTS: usize = 1024;

    /// Wait until the pump has taken every event off the broadcast: what
    /// the window hasn't read is in its backlog now, not the broadcast's.
    async fn drained(tx: &broadcast::Sender<SessionEvent>) {
        let t0 = std::time::Instant::now();
        while !tx.is_empty() {
            assert!(t0.elapsed().as_secs() < 10, "the pump never drained");
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    }

    /// A window that stops reading while its session prints 32 MiB: the
    /// pump drains the session's broadcast regardless, holds no more than
    /// its bound for the window, and when the window reads again it gets
    /// a resync (a fresh layout) and only the output since — never the
    /// 32 MiB it missed. Before, the 1,024-event broadcast held all of it
    /// for the stuck window (up to about 256 MiB).
    #[tokio::test]
    async fn a_window_that_stops_reading_is_resynced_at_the_bound() {
        let max = 1024 * 1024;
        let p = pumped(max, std::time::Duration::from_secs(60));
        let chunk = 128 * 1024;
        let n = 256u64; // 32 MiB, well within the broadcast's 1,024 events
        for seq in 1..=n {
            p.tx.send(output(seq, chunk)).unwrap();
            // The pump takes each as it comes, as from a running pane:
            // the first fills the window's socket and the writer blocks
            // on it; the rest pile up behind.
            tokio::task::yield_now().await;
        }
        p.tx.send(SessionEvent::PaneExit(PaneId(1), Some(0)))
            .unwrap();
        drained(&p.tx).await;

        // Now read: everything until the exit.
        let (mut r, _w) = p.window.into_split();
        let (mut got, mut layouts) = (0usize, 0);
        loop {
            let msg: ServerMsg =
                tokio::time::timeout(std::time::Duration::from_secs(10), read_frame(&mut r))
                    .await
                    .expect("the pump went quiet")
                    .unwrap();
            match msg {
                ServerMsg::PaneOutput { bytes, .. } => got += bytes.len(),
                ServerMsg::Layout(_) => layouts += 1,
                ServerMsg::PaneExit { .. } => break,
                _ => {}
            }
        }
        let missed = n as usize * chunk;
        eprintln!("{missed} bytes printed, {got} sent to the stalled window");
        assert_eq!(layouts, 1, "no resync");
        // What was in the socket before it filled, plus at most the bound.
        assert!(got <= max + 4 * chunk, "{got} bytes held for the window");
        assert!(!p.task.is_finished(), "the pump stopped");
        p.task.abort();
    }

    /// A window that takes nothing for the stall bound is let go: its
    /// pump stops, says the window stalled (which ends the connection's
    /// handler), and holds nothing for it from then on.
    #[tokio::test]
    async fn a_window_that_takes_nothing_is_dropped() {
        let p = pumped(1024 * 1024, std::time::Duration::from_millis(300));
        for seq in 1..=64 {
            p.tx.send(output(seq, 64 * 1024)).unwrap();
            tokio::task::yield_now().await;
        }
        let stalled = p.out.stalled.notified();
        tokio::time::timeout(std::time::Duration::from_secs(10), stalled)
            .await
            .expect("never said the window stalled");
        tokio::time::timeout(std::time::Duration::from_secs(10), p.task)
            .await
            .expect("the pump kept going")
            .unwrap();
        // Gone from the session's broadcast: nothing more is held for it.
        assert_eq!(p.tx.receiver_count(), 0);
        drop(p.window);
    }
}
