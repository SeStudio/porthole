//! Addon runtime for the headless CLI. The Luau host is not `Send`, so it lives on its own
//! thread; the run loop feeds it events through [`Addons`] and drains its actions. The datagram
//! plane is `Send` and crosses directly.
#![cfg(feature = "addons")]

use std::collections::HashMap;
use std::sync::mpsc as smpsc;
use std::time::Duration;

use bytes::Bytes;
use tokio::sync::mpsc;

use crate::gui::addons::{Action, Password, PromptAnswer, PromptKind};
use crate::gui::controller::{queue_frame, DgramSink};
use crate::gui::config::Config;

enum ToHost {
    Msg { addon: String, from: u64, data: Vec<u8> },
    Roster { members: Vec<(u64, String, bool)>, you: u64 },
    Answer { id: u64, answer: PromptAnswer },
    Stop,
}

pub enum Out {
    Action(Action),
    Dgram { addon: String, to: u64, data: Vec<u8>, held: porthole_core::backlog::Held },
}

pub struct Addons {
    to_host: smpsc::Sender<ToHost>,
    pub out: mpsc::UnboundedReceiver<Out>,
    sinks: HashMap<String, DgramSink>,
    handle: Option<std::thread::JoinHandle<()>>,
    /// What the members list shows this side running, as the window publishes it.
    pub own_list: String,
}

impl Addons {
    pub fn start(config: Config, role: &str, me: u64) -> Addons {
        let (to_host, from_loop) = smpsc::channel::<ToHost>();
        let (out_tx, out) = mpsc::unbounded_channel::<Out>();
        let (list_tx, list_rx) = smpsc::channel::<String>();
        let role = role.to_owned();
        let handle = std::thread::Builder::new()
            .name("porthole-addons".into())
            .spawn(move || run_host(config, role, me, from_loop, out_tx, list_tx))
            .ok();
        let own_list = list_rx.recv_timeout(Duration::from_secs(10)).unwrap_or_default();
        Addons { to_host, out, sinks: HashMap::new(), handle, own_list }
    }

    pub fn deliver_msg(&self, addon: String, from: u64, data: Vec<u8>) {
        let _ = self.to_host.send(ToHost::Msg { addon, from, data });
    }

    pub fn set_roster(&self, members: Vec<(u64, String, bool)>, you: u64) {
        let _ = self.to_host.send(ToHost::Roster { members, you });
    }

    pub fn deliver_dgram(&self, addon: &str, from: u64, data: Vec<u8>) {
        let Some(sink) = self.sinks.get(addon) else { return };
        let Ok(mut guard) = sink.lock() else { return };
        queue_frame(&mut guard, porthole_sidecar::Frame::Dgram { member: from, data });
    }

    pub fn set_sink(&mut self, addon: String, sink: Option<DgramSink>) {
        match sink {
            Some(s) => {
                self.sinks.insert(addon, s);
            }
            None => {
                self.sinks.remove(&addon);
            }
        }
    }

    pub fn answer(&self, id: u64, answer: PromptAnswer) {
        let _ = self.to_host.send(ToHost::Answer { id, answer });
    }
}

impl Drop for Addons {
    fn drop(&mut self) {
        let _ = self.to_host.send(ToHost::Stop);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn run_host(
    config: Config,
    role: String,
    me: u64,
    from_loop: smpsc::Receiver<ToHost>,
    out: mpsc::UnboundedSender<Out>,
    own_list: smpsc::Sender<String>,
) {
    let mut host = crate::gui::load_addons(&config, &[]);
    let _ = own_list.send(crate::gui::own_addon_list(&host));
    // Datagram sink and roster before the context: setting the role fires the addon's role-change
    // hook, and a host that starts its LAN there must already see itself in the roster to take an
    // address, and already have the sink so its first frames are not dropped.
    {
        let out = out.clone();
        let backlog = porthole_core::backlog::Backlog::frames();
        host.set_dgram_out(std::sync::Arc::new(move |addon, to, data| {
            if let Some(held) = backlog.admit(data.len()) {
                let _ = out.send(Out::Dgram { addon, to, data, held });
            }
        }));
    }
    host.set_roster(vec![(me, String::new(), role == "host")], me);
    host.set_context(&role, &me.to_string(), Vec::new(), "private");
    // A dedicated server usually runs no addons: don't burn a thread ticking an empty runtime,
    // just wait for shutdown so the join on Drop is clean.
    if !host.has_addons() {
        while let Ok(msg) = from_loop.recv() {
            if matches!(msg, ToHost::Stop) {
                break;
            }
        }
        return;
    }
    // Helper output, exits and sidecar state are pumped every pass; the addons' own tick runs at
    // the window's cadence (half a second), so a tick handler that sends a message is no flood.
    const TICK: Duration = Duration::from_millis(500);
    const PUMP: Duration = Duration::from_millis(10);
    let mut last_tick = std::time::Instant::now() - TICK;
    let mut first: Option<ToHost> = None;
    'run: loop {
        let mut stop = false;
        loop {
            let msg = match first.take() {
                Some(msg) => Ok(msg),
                None => from_loop.try_recv(),
            };
            match msg {
                Ok(ToHost::Msg { addon, from, data }) => host.deliver_message(&addon, from, &data),
                Ok(ToHost::Roster { members, you }) => host.set_roster(members, you),
                Ok(ToHost::Answer { id, answer }) => host.answer_prompt(id, answer),
                Ok(ToHost::Stop) | Err(smpsc::TryRecvError::Disconnected) => {
                    stop = true;
                    break;
                }
                Err(smpsc::TryRecvError::Empty) => break,
            }
        }
        if stop {
            break;
        }
        host.pump();
        if last_tick.elapsed() >= TICK {
            last_tick = std::time::Instant::now();
            host.tick();
            host.retire_faulted();
        }
        for action in host.drain_actions() {
            if out.send(Out::Action(action)).is_err() {
                break 'run;
            }
        }
        // A message wakes the loop at once; otherwise the pump gets its turn.
        match from_loop.recv_timeout(PUMP) {
            Ok(msg) => first = Some(msg),
            Err(smpsc::RecvTimeoutError::Timeout) => {}
            Err(smpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    // Let every addon tear its helper down cleanly (remove the adapter, drop the firewall rules and
    // routes) before the thread ends; Drop alone would leave an elevated helper and its TAP behind.
    host.on_session_end();
}

pub enum SendReq {
    Msg { addon: String, to: u64, data: Bytes },
    Dgram { addon: String, to: u64, data: Bytes, held: porthole_core::backlog::Held },
    SharePort { proto: String, port: u16, label: Option<String> },
    ApprovePort { proto: String, port: u16, local: Option<u16> },
}

enum Feed {
    Msg { addon: String, from: u64, data: Vec<u8> },
    Dgram { addon: String, from: u64, data: Vec<u8> },
    Roster { members: Vec<(u64, String, bool)>, you: u64 },
}

/// The run loop's handle to the addon bridge. Dropping it ends the bridge task, which drops the
/// [`Addons`] and so stops the addon thread.
pub struct Bridge {
    feed: mpsc::UnboundedSender<Feed>,
    pub own_addons: String,
}

impl Bridge {
    pub fn msg(&self, addon: String, from: u64, data: Vec<u8>) {
        let _ = self.feed.send(Feed::Msg { addon, from, data });
    }

    pub fn dgram(&self, addon: String, from: u64, data: Vec<u8>) {
        let _ = self.feed.send(Feed::Dgram { addon, from, data });
    }

    pub fn roster(&self, members: Vec<(u64, String, bool)>, you: u64) {
        let _ = self.feed.send(Feed::Roster { members, you });
    }
}

pub fn spawn_peer(config: Config, me: u64, send: mpsc::UnboundedSender<crate::run::AddonSend>) -> Bridge {
    spawn(config, "peer", me, send)
}

pub fn spawn_host(config: Config, me: u64, send: mpsc::UnboundedSender<crate::run::AddonSend>) -> Bridge {
    spawn(config, "host", me, send)
}

fn spawn(config: Config, role: &str, me: u64, send: mpsc::UnboundedSender<crate::run::AddonSend>) -> Bridge {
    let (feed_tx, mut feed_rx) = mpsc::unbounded_channel::<Feed>();
    let mut addons = Addons::start(config, role, me);
    let own_addons = addons.own_list.clone();
    tokio::spawn(async move {
        loop {
            tokio::select! {
                f = feed_rx.recv() => match f {
                    Some(Feed::Msg { addon, from, data }) => addons.deliver_msg(addon, from, data),
                    Some(Feed::Dgram { addon, from, data }) => addons.deliver_dgram(&addon, from, data),
                    Some(Feed::Roster { members, you }) => addons.set_roster(members, you),
                    None => break,
                },
                o = addons.out.recv() => match o {
                    Some(out) => {
                        if let Some(req) = apply(out, &mut addons) {
                            let msg = match req {
                                SendReq::Msg { addon, to, data } => {
                                    crate::run::AddonSend::Msg { addon, to, data }
                                }
                                SendReq::Dgram { addon, to, data, held } => {
                                    crate::run::AddonSend::Dgram { addon, to, data, held }
                                }
                                SendReq::SharePort { proto, port, label } => {
                                    crate::run::AddonSend::SharePort { proto, port, label }
                                }
                                SendReq::ApprovePort { proto, port, local } => {
                                    crate::run::AddonSend::ApprovePort { proto, port, local }
                                }
                            };
                            if send.send(msg).is_err() {
                                break;
                            }
                        }
                    }
                    None => break,
                },
            }
        }
    });
    Bridge { feed: feed_tx, own_addons }
}

pub fn apply(out: Out, addons: &mut Addons) -> Option<SendReq> {
    match out {
        Out::Dgram { addon, to, data, held } => Some(SendReq::Dgram { addon, to, data: Bytes::from(data), held }),
        Out::Action(Action::SendAddonMsg { addon, to, data }) => {
            Some(SendReq::Msg { addon, to, data: Bytes::from(data) })
        }
        Out::Action(Action::SidecarSink { addon, sink }) => {
            addons.set_sink(addon, sink);
            None
        }
        Out::Action(Action::Notify { addon, level, message }) => {
            eprintln!("addon {addon} [{level}]: {message}");
            None
        }
        Out::Action(Action::Log { addon, message }) => {
            // A helper's own lines; the CLI has no log window, so they go where the notices go.
            eprintln!("addon {addon}: {message}");
            crate::logbook::line(&format!("addon {addon}: {message}"));
            None
        }
        Out::Action(Action::Prompt(p)) => {
            match &p.kind {
                PromptKind::Confirm { title, message, .. } => {
                    eprintln!("addon {}: {title} - {message} [auto-yes]", p.addon);
                }
                PromptKind::Elevate { password, .. }
                    if matches!(password, Password::Polkit { .. })
                        || (*password == Password::Sudo && crate::gui::addons::pkexec_present()) =>
                {
                    // Only our own polkit agent asked, and there is no card here to type into. A sudo
                    // card falls through: sudo asks on the terminal itself, or needs no password.
                    eprintln!("addon {} needs your password for administrator rights; run porthole with sudo", p.addon);
                    addons.answer(p.id, PromptAnswer::No);
                    return None;
                }
                PromptKind::Elevate { command, .. } if !crate::gui::addons::cli_allows_elevation() => {
                    // No card to ask on: refuse, and show the command so it can be run once by hand.
                    eprintln!("{}", crate::cli_text::tr("cli_elevation_refused").replace("{addon}", &p.addon).replace("{command}", command));
                    addons.answer(p.id, PromptAnswer::No);
                    return None;
                }
                PromptKind::Elevate { command, .. } => {
                    // Shown so the operator sees exactly what runs with admin rights, as the GUI's
                    // elevation card does. Where we are already root (a container, or a sudo-run
                    // CLI) it runs straight, without the shown sudo.
                    eprintln!("addon {} runs a helper with administrator rights: {command}", p.addon);
                }
            }
            addons.answer(p.id, PromptAnswer::Yes);
            None
        }
        Out::Action(Action::DismissPrompt(_)) => None,
        Out::Action(Action::SettingSaved { addon, key, value }) => {
            let mut config = Config::load();
            config.addon_settings.entry(addon).or_default().insert(key, value);
            config.save();
            None
        }
        // A host forwards one of its local ports over the tunnel; a peer takes an offered one.
        Out::Action(Action::SharePort { proto, port, label }) => {
            Some(SendReq::SharePort { proto, port, label })
        }
        Out::Action(Action::ApprovePort { proto, port, local }) => {
            Some(SendReq::ApprovePort { proto, port, local })
        }
    }
}
