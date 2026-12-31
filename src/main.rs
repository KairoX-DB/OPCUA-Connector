//! KairoX OPC UA connector: records OPC UA data into KairoX.

mod alarms;
mod app;
mod auth;
mod config;
mod finder;
mod link;
mod naming;
mod opc;
mod outbox;
mod recorder;
mod sender;
mod web;

use anyhow::Context;
use axum_server::tls_rustls::RustlsConfig;
use std::net::SocketAddr;
use std::path::Path;
use std::time::Duration;

const HELP: &str = "\
kairox-opcua                  run the connector
kairox-opcua setup-code       show the code for the first sign-in
kairox-opcua reset-password   make a new admin password
kairox-opcua health           exit 0 when the connector is running

Settings (environment):
  KAIROX_OPCUA_DATA       data folder (default ./data)
  KAIROX_OPCUA_LISTEN     address of the page (default 0.0.0.0:8085)
  KAIROX_OPCUA_BUFFER_GB  disk used while KairoX is away (default 10, a tenth for alarms)
  KAIROX_OPCUA_TLS_CERT   own certificate (PEM), with KAIROX_OPCUA_TLS_KEY
  KAIROX_OPCUA_HTTP       set to 1 to serve plain HTTP, behind a proxy only
  RUST_LOG                log level (default info)";

pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

fn env(k: &str, default: &str) -> String {
    std::env::var(k).ok().filter(|v| !v.is_empty()).unwrap_or_else(|| default.into())
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let data = env("KAIROX_OPCUA_DATA", "data");
    let listen: SocketAddr = env("KAIROX_OPCUA_LISTEN", "0.0.0.0:8085").parse().context("KAIROX_OPCUA_LISTEN")?;
    let http = env("KAIROX_OPCUA_HTTP", "0") == "1";
    match std::env::args().nth(1).as_deref() {
        None => {}
        Some("setup-code") => {
            match config::Store::open(&data)?.load::<String>("setup-code")? {
                Some(c) => println!("{c}"),
                None => println!("The first sign-in is already done."),
            }
            return Ok(());
        }
        Some("reset-password") => {
            println!("New admin password: {}", web::reset_password(&config::Store::open(&data)?)?);
            return Ok(());
        }
        Some("health") => {
            let to = SocketAddr::from(([127, 0, 0, 1], listen.port()));
            tokio::time::timeout(Duration::from_secs(3), tokio::net::TcpStream::connect(to)).await??;
            return Ok(());
        }
        Some(_) => {
            println!("{HELP}");
            return Ok(());
        }
    }
    // The connector tells what went wrong itself; the library reports even a
    // normal disconnect as an error.
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| "info,opcua_client=off,opcua_core=off,opcua_crypto=off".into());
    let color = std::io::IsTerminal::is_terminal(&std::io::stdout());
    tracing_subscriber::fmt().with_ansi(color).with_env_filter(filter).init();
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();

    let store = config::Store::open(&data)?;
    let dir = store.dir.clone();
    let gb: f64 = env("KAIROX_OPCUA_BUFFER_GB", "10").parse().context("KAIROX_OPCUA_BUFFER_GB")?;
    let app = app::App::start(store, (gb.max(0.1) * (1u64 << 30) as f64) as u64)?;
    if let Some(code) = web::setup_code(&app)? {
        tracing::info!("open the page on port {} and type the setup code {code}", listen.port());
    }
    let service = web::router(app.clone(), !http).into_make_service_with_connect_info::<SocketAddr>();
    let handle = axum_server::Handle::new();
    let h = handle.clone();
    tokio::spawn(async move {
        stop_signal().await;
        h.graceful_shutdown(Some(Duration::from_secs(2)));
    });
    tracing::info!("listening on {}://{listen}", if http { "http" } else { "https" });
    if http {
        axum_server::bind(listen).handle(handle).serve(service).await?;
    } else {
        let (cert, key) = tls_files(&dir)?;
        let tls = RustlsConfig::from_pem_file(cert, key).await.context("the page's certificate")?;
        axum_server::bind_rustls(listen, tls).handle(handle).serve(service).await?;
    }
    tracing::info!("stopping");
    app.shut_down().await;
    Ok(())
}

async fn stop_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut term = signal(SignalKind::terminate()).expect("signal");
        tokio::select! { _ = term.recv() => {}, _ = tokio::signal::ctrl_c() => {} }
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
}

/// The admin's certificate for the page, or one made at the first start.
fn tls_files(dir: &Path) -> anyhow::Result<(String, String)> {
    let (c, k) = (env("KAIROX_OPCUA_TLS_CERT", ""), env("KAIROX_OPCUA_TLS_KEY", ""));
    if !c.is_empty() || !k.is_empty() {
        anyhow::ensure!(!c.is_empty() && !k.is_empty(), "set both KAIROX_OPCUA_TLS_CERT and KAIROX_OPCUA_TLS_KEY");
        return Ok((c, k));
    }
    let (cert, key) = (dir.join("page-cert.pem"), dir.join("page-key.pem"));
    if !cert.exists() || !key.exists() {
        let mut names = vec!["localhost".to_string()];
        names.extend(
            std::fs::read_to_string("/etc/hostname").ok().map(|h| h.trim().to_string()).filter(|h| !h.is_empty()),
        );
        let mut p = rcgen::CertificateParams::new(names)?;
        p.distinguished_name.push(rcgen::DnType::CommonName, "KairoX OPC UA Connector");
        let pair = rcgen::KeyPair::generate()?;
        let made = p.self_signed(&pair)?;
        config::write_private(&key, pair.serialize_pem().as_bytes())?;
        config::write_private(&cert, made.pem().as_bytes())?;
    }
    Ok((cert.display().to_string(), key.display().to_string()))
}
