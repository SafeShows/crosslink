//! `crosslink://host:port?wt=50201&web=50202#sha256=<hex>` (PLAN §4).

use anyhow::{Context, Result, bail};
use crosslink_protocol::{DEFAULT_GAME_PORT, DEFAULT_HTTPS_PORT, DEFAULT_WT_PORT};
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectLink {
    /// Hostname or IP; IPv6 without brackets.
    pub host: String,
    pub port: u16,
    pub wt_port: u16,
    pub web_port: u16,
    /// Only in self-signed mode.
    pub cert_sha256: Option<[u8; 32]>,
}

impl fmt::Display for ConnectLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let host = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        write!(
            f,
            "crosslink://{host}:{}?wt={}&web={}",
            self.port, self.wt_port, self.web_port
        )?;
        if let Some(h) = &self.cert_sha256 {
            f.write_str("#sha256=")?;
            for b in h {
                write!(f, "{b:02x}")?;
            }
        }
        Ok(())
    }
}

pub(crate) fn parse(s: &str) -> Result<ConnectLink> {
    let rest = s
        .trim()
        .strip_prefix("crosslink://")
        .context("connect link must start with crosslink://")?;
    let (rest, fragment) = rest.split_once('#').unwrap_or((rest, ""));
    let (authority, query) = rest.split_once('?').unwrap_or((rest, ""));
    let authority = authority.trim_end_matches('/');

    let (host, port) = if let Some(v6) = authority.strip_prefix('[') {
        let (h, p) = v6.split_once(']').context("unclosed [ in host")?;
        (h, p.strip_prefix(':'))
    } else {
        match authority.rsplit_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (authority, None),
        }
    };
    if host.is_empty() {
        bail!("connect link has no host");
    }
    let port_of = |p: &str| p.parse::<u16>().with_context(|| format!("bad port {p:?}"));

    let mut link = ConnectLink {
        host: host.to_owned(),
        port: port.map(port_of).transpose()?.unwrap_or(DEFAULT_GAME_PORT),
        wt_port: DEFAULT_WT_PORT,
        web_port: DEFAULT_HTTPS_PORT,
        cert_sha256: None,
    };
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        match pair.split_once('=') {
            Some(("wt", v)) => link.wt_port = port_of(v)?,
            Some(("web", v)) => link.web_port = port_of(v)?,
            _ => {} // unknown keys are ignored for forward compatibility
        }
    }
    if let Some(hex) = fragment.strip_prefix("sha256=") {
        link.cert_sha256 = Some(parse_hex32(hex)?);
    }
    Ok(link)
}

fn parse_hex32(s: &str) -> Result<[u8; 32]> {
    if s.len() != 64 || !s.is_ascii() {
        bail!("cert hash must be 64 hex characters");
    }
    let mut out = [0; 32];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).context("cert hash is not hex")?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_defaults() {
        let link = ConnectLink {
            host: "play.example.org".into(),
            port: 1,
            wt_port: 2,
            web_port: 3,
            cert_sha256: Some([0xab; 32]),
        };
        assert_eq!(parse(&link.to_string()).unwrap(), link);

        let v6 = ConnectLink {
            host: "::1".into(),
            cert_sha256: None,
            ..link
        };
        assert_eq!(v6.to_string(), "crosslink://[::1]:1?wt=2&web=3");
        assert_eq!(parse(&v6.to_string()).unwrap(), v6);

        let bare = parse("crosslink://host").unwrap();
        assert_eq!(
            (bare.port, bare.wt_port, bare.web_port),
            (50200, 50201, 50202)
        );
    }

    #[test]
    fn rejects_bad_links() {
        for bad in [
            "http://x",
            "crosslink://",
            "crosslink://h:99999",
            "crosslink://h#sha256=abc",
            "crosslink://[::1",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }
}
