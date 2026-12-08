//! `crosslink-protocol` for the browser: build with
//! `wasm-pack build crates/crosslink-wasm --target web --out-dir ../../web/wasm`.
//!
//! Messages come out as plain JS objects shaped like the Rust types (enums as
//! `{ Variant: {...} }`); `u64` ids and counters become `BigInt`.

use crosslink_protocol::*;
use serde::Serialize;
use wasm_bindgen::prelude::*;

fn to_js<T: Serialize>(v: &T) -> Result<JsValue, JsError> {
    let s = serde_wasm_bindgen::Serializer::new().serialize_large_number_types_as_bigints(true);
    v.serialize(&s).map_err(|e| JsError::new(&e.to_string()))
}

fn err(e: impl std::fmt::Display) -> JsError {
    JsError::new(&e.to_string())
}

/// The first frame a browser sends: an Observer `Hello`.
#[wasm_bindgen]
pub fn hello_frame(name: &str) -> Result<Vec<u8>, JsError> {
    encode_frame(&StreamMsg::Hello(Hello {
        protocol: PROTOCOL_VERSION,
        ksa_build: String::new(),
        mods: vec![],
        role_request: Role::Observer,
        name: name.into(),
        auth: None,
    }))
    .map_err(err)
}

/// A datagram (`XLNK` + postcard) as a JS object.
#[wasm_bindgen]
pub fn decode_datagram(bytes: &[u8]) -> Result<JsValue, JsError> {
    to_js(&crosslink_protocol::decode_datagram(bytes).map_err(err)?)
}

/// On the WebSocket fallback: is this binary message a datagram (else a stream frame)?
#[wasm_bindgen]
pub fn is_datagram(bytes: &[u8]) -> bool {
    bytes.starts_with(&MAGIC)
}

/// Collects stream bytes and returns the complete frames in them.
#[wasm_bindgen]
#[derive(Default)]
pub struct FrameReader {
    buf: Vec<u8>,
}

#[wasm_bindgen]
impl FrameReader {
    #[wasm_bindgen(constructor)]
    pub fn new() -> FrameReader {
        FrameReader::default()
    }

    /// Adds bytes; returns the messages completed by them (possibly none).
    pub fn push(&mut self, bytes: &[u8]) -> Result<js_sys::Array, JsError> {
        self.buf.extend_from_slice(bytes);
        let out = js_sys::Array::new();
        while let Some((msg, used)) = decode_frame(&self.buf).map_err(err)? {
            self.buf.drain(..used);
            out.push(&to_js(&msg)?);
        }
        Ok(out)
    }
}
