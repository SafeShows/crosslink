//! Crosslink wire protocol: message types, codec and constants. No game, no I/O.
//!
//! Wire format is documented in `docs/PROTOCOL.md`; keep both in sync.
//! Enums are encoded by variant index: only append variants. Reordering, removing or
//! changing a field is a breaking change and must bump [`PROTOCOL_VERSION`].

mod codec;
mod msg;

pub use codec::*;
pub use msg::*;

/// Bumped on every breaking wire change.
pub const PROTOCOL_VERSION: u16 = 1;
/// QUIC ALPN for game clients.
pub const ALPN: &[u8] = b"xlnk/1";
/// Prefix of every datagram.
pub const MAGIC: [u8; 4] = *b"XLNK";

pub const DEFAULT_GAME_PORT: u16 = 50200;
pub const DEFAULT_WT_PORT: u16 = 50201;
pub const DEFAULT_HTTPS_PORT: u16 = 50202;

/// Largest encoded datagram, magic included (PLAN §5.3).
pub const MAX_DATAGRAM_SIZE: usize = 1200;
/// Largest stream frame payload (craft definitions and snapshots can be large).
pub const MAX_FRAME_SIZE: usize = 16 * 1024 * 1024;
