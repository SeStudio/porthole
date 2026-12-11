use std::io::Write;

use serde_json::json;
use porthole_core::protocol::PortProto;
use porthole_core::{BindError, DeniedReason, StateEvent};

pub const PROMPT: &str = "porthole> ";

pub struct Output {
    pub json: bool,
    /// True only for a human at a real terminal (not JSON, not a pipe). Async output then
    /// clears the current line before printing and the caller redraws the prompt after, so
    /// events never land in the middle of a half-typed command. A pipe gets plain lines so
    /// scripts parse clean output.
    pub interactive: bool,
    /// Silence events repeat every second; report it once.
    pub host_silent_said: std::cell::Cell<bool>,
    /// Some advice is for the host only.
    pub hosting: bool,
}

pub fn proto_str(proto: PortProto) -> &'static str {
    match proto {
        PortProto::Tcp => "tcp",
        PortProto::Udp => "udp",
    }
}

impl Output {
    pub fn style(&self) -> crate::ask::Style {
        crate::ask::Style { json: self.json, interactive: self.interactive }
    }

    fn human(&self, s: &str) {
        if self.interactive {
            print!("\r\x1b[2K{s}\n");
            let _ = std::io::stdout().flush();
        } else {
            println!("{s}");
        }
    }

    pub fn prompt(&self) {
        if self.interactive {
            print!("\r\x1b[2K{PROMPT}");
            let _ = std::io::stdout().flush();
        }
    }

    pub fn info(&self, msg: &str) {
        if self.json {
            println!("{}", json!({"event": "info", "message": msg}));
        } else {
            self.human(msg);
        }
    }

    /// Steam reports only changes, so this never repeats while nothing changes.
    pub fn relay(&self, available: bool) {
        if self.json {
            println!("{}", json!({"event": "relay", "available": available}));
        } else if !available && self.hosting {
            self.human(&crate::cli_text::tr("host_no_relay"));
        }
    }

    pub fn steam_id(&self, id: u64) {
        if self.json {
            println!("{}", json!({"event": "steam_id", "steam_id": id.to_string()}));
        } else {
            self.human(&crate::cli_text::tr("cli_steam_id").replace("{id}", &id.to_string()));
        }
    }

    pub fn static_code(&self, code: &str) {
        if self.json {
            println!("{}", json!({"event": "static_code", "code": code}));
        } else {
            self.human(&crate::cli_text::tr("cli_static_share_code").replace("{code}", code));
        }
    }

    pub fn server_ready(&self, steam_id: u64, code: &str) {
        if self.json {
            println!(
                "{}",
                json!({"event": "server_ready", "steam_id": steam_id.to_string(), "code": code, "target": format!("peer:{steam_id}")})
            );
        } else {
            self.human(
                &crate::cli_text::tr("cli_listening_as_steam_id")
                    .replace("{steam_id}", &steam_id.to_string()),
            );
            self.human(
                &crate::cli_text::tr("cli_share_code_or_peer")
                    .replace("{code}", code)
                    .replace("{steam_id}", &steam_id.to_string()),
            );
        }
    }

    pub fn member(&self, steam_id: u64, name: &str, present: bool) {
        if self.json {
            println!(
                "{}",
                json!({"event": "member", "steam_id": steam_id.to_string(), "name": name, "present": present})
            );
        } else {
            let msg = if present {
                crate::cli_text::tr("cli_member_joined")
            } else {
                crate::cli_text::tr("cli_member_left")
            };
            self.human(&msg.replace("{name}", name).replace("{steam_id}", &steam_id.to_string()));
        }
    }

    pub fn version_action(&self, steam_id: u64, name: &str, version: &str) {
        if self.json {
            println!(
                "{}",
                json!({
                    "event": "version_mismatch",
                    "action": "warn",
                    "steam_id": steam_id.to_string(),
                    "name": name,
                    "version": version,
                })
            );
        } else {
            self.human(
                &crate::cli_text::tr("cli_version_warning")
                    .replace("{name}", name)
                    .replace("{steam_id}", &steam_id.to_string())
                    .replace("{version}", version),
            );
        }
    }

    pub fn chat(&self, steam_id: u64, name: &str, text: &str) {
        if self.json {
            println!(
                "{}",
                json!({"event": "chat", "steam_id": steam_id.to_string(), "name": name, "text": text})
            );
        } else {
            self.human(&crate::cli_text::tr("cli_chat_line").replace("{name}", name).replace("{text}", text));
        }
    }

    pub fn members(&self, members: &std::collections::HashMap<u64, String>) {
        if self.json {
            let list: Vec<_> = members
                .iter()
                .map(|(id, name)| json!({"steam_id": id.to_string(), "name": name}))
                .collect();
            println!("{}", json!({"event": "members", "members": list}));
        } else if members.is_empty() {
            self.human(&crate::cli_text::tr("cli_no_members_yet"));
        } else {
            for (id, name) in members {
                self.human(
                    &crate::cli_text::tr("cli_member_line")
                        .replace("{id}", &id.to_string())
                        .replace("{name}", name),
                );
            }
        }
    }

    pub fn lobby_list(&self, entries: &[porthole_steam::transport::LobbyBrowseEntry]) {
        if self.json {
            let list: Vec<_> = entries
                .iter()
                .map(|e| {
                    json!({
                        "lobby_id": e.lobby_id.to_string(),
                        "owner_id": e.owner_id.to_string(),
                        "owner_name": e.owner_name,
                        "game": e.game,
                        "description": e.description,
                        "has_password": e.has_password,
                        "version": e.version,
                        "addons": e.addons,
                        "players": e.players.map(|p| p.count),
                        "max_players": e.players.map(|p| p.limit),
                    })
                })
                .collect();
            println!("{}", json!({"event": "lobby_list", "lobbies": list}));
        } else if entries.is_empty() {
            self.human(&crate::cli_text::tr("cli_no_public_lobbies"));
        } else {
            self.human(
                &crate::cli_text::tr("cli_public_lobbies_count")
                    .replace("{count}", &entries.len().to_string()),
            );
            for e in entries {
                let name = if e.owner_name.is_empty() { "?" } else { e.owner_name.as_str() };
                let mut parts = vec![format!("lobby:{}", e.lobby_id), format!("host={name}")];
                if !e.game.is_empty() {
                    parts.push(format!("game={:?}", e.game));
                }
                if let Some(players) = e.players {
                    parts.push(format!("players={players}"));
                }
                if e.has_password {
                    parts.push("password=yes".to_string());
                }
                if !e.version.is_empty() {
                    parts.push(format!("v{}", e.version));
                }
                if !e.addons.is_empty() {
                    parts.push(format!("addons={}", e.addons));
                }
                self.human(&format!("  {}", parts.join("  ")));
            }
        }
    }

    pub fn error(&self, msg: &str) {
        if self.json {
            println!("{}", json!({"event": "error", "message": msg}));
        } else {
            let line = crate::cli_text::tr("cli_error").replace("{msg}", msg);
            if self.interactive {
                self.human(&line);
            } else {
                eprintln!("{line}");
            }
        }
    }

    /// JSON only: the controller's inputs and decision each tick, for the lab.
    pub fn tick(&self, t: &porthole_steam::transport::TickStats) {
        if self.json {
            println!(
                "{}",
                json!({
                    "event": "tick", "relayed": t.relayed, "out_bps": t.out_bytes_per_sec, "sent_now_bps": t.sent_now,
                    "sent_then_bps": t.report.map(|(sent, _)| sent), "delivered_bps": t.report.map(|(_, got)| got),
                    "remote_received": t.remote_received,
                    "excess_ms": t.excess_ms, "rate_bps": t.rate, "budget_bps": t.budget
                })
            );
        }
    }

    pub fn link(&self, s: &porthole_steam::transport::LinkStats) {
        if self.json {
            println!(
                "{}",
                json!({
                    "event": "link", "steam_id": s.peer.to_string(), "ping_ms": s.ping_ms,
                    "jitter_ms": s.jitter_ms, "connecting": s.connecting,
                    "quality": s.quality, "quality_remote": s.quality_remote, "out_bps": s.out_bytes_per_sec,
                    "in_bps": s.in_bytes_per_sec, "send_rate_bps": s.send_rate_bytes_per_sec,
                    "pending_reliable": s.pending_reliable,
                    "target_rate_bps": s.target_rate_bytes_per_sec,
                    "pending_unreliable": s.pending_unreliable,
                    "relayed": s.relayed, "relay": s.relay_location, "dgram_drops": s.dgram_drops, "frame_drops": s.frame_drops
                })
            );
        } else if s.connecting {
            self.human(&crate::cli_text::tr("cli_link_connecting").replace("{peer}", &s.peer.to_string()));
        } else {
            let route = match &s.relay_location {
                Some(loc) => crate::cli_text::tr("cli_link_relay").replace("{loc}", loc),
                None if s.relayed => crate::cli_text::tr("cli_link_relay_locating"),
                None => crate::cli_text::tr("cli_link_direct"),
            };
            self.human(
                &crate::cli_text::tr("cli_link_stats")
                    .replace("{peer}", &s.peer.to_string())
                    .replace("{ping}", &s.ping_ms.to_string())
                    .replace("{jitter}", &format!("{:.0}", s.jitter_ms))
                    .replace("{quality}", &format!("{:.0}", s.quality * 100.0))
                    .replace("{out}", &human(s.out_bytes_per_sec as u64))
                    .replace("{in}", &human(s.in_bytes_per_sec as u64))
                    .replace("{target}", &human(s.target_rate_bytes_per_sec as u64))
                    .replace("{pending}", &human(s.pending_reliable as u64))
                    .replace("{route}", &route),
            );
        }
    }

    pub fn lobby_ready(&self, lobby_id: u64) {
        if self.json {
            println!("{}", json!({"event": "lobby_ready", "lobby_id": lobby_id}));
        } else {
            // The shareable (static) code was printed at startup; this just marks the lobby live.
            self.human(&crate::cli_text::tr("cli_lobby_ready"));
        }
    }

    pub fn event(&self, ev: &StateEvent) {
        match ev {
            StateEvent::PeerConnected(peer) => {
                self.line(json!({"event": "peer_connected", "steam_id": peer.to_string()}),
                    crate::cli_text::tr("cli_peer_connected").replace("{peer}", &peer.to_string()));
            }
            // The host core prints the human line itself.
            StateEvent::PasswordsPaused { peer, secs, everyone } => {
                if self.json {
                    println!("{}", json!({"event": "passwords_paused", "steam_id": peer.to_string(), "seconds": secs, "everyone": everyone}));
                }
            }
            StateEvent::PeerOutdated { peer, newer } => {
                self.line(
                    json!({"event": if *newer { "peer_newer" } else { "peer_outdated" }, "steam_id": peer.to_string()}),
                    crate::cli_text::tr(if *newer { "cli_peer_newer" } else { "cli_peer_outdated" }).replace("{peer}", &peer.to_string()),
                );
            }
            StateEvent::PeerDisconnected(peer, reason) => {
                self.line(
                    json!({"event": "peer_disconnected", "steam_id": peer.to_string(), "reason": reason}),
                    crate::cli_text::tr("cli_peer_disconnected")
                        .replace("{peer}", &peer.to_string())
                        .replace("{reason}", reason),
                );
            }
            StateEvent::Ready(peer) => {
                self.line(json!({"event": "ready", "steam_id": peer.to_string()}),
                    crate::cli_text::tr("cli_tunnel_ready").replace("{peer}", &peer.to_string()));
            }
            StateEvent::PortOffered { proto, port, label } => {
                self.line(
                    json!({"event": "port_offered", "proto": proto_str(*proto), "port": port, "label": label}),
                    crate::cli_text::tr("cli_port_offered")
                        .replace("{proto}", proto_str(*proto))
                        .replace("{port}", &port.to_string())
                        .replace("{label}", label),
                );
            }
            StateEvent::ApprovalRequired { proto, port, label } => {
                // The human-mode prompt ("approve x/y? [y/n]") is printed by the peer run
                // loop; here we only emit the machine event so a script can answer it.
                if self.json {
                    println!(
                        "{}",
                        json!({"event": "approval_required", "proto": proto_str(*proto), "port": port, "label": label})
                    );
                }
            }
            StateEvent::PortWithdrawn { proto, port } => {
                self.line(
                    json!({"event": "port_withdrawn", "proto": proto_str(*proto), "port": port}),
                    crate::cli_text::tr("cli_port_withdrawn")
                        .replace("{proto}", proto_str(*proto))
                        .replace("{port}", &port.to_string()),
                );
            }
            StateEvent::PortReady { proto, port, local } => {
                self.line(
                    json!({"event": "port_ready", "proto": proto_str(*proto), "port": port, "local": local.to_string()}),
                    crate::cli_text::tr("cli_port_ready")
                        .replace("{proto}", proto_str(*proto))
                        .replace("{port}", &port.to_string())
                        .replace("{local}", &local.to_string()),
                );
            }
            StateEvent::PortBindFailed { proto, port, reason } => {
                let reason = bind_error_str(reason);
                self.line(
                    json!({"event": "port_bind_failed", "proto": proto_str(*proto), "port": port, "reason": reason}),
                    crate::cli_text::tr("cli_port_bind_failed")
                        .replace("{proto}", proto_str(*proto))
                        .replace("{port}", &port.to_string())
                        .replace("{reason}", &reason),
                );
            }
            StateEvent::PortBroadcastFallback { proto, port } => {
                self.line(
                    json!({"event": "port_broadcast_fallback", "proto": proto_str(*proto), "port": port}),
                    crate::cli_text::tr("cli_port_broadcast_fallback")
                        .replace("{proto}", proto_str(*proto))
                        .replace("{port}", &port.to_string()),
                );
            }
            StateEvent::PortAccepted { peer, proto, port } => {
                self.line(
                    json!({"event": "port_accepted", "steam_id": peer.to_string(), "proto": proto_str(*proto), "port": port}),
                    crate::cli_text::tr("cli_port_accepted")
                        .replace("{peer}", &peer.to_string())
                        .replace("{proto}", proto_str(*proto))
                        .replace("{port}", &port.to_string()),
                );
            }
            StateEvent::PortRejected { peer, proto, port, .. } => {
                self.line(
                    json!({"event": "port_rejected", "steam_id": peer.to_string(), "proto": proto_str(*proto), "port": port}),
                    crate::cli_text::tr("cli_port_rejected")
                        .replace("{peer}", &peer.to_string())
                        .replace("{proto}", proto_str(*proto))
                        .replace("{port}", &port.to_string()),
                );
            }
            StateEvent::SessionOpened { session, proto, port, .. } => {
                self.line(
                    json!({"event": "session_opened", "session": session, "proto": proto_str(*proto), "port": port}),
                    crate::cli_text::tr("cli_session_opened")
                        .replace("{session}", &session.to_string())
                        .replace("{proto}", proto_str(*proto))
                        .replace("{port}", &port.to_string()),
                );
            }
            StateEvent::SessionClosed { session, .. } => {
                self.line(
                    json!({"event": "session_closed", "session": session}),
                    crate::cli_text::tr("cli_session_closed").replace("{session}", &session.to_string()),
                );
            }
            StateEvent::BackendUnreachable { backend, .. } => {
                self.line(
                    json!({"event": "backend_unreachable", "backend": backend}),
                    crate::cli_text::tr("cli_backend_unreachable").replace("{backend}", backend),
                );
            }
            StateEvent::Denied { reason } => {
                let (token, key) = denied_str(*reason);
                let secs = match reason {
                    DeniedReason::TooManyTries { secs } => u64::from(*secs),
                    _ => 0,
                };
                let time = if secs < 120 { format!("{secs} s") } else { format!("{} min", secs.div_ceil(60)) };
                self.line(json!({"event": "denied", "reason": token, "wait_seconds": secs}), crate::cli_text::tr(key).replace("{time}", &time));
            }
            StateEvent::Redirect { host, via, .. } => {
                let text = crate::cli_text::tr("cli_redirected").replace("{via}", &via.to_string()).replace("{host}", &host.to_string());
                self.line(json!({"event": "redirect", "host": host.to_string(), "via": via.to_string()}), text);
            }
            StateEvent::PasswordRequired { retry } => {
                let text = if *retry {
                    crate::cli_text::tr("cli_wrong_password")
                } else {
                    crate::cli_text::tr("cli_password_required")
                };
                self.line(
                    json!({"event": "password_required", "retry": retry}),
                    text,
                );
            }
            StateEvent::ProtocolViolation { peer, detail } => {
                self.line(
                    json!({"event": "protocol_violation", "steam_id": peer.to_string(), "detail": detail}),
                    crate::cli_text::tr("cli_protocol_violation")
                        .replace("{peer}", &peer.to_string())
                        .replace("{detail}", detail),
                );
            }
            StateEvent::Chat { from, text } => {
                self.line(
                    json!({"event": "chat", "steam_id": from.to_string(), "text": text}),
                    crate::cli_text::tr("cli_chat_event")
                        .replace("{from}", &from.to_string())
                        .replace("{text}", text),
                );
            }
            StateEvent::Roster { members } => {
                let ids: Vec<String> = members.iter().map(|(id, ..)| id.to_string()).collect();
                self.line(
                    json!({"event": "roster", "members": ids}),
                    crate::cli_text::tr("cli_roster").replace("{members}", &ids.join(", ")),
                );
            }
            StateEvent::CosmeticStyles { .. } | StateEvent::BadgeStyles { .. } | StateEvent::BannerTints { .. } | StateEvent::Avatar { .. } | StateEvent::RelayRules { .. } | StateEvent::MemberAddons { .. } => {}
            StateEvent::Versions { members } => {
                let listed: Vec<serde_json::Value> = members
                    .iter()
                    .map(|(id, v)| json!({"steam_id": id.to_string(), "version": v}))
                    .collect();
                let human: Vec<String> = members.iter().map(|(id, v)| format!("{id} {v}")).collect();
                self.line(json!({"event": "versions", "members": listed}), crate::cli_text::tr("cli_versions").replace("{versions}", &human.join(", ")));
            }
            StateEvent::HostNotice { code } => {
                self.line(
                    json!({"event": "host_notice", "code": code}),
                    crate::cli_text::tr("cli_host_notice").replace("{code}", &code.to_string()),
                );
            }
            StateEvent::HostGame { name } => {
                self.line(
                    json!({"event": "host_game", "name": name}),
                    crate::cli_text::tr("cli_host_game").replace("{name}", name),
                );
            }
            StateEvent::HostSilent { secs } => {
                if *secs == 0 {
                    self.line(json!({"event": "host_silent", "secs": 0}), crate::cli_text::tr("cli_host_back").to_string());
                } else if !self.host_silent_said.get() {
                    self.host_silent_said.set(true);
                    self.line(
                        json!({"event": "host_silent", "secs": secs}),
                        crate::cli_text::tr("cli_host_silent").replace("{secs}", &secs.to_string()),
                    );
                }
                if *secs == 0 {
                    self.host_silent_said.set(false);
                }
            }
            // Plain leaves add no line; the roster shows who left.
            StateEvent::MemberLeft { member, reason } => {
                let key = match *reason {
                    porthole_core::protocol::LEFT_LOST => "chat_left_lost",
                    porthole_core::protocol::LEFT_KICKED => "chat_left_kicked",
                    porthole_core::protocol::LEFT_BANNED => "chat_left_banned",
                    _ => return,
                };
                self.line(
                    json!({"event": "member_left", "steam_id": member, "reason": reason}),
                    crate::cli_text::tr(key).replace("{name}", &member.to_string()),
                );
            }
            // Display-only host badge cosmetics; the CLI has no badges to show.
            StateEvent::HostCosmetics { .. }
            | StateEvent::PeerSilent { .. }
            | StateEvent::AddonMsg { .. }
            | StateEvent::InviteRequested { .. }
            | StateEvent::LobbyInfo(_)
            | StateEvent::UninviteRequested { .. }
            | StateEvent::LinkCapabilities { .. }
            | StateEvent::Graph { .. } => {}
        }
    }

    fn line(&self, machine: serde_json::Value, human: String) {
        if self.json {
            println!("{machine}");
        } else {
            self.human(&human);
        }
    }
}

/// Returns (machine token for `--json`, localization key for the human line). The token stays
/// English so scripts parse it; the key is resolved through the catalog for the shown message.
fn denied_str(reason: DeniedReason) -> (&'static str, &'static str) {
    match reason {
        DeniedReason::Kicked => ("kicked", "cli_denied_kicked"),
        DeniedReason::Banned => ("banned", "cli_denied_banned"),
        DeniedReason::Full => ("full", "cli_denied_full"),
        DeniedReason::HostClosed => ("closed", "cli_denied_closed"),
        DeniedReason::Refused => ("refused", "cli_denied_refused"),
        DeniedReason::Unreachable => ("unreachable", "cli_denied_unreachable"),
        DeniedReason::InviteOnly => ("invite_only", "cli_denied_invite_only"),
        DeniedReason::FriendsOnly => ("friends_only", "cli_denied_friends_only"),
        DeniedReason::HostOutdated => ("host_outdated", "cli_denied_host_outdated"),
        DeniedReason::TooManyTries { secs: 0 } => ("too_many_tries", "cli_denied_too_many_tries"),
        DeniedReason::TooManyTries { .. } => ("too_many_tries", "cli_denied_too_many_tries_for"),
        DeniedReason::NeedsAddon => ("needs_addon", "cli_denied_needs_addon"),
        DeniedReason::NoAccountless => ("no_accountless", "cli_denied_no_accountless"),
        DeniedReason::Outdated => ("outdated", "cli_denied_outdated"),
    }
}

fn bind_error_str(e: &BindError) -> String {
    match e {
        BindError::PortInUse => "that port is already in use".into(),
        BindError::PermissionDenied => "permission denied (ports below 1024 need admin)".into(),
        BindError::AddrNotAvailable => "that bind address is not available on this machine".into(),
        BindError::Other(err) => err.clone(),
    }
}

pub fn human(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}
