//! Self-signed mode (PLAN §8.3): ECDSA P-256, valid < 14 days (WebTransport
//! `serverCertificateHashes` limit), kept in the data dir so the connect link stays the
//! same across restarts, and replaced at startup when it has < 2 days left.

use anyhow::{Context, Result};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use std::path::Path;
use time::{Duration, OffsetDateTime};

pub struct Cert {
    pub cert: CertificateDer<'static>,
    pub key: PrivateKeyDer<'static>,
    pub sha256: [u8; 32],
    pub expires: OffsetDateTime,
}

const VALIDITY: Duration = Duration::days(13);
const RENEW_BEFORE: Duration = Duration::days(2);

// ponytail: renewed at startup only; a server running > 11 days serves an expiring cert.
// Hot rotation (and refreshing the hash for browsers) comes with the cert-mode work in M10.
pub fn load_or_create_self_signed(data_dir: &Path, names: &[String]) -> Result<Cert> {
    let (cert_p, key_p, exp_p) = (
        data_dir.join("selfsigned.cert.der"),
        data_dir.join("selfsigned.key.der"),
        data_dir.join("selfsigned.expires"),
    );
    if let Ok(cert) = load(&cert_p, &key_p, &exp_p)
        && cert.expires - OffsetDateTime::now_utc() > RENEW_BEFORE
    {
        return Ok(cert);
    }

    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)?;
    let mut params = rcgen::CertificateParams::new(names.to_vec())?;
    let now = OffsetDateTime::now_utc();
    params.not_before = now - Duration::hours(1);
    params.not_after = now + VALIDITY;
    let cert = params.self_signed(&key)?;

    std::fs::write(&cert_p, cert.der())?;
    write_private(&key_p, &key.serialize_der())?;
    std::fs::write(&exp_p, params.not_after.unix_timestamp().to_string())?;
    load(&cert_p, &key_p, &exp_p).context("reading back the new certificate")
}

fn load(cert_p: &Path, key_p: &Path, exp_p: &Path) -> Result<Cert> {
    let cert = CertificateDer::from(std::fs::read(cert_p)?);
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(std::fs::read(key_p)?));
    let expires =
        OffsetDateTime::from_unix_timestamp(std::fs::read_to_string(exp_p)?.trim().parse()?)?;
    Ok(Cert {
        sha256: crosslink_client::cert_sha256(&cert),
        cert,
        key,
        expires,
    })
}

/// Writes a file only the current user can read (on Unix; Windows ACLs inherit the folder's).
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    opts.open(path)?.write_all(bytes)
}
