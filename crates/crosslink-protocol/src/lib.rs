//! Crosslink wire protocol: message types, codec and constants. No game, no I/O.

/// Bumped on every breaking wire change.
pub const PROTOCOL_VERSION: u16 = 0;
/// QUIC ALPN for game clients.
pub const ALPN: &[u8] = b"xlnk/1";
/// Datagram / frame magic.
pub const MAGIC: [u8; 4] = *b"XLNK";

pub const DEFAULT_GAME_PORT: u16 = 50200;
pub const DEFAULT_WT_PORT: u16 = 50201;
pub const DEFAULT_HTTPS_PORT: u16 = 50202;
