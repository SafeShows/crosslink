//! Crosslink dedicated server: QUIC for game clients, WebTransport and HTTPS (page, API,
//! WebSocket fallback) for browsers. Self-signed certificate mode only for now.

pub mod cert;
pub mod config;
mod web;
mod world;
mod wt;

use anyhow::{Context, Result, bail};
use config::Config;
use crosslink_client::{ConnectLink, read_frame};
use crosslink_protocol::*;
use quinn::Endpoint;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc;
use tracing::{debug, info};
use world::{Peer, World};

const HELLO_TIMEOUT: Duration = Duration::from_secs(10);
const CLOCK_INTERVAL: Duration = Duration::from_millis(200);

/// Who may open a browser session (WebTransport or WebSocket).
pub struct Browser {
    /// Set by `--dev-no-auth`: browsers may watch without logging in (logins come in M9).
    pub open: bool,
    /// Allowed `Origin` values (PLAN §5.5).
    pub origins: Vec<String>,
}

impl Browser {
    fn check(&self, origin: Option<&str>) -> Result<(), String> {
        if !self.open {
            return Err("browser access needs a login, which comes later; start the server with --dev-no-auth to try it".into());
        }
        match origin {
            Some(o) if self.origins.iter().any(|a| a == o) => Ok(()),
            o => Err(format!("origin {o:?} not allowed")),
        }
    }
}

pub struct Server {
    endpoint: Endpoint,
    wt: wtransport::Endpoint<wtransport::endpoint::endpoint_side::Server>,
    https: std::net::TcpListener,
    https_tls: Arc<rustls::ServerConfig>,
    world: Arc<Mutex<World>>,
    pub link: ConnectLink,
    pub cert_expires: time::OffsetDateTime,
    /// Allow browsers without a login. Off by default.
    pub dev_no_auth: bool,
    origins: Vec<String>,
    name: String,
}

impl Server {
    pub fn bind(cfg: &Config) -> Result<Self> {
        let mut names = vec![cfg.public_host.clone()];
        if cfg.public_host != "localhost" {
            names.push("localhost".into());
        }
        let cert = cert::load_or_create_self_signed(&cfg.data_dir, &names)?;
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());

        let mut tls = rustls::ServerConfig::builder_with_provider(provider.clone())
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .with_no_client_auth()
            .with_single_cert(vec![cert.cert.clone()], cert.key.clone_key())?;
        tls.alpn_protocols = vec![ALPN.to_vec()];
        let quic = quinn::crypto::rustls::QuicServerConfig::try_from(tls)?;
        let addr = SocketAddr::new(cfg.bind, cfg.game_port);
        let endpoint = Endpoint::server(quinn::ServerConfig::with_crypto(Arc::new(quic)), addr)
            .with_context(|| format!("cannot listen on udp {addr}"))?;

        let identity = wtransport::Identity::new(
            wtransport::tls::CertificateChain::single(wtransport::tls::Certificate::from_der(
                cert.cert.to_vec(),
            )?),
            wtransport::tls::PrivateKey::from_der_pkcs8(cert.key.secret_der().to_vec()),
        );
        let wt_addr = SocketAddr::new(cfg.bind, cfg.wt_port);
        // Browsers try IPv6 first for names like `localhost` and don't fall back to IPv4 for
        // WebTransport, so "all IPv4" (the default) also listens on IPv6 here.
        let wt_builder = if cfg.bind == std::net::IpAddr::from([0, 0, 0, 0]) {
            wtransport::ServerConfig::builder()
                .with_bind_config(wtransport::config::IpBindConfig::InAddrAnyDual, cfg.wt_port)
        } else {
            wtransport::ServerConfig::builder().with_bind_address(wt_addr)
        };
        let wt = wtransport::Endpoint::server(
            wt_builder
                .with_identity(identity)
                .keep_alive_interval(Some(Duration::from_secs(5)))
                .build(),
        )
        .with_context(|| format!("cannot listen on udp {wt_addr}"))?;

        // Browsers still speak TLS 1.2 to some proxies; HTTP/1.1 only, so WebSocket upgrades work.
        let mut https_tls = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()?
            .with_no_client_auth()
            .with_single_cert(vec![cert.cert], cert.key)?;
        https_tls.alpn_protocols = vec![b"http/1.1".to_vec()];
        let web_addr = SocketAddr::new(cfg.bind, cfg.web_port);
        let https = std::net::TcpListener::bind(web_addr)
            .with_context(|| format!("cannot listen on tcp {web_addr}"))?;
        https.set_nonblocking(true)?;

        let web_port = https.local_addr()?.port();
        let mut origins: Vec<String> = names
            .iter()
            .chain(["127.0.0.1".to_string()].iter())
            .map(|h| format!("https://{h}:{web_port}"))
            .collect();
        origins.extend(cfg.web_origins.iter().cloned());

        let link = ConnectLink {
            host: cfg.public_host.clone(),
            port: endpoint.local_addr()?.port(),
            wt_port: wt.local_addr()?.port(),
            web_port,
            cert_sha256: Some(cert.sha256),
        };
        Ok(Self {
            endpoint,
            wt,
            https,
            https_tls: Arc::new(https_tls),
            // ponytail: one world per run, not persisted yet (world saves come with M7).
            world: Arc::new(Mutex::new(World::new("default".into()))),
            link,
            cert_expires: cert.expires,
            dev_no_auth: false,
            origins,
            name: cfg.name.clone(),
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.endpoint
            .local_addr()
            .expect("bound endpoint has an address")
    }

    /// The page's address, e.g. `https://localhost:50202/`.
    pub fn web_url(&self) -> String {
        format!("https://{}:{}/", self.link.host, self.link.web_port)
    }

    /// Runs until the game endpoint is closed.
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

        let browser = Arc::new(Browser {
            open: self.dev_no_auth,
            origins: self.origins,
        });
        tokio::spawn(wt::run(self.wt, self.world.clone(), browser.clone()));

        let info = web::Info {
            name: self.name,
            world_id: self.world.lock().unwrap().world_id().to_string(),
            wt_port: self.link.wt_port,
            cert_sha256: self
                .link
                .cert_sha256
                .map(|h| h.iter().map(|b| format!("{b:02x}")).collect()),
            browser_feed: browser.open,
        };
        let app = web::router(self.world.clone(), browser, info);
        let https = axum_server::from_tcp_rustls(
            self.https,
            axum_server::tls_rustls::RustlsConfig::from_config(self.https_tls),
        )?;
        tokio::spawn(async move {
            if let Err(e) = https
                .serve(app.into_make_service_with_connect_info::<SocketAddr>())
                .await
            {
                tracing::error!("https server stopped: {e}");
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

/// Admits `hello` and starts the writer for reliable messages. `None` = rejected (the
/// `Reject` has been sent).
async fn start_session<W: AsyncWrite + Unpin + Send + 'static>(
    world: &Mutex<World>,
    hello: &Hello,
    peer: Peer,
    mut send: W,
) -> Result<Option<SessionId>> {
    let (tx, mut rx) = mpsc::channel(world::SESSION_QUEUE);
    let admitted = world.lock().unwrap().admit(hello, peer.clone(), tx);
    let id = match admitted {
        Ok(id) => id,
        Err(reason) => {
            info!(addr = %peer.addr(), name = hello.name, "rejected: {reason}");
            send.write_all(&encode_frame(&StreamMsg::Reject(Reject { reason }))?)
                .await?;
            send.shutdown().await?;
            // Let the client read the Reject and close; force it after a while.
            tokio::time::sleep(Duration::from_secs(5)).await;
            peer.close("rejected");
            return Ok(None);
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
    Ok(Some(id))
}

async fn read_streams<R: AsyncRead + Unpin>(
    world: &Mutex<World>,
    id: SessionId,
    recv: &mut R,
    buf: &mut Vec<u8>,
) -> Result<()> {
    while let Some(msg) = read_frame(recv, buf).await? {
        world.lock().unwrap().on_stream(id, msg);
    }
    Ok(())
}

async fn handle(incoming: quinn::Incoming, world: Arc<Mutex<World>>) -> Result<()> {
    let conn = incoming.await?;
    let (send, mut recv) = tokio::time::timeout(HELLO_TIMEOUT, conn.accept_bi())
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
    let peer = Peer::Quic(conn.clone());
    let Some(id) = start_session(&world, &hello, peer.clone(), send).await? else {
        return Ok(());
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
        r = read_streams(&world, id, &mut recv, &mut buf) => r,
        r = datagrams => r,
    };
    world.lock().unwrap().remove_session(id);
    conn.close(0u32.into(), b"bye");
    result
}
