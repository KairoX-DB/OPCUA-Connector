//! Talking to OPC UA servers: finding them, security, browsing and reading.

use crate::config::{Connection, Login};
use kairox_core::{Quality, Value};
use opcua::client::{Client, ClientBuilder, IdentityToken, Session};
use opcua::crypto::{CertificateStore, CertificateValidationContext, PrivateKey, SecurityPolicy, X509, X509Data};
use opcua::types::{
    AttributeId, BrowseDescription, BrowseDirection, ByteString, ByteStringBody, Context, ContextOwned, DataValue,
    DynEncodable, EncodingResult, EndpointDescription, Error, GeneratedTypeLoader, MessageSecurityMode, NamespaceMap,
    NodeClass, NodeId, QualifiedName, ReadValueId, ReferenceDescription, StatusCode, TimestampsToReturn, TypeLoader,
    TypeLoaderCollection, UserTokenType, Variant,
};
use serde::Serialize;
use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::time::Duration;

/// Ports to try on a host given without one: the standard port and those of
/// common products.
const PORTS: [u16; 12] = [4840, 4841, 4855, 48010, 48020, 48030, 49320, 49380, 50000, 53530, 62541, 62546];
/// Most variables one scan returns.
pub const MAX_SCAN: usize = 200_000;

// ------------------------------------------------------------- identity

/// This connector's own certificate, kept in the data folder.
pub struct Identity {
    pki: PathBuf,
    uri: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct CertInfo {
    pub fingerprint: String,
    /// SHA-1, as UaExpert shows it.
    pub thumbprint: String,
    pub subject: String,
    pub not_before: Option<String>,
    pub not_after: Option<String>,
    pub key_bits: Option<usize>,
    /// Things to know before trusting it.
    pub warnings: Vec<String>,
}

impl Identity {
    pub fn open(dir: &Path) -> anyhow::Result<Identity> {
        let pki = dir.join("pki");
        std::fs::create_dir_all(pki.join("own"))?;
        std::fs::create_dir_all(pki.join("private"))?;
        let uri_file = pki.join("application-uri");
        let uri = match std::fs::read_to_string(&uri_file) {
            Ok(u) => u.trim().to_string(),
            Err(_) => {
                let u = format!("urn:kairox:opcua-connector:{:08x}", rand::random::<u32>());
                std::fs::write(&uri_file, &u)?;
                u
            }
        };
        let id = Identity { pki, uri };
        if !id.cert_path().exists() || !id.key_path().exists() {
            let data = X509Data {
                key_size: 2048,
                common_name: "KairoX OPC UA Connector".into(),
                organization: "KairoX".into(),
                organizational_unit: String::new(),
                country: String::new(),
                state: String::new(),
                alt_host_names: X509Data::alt_host_names(&id.uri, None, false, true, false),
                certificate_duration_days: 3650,
            };
            CertificateStore::create_certificate_and_key(
                opcua::crypto::ApplicationCertificateKind::RSA,
                &data,
                true,
                &id.cert_path(),
                &id.key_path(),
            )
            .map_err(|e| anyhow::anyhow!("own certificate: {e}"))?;
        }
        Ok(id)
    }

    fn cert_path(&self) -> PathBuf {
        self.pki.join("own/cert.der")
    }

    fn key_path(&self) -> PathBuf {
        self.pki.join("private/private.pem")
    }

    pub fn cert_der(&self) -> std::io::Result<Vec<u8>> {
        std::fs::read(self.cert_path())
    }

    pub fn cert_info(&self) -> Option<CertInfo> {
        cert_info(&self.cert_der().ok()?, None)
    }

    /// A client that accepts one server certificate only, the trusted one.
    pub fn client(&self, trusted: Option<String>) -> Result<Client, String> {
        ClientBuilder::new()
            .application_name("KairoX OPC UA Connector")
            .application_uri(&self.uri)
            .product_uri("https://github.com/KairoX-DB/OPCUA-Connector")
            .session_name("KairoX OPC UA Connector")
            .pki_dir(&self.pki)
            .certificate_path("own/cert.der")
            .private_key_path("private/private.pem")
            .create_sample_keypair(false)
            .certificate_validator(move |cert: &X509, _: &CertificateValidationContext<'_>| {
                if trusted.as_deref() == Some(fingerprint(cert).as_str()) {
                    Ok(())
                } else {
                    Err(Error::new(StatusCode::BadCertificateUntrusted, "not the certificate that was trusted"))
                }
            })
            .session_retry_limit(0)
            .keep_alive_interval(Duration::from_secs(5))
            .max_failed_keep_alive_count(2)
            .request_timeout(Duration::from_secs(20))
            .session_timeout(60_000)
            .max_message_size(64 << 20)
            .max_chunk_count(0)
            .max_array_length(1_000_000)
            .max_string_length(16 << 20)
            .max_byte_string_length(16 << 20)
            .recreate_subscriptions(false)
            .client()
            .map_err(|e| e.join(", "))
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn fingerprint(c: &X509) -> String {
    hex(&c.sha256_fingerprint())
}

pub fn cert_info(der: &[u8], host: Option<&str>) -> Option<CertInfo> {
    let c = X509::from_der(der).ok()?;
    let mut warnings = Vec::new();
    if c.is_time_valid(&chrono_now()).is_err() {
        warnings.push("It is outside its valid dates.".into());
    }
    if let Some(h) = host
        && c.is_hostname_valid(h).is_err()
    {
        warnings
            .push(format!("It was not made for the address {h}. This is common when a server was moved or renamed."));
    }
    let bits = c.key_length().ok();
    if bits.is_some_and(|b| b < 2048) {
        warnings.push("Its key is short, which is weak by current standards.".into());
    }
    Some(CertInfo {
        fingerprint: fingerprint(&c),
        thumbprint: c.thumbprint().as_hex_string(),
        subject: c.subject_name(),
        not_before: c.not_before().ok().map(|d| d.to_rfc3339()),
        not_after: c.not_after().ok().map(|d| d.to_rfc3339()),
        key_bits: bits,
        warnings,
    })
}

fn chrono_now() -> chrono::DateTime<chrono::Utc> {
    chrono::Utc::now()
}

// ------------------------------------------------------------ discovery

/// One way to connect to a server.
#[derive(Debug, Clone, Serialize)]
pub struct Endpoint {
    pub policy: String,
    pub mode: String,
    /// Higher is safer, as the server ranks them.
    pub level: u8,
    /// This connector can use it.
    pub supported: bool,
    /// An old policy with known weaknesses.
    pub outdated: bool,
    /// `anonymous`, `user` and `certificate`, as the server allows.
    pub logins: Vec<&'static str>,
    /// The password would travel readable.
    pub plain_password: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Discovered {
    pub url: String,
    pub server: String,
    pub endpoints: Vec<Endpoint>,
    pub cert: Option<CertInfo>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FoundServer {
    pub name: String,
    pub url: String,
}

/// `(host, port)` of an address such as `opc.tcp://10.0.0.5:4840/path` or `10.0.0.5`.
pub fn host_port(url: &str) -> Option<(String, Option<u16>)> {
    let rest = url.trim().strip_prefix("opc.tcp://").unwrap_or(url.trim());
    let auth = rest.split('/').next()?;
    let (h, p) = if let Some(v6) = auth.strip_prefix('[') {
        let (h, r) = v6.split_once(']')?;
        (h.to_string(), r.strip_prefix(':'))
    } else {
        match auth.rsplit_once(':') {
            Some((h, p)) => (h.to_string(), Some(p)),
            None => (auth.to_string(), None),
        }
    };
    if h.is_empty() || h.contains(char::is_whitespace) {
        return None;
    }
    match p {
        Some(p) => Some((h, Some(p.parse().ok()?))),
        None => Some((h, None)),
    }
}

/// The address with `opc.tcp://` and a port.
pub fn full_url(url: &str) -> Result<String, String> {
    let bad = || "Enter an address such as opc.tcp://10.0.0.5:4840.".to_string();
    let url = url.trim();
    if url.contains("://") && !url.starts_with("opc.tcp://") {
        return Err("Only addresses starting with opc.tcp:// are supported.".into());
    }
    let (h, p) = host_port(url).ok_or_else(bad)?;
    let rest = url.strip_prefix("opc.tcp://").unwrap_or(url);
    let path = rest.find('/').map_or("", |i| &rest[i..]);
    let h = if h.contains(':') { format!("[{h}]") } else { h };
    Ok(format!("opc.tcp://{h}:{}{path}", p.unwrap_or(4840)))
}

async fn endpoints(client: &Client, url: &str) -> Result<Vec<EndpointDescription>, String> {
    tokio::time::timeout(Duration::from_secs(15), client.get_server_endpoints_from_url(url))
        .await
        .map_err(|_| explain(StatusCode::BadTimeout))?
        .map_err(|e| explain(e.status()))
}

fn mode_name(m: MessageSecurityMode) -> &'static str {
    match m {
        MessageSecurityMode::None => "None",
        MessageSecurityMode::Sign => "Sign",
        MessageSecurityMode::SignAndEncrypt => "SignAndEncrypt",
        _ => "Invalid",
    }
}

/// `Basic256Sha256` from the policy's address.
fn policy_name(uri: &str) -> &str {
    uri.rsplit_once('#').map_or(uri, |(_, n)| n)
}

pub async fn discover(id: &Identity, url: &str) -> Result<Discovered, String> {
    let url = full_url(url)?;
    let client = id.client(None)?;
    let eps = endpoints(&client, &url).await?;
    let host = host_port(&url).map(|h| h.0);
    let mut out = Discovered { url, server: String::new(), endpoints: Vec::new(), cert: None };
    for e in &eps {
        if !e.endpoint_url.as_ref().starts_with("opc.tcp://") {
            continue;
        }
        if out.server.is_empty() {
            out.server = e.server.application_name.text.as_ref().to_string();
        }
        if out.cert.is_none() {
            out.cert = cert_info(e.server_certificate.as_ref(), host.as_deref());
        }
        let policy = SecurityPolicy::from_uri(e.security_policy_uri.as_ref());
        let tokens = e.user_identity_tokens.iter().flatten();
        let mut logins = Vec::new();
        let mut plain_password = false;
        for t in tokens {
            let l = match t.token_type {
                UserTokenType::Anonymous => "anonymous",
                UserTokenType::UserName => {
                    let own = t.security_policy_uri.as_ref();
                    let p = if own.is_empty() { policy } else { SecurityPolicy::from_uri(own) };
                    plain_password |=
                        p == SecurityPolicy::None && e.security_mode != MessageSecurityMode::SignAndEncrypt;
                    "user"
                }
                UserTokenType::Certificate => "certificate",
                _ => continue,
            };
            if !logins.contains(&l) {
                logins.push(l);
            }
        }
        let ep = Endpoint {
            policy: policy_name(e.security_policy_uri.as_ref()).to_string(),
            mode: mode_name(e.security_mode).to_string(),
            level: e.security_level,
            supported: client.is_supported_endpoint(e) && !logins.is_empty(),
            outdated: matches!(policy, SecurityPolicy::Basic128Rsa15 | SecurityPolicy::Basic256),
            logins,
            plain_password,
        };
        if !out.endpoints.iter().any(|x| x.policy == ep.policy && x.mode == ep.mode) {
            out.endpoints.push(ep);
        }
    }
    if out.endpoints.is_empty() {
        return Err("This server offers no opc.tcp connection.".into());
    }
    // Strongest first. Servers often rank badly, so go by what we know.
    let rank = |e: &Endpoint| {
        let m = ["None", "Sign", "SignAndEncrypt"].iter().position(|m| *m == e.mode).unwrap_or(0);
        (e.supported, m > 0, !e.outdated, m, e.level)
    };
    out.endpoints.sort_by_key(|e| std::cmp::Reverse(rank(e)));
    Ok(out)
}

/// Servers on a host: those its discovery service knows and those answering
/// on common ports.
pub async fn find_servers(id: &Identity, host: &str) -> Result<Vec<FoundServer>, String> {
    let (h, port) = host_port(host).ok_or("Enter a computer name or IP address, for example 10.0.0.5.")?;
    let ports: Vec<u16> = port.map_or(PORTS.to_vec(), |p| vec![p]);
    let show = if h.contains(':') { format!("[{h}]") } else { h.clone() };
    let checks = ports.into_iter().map(|p| {
        let (h, show) = (h.clone(), show.clone());
        async move {
            let ok = tokio::time::timeout(Duration::from_millis(1500), tokio::net::TcpStream::connect((h.as_str(), p)));
            if !matches!(ok.await, Ok(Ok(_))) {
                return Vec::new();
            }
            let url = format!("opc.tcp://{show}:{p}");
            let Ok(client) = id.client(None) else { return Vec::new() };
            let mut out = Vec::new();
            let find = client.find_servers(url.as_str(), None, None);
            if let Ok(Ok(list)) = tokio::time::timeout(Duration::from_secs(8), find).await {
                for s in list {
                    for u in s.discovery_urls.iter().flatten() {
                        // Servers often give a name other computers can't look up.
                        let port = host_port(u.as_ref()).and_then(|x| x.1).unwrap_or(4840);
                        if u.as_ref().starts_with("opc.tcp://") {
                            let path = u.as_ref()["opc.tcp://".len()..].split_once('/').map_or("", |x| x.1);
                            let sep = if path.is_empty() { "" } else { "/" };
                            out.push(FoundServer {
                                name: s.application_name.text.as_ref().to_string(),
                                url: format!("opc.tcp://{show}:{port}{sep}{path}"),
                            });
                        }
                    }
                }
            }
            if out.is_empty() {
                out.push(FoundServer { name: "OPC UA server".into(), url });
            }
            out
        }
    });
    let mut out: Vec<FoundServer> = Vec::new();
    for s in futures::future::join_all(checks).await.into_iter().flatten() {
        if !out.iter().any(|x| x.url == s.url) {
            out.push(s);
        }
    }
    Ok(out)
}

// ----------------------------------------------------------- connecting

#[derive(Debug, Clone)]
pub enum ConnectError {
    Other(String),
    /// The admin has to look at the certificate first.
    Untrusted(Box<CertInfo>, String),
}

impl From<String> for ConnectError {
    fn from(s: String) -> Self {
        ConnectError::Other(s)
    }
}

/// The session and the loop that drives it, ready to be polled.
pub async fn open(
    id: &Identity,
    c: &Connection,
) -> Result<
    (Arc<Session>, impl futures::Stream<Item = Result<opcua::client::SessionPollResult, StatusCode>> + use<>),
    ConnectError,
> {
    let client = id.client(c.trusted.clone())?;
    let eps = endpoints(&client, &c.url).await?;
    let Some(mut ep) = eps
        .into_iter()
        .find(|e| policy_name(e.security_policy_uri.as_ref()) == c.policy && mode_name(e.security_mode) == c.mode)
    else {
        return Err(ConnectError::Other(format!(
            "The server no longer offers the security you chose ({}, {}). Edit the connection and choose again.",
            c.policy, c.mode
        )));
    };
    let needs_cert = c.mode != "None" || c.login != Login::Anonymous;
    if needs_cert
        && let Some(info) = cert_info(ep.server_certificate.as_ref(), host_port(&c.url).map(|h| h.0).as_deref())
        && c.trusted.as_ref() != Some(&info.fingerprint)
    {
        let why = if c.trusted.is_some() {
            "The server shows a different certificate than the one you trusted. Check with whoever runs the server before you trust the new one."
        } else {
            "Check the server's certificate and trust it to connect."
        };
        return Err(ConnectError::Untrusted(Box::new(info), why.into()));
    }
    // Use the address the admin typed: servers often name themselves in a way
    // other computers can't look up.
    let path =
        ep.endpoint_url.as_ref().strip_prefix("opc.tcp://").and_then(|r| r.split_once('/')).map(|x| x.1.to_string());
    let base = c.url.strip_prefix("opc.tcp://").unwrap_or(&c.url).split('/').next().unwrap_or_default().to_string();
    ep.endpoint_url = format!("opc.tcp://{base}/{}", path.unwrap_or_default()).into();

    let token = match &c.login {
        Login::Anonymous => IdentityToken::Anonymous,
        Login::User { username, password } => IdentityToken::new_user_name(username, password.as_str()),
        Login::Certificate { cert_pem, key_pem } => IdentityToken::new_x509(
            X509::from_pem(cert_pem.as_bytes()).map_err(|_| "The user certificate can't be read.".to_string())?,
            PrivateKey::from_pem(key_pem.as_bytes()).map_err(|_| "The user key can't be read.".to_string())?,
        ),
    };
    let (session, event_loop) = client
        .session_builder()
        .user_identity_token(token)
        .connect_to_endpoint_directly(ep)
        .and_then(|b| b.build(client.certificate_store().clone()))
        .map_err(|e| explain(e.status()))?;
    let context = session.context();
    let mut context = context.write();
    let mut loaders = TypeLoaderCollection::new_empty();
    loaders.add_type_loader(OnlyNotifications);
    let options = context.options().clone();
    *context = ContextOwned::new(NamespaceMap::new(), loaders, options);
    drop(context);
    Ok((session, event_loop.enter()))
}

/// Reads the messages about changed values and events, and leaves every other structure
/// unread. One structure the library can't read would otherwise end the
/// connection for all variables.
struct OnlyNotifications;

impl TypeLoader for OnlyNotifications {
    fn load_from_binary(
        &self,
        id: &NodeId,
        stream: &mut dyn Read,
        ctx: &Context<'_>,
        length: Option<usize>,
    ) -> Option<EncodingResult<Box<dyn DynEncodable>>> {
        // DataChangeNotification, StatusChangeNotification, EventNotificationList.
        if [811u32, 820, 916].iter().any(|i| *id == NodeId::new(0, *i)) {
            return GeneratedTypeLoader.load_from_binary(id, stream, ctx, length);
        }
        let limit = ctx.options().max_message_size;
        let n = length.filter(|n| limit == 0 || *n <= limit)?;
        let mut raw = Vec::new();
        Some(match stream.take(n as u64).read_to_end(&mut raw) {
            Ok(got) if got == n => Ok(Box::new(ByteStringBody::new(raw.into(), id.clone())) as _),
            Ok(_) => Err(Error::decoding("a structure is cut off")),
            Err(e) => Err(e.into()),
        })
    }
}

/// What a status code means for the person reading it.
pub fn explain(s: StatusCode) -> String {
    let t = match s {
        s if s == StatusCode::BadUserAccessDenied => {
            "The server does not allow this for the login. Check the user name and password, and its rights on the server."
        }
        s if s == StatusCode::BadIdentityTokenRejected => {
            "The server refused the login. Check the user name and password."
        }
        s if s == StatusCode::BadIdentityTokenInvalid => "The server does not accept this kind of login.",
        s if s == StatusCode::BadSecurityChecksFailed || s == StatusCode::BadCertificateUntrusted => {
            "The server does not trust this connector yet. Download the connector's certificate, or accept it on the server: it is usually waiting in a folder or list called Rejected."
        }
        s if s == StatusCode::BadCertificateUriInvalid || s == StatusCode::BadCertificateInvalid => {
            "The server finds something wrong with the connector's certificate."
        }
        s if s == StatusCode::BadTimeout => {
            "The server did not answer in time. Check the address, the port and the firewall."
        }
        s if s == StatusCode::BadConnectionRejected
            || s == StatusCode::BadNotConnected
            || s == StatusCode::BadCommunicationError =>
        {
            "Nothing answers at this address. Check the address, the port and the firewall."
        }
        s if s == StatusCode::BadConnectionClosed || s == StatusCode::BadSecureChannelClosed => {
            "The server closed the connection."
        }
        s if s == StatusCode::BadTooManySessions => {
            "The server has no free connection left. Close another client, or raise its limit."
        }
        s if s == StatusCode::BadTooManyMonitoredItems || s == StatusCode::BadTooManySubscriptions => {
            "The server does not allow this many variables. Record fewer, or raise its limit."
        }
        s if s == StatusCode::BadNodeIdUnknown || s == StatusCode::BadNodeIdInvalid => {
            "This variable is no longer on the server."
        }
        s if s == StatusCode::BadNotReadable => "This variable can't be read, only written.",
        s if s == StatusCode::BadAttributeIdInvalid => "This is a folder, it has no value.",
        s if s == StatusCode::BadWaitingForInitialData => "The server has no value for it yet.",
        s if s == StatusCode::BadSensorFailure => "The sensor has failed.",
        s if s == StatusCode::BadDeviceFailure => "The device has failed.",
        s if s == StatusCode::BadNoCommunication => "The server has no connection to the device.",
        s if s == StatusCode::BadOutOfService => "The device is out of service.",
        _ => return format!("The server answered {s}."),
    };
    format!("{t} ({s})")
}

// --------------------------------------------------------------- values

/// A value KairoX can store, `None` for "no value", or why it can't.
pub fn to_value(v: Variant) -> Result<Option<Value>, &'static str> {
    let float = |f: f64| f.is_finite().then_some(Value::Double(f));
    Ok(Some(match v {
        Variant::Empty => return Ok(None),
        Variant::Boolean(b) => Value::Bool(b),
        Variant::SByte(n) => Value::Long(n.into()),
        Variant::Byte(n) => Value::Long(n.into()),
        Variant::Int16(n) => Value::Long(n.into()),
        Variant::UInt16(n) => Value::Long(n.into()),
        Variant::Int32(n) => Value::Long(n.into()),
        Variant::UInt32(n) => Value::Long(n.into()),
        Variant::Int64(n) => Value::Long(n),
        Variant::UInt64(n) => i64::try_from(n).map_or(Value::Double(n as f64), Value::Long),
        // 21.3 as a float is 21.299999237 as a double: keep what people see.
        Variant::Float(f) => return Ok(f.to_string().parse().ok().and_then(float)),
        Variant::Double(f) => return Ok(float(f)),
        Variant::String(s) => match s.is_null() {
            true => return Ok(None),
            false => Value::text(s.as_ref()),
        },
        Variant::DateTime(d) => Value::text(&d.as_chrono().to_rfc3339()),
        Variant::Guid(g) => Value::text(&g.to_string()),
        Variant::LocalizedText(t) => Value::text(t.text.as_ref()),
        Variant::QualifiedName(q) => Value::text(q.name.as_ref()),
        Variant::Variant(v) => return to_value(*v),
        Variant::Array(_) => return Err("Lists of values can't be recorded yet."),
        Variant::ExtensionObject(_) => return Err("Structures can't be recorded yet."),
        _ => return Err("This type of value can't be recorded."),
    }))
}

pub fn type_name(v: &Variant) -> &'static str {
    match v {
        Variant::Empty => "",
        Variant::Boolean(_) => "Boolean",
        Variant::SByte(_) => "SByte",
        Variant::Byte(_) => "Byte",
        Variant::Int16(_) => "Int16",
        Variant::UInt16(_) => "UInt16",
        Variant::Int32(_) => "Int32",
        Variant::UInt32(_) => "UInt32",
        Variant::Int64(_) => "Int64",
        Variant::UInt64(_) => "UInt64",
        Variant::Float(_) => "Float",
        Variant::Double(_) => "Double",
        Variant::String(_) => "String",
        Variant::DateTime(_) => "DateTime",
        Variant::Guid(_) => "Guid",
        Variant::LocalizedText(_) => "LocalizedText",
        Variant::Array(_) => "Array",
        Variant::ExtensionObject(_) => "Structure",
        _ => "Other",
    }
}

pub fn quality(s: Option<StatusCode>) -> Quality {
    match s {
        Some(s) if s.is_bad() => Quality::Bad,
        Some(s) if s.is_uncertain() => Quality::Uncertain,
        _ => Quality::Good,
    }
}

fn ms(d: &Option<opcua::types::DateTime>) -> Option<i64> {
    d.as_ref().filter(|d| !d.is_null()).map(|d| d.as_chrono().timestamp_millis())
}

pub fn times(v: &DataValue) -> (Option<i64>, Option<i64>) {
    (ms(&v.source_timestamp), ms(&v.server_timestamp))
}

/// One value for the live view.
#[derive(Debug, Clone, Serialize)]
pub struct Live {
    pub node: String,
    pub value: serde_json::Value,
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub quality: &'static str,
    /// Why there is no good value.
    pub problem: Option<String>,
    pub source_ts: Option<i64>,
    pub server_ts: Option<i64>,
}

pub async fn read_live(s: &Session, limits: &Limits, nodes: &[String]) -> Result<Vec<Live>, String> {
    let mut ids = Vec::new();
    for n in nodes {
        ids.push(ReadValueId::from(NodeId::from_str(n).map_err(|_| format!("{n} is not a node id."))?));
    }
    let mut out = Vec::new();
    for (chunk, names) in ids.chunks(limits.read).zip(nodes.chunks(limits.read)) {
        let vals = s.read(chunk, TimestampsToReturn::Both, 0.0).await.map_err(|e| explain(e.status()))?;
        for (node, v) in names.iter().zip(vals) {
            let (source_ts, server_ts) = times(&v);
            let q = quality(v.status);
            let kind = v.value.as_ref().map_or("", type_name);
            let (value, mut problem) = match v.value.map(to_value) {
                Some(Ok(Some(v))) => (serde_json::to_value(v).unwrap_or_default(), None),
                Some(Err(e)) => (serde_json::Value::Null, Some(e.to_string())),
                _ => (serde_json::Value::Null, None),
            };
            if q != Quality::Good {
                problem = v.status.map(explain);
            }
            out.push(Live { node: node.clone(), value, kind, quality: q.as_str(), problem, source_ts, server_ts });
        }
    }
    Ok(out)
}

// ------------------------------------------------------------- browsing

/// How much the server takes in one request.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub read: usize,
    pub browse: usize,
    pub monitor: usize,
}

impl Limits {
    pub async fn of(s: &Session) -> Limits {
        // MaxNodesPerRead, MaxNodesPerBrowse, MaxMonitoredItemsPerCall.
        let ids: Vec<ReadValueId> = [11705u32, 11710, 11714].iter().map(|i| NodeId::new(0, *i).into()).collect();
        let vals = s.read(&ids, TimestampsToReturn::Neither, 0.0).await.unwrap_or_default();
        let get = |i: usize, max: usize| match vals.get(i).and_then(|v| v.value.clone()).map(to_value) {
            Some(Ok(Some(Value::Long(n)))) if n > 0 => (n as usize).min(max),
            _ => max,
        };
        Limits { read: get(0, 1000), browse: get(1, 200), monitor: get(2, 1000) }
    }
}

/// The server's own clock, in milliseconds.
pub async fn server_time(s: &Session) -> Option<i64> {
    let v = s.read(&[NodeId::new(0, 2258u32).into()], TimestampsToReturn::Neither, 0.0).await.ok()?;
    match v.into_iter().next()?.value? {
        Variant::DateTime(d) => Some(d.as_chrono().timestamp_millis()),
        _ => None,
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Child {
    pub node: String,
    /// Used in metric names.
    pub name: String,
    pub display: String,
    pub variable: bool,
}

async fn children_of(s: &Session, limits: &Limits, nodes: &[NodeId]) -> Result<Vec<Vec<ReferenceDescription>>, String> {
    let ask: Vec<BrowseDescription> = nodes
        .iter()
        .map(|n| BrowseDescription {
            node_id: n.clone(),
            browse_direction: BrowseDirection::Forward,
            // HierarchicalReferences and everything below it.
            reference_type_id: NodeId::new(0, 33u32),
            include_subtypes: true,
            node_class_mask: 3,
            result_mask: 63,
        })
        .collect();
    let mut out = Vec::with_capacity(nodes.len());
    for chunk in ask.chunks(limits.browse) {
        let res = s.browse(chunk, 0, None).await.map_err(|e| explain(e.status()))?;
        for r in res {
            let mut refs = r.references.unwrap_or_default();
            let mut next: ByteString = r.continuation_point;
            while !next.is_null() && !next.as_ref().is_empty() {
                let more = s.browse_next(false, &[next]).await.map_err(|e| explain(e.status()))?;
                let Some(m) = more.into_iter().next() else { break };
                refs.extend(m.references.unwrap_or_default());
                next = m.continuation_point;
            }
            out.push(refs);
        }
    }
    if out.len() != nodes.len() {
        return Err("The server's answer to browsing was incomplete.".into());
    }
    Ok(out)
}

fn usable(r: &ReferenceDescription) -> Option<Child> {
    // HasProperty: limits and units, not process values. Server and Aliases:
    // the server's own inner workings.
    if r.reference_type_id == NodeId::new(0, 46u32)
        || r.node_id.server_index != 0
        || [2253u32, 23470].iter().any(|i| r.node_id.node_id == NodeId::new(0, *i))
    {
        return None;
    }
    let name = |q: &QualifiedName| q.name.as_ref().to_string();
    let (browse, display) = (name(&r.browse_name), r.display_name.text.as_ref().to_string());
    let node = r.node_id.node_id.to_string();
    let name = [&browse, &display, &node].into_iter().find(|s| !s.trim().is_empty())?.clone();
    Some(Child {
        node,
        display: if display.trim().is_empty() { name.clone() } else { display },
        name,
        variable: r.node_class == NodeClass::Variable,
    })
}

pub async fn browse(s: &Session, limits: &Limits, node: Option<&str>) -> Result<Vec<Child>, String> {
    let id = match node {
        Some(n) => NodeId::from_str(n).map_err(|_| format!("{n} is not a node id."))?,
        None => NodeId::new(0, 85u32),
    };
    let refs = children_of(s, limits, &[id]).await?.pop().unwrap_or_default();
    let mut seen = HashSet::new();
    Ok(refs.iter().filter_map(usable).filter(|c| seen.insert(c.node.clone())).collect())
}

/// A variable found under a ticked folder.
#[derive(Debug, Clone, Serialize)]
pub struct Found {
    pub node: String,
    pub path: Vec<String>,
}

#[derive(Default)]
pub struct Progress {
    pub found: AtomicUsize,
    pub cancel: AtomicBool,
}

#[derive(Debug, Default, Clone)]
pub struct Scan {
    pub found: Vec<Found>,
    /// Lists, structures and other types that can't be recorded.
    pub unsupported: usize,
    pub truncated: bool,
}

/// All variables below `node` (and `node` itself when it is one).
pub async fn scan(s: &Session, limits: &Limits, node: &str, path: &[String], p: &Progress) -> Result<Scan, String> {
    let start = NodeId::from_str(node).map_err(|_| format!("{node} is not a node id."))?;
    let mut seen = HashSet::from([start.clone()]);
    let mut found = vec![(start.clone(), path.to_vec())];
    let mut level = found.clone();
    let mut truncated = false;
    while !level.is_empty() && !truncated {
        let mut next = Vec::new();
        for chunk in level.chunks(limits.browse) {
            if p.cancel.load(Relaxed) {
                return Err("Stopped.".into());
            }
            let ids: Vec<NodeId> = chunk.iter().map(|c| c.0.clone()).collect();
            for (refs, (_, parent)) in children_of(s, limits, &ids).await?.iter().zip(chunk) {
                for r in refs {
                    let Some(c) = usable(r) else { continue };
                    let id = r.node_id.node_id.clone();
                    if !seen.insert(id.clone()) {
                        continue;
                    }
                    let mut path = parent.clone();
                    path.push(c.name);
                    if c.variable {
                        found.push((id.clone(), path.clone()));
                        p.found.fetch_add(1, Relaxed);
                    }
                    next.push((id, path));
                }
            }
            if found.len() > MAX_SCAN {
                truncated = true;
                break;
            }
        }
        level = next;
    }
    let mut out = recordable(s, limits, &found).await?;
    out.truncated = truncated;
    Ok(out)
}

/// How many variables [`all_recorded`] looks at before it gives up.
const MAX_CHECK: usize = 20_000;

/// Whether every variable below `node` that can be recorded is in `known`.
/// It stops at the first one that is not. None: too many to tell.
pub async fn all_recorded(
    s: &Session,
    limits: &Limits,
    node: &str,
    known: &HashSet<String>,
) -> Result<Option<bool>, String> {
    let start = NodeId::from_str(node).map_err(|_| format!("{node} is not a node id."))?;
    let mut seen = HashSet::from([start.clone()]);
    let mut level = vec![start];
    while !level.is_empty() {
        let mut next = Vec::new();
        for ids in level.chunks(limits.browse) {
            let mut others = Vec::new();
            for r in children_of(s, limits, ids).await?.iter().flatten() {
                let Some(c) = usable(r) else { continue };
                let id = r.node_id.node_id.clone();
                if !seen.insert(id.clone()) {
                    continue;
                }
                if c.variable && !known.contains(&c.node) {
                    others.push((id.clone(), Vec::new()));
                }
                next.push(id);
            }
            if !others.is_empty() && !recordable(s, limits, &others).await?.found.is_empty() {
                return Ok(Some(false));
            }
            if seen.len() > MAX_CHECK {
                return Ok(None);
            }
        }
        level = next;
    }
    Ok(Some(true))
}

/// Those of `found` that can be recorded. The type decides; folders have none.
async fn recordable(s: &Session, limits: &Limits, found: &[(NodeId, Vec<String>)]) -> Result<Scan, String> {
    let mut out = Scan::default();
    let mut typed: Vec<(Found, NodeId)> = Vec::new();
    for chunk in found.chunks((limits.read / 2).max(1)) {
        let ask: Vec<ReadValueId> = chunk
            .iter()
            .flat_map(|(n, _)| {
                [AttributeId::DataType, AttributeId::ValueRank]
                    .map(|a| ReadValueId { attribute_id: a as u32, ..ReadValueId::from(n.clone()) })
            })
            .collect();
        let vals = s.read(&ask, TimestampsToReturn::Neither, 0.0).await.map_err(|e| explain(e.status()))?;
        for ((n, path), v) in chunk.iter().zip(vals.chunks(2)) {
            let Some(Variant::NodeId(ty)) = &v[0].value else { continue };
            let list = matches!(v.get(1).and_then(|r| r.value.as_ref()), Some(Variant::Int32(r)) if *r >= 0);
            if list {
                out.unsupported += 1;
            } else {
                typed.push((Found { node: n.to_string(), path: path.clone() }, (**ty).clone()));
            }
        }
    }
    let types: HashSet<NodeId> = typed.iter().map(|t| t.1.clone()).collect();
    let never = never_recorded(s, limits, types).await?;
    for (f, ty) in typed {
        if never.contains(&ty) {
            out.unsupported += 1;
        } else {
            out.found.push(f);
        }
    }
    Ok(out)
}

/// Those of `types` that hold no single value: byte strings, XML, node ids,
/// status codes, structures, images and every type made from them.
async fn never_recorded(s: &Session, limits: &Limits, types: HashSet<NodeId>) -> Result<HashSet<NodeId>, String> {
    let bad = |t: &NodeId| [15u32, 16, 17, 18, 19, 22, 23, 25, 30].iter().any(|i| *t == NodeId::new(0, *i));
    let mut out = HashSet::new();
    // (type asked about, the ancestor reached so far)
    let mut open: Vec<(NodeId, NodeId)> = types.into_iter().map(|t| (t.clone(), t)).collect();
    for _ in 0..20 {
        open.retain(|(t, at)| {
            if bad(at) {
                out.insert(t.clone());
            }
            // The other basic types, up to Enumeration, are fine.
            !bad(at) && !(at.namespace == 0 && at.as_u32().is_some_and(|i| i <= 29))
        });
        if open.is_empty() {
            break;
        }
        let mut next = Vec::new();
        for chunk in open.chunks(limits.browse) {
            let ask: Vec<BrowseDescription> = chunk
                .iter()
                .map(|(_, at)| BrowseDescription {
                    node_id: at.clone(),
                    browse_direction: BrowseDirection::Inverse,
                    // HasSubtype.
                    reference_type_id: NodeId::new(0, 45u32),
                    include_subtypes: false,
                    node_class_mask: 0,
                    result_mask: 0,
                })
                .collect();
            let res = s.browse(&ask, 0, None).await.map_err(|e| explain(e.status()))?;
            for ((t, _), r) in chunk.iter().zip(res) {
                if let Some(up) = r.references.unwrap_or_default().first() {
                    next.push((t.clone(), up.node_id.node_id.clone()));
                }
            }
        }
        open = next;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        assert_eq!(full_url("10.0.0.5").unwrap(), "opc.tcp://10.0.0.5:4840");
        assert_eq!(full_url(" opc.tcp://plc:4841/a/b ").unwrap(), "opc.tcp://plc:4841/a/b");
        assert_eq!(full_url("opc.tcp://[::1]:4841").unwrap(), "opc.tcp://[::1]:4841");
        for bad in ["", "http://x", "opc.tcp://", "a b", "x:99999"] {
            assert!(full_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn values() {
        let v = |x| to_value(x).unwrap();
        assert_eq!(v(Variant::Float(21.3)), Some(Value::Double(21.3)));
        assert_eq!(v(Variant::Double(f64::NAN)), None);
        assert_eq!(v(Variant::Float(f32::INFINITY)), None);
        assert_eq!(v(Variant::UInt64(u64::MAX)), Some(Value::Double(u64::MAX as f64)));
        assert_eq!(v(Variant::from("12")), Some(Value::text("12")));
        assert!(to_value(Variant::from(vec![1i32, 2])).is_err());
    }

    #[test]
    fn own_certificate_is_kept() {
        let d = tempfile::tempdir().unwrap();
        let a = Identity::open(d.path()).unwrap().cert_info().unwrap();
        let b = Identity::open(d.path()).unwrap().cert_info().unwrap();
        assert_eq!(a.fingerprint, b.fingerprint);
        assert!(a.warnings.is_empty(), "{:?}", a.warnings);
        assert!(Identity::open(d.path()).unwrap().client(None).is_ok());
    }
}
