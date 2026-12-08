//! M5: browsers watch over WebTransport and the WebSocket fallback, and are refused without
//! `--dev-no-auth` or from a foreign origin.

use anyhow::{Context, Result};
use crosslink_client::{Client, ConnectLink};
use crosslink_protocol::*;
use crosslink_server::{Server, config::Config};
use futures_util::{SinkExt, StreamExt};
use std::sync::Arc;
use std::time::Duration;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};

const T: Duration = Duration::from_secs(5);

async fn start(dev_no_auth: bool) -> (ConnectLink, tempfile::TempDir) {
    start_on(dev_no_auth, [127, 0, 0, 1].into()).await
}

async fn start_on(dev_no_auth: bool, bind: std::net::IpAddr) -> (ConnectLink, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let (mut cfg, _) = Config::load_or_create(&dir.path().join("crosslink.toml")).unwrap();
    cfg.public_host = "127.0.0.1".into();
    cfg.bind = bind;
    (cfg.game_port, cfg.wt_port, cfg.web_port) = (0, 0, 0);
    let mut server = Server::bind(&cfg).unwrap();
    server.dev_no_auth = dev_no_auth;
    let link = server.link.clone();
    tokio::spawn(server.run());
    (link, dir)
}

fn origin(link: &ConnectLink) -> String {
    format!("https://127.0.0.1:{}", link.web_port)
}

fn hello(name: &str) -> StreamMsg {
    StreamMsg::Hello(Hello {
        protocol: PROTOCOL_VERSION,
        ksa_build: String::new(),
        mods: vec![],
        // Asks for Pilot; browsers are always made Observers.
        role_request: Role::Pilot,
        name: name.into(),
        auth: None,
    })
}

/// A game client that flies craft 7 and keeps sending states.
async fn pilot(link: &ConnectLink) -> Result<()> {
    let mut c = Client::connect(
        link,
        Hello {
            protocol: PROTOCOL_VERSION,
            ksa_build: "test".into(),
            mods: vec![],
            role_request: Role::Pilot,
            name: "pilot".into(),
            auth: None,
        },
    )
    .await?;
    c.send(&StreamMsg::CraftDefinition(CraftDefinition {
        craft_id: CraftId(7),
        ut: 0.0,
        gz_bytes: vec![1, 2, 3],
    }))
    .await?;
    tokio::spawn(async move {
        for seq in 1.. {
            let st = CraftState {
                craft_id: CraftId(7),
                owner: None,
                seq,
                ut: seq as f64,
                body_id: BodyId(3),
                pos_fixed: [0.0; 3],
                vel_fixed: [0.0; 3],
                pos_inertial: [6.8e6, 0.0, 0.0],
                vel_inertial: [0.0, 7.7e3, 0.0],
                attitude: [0.0, 0.0, 0.0, 1.0],
                spin: [0.0; 3],
                on_rails: true,
                landed: false,
                flags: 0,
            };
            if c.send_datagram(&Datagram::CraftState(st)).is_err() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    });
    Ok(())
}

fn wt_client(
    link: &ConnectLink,
) -> wtransport::Endpoint<wtransport::endpoint::endpoint_side::Client> {
    let cfg = wtransport::ClientConfig::builder()
        .with_bind_default()
        .with_server_certificate_hashes([wtransport::tls::Sha256Digest::new(
            link.cert_sha256.unwrap(),
        )])
        .build();
    wtransport::Endpoint::client(cfg).unwrap()
}

async fn wt_connect(link: &ConnectLink, origin: &str) -> Result<wtransport::Connection> {
    wt_connect_to(link, "127.0.0.1", origin).await
}

async fn wt_connect_to(
    link: &ConnectLink,
    host: &str,
    origin: &str,
) -> Result<wtransport::Connection> {
    let url = format!("https://{host}:{}/", link.wt_port);
    let opts = wtransport::endpoint::ConnectOptions::builder(url)
        .add_header("origin", origin)
        .build();
    Ok(timeout(T, wt_client(link).connect(opts)).await??)
}

#[tokio::test]
async fn webtransport_browser_sees_craft() -> Result<()> {
    let (link, _dir) = start(true).await;
    pilot(&link).await?;
    let conn = wt_connect(&link, &origin(&link)).await?;
    let (mut send, mut recv) = conn.open_bi().await?.await?;
    send.write_all(&encode_frame(&hello("browser"))?).await?;

    let mut buf = Vec::new();
    let mut next = async || {
        timeout(T, crosslink_client::read_frame(&mut recv, &mut buf))
            .await?
            .and_then(|m| m.context("stream ended"))
    };
    match next().await? {
        StreamMsg::Welcome(w) => assert_eq!(w.granted_role, Role::Observer),
        m => panic!("expected Welcome, got {m:?}"),
    }
    assert!(matches!(next().await?, StreamMsg::CraftDefinition(d) if d.craft_id == CraftId(7)));

    let state = timeout(T, async {
        loop {
            let d = conn.receive_datagram().await?;
            if let Datagram::CraftState(s) = decode_datagram(&d.payload())? {
                return anyhow::Ok(s);
            }
        }
    })
    .await??;
    assert_eq!(state.craft_id, CraftId(7));
    Ok(())
}

async fn ws_connect(
    link: &ConnectLink,
    origin: &str,
) -> Result<
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
> {
    let mut req = format!("wss://127.0.0.1:{}/ws", link.web_port).into_client_request()?;
    req.headers_mut().insert("origin", origin.parse()?);
    let tls = crosslink_client::pinned_tls_config(link.cert_sha256.unwrap())?;
    let (ws, _) = timeout(
        T,
        tokio_tungstenite::connect_async_tls_with_config(
            req,
            None,
            false,
            Some(tokio_tungstenite::Connector::Rustls(Arc::new(tls))),
        ),
    )
    .await??;
    Ok(ws)
}

#[tokio::test]
async fn websocket_browser_sees_craft() -> Result<()> {
    let (link, _dir) = start(true).await;
    pilot(&link).await?;
    let mut ws = ws_connect(&link, &origin(&link)).await?;
    ws.send(Message::Binary(encode_frame(&hello("browser"))?.into()))
        .await?;

    let (mut welcomed, mut defined, mut state) = (false, false, false);
    timeout(T, async {
        while !(welcomed && defined && state) {
            let Some(Message::Binary(b)) = ws.next().await.transpose()? else {
                continue;
            };
            if b.starts_with(&MAGIC) {
                state |= matches!(decode_datagram(&b)?, Datagram::CraftState(s) if s.craft_id == CraftId(7));
            } else {
                match decode_frame(&b)?.context("partial frame")?.0 {
                    StreamMsg::Welcome(w) => {
                        assert_eq!(w.granted_role, Role::Observer);
                        welcomed = true;
                    }
                    StreamMsg::CraftDefinition(d) => defined |= d.craft_id == CraftId(7),
                    _ => {}
                }
            }
        }
        anyhow::Ok(())
    })
    .await??;
    Ok(())
}

#[tokio::test]
async fn browsers_refused_without_dev_no_auth_or_from_other_origins() -> Result<()> {
    let (closed, _d1) = start(false).await;
    assert!(wt_connect(&closed, &origin(&closed)).await.is_err());
    assert!(ws_connect(&closed, &origin(&closed)).await.is_err());

    let (open, _d2) = start(true).await;
    assert!(wt_connect(&open, "https://evil.example").await.is_err());
    assert!(ws_connect(&open, "https://evil.example").await.is_err());
    // The page's own origin works.
    assert!(ws_connect(&open, &origin(&open)).await.is_ok());
    Ok(())
}

/// Browsers resolve `localhost` to ::1 first and don't fall back to IPv4 for WebTransport.
#[tokio::test]
async fn webtransport_listens_on_ipv6_too_by_default() -> Result<()> {
    let (link, _dir) = start_on(true, [0, 0, 0, 0].into()).await;
    wt_connect_to(&link, "[::1]", &origin(&link)).await?;
    wt_connect_to(&link, "127.0.0.1", &origin(&link)).await?;
    Ok(())
}
