//! HTTPS front end (PLAN §8.1, §9): the embedded mission-control page, `/api/info` for it, and
//! the WebSocket fallback for browsers without WebTransport.
//!
//! On the WebSocket each binary message is one encoded unit: a datagram (starts with the
//! `XLNK` magic) or a stream frame (u32 length + postcard). The two can't be confused: the
//! magic read as a frame length is far above `MAX_FRAME_SIZE`.

use crate::world::{Peer, SESSION_QUEUE, World};
use crate::{Browser, HELLO_TIMEOUT};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use crosslink_protocol::*;
use serde::Serialize;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use tokio::sync::{Notify, mpsc};
use tracing::{debug, info};

/// The static Nuxt build (`pnpm generate` in `web/`). Read from disk in debug builds,
/// compiled in for release builds.
#[derive(rust_embed::RustEmbed)]
#[folder = "../../web/.output/public"]
#[allow_missing = true]
struct Assets;

/// What the page needs to connect.
#[derive(Serialize, Clone)]
pub struct Info {
    pub name: String,
    pub world_id: String,
    pub wt_port: u16,
    /// Hex SHA-256 of the self-signed cert, for `serverCertificateHashes`.
    pub cert_sha256: Option<String>,
    /// False until the server runs with `--dev-no-auth` (browser logins come in M9).
    pub browser_feed: bool,
}

struct AppState {
    world: Arc<Mutex<World>>,
    browser: Arc<Browser>,
    info: Info,
}

pub fn router(world: Arc<Mutex<World>>, browser: Arc<Browser>, info: Info) -> Router {
    Router::new()
        .route("/api/info", get(api_info))
        .route("/ws", get(ws))
        .fallback(asset)
        .with_state(Arc::new(AppState {
            world,
            browser,
            info,
        }))
}

async fn api_info(State(s): State<Arc<AppState>>) -> Json<Info> {
    Json(s.info.clone())
}

async fn asset(uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    let path = if path.is_empty() { "index.html" } else { path };
    // Unknown paths without an extension are client-side routes of the single-page app.
    let file = Assets::get(path).or_else(|| {
        (!path.rsplit('/').next().unwrap_or("").contains('.'))
            .then(|| Assets::get("index.html"))
            .flatten()
    });
    match file {
        Some(f) => (
            [(header::CONTENT_TYPE, f.metadata.mimetype().to_string())],
            f.data,
        )
            .into_response(),
        None if Assets::get("index.html").is_none() => (
            StatusCode::SERVICE_UNAVAILABLE,
            "This server was built without the web UI (run `pnpm generate` in web/ and rebuild).",
        )
            .into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn ws(
    State(s): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    let origin = headers.get(header::ORIGIN).and_then(|o| o.to_str().ok());
    if let Err(why) = s.browser.check(origin) {
        debug!(%addr, "websocket refused: {why}");
        return (StatusCode::FORBIDDEN, why).into_response();
    }
    let world = s.world.clone();
    upgrade.on_upgrade(move |socket| async move {
        if let Err(e) = ws_session(socket, world, addr).await {
            debug!(%addr, "websocket session ended: {e:#}");
        }
    })
}

async fn ws_session(
    mut socket: WebSocket,
    world: Arc<Mutex<World>>,
    addr: SocketAddr,
) -> anyhow::Result<()> {
    let first = tokio::time::timeout(HELLO_TIMEOUT, socket.recv()).await;
    let mut hello = match first {
        Ok(Some(Ok(Message::Binary(b)))) => match decode_frame(&b)? {
            Some((StreamMsg::Hello(h), _)) => h,
            _ => anyhow::bail!("first message was not Hello"),
        },
        _ => anyhow::bail!("no Hello"),
    };
    hello.role_request = Role::Observer;

    let (tx, mut rx) = mpsc::channel(SESSION_QUEUE);
    let (dtx, mut drx) = mpsc::channel(256);
    let close = Arc::new(Notify::new());
    let peer = Peer::WebSocket {
        datagrams: dtx,
        close: close.clone(),
        addr,
    };
    let admitted = world.lock().unwrap().admit(&hello, peer, tx);
    let id = match admitted {
        Ok(id) => id,
        Err(reason) => {
            info!(%addr, name = hello.name, "rejected: {reason}");
            let reject = encode_frame(&StreamMsg::Reject(Reject { reason }))?;
            socket.send(Message::Binary(reject.into())).await?;
            return Ok(());
        }
    };

    let result = async {
        loop {
            tokio::select! {
                m = rx.recv() => match m {
                    Some(m) => socket.send(Message::Binary(encode_frame(&m)?.into())).await?,
                    None => return Ok(()),
                },
                Some(d) = drx.recv() => socket.send(Message::Binary(d)).await?,
                _ = close.notified() => return Ok(()),
                m = socket.recv() => match m {
                    Some(Ok(Message::Binary(b))) if b.starts_with(&MAGIC) => {
                        if let Ok(d) = decode_datagram(&b) {
                            world.lock().unwrap().on_datagram(id, d);
                        }
                    }
                    Some(Ok(Message::Binary(b))) => {
                        if let Some((msg, _)) = decode_frame(&b)? {
                            world.lock().unwrap().on_stream(id, msg);
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => return Ok(()),
                    Some(Ok(_)) => {}
                    Some(Err(e)) => return Err(e.into()),
                },
            }
        }
    }
    .await;
    world.lock().unwrap().remove_session(id);
    result
}
