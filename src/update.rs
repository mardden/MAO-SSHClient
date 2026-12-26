//! Asks GitHub which version was published last. Nothing about the person or the computer is sent,
//! and nothing is downloaded: the person gets the page with the packages for every system.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

pub const RELEASES: &str = "https://github.com/mardden/MAO-SSHClient/releases";
const TIMEOUT: Duration = Duration::from_secs(15);

type Version = (u64, u64, u64);

/// What is known about newer versions.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum State {
    #[default]
    Unknown,
    Checking,
    /// This is the newest one.
    Current,
    /// This version can be downloaded.
    Newer(String),
    Failed(String),
}

fn version(text: &str) -> Option<Version> {
    let mut parts = text.split('.').map(|p| p.parse().ok());
    let found = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(found)
}

/// The page to download it from. `version` came through `check`, so it only has numbers.
pub fn page(version: &str) -> String {
    format!("{RELEASES}/tag/v{version}")
}

/// Blocks. `releases` is the page of releases: its `latest` sends the browser to the newest one,
/// which tells the version without the hourly limit GitHub's API has for each network.
pub fn check(releases: &str, current: &str) -> Result<State> {
    let tls = TlsConfig::builder()
        .provider(TlsProvider::Rustls)
        .root_certs(RootCerts::PlatformVerifier)
        .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
        .build();
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(TIMEOUT))
        .max_redirects(0)
        .max_redirects_will_error(false)
        .http_status_as_error(false)
        .user_agent("mao-sshclient")
        .tls_config(tls)
        .build()
        .new_agent();
    let reply = agent.get(format!("{releases}/latest")).call().map_err(|e| {
        anyhow!(trf!("não foi possível falar com o GitHub: {e}", "could not talk to GitHub: {e}"))
    })?;
    let to = reply.headers().get("location").and_then(|l| l.to_str().ok()).unwrap_or_default();
    let Some(latest) = to.rsplit_once("/tag/v").and_then(|(_, v)| version(v)) else {
        bail!(tr!("o GitHub não informou a última versão", "GitHub did not say which version is the latest"));
    };
    if version(current).is_some_and(|c| latest > c) {
        let (a, b, c) = latest;
        return Ok(State::Newer(format!("{a}.{b}.{c}")));
    }
    Ok(State::Current)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    /// Answers one request the way GitHub does.
    fn github(answer: &'static str) -> String {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/releases", server.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut c, _) = server.accept().unwrap();
            let mut request = [0; 4096];
            let n = c.read(&mut request).unwrap();
            assert!(request[..n].starts_with(b"GET /releases/latest "));
            c.write_all(format!("HTTP/1.1 {answer}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes()).unwrap();
        });
        address
    }

    #[test]
    fn versions_are_compared_as_numbers() {
        assert!(version("0.42.10") > version("0.42.9"));
        assert!(version("1.0.0") > version("0.99.99"));
        for bad in ["", "1.2", "1.2.3.4", "1.2.x", "1.2.3-beta", "1.2.3/../x"] {
            assert_eq!(version(bad), None, "{bad}");
        }
        assert!(version(env!("CARGO_PKG_VERSION")).is_some(), "this version can be compared");
    }

    #[test]
    fn the_latest_release_is_found() {
        let found = "302 Found\r\nLocation: https://github.com/x/y/releases/tag/v0.43.0";
        assert_eq!(check(&github(found), "0.42.9").unwrap(), State::Newer("0.43.0".into()));
        assert_eq!(check(&github(found), "0.43.0").unwrap(), State::Current);
        assert_eq!(check(&github(found), "0.44.0").unwrap(), State::Current, "never an older one");
    }

    #[test]
    fn a_strange_answer_is_an_error() {
        // No release yet, a login page of the network, a server error.
        for odd in ["302 Found\r\nLocation: https://github.com/x/y/releases", "302 Found\r\nLocation: http://portal/login", "200 OK", "500 Oops"] {
            assert!(check(&github(odd), "0.1.0").is_err(), "{odd}");
        }
    }
}
