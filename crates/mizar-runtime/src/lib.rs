//! Command, snapshot, and event runtime that phone shells call.
//!
//! Route policy, reconnect plans, backoff, poll recovery, the running poll,
//! and the link watchdog stay pure decisions. `Connection` is the synchronous
//! socket pump. `PunchEngine` punches, `SignalLink` carries signaling text,
//! and `Mailbox` coalesces snapshots for the shell. The shell injects
//! sockets and datagrams, and the clock is a number the caller advances.
//! Nothing here opens a network connection or sleeps.
//!
//! Platform capabilities (keychain, push token, StoreKit, Bonjour results)
//! arrive later as inputs. Live Activity extensions do not link this crate.

mod backoff;
mod connection;
mod endpoint;
mod local_network;
mod mailbox;
mod os_socket;
mod poll_recovery;
mod port_map;
mod punch_engine;
mod punch_frame;
mod punch_session;
mod reconnect_plan;
mod route_policy;
mod running_poll;
mod signal_link;
mod watchdog;

pub use backoff::Backoff;
pub use connection::{
    CallOutcome, CallRequest, Configuration, ConnectFailure, Connection, Handshake, Inbound,
    P2pRoute, RequestError, ScriptedSocket, StreamItem, UpgradeRefused,
};
pub use endpoint::Endpoint;
pub use local_network::{host_of, is_local, is_loopback, reason_not_local};
pub use mailbox::{
    CoreEvent, DomainSnapshot, Mailbox, SnapshotDomain, MAILBOX_CAPACITY, SNAPSHOT_INTERVAL_MS,
};
pub use os_socket::{BoundTcp, BoundUdp, TcpPipe, UdpDatagram};
pub use poll_recovery::{PollRecovery, FAILURES_BEFORE_RECONNECT, MINIMUM_INTERVAL_MS};
pub use port_map::{MappingLease, OpenerOut, OpenerSpec, PortOpener};
pub use punch_engine::{Datagram, Intent, Policy, PunchEngine, PunchEngineError, SocketAddr};
pub use punch_frame::PunchFrameSocket;
pub use punch_session::{
    signed_hello, verified_hello, PunchHealth, PunchOpen, PunchRole, PunchSession, SessionClosed,
    SessionKeyError, VerifiedHello,
};
pub use reconnect_plan::ReconnectPlan;
pub use route_policy::{allowed, allows};
pub use running_poll::{
    PollAction, PollSession, RunningPoll, HELD_PROMPT_INTERVAL_MS, INTERVAL_MS, LOCAL_INTERVAL_MS,
};
pub use signal_link::{SignalLink, SignalLinkError};
pub use watchdog::{
    LinkWatchdog, ProbeDisposition, DROP_LOG, INTERVAL_MS as WATCHDOG_INTERVAL_MS, PROBE_TIMEOUT_MS,
};
