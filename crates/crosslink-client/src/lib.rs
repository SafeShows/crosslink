//! Game-side QUIC client shared by the bot, the mod and the server's tests.
//!
//! Only self-signed servers (cert hash in the connect link) are supported for now;
//! TOFU pinning and CA-signed certs come with the other cert modes (PLAN §5.5, M10).

use anyhow::{Context, Result, bail};
use crosslink_protocol::*;
use quinn::{Connection, Endpoint, RecvStream, SendStream};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};
use sha2::{Digest, Sha256};
use std::fmt;
use std::net::SocketAddr;
use std::str::FromStr;
use std::sync::Arc;

pub mod link;
pub use link::ConnectLink;

/// SHA-256 of a DER certificate, as used in connect links and WebTransport
/// `serverCertificateHashes`.
pub fn cert_sha256(der: &[u8]) -> [u8; 32] {
    Sha256::digest(der).into()
}

pub struct Client {
    pub conn: Connection,
    pub welcome: Welcome,
    send: SendStream,
    recv: RecvStream,
    buf: Vec<u8>,
    _endpoint: Endpoint,
}

impl Client {
    /// Connects, sends `hello` and waits for `Welcome`. A `Reject` becomes an error with its reason.
    pub async fn connect(link: &ConnectLink, hello: Hello) -> Result<Self> {
        let Some(hash) = link.cert_sha256 else {
            bail!(
                "connect link has no #sha256= cert hash (only self-signed servers are supported yet)"
            );
        };
        let addrs: Vec<SocketAddr> = tokio::net::lookup_host((link.host.as_str(), link.port))
            .await
            .with_context(|| format!("cannot resolve {}", link.host))?
            .collect();

        let mut tls = pinned_tls_config(hash)?;
        tls.alpn_protocols = vec![ALPN.to_vec()];
        let quic = quinn::crypto::rustls::QuicClientConfig::try_from(tls)?;
        let mut cfg = quinn::ClientConfig::new(Arc::new(quic));
        let mut transport = quinn::TransportConfig::default();
        transport.keep_alive_interval(Some(std::time::Duration::from_secs(5)));
        cfg.transport_config(Arc::new(transport));

        // A name can resolve to addresses the server does not listen on (e.g. `localhost` ->
        // ::1 first on Windows while the server is IPv4-only), so try each one in turn.
        let mut last_err = anyhow::anyhow!("{} resolved to no addresses", link.host);
        let mut found = None;
        for addr in addrs {
            match try_connect(addr, cfg.clone()).await {
                Ok(ok) => {
                    found = Some(ok);
                    break;
                }
                Err(e) => last_err = e.context(format!("connecting to {addr}")),
            }
        }
        let Some((endpoint, conn)) = found else {
            return Err(last_err);
        };

        let (send, recv) = conn.open_bi().await?;
        let mut client = Self {
            conn,
            welcome: Welcome {
                session_id: SessionId(0),
                granted_role: Role::Observer,
                server_time: 0.0,
                world_id: String::new(),
            },
            send,
            recv,
            buf: Vec::new(),
            _endpoint: endpoint,
        };
        client.send(&StreamMsg::Hello(hello)).await?;
        match client.recv().await? {
            StreamMsg::Welcome(w) => client.welcome = w,
            StreamMsg::Reject(r) => {
                client.conn.close(0u32.into(), b"rejected");
                bail!(Rejected(r.reason));
            }
            other => bail!("expected Welcome, got {other:?}"),
        }
        Ok(client)
    }

    pub async fn send(&mut self, msg: &StreamMsg) -> Result<()> {
        self.send.write_all(&encode_frame(msg)?).await?;
        Ok(())
    }

    /// Next reliable message from the server.
    pub async fn recv(&mut self) -> Result<StreamMsg> {
        read_frame(&mut self.recv, &mut self.buf)
            .await?
            .context("server closed the stream")
    }

    pub fn send_datagram(&self, msg: &Datagram) -> Result<()> {
        self.conn.send_datagram(encode_datagram(msg)?.into())?;
        Ok(())
    }

    pub async fn recv_datagram(&self) -> Result<Datagram> {
        Ok(decode_datagram(&self.conn.read_datagram().await?)?)
    }
}

/// TLS 1.3 client config that accepts exactly the certificate with SHA-256 `hash` (no ALPN set).
pub fn pinned_tls_config(hash: [u8; 32]) -> Result<rustls::ClientConfig> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    Ok(
        rustls::ClientConfig::builder_with_provider(provider.clone())
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(PinnedCert { hash, provider }))
            .with_no_client_auth(),
    )
}

const CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(4);

async fn try_connect(addr: SocketAddr, cfg: quinn::ClientConfig) -> Result<(Endpoint, Connection)> {
    let bind: SocketAddr = if addr.is_ipv6() {
        "[::]:0"
    } else {
        "0.0.0.0:0"
    }
    .parse()?;
    let mut endpoint = Endpoint::client(bind)?;
    endpoint.set_default_client_config(cfg);
    // The name is not checked (the hash is); it only has to be a valid SNI value.
    let connecting = endpoint.connect(addr, "crosslink")?;
    let conn = tokio::time::timeout(CONNECT_TIMEOUT, connecting)
        .await
        .context("no answer")??;
    Ok((endpoint, conn))
}

/// Reads one frame from a stream (QUIC or WebTransport), using `buf` to keep leftover bytes
/// between calls. `Ok(None)` = clean end of stream.
pub async fn read_frame<R: tokio::io::AsyncRead + Unpin>(
    recv: &mut R,
    buf: &mut Vec<u8>,
) -> Result<Option<StreamMsg>> {
    use tokio::io::AsyncReadExt;
    loop {
        if let Some((msg, used)) = decode_frame(buf)? {
            buf.drain(..used);
            return Ok(Some(msg));
        }
        buf.reserve(64 * 1024);
        if recv.read_buf(buf).await? == 0 {
            if buf.is_empty() {
                return Ok(None);
            }
            bail!("stream ended in the middle of a frame");
        }
    }
}

/// The server refused the connection; the reason is meant for the user.
#[derive(Debug)]
pub struct Rejected(pub String);

impl fmt::Display for Rejected {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "server rejected the connection: {}", self.0)
    }
}

impl std::error::Error for Rejected {}

/// Accepts exactly the certificate whose SHA-256 matches; signatures are still verified.
#[derive(Debug)]
struct PinnedCert {
    hash: [u8; 32],
    provider: Arc<rustls::crypto::CryptoProvider>,
}

impl ServerCertVerifier for PinnedCert {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if cert_sha256(end_entity) == self.hash {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::ApplicationVerificationFailure,
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        // QUIC is TLS 1.3 only.
        Err(rustls::Error::PeerIncompatible(
            rustls::PeerIncompatible::Tls12NotOffered,
        ))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

impl FromStr for ConnectLink {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Self> {
        link::parse(s)
    }
}
