//! Alarms and events on their way to KairoX.
//!
//! Like readings they go to a log on disk first and leave it only once KairoX
//! has them. The log is their own, so a KairoX that does not take alarms yet
//! never holds readings back, and the other way round.

use crate::config::Kairox;
use crate::sender::{self, SendState};
use kairox_wal::{Wal, WalConfig};
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashSet, VecDeque};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Duration;
use tokio::sync::{Notify, watch};

/// Most entries in one record on disk.
const PER_RECORD: usize = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// One step of an alarm.
    Alarms,
    Events,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Alarms => "alarms",
            Kind::Events => "events",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    pub kind: Kind,
    pub stream: String,
    /// As KairoX takes it.
    pub entry: Value,
}

/// Entries of one request.
struct Part {
    kind: Kind,
    stream: String,
    entries: Vec<Value>,
}

pub struct Outbox {
    wal: Wal,
    target: watch::Sender<Option<Kairox>>,
    pub sent: AtomicU64,
    /// Dropped: the log was full, or KairoX refused them.
    pub lost: AtomicU64,
    pub waiting: AtomicU64,
    pub state: RwLock<SendState>,
    pub last_refusal: Mutex<Option<String>>,
    /// Streams in use now. An entry of an earlier one that the key may not
    /// write any more must not block the rest.
    pub streams: RwLock<HashSet<String>>,
    retry: Notify,
}

impl Outbox {
    pub fn start(dir: &Path, max_bytes: u64, target: Option<Kairox>) -> anyhow::Result<Arc<Outbox>> {
        let segment_bytes = (max_bytes / 8).clamp(1 << 20, 16 << 20);
        let wal = Wal::open(WalConfig { max_bytes, segment_bytes, ..WalConfig::new(dir) })?;
        let mut waiting = 0;
        let mut r = wal.reader(wal.acked() + 1);
        loop {
            let recs = r.read(8 << 20)?;
            if recs.is_empty() {
                break;
            }
            waiting += recs.iter().map(|(_, p)| decode(p).len() as u64).sum::<u64>();
        }
        let o = Arc::new(Outbox {
            wal,
            target: watch::channel(target).0,
            sent: AtomicU64::new(0),
            lost: AtomicU64::new(0),
            waiting: AtomicU64::new(waiting),
            state: Default::default(),
            last_refusal: Default::default(),
            streams: Default::default(),
            retry: Notify::new(),
        });
        tokio::spawn(o.clone().send_loop());
        Ok(o)
    }

    /// Returns once the entries are on disk; false when the disk refused some.
    pub async fn add(&self, entries: &[Entry]) -> bool {
        let mut all = true;
        for part in entries.chunks(PER_RECORD) {
            let n = part.len() as u64;
            self.waiting.fetch_add(n, Relaxed);
            if let Err(e) = self.wal.append(serde_json::to_vec(part).expect("plain data")).await {
                tracing::error!("{n} alarms or events lost, the disk buffer refused them: {e}");
                self.waiting.fetch_sub(n, Relaxed);
                self.lost.fetch_add(n, Relaxed);
                *self.last_refusal.lock() = Some(format!("The disk buffer is full: {e}"));
                all = false;
            }
        }
        all
    }

    pub fn set_target(&self, k: Option<Kairox>) {
        self.target.send_replace(k);
        self.retry.notify_one();
    }

    pub fn disk_bytes(&self) -> u64 {
        self.wal.bytes()
    }

    fn problem(&self, e: String) {
        let mut s = self.state.write();
        s.ok = false;
        s.problem = Some(e);
    }

    async fn send_loop(self: Arc<Self>) {
        let mut target = self.target.subscribe();
        let mut head = self.wal.subscribe();
        let mut reader = self.wal.reader(self.wal.acked() + 1);
        let mut pending: Option<(u64, VecDeque<Part>)> = None;
        let mut client: Option<(Kairox, reqwest::Client)> = None;
        let mut wait = Duration::from_secs(1);
        loop {
            if pending.is_none() {
                match reader.read(2 << 20) {
                    Ok(recs) if !recs.is_empty() => {
                        let lsn = recs.last().expect("not empty").0;
                        pending = Some((lsn, parts(recs.iter().flat_map(|(_, p)| decode(p)))));
                    }
                    Ok(_) => {
                        if head.changed().await.is_err() {
                            return;
                        }
                        continue;
                    }
                    Err(e) => {
                        tracing::error!("disk buffer of alarms: {e}");
                        tokio::time::sleep(Duration::from_secs(5)).await;
                        continue;
                    }
                }
            }
            let Some(k) = target.borrow_and_update().clone() else {
                self.problem("Not connected to KairoX yet.".into());
                let _ = target.changed().await;
                continue;
            };
            if client.as_ref().is_none_or(|(c, _)| *c != k) {
                match sender::http_client(&k) {
                    Ok(c) => client = Some((k.clone(), c)),
                    Err(e) => {
                        self.problem(e);
                        let _ = target.changed().await;
                        continue;
                    }
                }
            }
            let http = &client.as_ref().expect("set").1;
            let (lsn, todo) = pending.as_mut().expect("set");
            match self.deliver(http, &k, todo).await {
                Ok(()) => {
                    if let Err(e) = self.wal.ack(*lsn) {
                        tracing::error!("disk buffer of alarms: {e}");
                    }
                    pending = None;
                    wait = Duration::from_secs(1);
                    *self.state.write() = SendState { ok: true, problem: None, last_ok_ms: Some(crate::now_ms()) };
                }
                Err(e) => {
                    tracing::warn!("KairoX did not take the alarms: {e}");
                    self.problem(e);
                    let _ = tokio::time::timeout(wait, self.retry.notified()).await;
                    wait = (wait * 2).min(Duration::from_secs(30));
                }
            }
        }
    }

    /// Post the parts in order. What KairoX took is taken off `todo`.
    async fn deliver(&self, http: &reqwest::Client, k: &Kairox, todo: &mut VecDeque<Part>) -> Result<(), String> {
        while let Some(part) = todo.front_mut() {
            let kind = part.kind.name();
            let body = json!({ "stream": part.stream, kind: part.entries }).to_string();
            let (code, errors) = sender::request(http, k, &format!("/api/v1/{kind}"), &body).await?;
            let why = errors.first().cloned().unwrap_or_default();
            let n = part.entries.len();
            match code {
                200..=299 => {
                    self.sent.fetch_add(n as u64, Relaxed);
                    self.waiting.fetch_sub(n as u64, Relaxed);
                    todo.pop_front();
                }
                // KairoX saves nothing of a request with a wrong entry, and
                // names the wrong ones.
                400 | 413 | 422 => {
                    let mut wrong: Vec<usize> =
                        errors.iter().filter_map(|e| index(kind, e)).filter(|i| *i < n).collect();
                    wrong.sort_unstable();
                    wrong.dedup();
                    if wrong.is_empty() && n > 1 {
                        let entries = part.entries.split_off(n / 2);
                        let half = Part { kind: part.kind, stream: part.stream.clone(), entries };
                        todo.insert(1, half);
                        continue;
                    }
                    if wrong.is_empty() {
                        wrong.push(0);
                    }
                    self.drop_some(part, &wrong, &why);
                    if part.entries.is_empty() {
                        todo.pop_front();
                    }
                }
                403 if !self.streams.read().contains(&part.stream) => {
                    self.drop_some(part, &(0..n).collect::<Vec<_>>(), &why);
                    todo.pop_front();
                }
                401 if k.key.is_empty() => {
                    return Err("KairoX asks for an API key. Paste one that may write alarms.".into());
                }
                401 => return Err("KairoX does not accept the API key. It may have been deleted or expired.".into()),
                403 => {
                    return Err(format!(
                        "The API key may not write alarms. In KairoX, allow it to write event:{}, or connect to KairoX again under Settings.",
                        part.stream
                    ));
                }
                300..=399 => return Err("This address sends visitors elsewhere. Use the KairoX address itself.".into()),
                404 | 405 => return Err(format!("This KairoX can't take {kind} yet. Upgrade it.")),
                503 => return Err(format!("KairoX can't save {kind} now: {why}")),
                _ => return Err(format!("KairoX answered with error {code}: {why}")),
            }
        }
        Ok(())
    }

    fn drop_some(&self, part: &mut Part, wrong: &[usize], why: &str) {
        tracing::error!(stream = part.stream, "KairoX refused {} {}, dropped: {why}", wrong.len(), part.kind.name());
        *self.last_refusal.lock() = Some(format!("{}: {why}", part.stream));
        for i in wrong.iter().rev() {
            part.entries.remove(*i);
        }
        self.lost.fetch_add(wrong.len() as u64, Relaxed);
        self.waiting.fetch_sub(wrong.len() as u64, Relaxed);
    }
}

fn decode(p: &[u8]) -> Vec<Entry> {
    serde_json::from_slice(p).unwrap_or_else(|e| {
        tracing::error!("a record of alarms on disk is unreadable, skipped: {e}");
        Vec::new()
    })
}

/// Neighbours of the same stream together; the order stays.
fn parts(entries: impl Iterator<Item = Entry>) -> VecDeque<Part> {
    let mut out: VecDeque<Part> = VecDeque::new();
    for e in entries {
        match out.back_mut() {
            Some(p) if p.kind == e.kind && p.stream == e.stream && p.entries.len() < 5000 => p.entries.push(e.entry),
            _ => out.push_back(Part { kind: e.kind, stream: e.stream, entries: vec![e.entry] }),
        }
    }
    out
}

/// 3 for `alarms[3]: time is missing`.
fn index(kind: &str, error: &str) -> Option<usize> {
    error.strip_prefix(kind)?.strip_prefix('[')?.split_once(']')?.0.parse().ok()
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use axum::http::{StatusCode, Uri};
    use axum::{Json, Router, response::IntoResponse};

    pub type Fake = Arc<Mutex<(u16, Vec<(String, Value)>)>>;

    /// A stand-in for KairoX: refuses entries with `bad`, and answers with
    /// another code when told to.
    pub async fn fake() -> (Kairox, Fake) {
        let st: Fake = Arc::new(Mutex::new((200, Vec::new())));
        let s2 = st.clone();
        let app = Router::new().fallback(move |uri: Uri, body: axum::body::Bytes| async move {
            let mut raw = String::new();
            std::io::Read::read_to_string(&mut flate2::read::GzDecoder::new(&body[..]), &mut raw).unwrap();
            let v: Value = serde_json::from_str(&raw).unwrap();
            let kind = uri.path().rsplit('/').next().unwrap().to_string();
            let mut st = s2.lock();
            if st.0 != 200 {
                let code = StatusCode::from_u16(st.0).unwrap();
                return (code, Json(json!({ "errors": ["told to"] }))).into_response();
            }
            let list = v[&kind].as_array().unwrap();
            let wrong: Vec<String> = (0..list.len())
                .filter(|i| list[*i]["bad"] == true)
                .map(|i| format!("{kind}[{i}]: it is bad"))
                .collect();
            if !wrong.is_empty() {
                return (StatusCode::BAD_REQUEST, Json(json!({ "errors": wrong }))).into_response();
            }
            let stream = v["stream"].as_str().unwrap().to_string();
            st.1.extend(list.iter().map(|e| (stream.clone(), e.clone())));
            Json(json!({ "saved": list.len() })).into_response()
        });
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, app).await });
        (Kairox { url, key: "k".into(), ca_pem: None }, st)
    }

    pub async fn until(f: impl Fn() -> bool) {
        for _ in 0..500 {
            if f() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("timed out");
    }

    fn entry(stream: &str, n: i64, bad: bool) -> Entry {
        Entry { kind: Kind::Alarms, stream: stream.into(), entry: json!({ "n": n, "bad": bad }) }
    }

    #[tokio::test]
    async fn drops_only_the_wrong_ones_and_keeps_the_order() {
        let d = tempfile::tempdir().unwrap();
        let (k, st) = fake().await;
        let o = Outbox::start(d.path(), 1 << 24, Some(k)).unwrap();
        let all: Vec<Entry> = (0..50).map(|i| entry("a", i, i == 7 || i == 30)).collect();
        assert!(o.add(&all).await);
        until(|| o.waiting.load(Relaxed) == 0).await;
        let got: Vec<i64> = st.lock().1.iter().map(|e| e.1["n"].as_i64().unwrap()).collect();
        assert_eq!(got, (0..50).filter(|i| *i != 7 && *i != 30).collect::<Vec<_>>());
        assert_eq!((o.sent.load(Relaxed), o.lost.load(Relaxed)), (48, 2));
    }

    #[tokio::test]
    async fn waits_on_disk_and_survives_a_restart() {
        let d = tempfile::tempdir().unwrap();
        let (k, st) = fake().await;
        st.lock().0 = 503;
        let o = Outbox::start(d.path(), 1 << 24, Some(k.clone())).unwrap();
        o.add(&[entry("a", 1, false), entry("b", 2, false)]).await;
        until(|| o.state.read().problem.is_some()).await;
        let d2 = tempfile::tempdir().unwrap();
        for e in std::fs::read_dir(d.path()).unwrap() {
            let e = e.unwrap();
            std::fs::copy(e.path(), d2.path().join(e.file_name())).unwrap();
        }
        let again = Outbox::start(d2.path(), 1 << 24, None).unwrap();
        assert_eq!(again.waiting.load(Relaxed), 2);
        st.lock().0 = 200;
        again.set_target(Some(k));
        until(|| again.waiting.load(Relaxed) == 0).await;
        assert!(st.lock().1.iter().any(|e| e.0 == "b"));
    }

    #[tokio::test]
    async fn a_stream_no_longer_used_does_not_block() {
        let d = tempfile::tempdir().unwrap();
        let (k, st) = fake().await;
        st.lock().0 = 403;
        let o = Outbox::start(d.path(), 1 << 24, Some(k)).unwrap();
        o.streams.write().insert("now".into());
        o.add(&[entry("earlier", 1, false), entry("now", 2, false)]).await;
        until(|| o.lost.load(Relaxed) == 1 && o.state.read().problem.is_some()).await;
        assert_eq!(o.waiting.load(Relaxed), 1, "the one in use waits");
    }
}
