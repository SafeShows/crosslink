//! WebTransport front end for browsers (PLAN §8.1). Same messages and framing as the game
//! endpoint: one bidirectional stream opened by the browser (Hello first), plus datagrams.

use crate::world::{Peer, World};
use crate::{Browser, HELLO_TIMEOUT, read_streams, start_session};
use anyhow::{Context, Result, bail};
use crosslink_client::read_frame;
use crosslink_protocol::*;
use std::sync::{Arc, Mutex};
use tracing::debug;

pub async fn run(
    endpoint: wtransport::Endpoint<wtransport::endpoint::endpoint_side::Server>,
    world: Arc<Mutex<World>>,
    browser: Arc<Browser>,
) {
    loop {
        let incoming = endpoint.accept().await;
        let (world, browser) = (world.clone(), browser.clone());
        tokio::spawn(async move {
            if let Err(e) = session(incoming, world, browser).await {
                debug!("webtransport session ended: {e:#}");
            }
        });
    }
}

async fn session(
    incoming: wtransport::endpoint::IncomingSession,
    world: Arc<Mutex<World>>,
    browser: Arc<Browser>,
) -> Result<()> {
    let request = incoming.await?;
    if let Err(why) = browser.check(request.origin()) {
        debug!(addr = %request.remote_address(), "webtransport refused: {why}");
        request.forbidden().await;
        return Ok(());
    }
    let conn = request.accept().await?;
    let (send, mut recv) = tokio::time::timeout(HELLO_TIMEOUT, conn.accept_bi())
        .await
        .context("no stream opened")??;
    let mut buf = Vec::new();
    let mut hello = match tokio::time::timeout(HELLO_TIMEOUT, read_frame(&mut recv, &mut buf))
        .await
        .context("no Hello")??
    {
        Some(StreamMsg::Hello(h)) => h,
        _ => bail!("first frame was not Hello"),
    };
    // Browsers only watch until logins exist (M9).
    hello.role_request = Role::Observer;
    let peer = Peer::WebTransport(conn.clone());
    let Some(id) = start_session(&world, &hello, peer.clone(), send).await? else {
        return Ok(());
    };
    let datagrams = async {
        loop {
            let d = conn.receive_datagram().await?;
            if let Ok(msg) = decode_datagram(&d.payload()) {
                world.lock().unwrap().on_datagram(id, msg);
            }
        }
        #[allow(unreachable_code)]
        anyhow::Ok(())
    };
    let result = tokio::select! {
        r = read_streams(&world, id, &mut recv, &mut buf) => r,
        r = datagrams => r,
    };
    world.lock().unwrap().remove_session(id);
    peer.close("bye");
    result
}
