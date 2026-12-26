//! Java Edition protocol 767 (1.21 / 1.21.1), written by us.
//!
//! Plan (docs/DESIGN.md §3.2): packet tables per connection state (handshake, login, configuration, play),
//! CFB8 encryption, zlib compression, and NeoForge client emulation (channel negotiation, configuration
//! tasks, registry sync).

/// The one Java protocol version this bridge speaks: our pack runs 1.21.1.
pub const PROTOCOL_VERSION: i32 = 767;

/// Connection states of the Java protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Handshake,
    Status,
    Login,
    Configuration,
    Play,
}
