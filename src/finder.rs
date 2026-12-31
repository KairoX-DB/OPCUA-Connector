//! Finding KairoX on the network, and asking it for access with one request.

use crate::app::App;
use crate::config::Kairox;
use crate::sender::{explain, http_client};
use parking_lot::Mutex;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use serde::{Deserialize, Serialize};
use serde_json::{Value as J, json};
use sha2::{Digest, Sha256};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

/// Where KairoX servers listen for a search. The question is padded: they
/// answer only when the answer is not larger than it.
const GROUP: (Ipv4Addr, u16) = (Ipv4Addr::new(239, 255, 42, 99), 8093);
const QUESTION: &str = "KAIROX-SERVERS 1 ";
const QUESTION_LEN: usize = 1024;
const SEARCH: Duration = Duration::from_secs(3);
const POLL: Duration = Duration::from_secs(2);

/// What a KairoX server says about itself.
#[derive(Debug, Clone, Deserialize)]
struct About {
    product: String,
    #[serde(default)]
    id: String,
    name: String,
    cluster: Option<String>,
    http_port: u16,
    https: bool,
    version: String,
    needs_key: bool,
    web_ui: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Found {
    pub url: String,
    pub name: String,
    pub cluster: Option<String>,
    pub version: String,
}

/// KairoX servers that answer on the networks of this computer.
pub async fn search() -> Vec<Found> {
    let ifaces: Vec<Ipv4Addr> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|i| match i.ip() {
            IpAddr::V4(a) if !a.is_loopback() && !a.is_link_local() => Some(a),
            _ => None,
        })
        .collect();
    let answers = futures::future::join_all(ifaces.into_iter().map(search_on)).await;
    list(answers.into_iter().flatten().collect())
}

/// One entry per server: one with two addresses answers twice.
fn list(answers: Vec<(IpAddr, About)>) -> Vec<Found> {
    let mut seen: Vec<String> = Vec::new();
    let mut out: Vec<Found> = Vec::new();
    for (ip, a) in answers.into_iter().filter(|(_, a)| a.product == "kairox") {
        let url = format!("{}://{}", if a.https { "https" } else { "http" }, SocketAddr::new(ip, a.http_port));
        if out.iter().any(|f| f.url == url) || (!a.id.is_empty() && seen.contains(&a.id)) {
            continue;
        }
        seen.push(a.id);
        out.push(Found { url, name: a.name, cluster: a.cluster, version: a.version });
    }
    out.sort_by(|a, b| (&a.name, &a.url).cmp(&(&b.name, &b.url)));
    out
}

async fn search_on(iface: Ipv4Addr) -> Vec<(IpAddr, About)> {
    let mut out = Vec::new();
    let Ok(sock) = tokio::net::UdpSocket::bind((iface, 0)).await else { return out };
    let _ = sock.set_multicast_ttl_v4(1);
    // Without this the system sends every search out of one network card.
    let _ = socket2::SockRef::from(&sock).set_multicast_if_v4(&iface);
    let question = format!("{QUESTION:<QUESTION_LEN$}");
    let until = tokio::time::Instant::now() + SEARCH;
    let mut buf = vec![0u8; 8192];
    // Asked twice, in case the first packet is lost.
    for wait in [SEARCH / 3, SEARCH] {
        let _ = sock.send_to(question.as_bytes(), GROUP).await;
        let end = (tokio::time::Instant::now() + wait).min(until);
        while let Ok(Ok((n, from))) = tokio::time::timeout_at(end, sock.recv_from(&mut buf)).await {
            if let Ok(a) = serde_json::from_slice(&buf[..n]) {
                out.push((from.ip(), a));
            }
        }
    }
    out
}

/// A request for access, as the page shows it.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Asked {
    /// An administrator of KairoX must accept; both pages show `code`.
    /// `web_ui`: the pages of KairoX are at `url` too.
    Waiting {
        url: String,
        code: String,
        expires_ms: i64,
        web_ui: bool,
    },
    /// KairoX uses a certificate that this computer does not know.
    Certificate {
        url: String,
        fingerprint: String,
        pem: String,
    },
    Connected {
        url: String,
    },
    Failed {
        url: String,
        problem: String,
    },
}

/// The request that is waiting, if any, and the task that follows it.
#[derive(Default)]
pub struct Asking {
    state: Mutex<Option<Asked>>,
    task: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl Asking {
    pub fn state(&self) -> Option<Asked> {
        self.state.lock().clone()
    }

    pub fn stop(&self) {
        if let Some(t) = self.task.lock().take() {
            t.abort();
        }
        *self.state.lock() = None;
    }

    fn set(&self, a: Asked) -> Asked {
        *self.state.lock() = Some(a.clone());
        a
    }
}

const BY_HAND: &str = "It may be an older version, or its administrator turned requests off. Paste an API key instead.";

async fn answer(r: reqwest::Response) -> Result<J, (u16, String)> {
    let code = r.status().as_u16();
    let body: J = r.json().await.unwrap_or_default();
    if (200..300).contains(&code) {
        return Ok(body);
    }
    Err((code, body["errors"][0].as_str().map_or_else(|| format!("KairoX answered {code}."), String::from)))
}

/// A name KairoX takes: letters, digits, spaces, dots, dashes, underscores.
fn plain(name: &str) -> String {
    let s: String =
        name.chars().map(|c| if c.is_ascii_alphanumeric() || " ._-".contains(c) { c } else { '-' }).collect();
    s.chars().take(64).collect()
}

/// Connect to the KairoX at `k.url`: at once when it needs no key, else with
/// a request that is followed until someone answers it.
pub async fn ask(app: &Arc<App>, k: Kairox) -> Result<Asked, String> {
    app.asking.stop();
    let url = k.url.clone();
    let http = http_client(&k)?;
    let sent = http.get(format!("{url}/api/v1/connectors/about")).timeout(Duration::from_secs(10)).send().await;
    let about: About = match sent {
        Ok(r) => {
            let v = answer(r)
                .await
                .map_err(|_| format!("This server does not take requests from connectors. {BY_HAND}"))?;
            serde_json::from_value(v)
                .ok()
                .filter(|a: &About| a.product == "kairox")
                .ok_or("This is not a KairoX server.")?
        }
        Err(e) => {
            let why = explain(&e);
            // Never send anything to a server that is not trusted: only look
            // at its certificate, and let the person decide.
            if url.starts_with("https://")
                && k.ca_pem.is_none()
                && let Ok((fingerprint, pem)) = certificate(&url).await
            {
                return Ok(Asked::Certificate { url, fingerprint, pem });
            }
            return Err(why);
        }
    };
    if !about.needs_key {
        app.set_kairox(Kairox { key: String::new(), ..k }).await?;
        return Ok(app.asking.set(Asked::Connected { url }));
    }
    let cfg = app.cfg();
    let mut body = json!({
        "name": plain(&cfg.name), "kind": "OPC UA", "version": env!("CARGO_PKG_VERSION"), "prefix": cfg.prefix,
        // Alarms too, in streams under the prefix.
        "events": true,
    });
    let to = format!("{url}/api/v1/connectors/requests");
    let mut r = answer(http.post(&to).json(&body).send().await.map_err(|e| explain(&e))?).await;
    if matches!(r, Err((400 | 422, _))) {
        // An older KairoX may not know that field. Readings work without it,
        // and sending alarms says what is missing.
        body.as_object_mut().expect("an object").remove("events");
        r = answer(http.post(&to).json(&body).send().await.map_err(|e| explain(&e))?).await;
    }
    let v = r.map_err(|e| format!("KairoX refused the request: {}", e.1))?;
    let (Some(id), Some(token), Some(code), Some(expires_ms)) =
        (v["id"].as_str(), v["token"].as_str(), v["code"].as_str(), v["expires"].as_i64())
    else {
        return Err("KairoX sent an answer this connector does not understand.".into());
    };
    let at = format!("{url}/api/v1/connectors/requests/{id}/key");
    let asked = app.asking.set(Asked::Waiting { url, code: code.into(), expires_ms, web_ui: about.web_ui });
    let task = tokio::spawn(follow(app.clone(), k, http, at, token.to_string(), expires_ms));
    *app.asking.task.lock() = Some(task);
    Ok(asked)
}

/// Ask how the request stands until it is answered or ends.
async fn follow(app: Arc<App>, k: Kairox, http: reqwest::Client, at: String, token: String, expires_ms: i64) {
    let url = k.url.clone();
    let failed = |problem: &str| Asked::Failed { url: url.clone(), problem: problem.into() };
    let end = loop {
        tokio::time::sleep(POLL).await;
        // KairoX away for a moment is no reason to give up.
        let got = match http.post(&at).json(&json!({ "token": token })).send().await {
            Ok(r) => answer(r).await,
            Err(_) => Err((0, String::new())),
        };
        match got {
            Ok(v) if v["state"] == "waiting" => {}
            Ok(v) if v["state"] == "declined" => break failed("The administrator of KairoX declined the request."),
            Ok(v) => {
                let Some(key) = v["key"].as_str() else { break failed("KairoX sent no key. Ask again.") };
                match app.set_kairox(Kairox { key: key.into(), ..k.clone() }).await {
                    Ok(()) => break Asked::Connected { url: url.clone() },
                    Err(e) => break failed(&format!("Accepted, but the test reading did not get through. {e}")),
                }
            }
            Err((404, m)) => break failed(&m),
            Err(_) => {}
        }
        // An accepted request may be collected a while longer, but not for ever.
        if crate::now_ms() > expires_ms + 15 * 60_000 {
            break failed("Nobody answered the request in time. Ask again.");
        }
    };
    app.asking.set(end);
}

/// Accepts any certificate, to look at it. Used by [`certificate`] alone,
/// which closes the connection without sending anything on it.
#[derive(Debug)]
struct LookOnly;

impl rustls::client::danger::ServerCertVerifier for LookOnly {
    fn verify_server_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }
    fn verify_tls13_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }
    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        rustls::crypto::aws_lc_rs::default_provider().signature_verification_algorithms.supported_schemes()
    }
}

/// SHA-256 fingerprint and PEM of the certificate a server shows. Of a chain
/// it is the last one: the authority that signed the others.
async fn certificate(url: &str) -> Result<(String, String), String> {
    let u = reqwest::Url::parse(url).map_err(|e| e.to_string())?;
    let host = u.host_str().ok_or("no host")?.trim_matches(['[', ']']).to_string();
    let port = u.port_or_known_default().unwrap_or(443);
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(LookOnly))
        .with_no_client_auth();
    let name = ServerName::try_from(host.clone()).map_err(|e| e.to_string())?;
    let look = async {
        let tcp = tokio::net::TcpStream::connect((host.as_str(), port)).await.map_err(|e| e.to_string())?;
        let tls = tokio_rustls::TlsConnector::from(Arc::new(config)).connect(name, tcp).await;
        let tls = tls.map_err(|e| e.to_string())?;
        let certs = tls.get_ref().1.peer_certificates().unwrap_or_default();
        certs.last().map(|c| c.to_vec()).ok_or_else(|| "no certificate".to_string())
    };
    let der = tokio::time::timeout(Duration::from_secs(10), look).await.map_err(|e| e.to_string())??;
    let hex: Vec<String> = Sha256::digest(&der).iter().map(|b| format!("{b:02X}")).collect();
    Ok((hex.join(":"), pem(&der)))
}

fn pem(der: &[u8]) -> String {
    use base64::Engine;
    let b = base64::engine::general_purpose::STANDARD.encode(der);
    let lines: Vec<&str> = (0..b.len()).step_by(64).map(|i| &b[i..(i + 64).min(b.len())]).collect();
    format!("-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n", lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_entry_per_server() {
        let a = |id: &str, name: &str, https| About {
            product: "kairox".into(),
            id: id.into(),
            name: name.into(),
            cluster: None,
            http_port: 8080,
            https,
            version: "1.1.0".into(),
            needs_key: true,
            web_ui: true,
        };
        let ip = |n| IpAddr::from([10, 0, 0, n]);
        let other = About { product: "x".into(), ..a("o", "o", false) };
        let f = list(vec![
            (ip(2), a("b", "b", true)),
            (ip(1), a("a", "a", false)),
            (ip(1), a("a", "a", false)),
            (ip(9), a("a", "a", false)),
            (ip(3), other),
        ]);
        let urls: Vec<&str> = f.iter().map(|f| f.url.as_str()).collect();
        assert_eq!(urls, ["http://10.0.0.1:8080", "https://10.0.0.2:8080"]);
    }

    #[test]
    fn names_kairox_takes() {
        assert_eq!(plain("Kessel (Süd) 1"), "Kessel -S-d- 1");
    }
}
