use std::time::Duration;

pub mod backlog;
pub mod census;
pub mod events;
pub mod host;
pub mod peer;
pub mod protocol;
mod session;
pub mod text;
mod tries;
pub use tries::{Limits, Step};
pub mod transport;

/// How long a session writer waits on a stuck local socket before ending the session. MUST stay
/// below the transport's connected-timeout: a stuck write pauses that peer's inbound draining, and
/// outlasting the GNS timeout drops the whole P2P link (the peer falls out, the Steam lobby survives).
pub const DEFAULT_WRITE_STALL: Duration = Duration::from_secs(15);
/// Both sides report every second, so this much silence means not answering.
pub const SILENT_AFTER: Duration = Duration::from_secs(3);
/// Silence after which a player dials a second link beside the first and moves to it if it
/// works. Steam gives a link up only after twenty seconds, longer than most games wait.
pub const STANDBY_AFTER: Duration = Duration::from_secs(3);
/// A move that is a reconnect (the host keeps no count of what arrived) ends every TCP
/// connection of the game, which a stall of a few seconds would not: with one open, the first
/// link gets longer to come back.
pub const STANDBY_AFTER_TCP: Duration = Duration::from_secs(8);
/// A direct route can carry Steam's keepalives but none of the host's data, and then the link never
/// times out on its own.
pub const REDIAL_AFTER_SILENT: Duration = Duration::from_secs(10);
/// A host that took the link but never answered the hello is dropped, so the player retries.
pub const HELLO_LIMIT: Duration = Duration::from_secs(30);
/// Ports one player takes from a host. Bounds the sockets and memory a malicious host can force
/// through auto-approved offers; a host's window stages no more than this, so none go missing.
pub const MAX_OFFERS: usize = 256;
/// How long after its link dropped a host still takes a player back without asking again.
pub const REMEMBERED_FOR: Duration = Duration::from_secs(10 * 60);

pub use events::{Asked, BindError, DeniedReason, StateEvent, Stats};
pub use host::{Backend, HostConfig, HostCore, HostHandle};
pub use peer::{PeerConfig, PeerCore, PeerHandle};
