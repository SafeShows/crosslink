//! Crosslink dedicated server. M2: QUIC game endpoint, self-signed mode only.

pub mod cert;
pub mod config;
mod world;

use anyhow::{Context, Result, bail};
use config::Config;
use crosslink_client::{ConnectLink, read_frame};
use crosslink_protocol::*;
use quinn::Endpoint;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tracing::{debug, info};
use world::World;

const HELLO_TIMEOUT: Duration = Duration::from_secs(10);
const CLOCK_INTERVAL: Duration = Duration::from_millis(200);

pub struct Server {
    endpoint: Endpoint,
    world: Arc<Mutex<World>>,
    pub link: ConnectLink,
    pub cert_expires: time::OffsetDateTime,
}

impl Server {
    pub fn bind(cfg: &Config) -> Result<Self> {
        let mut names = vec![cfg.public_host.clone()];
        if cfg.public_host != "localhost" {
            names.push("localhost".into());
        }
        let cert = cert::load_or_create_self_signed(&cfg.data_dir, &names)?;

        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let mut tls = rustls::ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .with_no_client_auth()
            .with_single_cert(vec![cert.cert], cert.key)?;
        tls.alpn_protocols = vec![ALPN.to_vec()];
        let quic = quinn::crypto::rustls::QuicServerConfig::try_from(tls)?;
        let server_cfg = quinn::ServerConfig::with_crypto(Arc::new(quic));

        let addr = SocketAddr::new(cfg.bind, cfg.game_port);
        let endpoint = Endpoint::server(server_cfg, addr)
            .with_context(|| format!("cannot listen on udp {addr}"))?;
        let link = ConnectLink {
            host: cfg.public_host.clone(),
            port: endpoint.local_addr()?.port(),
            wt_port: cfg.wt_port,
            web_port: cfg.web_port,
            cert_sha256: Some(cert.sha256),
        };
        Ok(Self {
            endpoint,
            // ponytail: one world per run, not persisted yet (world saves come with M7).
            world: Arc::new(Mutex::new(World::new("default".into()))),
            link,
            cert_expires: cert.expires,
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.endpoint
            .local_addr()
            .expect("bound endpoint has an address")
    }

    /// Runs until the endpoint is closed.
    pub async fn run(self) -> Result<()> {
        let world = self.world.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(CLOCK_INTERVAL);
            let mut last = Instant::now();
            loop {
                tick.tick().await;
                let now = Instant::now();
                world.lock().unwrap().tick_clock((now - last).as_secs_f64());
                last = now;
            }
        });

        while let Some(incoming) = self.endpoint.accept().await {
            let world = self.world.clone();
            tokio::spawn(async move {
                if let Err(e) = handle(incoming, world).await {
                    debug!("connection ended: {e:#}");
                }
            });
        }
        Ok(())
    }
}

async fn handle(incoming: quinn::Incoming, world: Arc<Mutex<World>>) -> Result<()> {
    let conn = incoming.await?;
    let (mut send, mut recv) = tokio::time::timeout(HELLO_TIMEOUT, conn.accept_bi())
        .await
        .context("no stream opened")??;
    let mut buf = Vec::new();
    let hello = match tokio::time::timeout(HELLO_TIMEOUT, read_frame(&mut recv, &mut buf))
        .await
        .context("no Hello")??
    {
        Some(StreamMsg::Hello(h)) => h,
        _ => bail!("first frame was not Hello"),
    };

    let (tx, mut rx) = mpsc::channel(world::SESSION_QUEUE);
    let admitted = world.lock().unwrap().admit(&hello, conn.clone(), tx);
    let id = match admitted {
        Ok(id) => id,
        Err(reason) => {
            info!(addr = %conn.remote_address(), name = hello.name, "rejected: {reason}");
            send.write_all(&encode_frame(&StreamMsg::Reject(Reject { reason }))?)
                .await?;
            send.finish()?;
            // Let the client read the Reject and close; force it after a while.
            let _ = tokio::time::timeout(Duration::from_secs(5), conn.closed()).await;
            conn.close(0u32.into(), b"rejected");
            return Ok(());
        }
    };

    tokio::spawn(async move {
        while let Some(msg) = rx.recv().await {
            let Ok(bytes) = encode_frame(&msg) else {
                continue;
            };
            if send.write_all(&bytes).await.is_err() {
                break;
            }
        }
    });

    let streams = async {
        while let Some(msg) = read_frame(&mut recv, &mut buf).await? {
            world.lock().unwrap().on_stream(id, msg);
        }
        anyhow::Ok(())
    };
    let datagrams = async {
        loop {
            let bytes = conn.read_datagram().await?;
            match decode_datagram(&bytes) {
                Ok(msg) => world.lock().unwrap().on_datagram(id, msg),
                Err(e) => debug!(session = id.0, "bad datagram: {e}"),
            }
        }
        #[allow(unreachable_code)]
        anyhow::Ok(())
    };
    let result = tokio::select! {
        r = streams => r,
        r = datagrams => r,
    };
    world.lock().unwrap().remove_session(id);
    conn.close(0u32.into(), b"bye");
    result
}
