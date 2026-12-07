//! Encoding: postcard.
//!
//! - Datagram: `MAGIC` ++ postcard(`Datagram`), at most `MAX_DATAGRAM_SIZE` bytes in total.
//! - Stream frame: u32 little-endian payload length ++ postcard(`StreamMsg`),
//!   payload at most `MAX_FRAME_SIZE` bytes.

use crate::{Datagram, MAGIC, MAX_DATAGRAM_SIZE, MAX_FRAME_SIZE, StreamMsg};
use core::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodecError {
    BadMagic,
    TooLarge { size: usize, max: usize },
    Postcard(postcard::Error),
}

impl fmt::Display for CodecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadMagic => f.write_str("bad magic"),
            Self::TooLarge { size, max } => write!(f, "message is {size} bytes, max {max}"),
            Self::Postcard(e) => write!(f, "postcard: {e}"),
        }
    }
}

impl std::error::Error for CodecError {}

impl From<postcard::Error> for CodecError {
    fn from(e: postcard::Error) -> Self {
        Self::Postcard(e)
    }
}

pub fn encode_datagram(msg: &Datagram) -> Result<Vec<u8>, CodecError> {
    let buf = postcard::to_extend(msg, MAGIC.to_vec())?;
    if buf.len() > MAX_DATAGRAM_SIZE {
        return Err(CodecError::TooLarge {
            size: buf.len(),
            max: MAX_DATAGRAM_SIZE,
        });
    }
    Ok(buf)
}

pub fn decode_datagram(buf: &[u8]) -> Result<Datagram, CodecError> {
    if buf.len() > MAX_DATAGRAM_SIZE {
        return Err(CodecError::TooLarge {
            size: buf.len(),
            max: MAX_DATAGRAM_SIZE,
        });
    }
    let body = buf.strip_prefix(&MAGIC).ok_or(CodecError::BadMagic)?;
    Ok(postcard::from_bytes(body)?)
}

pub fn encode_frame(msg: &StreamMsg) -> Result<Vec<u8>, CodecError> {
    let mut buf = postcard::to_extend(msg, vec![0; 4])?;
    let len = buf.len() - 4;
    if len > MAX_FRAME_SIZE {
        return Err(CodecError::TooLarge {
            size: len,
            max: MAX_FRAME_SIZE,
        });
    }
    buf[..4].copy_from_slice(&(len as u32).to_le_bytes());
    Ok(buf)
}

/// Decodes one frame from the start of `buf`.
/// Returns `Ok(None)` if more bytes are needed, else the message and the bytes consumed.
pub fn decode_frame(buf: &[u8]) -> Result<Option<(StreamMsg, usize)>, CodecError> {
    let Some(len) = buf.first_chunk::<4>() else {
        return Ok(None);
    };
    let len = u32::from_le_bytes(*len) as usize;
    if len > MAX_FRAME_SIZE {
        return Err(CodecError::TooLarge {
            size: len,
            max: MAX_FRAME_SIZE,
        });
    }
    let Some(payload) = buf.get(4..4 + len) else {
        return Ok(None);
    };
    Ok(Some((postcard::from_bytes(payload)?, 4 + len)))
}
