//! Store and forward: readings go to a log on disk first, then to KairoX.
//!
//! One writer groups readings and appends them to the log (a [`kairox_wal`]
//! write-ahead log). One reader follows the log, posts it to the KairoX REST
//! API and forgets it only once KairoX has accepted it. While KairoX is away
//! the log grows, up to its limit.

use crate::config::{Kairox, Tags};
use flate2::{Compression, write::GzEncoder};
use kairox_core::{Point, Value, WriteBatch};
use kairox_wal::{Wal, WalConfig, codec};
use parking_lot::{Mutex, RwLock};
use serde::Serialize;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Duration;
use tokio::sync::{Notify, mpsc, oneshot, watch};

/// Metric and tags of one variable.
#[derive(Debug, PartialEq, Eq, Hash)]
pub struct Series {
    pub metric: String,
    pub tags: Tags,
}

enum Msg {
    Points(Vec<(Arc<Series>, Point)>),
    /// Answered once everything before it is on disk.
    Flush(oneshot::Sender<()>),
}

/// Most readings waiting in memory for the disk.
const MAX_IN_MEMORY: u64 = 2_000_000;
const MAX_POINTS_PER_RECORD: usize = 20_000;
const MAX_POINTS_PER_REQUEST: usize = 50_000;
/// KairoX refuses longer text.
const MAX_TEXT: usize = 65_536;

#[derive(Debug, Clone, Default, Serialize)]
pub struct SendState {
    pub ok: bool,
    /// Plain-word reason readings are not getting through.
    pub problem: Option<String>,
    pub last_ok_ms: Option<i64>,
}

pub struct Sender {
    tx: mpsc::UnboundedSender<Msg>,
    in_memory: AtomicU64,
    target: watch::Sender<Option<Kairox>>,
    wal: Arc<Wal>,
    pub sent: AtomicU64,
    /// Readings dropped: the disk log was full, or KairoX refused them.
    pub lost: AtomicU64,
    /// Readings on disk that KairoX has not accepted yet.
    pub waiting: AtomicU64,
    pub state: RwLock<SendState>,
    pub last_refusal: Mutex<Option<String>>,
    retry: Notify,
}

impl Sender {
    pub fn start(dir: &Path, max_bytes: u64, target: Option<Kairox>) -> anyhow::Result<Arc<Sender>> {
        let wal = Arc::new(Wal::open(WalConfig { max_bytes, segment_bytes: 16 << 20, ..WalConfig::new(dir) })?);
        let (tx, rx) = mpsc::unbounded_channel();
        let s = Arc::new(Sender {
            tx,
            in_memory: AtomicU64::new(0),
            target: watch::channel(target).0,
            wal,
            sent: AtomicU64::new(0),
            lost: AtomicU64::new(0),
            waiting: AtomicU64::new(0),
            state: Default::default(),
            last_refusal: Default::default(),
            retry: Notify::new(),
        });
        // Count what an earlier run left on disk.
        let mut r = s.wal.reader(s.wal.acked() + 1);
        loop {
            let recs = r.read(8 << 20)?;
            if recs.is_empty() {
                break;
            }
            for (_, p) in recs {
                s.waiting.fetch_add(codec::decode(&p).map_or(0, |b| count(&b)), Relaxed);
            }
        }
        tokio::spawn(s.clone().write_loop(rx));
        tokio::spawn(s.clone().send_loop());
        Ok(s)
    }

    pub fn push(&self, points: Vec<(Arc<Series>, Point)>) {
        if points.is_empty() {
            return;
        }
        let n = points.len() as u64;
        if self.in_memory.fetch_add(n, Relaxed) + n > MAX_IN_MEMORY {
            self.in_memory.fetch_sub(n, Relaxed);
            self.lost.fetch_add(n, Relaxed);
            return;
        }
        let _ = self.tx.send(Msg::Points(points));
    }

    /// Wait until everything pushed so far is on disk.
    pub async fn flush(&self) {
        let (tx, rx) = oneshot::channel();
        if self.tx.send(Msg::Flush(tx)).is_ok() {
            let _ = rx.await;
        }
    }

    pub fn set_target(&self, k: Option<Kairox>) {
        self.target.send_replace(k);
        self.retry.notify_one();
    }

    pub fn disk_bytes(&self) -> u64 {
        self.wal.bytes()
    }

    async fn write_loop(self: Arc<Self>, mut rx: mpsc::UnboundedReceiver<Msg>) {
        let mut flushes = Vec::new();
        while let Some(first) = rx.recv().await {
            let mut groups: HashMap<Arc<Series>, Vec<Point>> = HashMap::new();
            let mut n = 0;
            let mut next = Some(first);
            let until = tokio::time::Instant::now() + Duration::from_millis(250);
            while let Some(m) = next.take() {
                match m {
                    Msg::Points(ps) => {
                        n += ps.len();
                        for (s, p) in ps {
                            groups.entry(s).or_default().push(p);
                        }
                    }
                    Msg::Flush(tx) => {
                        flushes.push(tx);
                        break;
                    }
                }
                if n < MAX_POINTS_PER_RECORD {
                    next = tokio::time::timeout_at(until, rx.recv()).await.ok().flatten();
                }
            }
            if n > 0 {
                let batches: Vec<WriteBatch> = groups
                    .into_iter()
                    .map(|(s, points)| WriteBatch { name: s.metric.clone(), tags: s.tags.clone(), points })
                    .collect();
                self.waiting.fetch_add(n as u64, Relaxed);
                if let Err(e) = self.wal.append(codec::encode(&batches)).await {
                    tracing::error!("{n} readings lost, the disk buffer refused them: {e}");
                    self.waiting.fetch_sub(n as u64, Relaxed);
                    self.lost.fetch_add(n as u64, Relaxed);
                }
                self.in_memory.fetch_sub(n as u64, Relaxed);
            }
            flushes.drain(..).for_each(|tx| {
                let _ = tx.send(());
            });
        }
    }

    async fn send_loop(self: Arc<Self>) {
        let mut target = self.target.subscribe();
        let mut head = self.wal.subscribe();
        let mut reader = self.wal.reader(self.wal.acked() + 1);
        let mut pending: Option<(u64, Vec<WriteBatch>)> = None;
        let mut client: Option<(Kairox, reqwest::Client)> = None;
        let mut wait = Duration::from_secs(1);
        loop {
            if pending.is_none() {
                match reader.read(2 << 20) {
                    Ok(recs) if !recs.is_empty() => {
                        let lsn = recs.last().expect("not empty").0;
                        let mut all = Vec::new();
                        for (lsn, p) in recs {
                            match codec::decode(&p) {
                                Ok(b) => all.extend(b),
                                Err(e) => tracing::error!("record {lsn} on disk is unreadable, skipped: {e}"),
                            }
                        }
                        pending = Some((lsn, all));
                    }
                    Ok(_) => {
                        if head.changed().await.is_err() {
                            return;
                        }
                        continue;
                    }
                    Err(e) => {
                        tracing::error!("disk buffer: {e}");
                        tokio::time::sleep(Duration::from_secs(5)).await;
                        continue;
                    }
                }
            }
            let Some(k) = target.borrow_and_update().clone() else {
                self.set_problem("Not connected to KairoX yet.".into());
                let _ = target.changed().await;
                continue;
            };
            if client.as_ref().is_none_or(|(c, _)| *c != k) {
                match http_client(&k) {
                    Ok(c) => client = Some((k.clone(), c)),
                    Err(e) => {
                        self.set_problem(e);
                        let _ = target.changed().await;
                        continue;
                    }
                }
            }
            let http = &client.as_ref().expect("set").1;
            let (lsn, batches) = pending.as_ref().expect("set");
            match self.deliver(http, &k, batches).await {
                Ok(()) => {
                    self.waiting.fetch_sub(count(batches), Relaxed);
                    if let Err(e) = self.wal.ack(*lsn) {
                        tracing::error!("disk buffer: {e}");
                    }
                    pending = None;
                    wait = Duration::from_secs(1);
                    self.set_reached();
                }
                Err(e) => {
                    tracing::warn!("KairoX did not take the readings: {e}");
                    self.set_problem(e);
                    // A new address or key is tried at once.
                    let _ = tokio::time::timeout(wait, self.retry.notified()).await;
                    wait = (wait * 2).min(Duration::from_secs(30));
                }
            }
        }
    }

    pub fn set_reached(&self) {
        *self.state.write() = SendState { ok: true, problem: None, last_ok_ms: Some(now_ms()) };
    }

    fn set_problem(&self, e: String) {
        let mut s = self.state.write();
        s.ok = false;
        s.problem = Some(e);
    }

    /// Post everything. KairoX refuses a whole request for one bad reading, so
    /// a refused request is split until the reading at fault is found.
    async fn deliver(&self, http: &reqwest::Client, k: &Kairox, batches: &[WriteBatch]) -> Result<(), String> {
        let mut todo: Vec<Vec<WriteBatch>> = chunks(batches);
        todo.reverse();
        while let Some(part) = todo.pop() {
            let n = count(&part);
            match post(http, k, &part).await {
                Ok(()) => {
                    self.sent.fetch_add(n, Relaxed);
                }
                Err(PostError::Refused(e)) => match split(part) {
                    Ok((a, b)) => {
                        todo.push(b);
                        todo.push(a);
                    }
                    Err(one) => {
                        tracing::error!(metric = one[0].name, "KairoX refused a reading, dropped: {e}");
                        *self.last_refusal.lock() = Some(format!("{}: {e}", one[0].name));
                        self.lost.fetch_add(n, Relaxed);
                    }
                },
                Err(PostError::Retry(e)) => return Err(e),
            }
        }
        Ok(())
    }
}

fn now_ms() -> i64 {
    crate::now_ms()
}

fn count(b: &[WriteBatch]) -> u64 {
    b.iter().map(|b| b.points.len() as u64).sum()
}

fn chunks(batches: &[WriteBatch]) -> Vec<Vec<WriteBatch>> {
    let mut out = vec![Vec::new()];
    let mut n = 0;
    for b in batches {
        for p in b.points.chunks(MAX_POINTS_PER_REQUEST) {
            if n > 0 && n + p.len() > MAX_POINTS_PER_REQUEST {
                out.push(Vec::new());
                n = 0;
            }
            n += p.len();
            out.last_mut().expect("one").push(WriteBatch {
                name: b.name.clone(),
                tags: b.tags.clone(),
                points: p.to_vec(),
            });
        }
    }
    out
}

/// Two halves, or the input back when it is a single reading.
fn split(mut part: Vec<WriteBatch>) -> Result<(Vec<WriteBatch>, Vec<WriteBatch>), Vec<WriteBatch>> {
    if part.len() > 1 {
        let b = part.split_off(part.len() / 2);
        return Ok((part, b));
    }
    if part[0].points.len() > 1 {
        let half = part[0].points.len() / 2;
        let points = part[0].points.split_off(half);
        let b = WriteBatch { name: part[0].name.clone(), tags: part[0].tags.clone(), points };
        return Ok((part, vec![b]));
    }
    Err(part)
}

pub fn http_client(k: &Kairox) -> Result<reqwest::Client, String> {
    let mut b = reqwest::Client::builder()
        .timeout(Duration::from_secs(60))
        .connect_timeout(Duration::from_secs(10))
        // Never follow a redirect with the API key.
        .redirect(reqwest::redirect::Policy::none());
    if let Some(pem) = &k.ca_pem {
        let certs = reqwest::Certificate::from_pem_bundle(pem.as_bytes())
            .map_err(|e| format!("The KairoX certificate can't be read: {e}"))?;
        if certs.is_empty() {
            return Err("The KairoX certificate can't be read: it must be a PEM file.".into());
        }
        b = b.tls_certs_merge(certs);
    }
    b.build().map_err(|e| e.to_string())
}

pub enum PostError {
    /// Something in the request is wrong; sending it again won't help.
    Refused(String),
    /// KairoX is away, busy or does not know the key: keep the readings.
    Retry(String),
}

/// Post JSON to KairoX: the answer's code and errors, or why there is none.
pub async fn request(http: &reqwest::Client, k: &Kairox, path: &str, body: &str) -> Result<(u16, Vec<String>), String> {
    let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
    gz.write_all(body.as_bytes()).expect("memory");
    let mut req = http
        .post(format!("{}{path}", k.url.trim_end_matches('/')))
        .header("content-type", "application/json")
        .header("content-encoding", "gzip")
        .body(gz.finish().expect("memory"));
    if !k.key.is_empty() {
        req = req.bearer_auth(&k.key);
    }
    let res = req.send().await.map_err(|e| explain(&e))?;
    let code = res.status().as_u16();
    if res.status().is_success() {
        return Ok((code, Vec::new()));
    }
    let text = res.text().await.unwrap_or_default();
    let errors = serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .and_then(|v| Some(v["errors"].as_array()?.iter().filter_map(|e| e.as_str().map(String::from)).collect()))
        .filter(|v: &Vec<String>| !v.is_empty())
        .unwrap_or_else(|| vec![text.chars().take(200).collect()]);
    Ok((code, errors))
}

pub async fn post(http: &reqwest::Client, k: &Kairox, batches: &[WriteBatch]) -> Result<(), PostError> {
    let (code, errors) = request(http, k, "/api/v1/datapoints", &body(batches)).await.map_err(PostError::Retry)?;
    let why = errors.into_iter().next().unwrap_or_default();
    Err(match code {
        200..=299 => return Ok(()),
        400 | 413 | 422 => PostError::Refused(why),
        401 if k.key.is_empty() => {
            PostError::Retry("KairoX asks for an API key. Paste one that may write your metrics.".into())
        }
        401 => PostError::Retry("KairoX does not accept the API key. It may have been deleted or expired.".into()),
        403 => PostError::Retry(format!("The API key may not write these metrics: {why}")),
        300..=399 => PostError::Retry("This address sends visitors elsewhere. Use the KairoX address itself.".into()),
        404 => PostError::Retry("There is no KairoX at this address.".into()),
        _ => PostError::Retry(format!("KairoX answered with error {code}: {why}")),
    })
}

/// A connection error in plain words.
pub fn explain(e: &reqwest::Error) -> String {
    let mut full = e.to_string();
    let mut src = std::error::Error::source(e);
    while let Some(s) = src {
        let _ = write!(full, ": {s}");
        src = s.source();
    }
    let low = full.to_lowercase();
    if low.contains("certificate") {
        format!(
            "The KairoX certificate is not trusted. Use Find and connect under Settings to check and trust it, or paste it there. ({full})"
        )
    } else if e.is_timeout() {
        "KairoX did not answer in time.".into()
    } else if low.contains("dns") || low.contains("lookup") {
        "The KairoX address was not found on the network.".into()
    } else if e.is_connect() {
        "Nothing answers at the KairoX address. Check the address and port, and that KairoX is running.".into()
    } else {
        full
    }
}

/// The request body. Text goes in its own entry marked as text, so that a
/// text value such as "12" is not taken for a number.
fn body(batches: &[WriteBatch]) -> String {
    let mut out = String::from("[");
    for b in batches {
        for text in [false, true] {
            let mut pts = b.points.iter().filter(|p| matches!(p.value, Value::Text(_)) == text).peekable();
            if pts.peek().is_none() {
                continue;
            }
            if out.len() > 1 {
                out.push(',');
            }
            let _ = write!(
                out,
                r#"{{"name":{},"tags":{}{},"datapoints":["#,
                json(&b.name),
                json(&b.tags),
                if text { r#","type":"string""# } else { "" }
            );
            for (i, p) in pts.enumerate() {
                if i > 0 {
                    out.push(',');
                }
                let _ = write!(out, "[{},", p.ts);
                match &p.value {
                    Value::Text(t) => out.push_str(&json(&cut(t))),
                    v => out.push_str(&json(v)),
                }
                let _ = write!(out, r#","{}""#, p.quality.as_str());
                if let Some(s) = p.server_ts {
                    let _ = write!(out, ",{s}");
                }
                out.push(']');
            }
            out.push_str("]}");
        }
    }
    out.push(']');
    out
}

fn json<T: Serialize + ?Sized>(v: &T) -> String {
    serde_json::to_string(v).expect("plain data")
}

fn cut(t: &str) -> &str {
    let mut n = t.len().min(MAX_TEXT);
    while !t.is_char_boundary(n) {
        n -= 1;
    }
    &t[..n]
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, body::Bytes, http::StatusCode, routing::post};
    use kairox_core::Quality;
    use std::io::Read;

    fn series(m: &str) -> Arc<Series> {
        Arc::new(Series { metric: m.into(), tags: [("node_id".to_string(), m.to_string())].into() })
    }

    #[test]
    fn body_keeps_types_quality_and_times() {
        let b = WriteBatch {
            name: "a.\"b".into(),
            tags: [("node_id".to_string(), "x".to_string())].into(),
            points: vec![
                Point::new(1, Value::Double(2.0)).at_server(Some(5)),
                Point::with_quality(2, Value::text("12"), Quality::Bad),
                Point::new(3, Value::Bool(true)),
            ],
        };
        assert_eq!(
            body(&[b]),
            concat!(
                r#"[{"name":"a.\"b","tags":{"node_id":"x"},"datapoints":[[1,2.0,"good",5],[3,true,"good"]]},"#,
                r#"{"name":"a.\"b","tags":{"node_id":"x"},"type":"string","datapoints":[[2,"12","bad"]]}]"#
            )
        );
    }

    /// A stand-in for KairoX that can be told to fail and refuses metric "bad".
    async fn fake() -> (String, Arc<Mutex<(u16, Vec<serde_json::Value>)>>) {
        let st = Arc::new(Mutex::new((204u16, Vec::new())));
        let s2 = st.clone();
        let app = Router::new().route(
            "/api/v1/datapoints",
            post(move |b: Bytes| async move {
                let mut s = String::new();
                flate2::read::GzDecoder::new(&b[..]).read_to_string(&mut s).unwrap();
                let v: serde_json::Value = serde_json::from_str(&s).unwrap();
                let mut st = s2.lock();
                if st.0 != 204 {
                    return StatusCode::from_u16(st.0).unwrap();
                }
                if v.as_array().unwrap().iter().any(|m| m["name"] == "bad") {
                    return StatusCode::BAD_REQUEST;
                }
                st.1.extend(v.as_array().unwrap().iter().cloned());
                StatusCode::NO_CONTENT
            }),
        );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, app).await });
        (url, st)
    }

    async fn until(f: impl Fn() -> bool) {
        for _ in 0..500 {
            if f() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("timed out");
    }

    fn values(st: &Mutex<(u16, Vec<serde_json::Value>)>) -> usize {
        st.lock().1.iter().map(|m| m["datapoints"].as_array().unwrap().len()).sum()
    }

    #[tokio::test]
    async fn waits_on_disk_until_kairox_takes_it() {
        let d = tempfile::tempdir().unwrap();
        let (url, st) = fake().await;
        st.lock().0 = 503;
        let k = Kairox { url, key: "k".into(), ca_pem: None };
        let s = Sender::start(d.path(), 1 << 30, Some(k.clone())).unwrap();
        s.push((0..100).map(|i| (series("a"), Point::new(i, Value::Long(i)))).collect());
        until(|| s.state.read().problem.is_some()).await;
        assert_eq!(s.waiting.load(Relaxed), 100);
        drop(s);
        // A second start finds the readings on disk.
        let d2 = tempfile::tempdir().unwrap();
        for e in std::fs::read_dir(d.path()).unwrap() {
            let e = e.unwrap();
            std::fs::copy(e.path(), d2.path().join(e.file_name())).unwrap();
        }
        st.lock().0 = 204;
        let before = values(&st);
        let s = Sender::start(d2.path(), 1 << 30, Some(k)).unwrap();
        until(|| s.waiting.load(Relaxed) == 0).await;
        assert!(values(&st) >= before + 100);
        assert!(s.state.read().ok);
    }

    #[tokio::test]
    async fn one_refused_reading_does_not_block_the_rest() {
        let d = tempfile::tempdir().unwrap();
        let (url, st) = fake().await;
        let s = Sender::start(d.path(), 1 << 30, Some(Kairox { url, key: String::new(), ca_pem: None })).unwrap();
        let mut p: Vec<_> = (0..50).map(|i| (series(&format!("m{i}")), Point::new(1, Value::Long(i)))).collect();
        p.push((series("bad"), Point::new(1, Value::Long(1))));
        s.push(p);
        s.flush().await;
        until(|| s.waiting.load(Relaxed) == 0).await;
        assert_eq!((values(&st), s.lost.load(Relaxed), s.sent.load(Relaxed)), (50, 1, 50));
    }
}
