//! Alarms and events of one OPC UA server.
//!
//! The server sends an event with the alarm's whole state for each change.
//! This hands it on to KairoX as one step, and keeps a list of the alarms that
//! are open, on disk. After each connect the server is asked for all its
//! current alarms: one on our list that it no longer names has ended while we
//! were away, and KairoX is told that its end was not seen.
//!
//! The list is saved before a step that opens an alarm goes to the disk
//! buffer, and after one that closes it. So a crash in between can make us
//! say twice that an alarm is gone, but never leaves it open for ever.

use crate::config::{self, Record, Store};
use crate::opc;
use crate::outbox::{Entry, Kind, Outbox};
use opcua::client::{MonitoredItemMap, OnSubscriptionNotificationCore, Session};
use opcua::types::{
    AttributeId, CallMethodRequest, ContentFilter, EventFilter, EventNotificationList, ExtensionObject,
    MonitoredItemCreateRequest, MonitoringMode, MonitoringParameters, NodeId, NotificationMessage, NumericRange,
    ObjectTypeId, QualifiedName, ReadValueId, SimpleAttributeOperand, StatusChangeNotification, StatusCode,
    TimestampsToReturn, Variant,
};
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Duration;
use tokio::sync::{Notify, mpsc, watch};
use tokio::time::Instant;

const SERVER: u32 = 2253;
const CONDITION: u32 = 2782;
const CONDITION_REFRESH: u32 = 3875;
const REFRESH_START: u32 = 2787;
const REFRESH_END: u32 = 2788;
const REFRESH_REQUIRED: u32 = 2789;
const QUEUE_OVERFLOW: u32 = 3035;
/// Most events the server keeps for us between two answers.
const QUEUE: u32 = 10_000;
const MAX_BATCH: usize = 1000;
const REFRESH_TIME: Duration = Duration::from_secs(60);
const DAY_US: i64 = 86_400_000_000;

/// What the events are asked for: the type that defines it, its path, and
/// the name it goes by here.
type Field = (u32, &'static [&'static str], &'static str);
const EVENT: &[Field] = &[
    (2041, &["EventId"], "id"),
    (2041, &["EventType"], "type"),
    (2041, &["SourceName"], "source"),
    (2041, &["SourceNode"], "source_node"),
    (2041, &["Time"], "time"),
    (2041, &["Message"], "message"),
    (2041, &["Severity"], "severity"),
];
const ALARM: &[Field] = &[
    // An empty path is the alarm itself.
    (CONDITION, &[], "alarm"),
    (CONDITION, &["ConditionName"], "name"),
    (CONDITION, &["BranchId"], "branch"),
    (CONDITION, &["Retain"], "retain"),
    (CONDITION, &["EnabledState", "Id"], "enabled"),
    (CONDITION, &["Quality"], "quality"),
    (CONDITION, &["Comment"], "comment"),
    (CONDITION, &["ClientUserId"], "user"),
    (2881, &["AckedState", "Id"], "acknowledged"),
    (2881, &["ConfirmedState", "Id"], "confirmed"),
    (2915, &["ActiveState", "Id"], "active"),
    (2915, &["ActiveState", "TransitionTime"], "active_since"),
    (2915, &["SuppressedState", "Id"], "suppressed"),
    (2915, &["OutOfServiceState", "Id"], "out_of_service"),
    (2915, &["ShelvingState", "CurrentState", "Id"], "shelving"),
    (2915, &["InputNode"], "input"),
];
/// Only for the limit that was crossed. A server may not know these types.
const LIMIT: &[Field] = &[
    (2955, &["HighHighLimit"], "high_high_limit"),
    (2955, &["HighLimit"], "high_limit"),
    (2955, &["LowLimit"], "low_limit"),
    (2955, &["LowLowLimit"], "low_low_limit"),
    (9341, &["LimitState", "CurrentState", "Id"], "limit_state"),
    (9906, &["HighHighState", "Id"], "is_high_high"),
    (9906, &["HighState", "Id"], "is_high"),
    (9906, &["LowState", "Id"], "is_low"),
    (9906, &["LowLowState", "Id"], "is_low_low"),
];
const LIMITS: [(&str, &str, &str); 4] = [
    ("high_high", "is_high_high", "high_high_limit"),
    ("low_low", "is_low_low", "low_low_limit"),
    ("high", "is_high", "high_limit"),
    ("low", "is_low", "low_limit"),
];
/// The parts of an alarm's state that are true, false or not known.
const FLAGS: [&str; 6] = ["active", "acknowledged", "confirmed", "suppressed", "out_of_service", "enabled"];

/// The stream of a connection. KairoX takes at most 100 characters.
pub fn stream(prefix: &str, connection: &str) -> String {
    let mut s = format!("{prefix}.{}", crate::naming::clean(connection));
    s.truncate(100);
    s
}

#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub stream: String,
    pub alarms: config::Alarms,
}

impl Plan {
    fn off(&self) -> bool {
        self.alarms.record == Record::Off
    }
}

/// An alarm that is open, as last reported.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Open {
    pub alarm: String,
    pub branch: Option<String>,
    pub name: String,
    pub source: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub severity: u16,
    pub message: String,
    pub state: Map<String, Value>,
    /// Microseconds since 1970, by the server's clock.
    pub active_since: Option<i64>,
    pub time: i64,
    comment: String,
}

type Key = (String, Option<String>);

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    stream: String,
    open: Vec<Open>,
}

#[derive(Default)]
struct Track {
    stream: String,
    open: BTreeMap<Key, Open>,
}

/// How a refresh stands.
#[derive(Default)]
struct Refresh {
    /// Alarms on our list when the server began, not named by it yet.
    left: Option<BTreeSet<Key>>,
    /// The server finished its list.
    done: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Status {
    /// `off`, `waiting` (no connection), `listening` or `problem`.
    pub state: &'static str,
    pub problem: Option<String>,
    /// The server can't list its current alarms.
    pub no_refresh: bool,
    pub open: usize,
}

pub struct Alarms {
    file: String,
    store: Arc<Store>,
    outbox: Arc<Outbox>,
    want: RwLock<Plan>,
    using: RwLock<Plan>,
    track: tokio::sync::Mutex<Track>,
    status: RwLock<Status>,
    pub received: AtomicU64,
    /// Names of the server's own event types.
    types: Mutex<HashMap<NodeId, String>>,
    /// Something was not saved: compare with the server again.
    again: Notify,
}

impl Alarms {
    pub fn open(id: &str, store: Arc<Store>, outbox: Arc<Outbox>) -> Arc<Alarms> {
        let file = format!("alarms-{id}.json");
        let saved: Saved = store
            .load(&file)
            .unwrap_or_else(|e| {
                tracing::error!("the list of open alarms can't be read: {e}");
                None
            })
            .unwrap_or_default();
        let off = Plan { stream: saved.stream.clone(), alarms: Default::default() };
        let open: BTreeMap<Key, Open> =
            saved.open.into_iter().map(|o| ((o.alarm.clone(), o.branch.clone()), o)).collect();
        Arc::new(Alarms {
            file,
            store,
            outbox,
            want: RwLock::new(off.clone()),
            using: RwLock::new(off),
            status: RwLock::new(Status { state: "off", open: open.len(), ..Default::default() }),
            track: tokio::sync::Mutex::new(Track { stream: saved.stream, open }),
            received: AtomicU64::new(0),
            types: Default::default(),
            again: Notify::new(),
        })
    }

    pub fn status(&self) -> Status {
        self.status.read().clone()
    }

    pub async fn list(&self) -> Vec<Open> {
        self.track.lock().await.open.values().cloned().collect()
    }

    /// What to record from now on, used at the next [`follow`](Self::follow).
    pub fn want(&self, p: Plan) {
        *self.want.write() = p;
    }

    pub fn changed(&self) -> bool {
        *self.want.read() != *self.using.read()
    }

    /// Switch to what is wanted. No collector may run meanwhile. Alarms of a
    /// stream that gets no more steps would stay open there for ever.
    pub async fn follow(&self) {
        let plan = self.want.read().clone();
        let mut t = self.track.lock().await;
        if plan.off() || plan.stream != t.stream {
            let all = t.open.keys().cloned().collect();
            self.gone(&mut t, all, 0).await;
            // What could not be told is lost with the old stream.
            t.open.clear();
            t.stream = plan.stream.clone();
            self.save(&t);
        }
        let state = if plan.off() { "off" } else { "waiting" };
        *self.status.write() = Status { state, open: t.open.len(), ..Default::default() };
        *self.using.write() = plan;
    }

    /// The connection is being removed.
    pub async fn leave(&self) {
        self.want.write().alarms.record = Record::Off;
        self.follow().await;
    }

    fn save(&self, t: &Track) {
        let s = Saved { stream: t.stream.clone(), open: t.open.values().cloned().collect() };
        if let Err(e) = self.store.save(&self.file, &s) {
            tracing::error!("saving the open alarms: {e}");
        }
        self.status.write().open = t.open.len();
    }

    /// Tell KairoX that the end of these alarms was not seen.
    async fn gone(&self, t: &mut Track, keys: Vec<Key>, skew_ms: i64) {
        let now = (crate::now_ms() + skew_ms) * 1000;
        let entries: Vec<Entry> = keys
            .iter()
            .filter_map(|k| t.open.get(k))
            .map(|o| {
                let time = usable(now).max(o.time + 1);
                let mut e = json!({
                    "alarm": o.alarm, "time": time, "id": format!("lost:{time}"), "action": "lost",
                    "name": o.name, "source": o.source, "type": o.kind, "severity": o.severity,
                });
                if let Some(b) = &o.branch {
                    e["branch"] = json!(b);
                }
                Entry { kind: Kind::Alarms, stream: t.stream.clone(), entry: e }
            })
            .collect();
        if entries.is_empty() {
            return;
        }
        if self.outbox.add(&entries).await {
            for k in &keys {
                t.open.remove(k);
            }
            self.save(t);
        } else {
            self.again.notify_one();
        }
    }

    /// Hand a batch on to KairoX and bring the list up to date.
    async fn take(&self, events: Vec<Fields>, refresh: &mut Refresh, skew_ms: i64, metric: &Metric) {
        let plan = self.using.read().clone();
        if plan.off() {
            return;
        }
        let mut t = self.track.lock().await;
        let mut out = Vec::new();
        let mut closed: BTreeSet<Key> = BTreeSet::new();
        for ev in events {
            match ev.standard_type() {
                Some(REFRESH_START) => {
                    refresh.left = Some(t.open.keys().filter(|k| !closed.contains(*k)).cloned().collect());
                    continue;
                }
                Some(REFRESH_END) => {
                    refresh.done = true;
                    let Some(left) = refresh.left.take() else { continue };
                    // In order: first what came before, then the lost ones.
                    self.pass(&mut t, std::mem::take(&mut out), std::mem::take(&mut closed)).await;
                    self.gone(&mut t, left.into_iter().collect(), skew_ms).await;
                    continue;
                }
                Some(REFRESH_REQUIRED | QUEUE_OVERFLOW) => {
                    self.again.notify_one();
                    continue;
                }
                _ => {}
            }
            self.received.fetch_add(1, Relaxed);
            let severity = ev.severity();
            let Some(alarm) = ev.node("alarm") else {
                if plan.alarms.record == Record::All && severity >= plan.alarms.min_severity {
                    out.push(Entry { kind: Kind::Events, stream: plan.stream.clone(), entry: ev.event(metric) });
                }
                continue;
            };
            let key = (alarm, ev.node("branch"));
            if let Some(left) = &mut refresh.left {
                left.remove(&key);
            }
            let old = t.open.get(&key).filter(|_| !closed.contains(&key)).cloned();
            // An alarm on the list is followed to its end, whatever its severity.
            if old.is_none() && severity < plan.alarms.min_severity {
                continue;
            }
            let (entry, now) = ev.step(&key, old.as_ref(), refresh.left.is_some(), metric);
            out.push(Entry { kind: Kind::Alarms, stream: plan.stream.clone(), entry });
            if ev.flag("retain") == Some(false) {
                closed.insert(key);
            } else {
                closed.remove(&key);
                t.open.insert(key, now);
            }
        }
        self.pass(&mut t, out, closed).await;
    }

    async fn pass(&self, t: &mut Track, out: Vec<Entry>, closed: BTreeSet<Key>) {
        if out.is_empty() {
            return;
        }
        if out.iter().any(|e| e.kind == Kind::Alarms) {
            self.save(t);
        }
        if !self.outbox.add(&out).await {
            // Closed ones stay on the list, so the next refresh finds them.
            self.again.notify_one();
            return;
        }
        let before = t.open.len();
        for k in &closed {
            t.open.remove(k);
        }
        if t.open.len() != before {
            self.save(t);
        }
    }

    fn set(&self, state: &'static str, problem: Option<String>) {
        let mut s = self.status.write();
        s.state = state;
        s.problem = problem;
    }

    /// Start recording on this session, unless it is off.
    pub fn collect(
        self: &Arc<Self>,
        session: Arc<Session>,
        skew_ms: i64,
        metric: Box<Metric>,
        ended: Box<dyn Fn(StatusCode) + Send + Sync>,
    ) -> Option<Collector> {
        if self.using.read().off() {
            return None;
        }
        let (stop, stopped) = watch::channel(false);
        let task = tokio::spawn(self.clone().run(session, skew_ms, metric, Arc::from(ended), stopped));
        Some(Collector { stop, task })
    }

    async fn run(
        self: Arc<Self>,
        session: Arc<Session>,
        skew_ms: i64,
        metric: Box<Metric>,
        ended: Arc<dyn Fn(StatusCode) + Send + Sync>,
        mut stop: watch::Receiver<bool>,
    ) {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let sub = loop {
            let r = tokio::select! {
                r = subscribe(&session, &tx, &ended) => r,
                _ = stop.changed() => break None,
            };
            match r {
                Ok(id) => break Some(id),
                Err(e) => self.set("problem", Some(e)),
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(60)) => {}
                _ = stop.changed() => break None,
            }
        };
        if let Some(sub) = sub {
            self.set("listening", None);
            let mut refresh = Refresh::default();
            // When to ask for all alarms, and when to stop waiting for them.
            let mut ask = Some(Instant::now());
            let mut limit: Option<Instant> = None;
            let mut pause = Duration::from_secs(10);
            loop {
                let far = Instant::now() + Duration::from_secs(86_400);
                tokio::select! {
                    biased;
                    Some(first) = rx.recv() => {
                        self.batch(first, &mut rx, &session, &mut refresh, skew_ms, &*metric).await;
                        if std::mem::take(&mut refresh.done) {
                            limit = None;
                            pause = Duration::from_secs(10);
                            self.set("listening", None);
                        }
                    }
                    _ = stop.changed() => break,
                    _ = self.again.notified() => {
                        let at = Instant::now() + pause;
                        ask = Some(ask.map_or(at, |a| a.min(at)));
                    }
                    _ = tokio::time::sleep_until(ask.unwrap_or(far)) => {
                        ask = None;
                        refresh.left = None;
                        limit = Some(Instant::now() + REFRESH_TIME);
                        match ask_refresh(&session, sub).await {
                            Ok(true) => {}
                            Ok(false) => {
                                limit = None;
                                self.status.write().no_refresh = true;
                            }
                            Err(e) => {
                                limit = None;
                                pause = (pause * 2).min(Duration::from_secs(300));
                                ask = Some(Instant::now() + pause);
                                self.set("listening", Some(format!("The server did not list its current alarms: {e}")));
                            }
                        }
                    }
                    _ = tokio::time::sleep_until(limit.unwrap_or(far)) => {
                        // Without the end mark nothing may be called gone.
                        limit = None;
                        refresh.left = None;
                        pause = (pause * 2).min(Duration::from_secs(300));
                        ask = Some(Instant::now() + pause);
                        self.set("listening", Some("The server did not finish the list of its current alarms.".into()));
                    }
                }
            }
            // The last ones may still be on their way to us.
            while let Ok(first) = rx.try_recv() {
                self.batch(first, &mut rx, &session, &mut refresh, skew_ms, &*metric).await;
            }
            let _ = tokio::time::timeout(Duration::from_secs(1), session.delete_subscription(sub)).await;
        }
        let mut s = self.status.write();
        s.state = "waiting";
        s.problem = None;
    }

    async fn batch(
        &self,
        mut events: Vec<Fields>,
        rx: &mut mpsc::UnboundedReceiver<Vec<Fields>>,
        session: &Session,
        refresh: &mut Refresh,
        skew_ms: i64,
        metric: &Metric,
    ) {
        while events.len() < MAX_BATCH
            && let Ok(more) = rx.try_recv()
        {
            events.extend(more);
        }
        for e in &mut events {
            e.kind = self.type_name(session, e.type_id()).await;
        }
        self.take(events, refresh, skew_ms, metric).await;
    }

    async fn type_name(&self, session: &Session, id: Option<NodeId>) -> String {
        let Some(id) = id else { return String::new() };
        if let Some(t) = standard(&id).and_then(|n| ObjectTypeId::try_from(n).ok()) {
            return format!("{t:?}");
        }
        if let Some(n) = self.types.lock().get(&id) {
            return n.clone();
        }
        let ask = [ReadValueId {
            node_id: id.clone(),
            attribute_id: AttributeId::BrowseName as u32,
            index_range: NumericRange::None,
            data_encoding: QualifiedName::null(),
        }];
        let read = session.read(&ask, TimestampsToReturn::Neither, 0.0);
        let Ok(Ok(v)) = tokio::time::timeout(Duration::from_secs(5), read).await else { return id.to_string() };
        let name = match v.into_iter().next().and_then(|v| v.value) {
            Some(Variant::QualifiedName(q)) if !q.name.as_ref().is_empty() => q.name.as_ref().to_string(),
            _ => id.to_string(),
        };
        self.types.lock().insert(id, name.clone());
        name
    }
}

/// The metric recorded from a variable, if any.
type Metric = dyn Fn(&NodeId) -> Option<String> + Send + Sync;

/// Records the alarms of one session until it is stopped.
pub struct Collector {
    stop: watch::Sender<bool>,
    task: tokio::task::JoinHandle<()>,
}

impl Collector {
    /// Returns when everything received is on disk.
    pub async fn stop(mut self) {
        self.stop.send_replace(true);
        if tokio::time::timeout(Duration::from_secs(8), &mut self.task).await.is_err() {
            self.task.abort();
        }
    }
}

struct Callback {
    fields: Arc<Vec<Field>>,
    tx: mpsc::UnboundedSender<Vec<Fields>>,
    ended: Arc<dyn Fn(StatusCode) + Send + Sync>,
}

impl OnSubscriptionNotificationCore for Callback {
    fn on_subscription_notification(&mut self, n: NotificationMessage, _: MonitoredItemMap<'_>) {
        let mut out = Vec::new();
        for o in n.notification_data.into_iter().flatten() {
            if let Some(s) = o.inner_as::<StatusChangeNotification>() {
                (self.ended)(s.status);
            } else if let Some(l) = o.into_inner_as::<EventNotificationList>() {
                for e in l.events.into_iter().flatten() {
                    let v = self.fields.iter().map(|f| f.2).zip(e.event_fields.into_iter().flatten()).collect();
                    out.push(Fields { v, kind: String::new() });
                }
            }
        }
        if !out.is_empty() {
            let _ = self.tx.send(out);
        }
    }
}

/// Ask for events. Tried again without the limits, for servers that refuse
/// types they don't know.
async fn subscribe(
    session: &Session,
    tx: &mpsc::UnboundedSender<Vec<Fields>>,
    ended: &Arc<dyn Fn(StatusCode) + Send + Sync>,
) -> Result<u32, String> {
    let mut last = String::new();
    for sets in [&[EVENT, ALARM, LIMIT][..], &[EVENT, ALARM], &[EVENT]] {
        let fields: Arc<Vec<Field>> = Arc::new(sets.concat());
        let cb = Callback { fields: fields.clone(), tx: tx.clone(), ended: ended.clone() };
        let sub = session
            .create_subscription(Duration::from_millis(500), 120, 20, 0, 0, true, cb)
            .await
            .map_err(|e| opc::explain(e.status()))?;
        let select = fields
            .iter()
            .map(|(of, path, _)| SimpleAttributeOperand {
                type_definition_id: NodeId::new(0, *of),
                browse_path: Some(path.iter().map(|p| QualifiedName::from(*p)).collect()),
                attribute_id: if path.is_empty() { AttributeId::NodeId } else { AttributeId::Value } as u32,
                index_range: NumericRange::None,
            })
            .collect();
        let filter = EventFilter { select_clauses: Some(select), where_clause: ContentFilter { elements: None } };
        let what = ReadValueId {
            node_id: NodeId::new(0, SERVER),
            attribute_id: AttributeId::EventNotifier as u32,
            index_range: NumericRange::None,
            data_encoding: QualifiedName::null(),
        };
        let how = MonitoringParameters {
            sampling_interval: 0.0,
            queue_size: QUEUE,
            discard_oldest: true,
            filter: ExtensionObject::from_message(filter),
            ..Default::default()
        };
        let ask = vec![MonitoredItemCreateRequest::new(what, MonitoringMode::Reporting, how)];
        let code = match session.create_monitored_items(sub, TimestampsToReturn::Both, ask).await {
            Ok(r) => r.first().map_or(StatusCode::BadUnexpectedError, |r| r.result.status_code),
            Err(e) => e.status(),
        };
        if code.is_good() {
            return Ok(sub);
        }
        let _ = session.delete_subscription(sub).await;
        last = match code {
            c if c == StatusCode::BadAttributeIdInvalid || c == StatusCode::BadNodeIdUnknown => {
                return Err("This server offers no alarms or events.".into());
            }
            c if c == StatusCode::BadUserAccessDenied => {
                return Err("The login may not read alarms on this server.".into());
            }
            c => opc::explain(c),
        };
    }
    Err(last)
}

/// Ask the server to send all its current alarms again. False when it can't.
async fn ask_refresh(session: &Session, sub: u32) -> Result<bool, String> {
    let ask = CallMethodRequest {
        object_id: NodeId::new(0, CONDITION),
        method_id: NodeId::new(0, CONDITION_REFRESH),
        input_arguments: Some(vec![Variant::from(sub)]),
    };
    let code = match session.call(vec![ask]).await {
        Ok(r) => r.first().map_or(StatusCode::BadUnexpectedError, |r| r.status_code),
        Err(e) => e.status(),
    };
    let never = [
        StatusCode::BadMethodInvalid,
        StatusCode::BadNodeIdUnknown,
        StatusCode::BadNodeIdInvalid,
        StatusCode::BadNotSupported,
        StatusCode::BadNotImplemented,
        StatusCode::BadServiceUnsupported,
    ];
    match code {
        c if c.is_good() => Ok(true),
        c if never.contains(&c) => Ok(false),
        c => Err(opc::explain(c)),
    }
}

// --------------------------------------------------------------- one event

fn standard(n: &NodeId) -> Option<u32> {
    match (&n.identifier, n.namespace) {
        (opcua::types::Identifier::Numeric(i), 0) => Some(*i),
        _ => None,
    }
}

/// One event of the server.
#[derive(Default, Clone)]
struct Fields {
    v: HashMap<&'static str, Variant>,
    /// Name of its type.
    kind: String,
}

/// Short text as KairoX takes it: at most 512 bytes on one line.
fn short(s: &str) -> String {
    cut(&s.replace(|c: char| c.is_control(), " "), 512).to_string()
}

fn cut(s: &str, max: usize) -> &str {
    let mut n = s.len().min(max);
    while !s.is_char_boundary(n) {
        n -= 1;
    }
    &s[..n]
}

/// KairoX refuses times from before 1980 and more than a day ahead.
fn usable(t: i64) -> i64 {
    let now = crate::now_ms() * 1000;
    if t < 315_532_800_000_000 || t > now + DAY_US - 3_600_000_000 { now } else { t }
}

impl Fields {
    fn type_id(&self) -> Option<NodeId> {
        match self.v.get("type") {
            Some(Variant::NodeId(n)) => Some((**n).clone()),
            _ => None,
        }
    }

    fn standard_type(&self) -> Option<u32> {
        standard(&self.type_id()?)
    }

    fn node_id(&self, k: &str) -> Option<NodeId> {
        match self.v.get(k) {
            Some(Variant::NodeId(n)) if !n.is_null() => Some((**n).clone()),
            _ => None,
        }
    }

    fn node(&self, k: &str) -> Option<String> {
        let s = self.node_id(k)?.to_string();
        if s.len() <= 512 && !s.contains(|c: char| c.is_control()) {
            return Some(s);
        }
        // Too long for an id: name it by its content.
        use sha2::{Digest, Sha256};
        Some(Sha256::digest(&s).iter().fold("sha256:".to_string(), |a, b| format!("{a}{b:02x}")))
    }

    fn text(&self, k: &str) -> String {
        match self.v.get(k) {
            Some(Variant::String(s)) => s.as_ref().to_string(),
            Some(Variant::LocalizedText(t)) => t.text.as_ref().to_string(),
            _ => String::new(),
        }
    }

    fn flag(&self, k: &str) -> Option<bool> {
        match self.v.get(k) {
            Some(Variant::Boolean(b)) => Some(*b),
            _ => None,
        }
    }

    fn number(&self, k: &str) -> Option<f64> {
        match opc::to_value(self.v.get(k)?.clone()) {
            Ok(Some(kairox_core::Value::Double(f))) => Some(f),
            Ok(Some(kairox_core::Value::Long(n))) => Some(n as f64),
            _ => None,
        }
    }

    /// Microseconds since 1970.
    fn at(&self, k: &str) -> Option<i64> {
        match self.v.get(k) {
            Some(Variant::DateTime(d)) if !d.is_null() => Some(d.as_chrono().timestamp_micros()),
            _ => None,
        }
    }

    fn severity(&self) -> u16 {
        self.number("severity").map_or(1, |s| s.clamp(1.0, 1000.0) as u16)
    }

    /// What alarms and other events have in common.
    fn common(&self, metric: &Metric) -> (Map<String, Value>, Map<String, Value>) {
        let mut e = Map::new();
        let mut more = Map::new();
        let real = self.at("time").unwrap_or(0);
        let time = usable(real);
        e.insert("time".into(), time.into());
        if time != real && real != 0 {
            more.insert("server_time_us".into(), real.into());
        }
        if let Some(Variant::ByteString(b)) = self.v.get("id")
            && !b.is_null_or_empty()
        {
            let hex: String = b.as_ref().iter().take(256).map(|x| format!("{x:02x}")).collect();
            e.insert("id".into(), hex.into());
        }
        for (k, v) in [("type", short(&self.kind)), ("source", short(&self.text("source")))] {
            if !v.is_empty() {
                e.insert(k.into(), v.into());
            }
        }
        e.insert("severity".into(), self.severity().into());
        let message = self.text("message");
        if !message.is_empty() {
            e.insert("message".into(), cut(&message, 16 * 1024).into());
        }
        for (k, name) in [("source_node", "source_node"), ("input", "input_node")] {
            if let Some(n) = self.node(k) {
                more.insert(name.into(), n.into());
            }
        }
        if let Some(m) = self.node_id("input").as_ref().or(self.node_id("source_node").as_ref()).and_then(metric) {
            more.insert("metric".into(), m.into());
        }
        (e, more)
    }

    fn event(&self, metric: &Metric) -> Value {
        let (mut e, more) = self.common(metric);
        if self.kind.starts_with("Audit") {
            e.insert("category".into(), "audit".into());
        }
        if !more.is_empty() {
            e.insert("attributes".into(), more.into());
        }
        e.into()
    }

    /// The step for KairoX, and the alarm as it is after it.
    fn step(&self, key: &Key, old: Option<&Open>, refreshing: bool, metric: &Metric) -> (Value, Open) {
        let (mut e, mut more) = self.common(metric);
        let time = e["time"].as_i64().unwrap_or(0);
        let enabled = self.flag("enabled");
        let mut state = Map::new();
        for k in FLAGS {
            match self.flag(k) {
                Some(b) => state.insert(k.into(), b.into()),
                // The rest of a disabled alarm is not known.
                None if enabled == Some(false) => state.insert(k.into(), Value::Null),
                None => None,
            };
        }
        match self.v.get("shelving") {
            Some(Variant::NodeId(n)) if !n.is_null() => {
                let s = standard(n);
                state.insert("shelved".into(), (s != Some(2930)).into());
                if let Some(how) = [(2932, "timed"), (2933, "once")].iter().find(|x| s == Some(x.0)) {
                    more.insert("shelving".into(), how.1.into());
                }
            }
            _ => {}
        }
        if let Some(b) = self.flag("retain") {
            state.insert("open".into(), b.into());
        }
        let since = self.at("active_since").filter(|t| self.flag("active") == Some(true) && usable(*t) == *t);
        if let Some(t) = since {
            state.insert("active_since".into(), t.into());
        }
        let now = Open {
            alarm: key.0.clone(),
            branch: key.1.clone(),
            name: short(&self.text("name")),
            source: short(&self.text("source")),
            kind: short(&self.kind),
            severity: self.severity(),
            message: cut(&self.text("message"), 1000).into(),
            active_since: since,
            time,
            comment: short(&self.text("comment")),
            state,
        };
        // In a refresh several steps may have become one, so only the state is sure.
        let action = if refreshing { None } else { action(old, &now) };
        if let Some(a) = action {
            e.insert("action".into(), a.into());
        }
        // The server repeats who did the last step in every later one.
        let person = !matches!(action, None | Some("raised" | "cleared" | "changed"));
        for (k, v) in [("user", short(&self.text("user"))), ("comment", now.comment.clone())] {
            if person && !v.is_empty() {
                e.insert(k.into(), v.into());
            }
        }
        e.insert("alarm".into(), key.0.clone().into());
        if let Some(b) = &key.1 {
            e.insert("branch".into(), b.clone().into());
        }
        if !now.name.is_empty() {
            e.insert("name".into(), now.name.clone().into());
        }
        e.insert("state".into(), now.state.clone().into());
        for (_, _, k) in LIMITS {
            if let Some(n) = self.number(k) {
                more.insert(k.into(), n.into());
            }
        }
        if let Some((level, _, k)) = self.level() {
            more.insert("level".into(), level.into());
            if let Some(n) = self.number(k) {
                e.insert("limit".into(), n.into());
            }
        }
        if let Some(Variant::StatusCode(q)) = self.v.get("quality")
            && !q.is_good()
        {
            more.insert("quality".into(), if q.is_bad() { "bad" } else { "uncertain" }.into());
        }
        if !more.is_empty() {
            e.insert("attributes".into(), more.into());
        }
        (e.into(), now)
    }

    /// Which limit is crossed, the furthest first.
    fn level(&self) -> Option<(&'static str, &'static str, &'static str)> {
        if self.flag("active") != Some(true) {
            return None;
        }
        let exclusive = match self.v.get("limit_state") {
            Some(Variant::NodeId(n)) => match standard(n) {
                Some(9329) => Some("high_high"),
                Some(9331) => Some("high"),
                Some(9333) => Some("low"),
                Some(9335) => Some("low_low"),
                _ => None,
            },
            _ => None,
        };
        LIMITS.into_iter().find(|(name, on, _)| Some(*name) == exclusive || self.flag(on) == Some(true))
    }
}

/// What happened between two reports of an alarm.
fn action(old: Option<&Open>, now: &Open) -> Option<&'static str> {
    let get = |o: &Open, k: &str| o.state.get(k).and_then(Value::as_bool);
    let Some(old) = old else { return (get(now, "active") == Some(true)).then_some("raised") };
    let turned = |k: &str, to: bool| get(now, k) == Some(to) && get(old, k) == Some(!to);
    let steps = [
        ("active", true, "raised"),
        ("active", false, "cleared"),
        ("acknowledged", true, "acknowledged"),
        ("confirmed", true, "confirmed"),
        ("shelved", true, "shelved"),
        ("shelved", false, "unshelved"),
        ("suppressed", true, "suppressed"),
        ("suppressed", false, "unsuppressed"),
        ("out_of_service", true, "out_of_service"),
        ("out_of_service", false, "in_service"),
        ("enabled", true, "enabled"),
        ("enabled", false, "disabled"),
    ];
    if let Some(s) = steps.iter().find(|s| turned(s.0, s.1)) {
        return Some(s.2);
    }
    if now.comment != old.comment && !now.comment.is_empty() {
        return Some("commented");
    }
    let same = now.severity == old.severity && now.message == old.message && now.state == old.state;
    (!same).then_some("changed")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::outbox::tests::{Fake, fake, until};
    use opcua::types::{DateTime, LocalizedText, UAString};

    const NOW: i64 = 1_798_620_000_000_000;

    fn mark(kind: u32) -> Fields {
        Fields { v: [("type", Variant::from(NodeId::new(0, kind)))].into(), kind: String::new() }
    }

    /// One event: `flags` are active, acknowledged and retain.
    fn ev(alarm: &str, sec: i64, flags: [bool; 3]) -> Fields {
        let t = DateTime::from(chrono::DateTime::from_timestamp_micros(NOW + sec * 1_000_000).unwrap());
        let v = [
            ("type", Variant::from(NodeId::new(0, 9341u32))),
            // The same id for all alarms at a time, as seen on a real server.
            ("id", Variant::from(opcua::types::ByteString::from(sec.to_be_bytes().to_vec()))),
            ("time", Variant::from(t)),
            ("severity", Variant::from(500u16)),
            ("message", Variant::from(LocalizedText::from("Too hot"))),
            ("alarm", Variant::from(NodeId::new(7, alarm))),
            ("branch", Variant::from(NodeId::null())),
            ("active", Variant::from(flags[0])),
            ("acknowledged", Variant::from(flags[1])),
            ("retain", Variant::from(flags[2])),
            ("limit_state", Variant::from(NodeId::new(0, 9331u32))),
            ("high_limit", Variant::from(80.0)),
            ("user", Variant::from(UAString::from("asha"))),
        ];
        Fields { v: v.into(), kind: "ExclusiveLevelAlarmType".into() }
    }

    struct Setup {
        dir: tempfile::TempDir,
        outbox: Arc<Outbox>,
        got: Fake,
    }

    async fn setup() -> Setup {
        let dir = tempfile::tempdir().unwrap();
        let (k, got) = fake().await;
        let outbox = Outbox::start(&dir.path().join("b"), 1 << 24, Some(k)).unwrap();
        Setup { dir, outbox, got }
    }

    impl Setup {
        async fn alarms(&self, record: Record, min_severity: u16) -> Arc<Alarms> {
            let a = Alarms::open("x", Arc::new(Store::open(self.dir.path()).unwrap()), self.outbox.clone());
            a.want(Plan { stream: "p.dcs1".into(), alarms: config::Alarms { record, min_severity } });
            a.follow().await;
            a
        }

        /// What KairoX got since the last call: `(alarm, action)`.
        async fn steps(&self) -> Vec<(String, String)> {
            until(|| self.outbox.waiting.load(Relaxed) == 0).await;
            let all = std::mem::take(&mut self.got.lock().1);
            let s = |v: &Value| v.as_str().unwrap_or("-").trim_start_matches("ns=7;s=").to_string();
            all.iter().map(|(_, e)| (s(&e["alarm"]), s(&e["action"]))).collect()
        }
    }

    fn want(l: &[(&str, &str)]) -> Vec<(String, String)> {
        l.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
    }

    async fn take(a: &Alarms, r: &mut Refresh, e: Vec<Fields>) {
        a.take(e, r, 0, &|_| None).await;
    }

    #[tokio::test]
    async fn names_each_step_of_an_alarm() {
        let s = setup().await;
        let a = s.alarms(Record::Alarms, 1).await;
        let r = &mut Refresh::default();
        take(&a, r, vec![ev("a", 1, [true, false, true]), ev("a", 2, [true, true, true])]).await;
        assert_eq!(a.list().await.len(), 1);
        until(|| s.outbox.waiting.load(Relaxed) == 0).await;
        let (stream, first) = s.got.lock().1[0].clone();
        assert_eq!((stream.as_str(), first["time"].as_i64()), ("p.dcs1", Some(NOW + 1_000_000)));
        assert_eq!(first["state"], json!({"active": true, "acknowledged": false, "open": true}));
        assert_eq!((&first["limit"], &first["attributes"]["level"]), (&json!(80.0), &json!("high")));
        assert_eq!((&first["user"], &s.got.lock().1[1].1["user"]), (&Value::Null, &json!("asha")));
        // Cleared and closed, raised again, all in one batch.
        take(&a, r, vec![ev("a", 3, [false, true, false]), ev("a", 4, [true, false, true])]).await;
        assert_eq!(s.steps().await, want(&[("a", "raised"), ("a", "acknowledged"), ("a", "cleared"), ("a", "raised")]));
        assert_eq!(a.list().await.len(), 1);
    }

    #[tokio::test]
    async fn finds_what_ended_while_away() {
        let s = setup().await;
        let a = s.alarms(Record::Alarms, 1).await;
        let on = [true, false, true];
        take(&a, &mut Refresh::default(), vec![ev("a", 1, on), ev("b", 1, on)]).await;
        s.steps().await;
        // A restart: the list comes from disk.
        drop(a);
        let a = s.alarms(Record::Alarms, 1).await;
        assert_eq!(a.list().await.len(), 2);
        let r = &mut Refresh::default();
        // An unfinished list proves nothing.
        take(&a, r, vec![mark(REFRESH_START), ev("a", 1, on)]).await;
        assert_eq!(s.steps().await, want(&[("a", "-")]));
        r.left = None;
        take(&a, r, vec![mark(REFRESH_START), ev("a", 1, on), ev("c", 5, on)]).await;
        take(&a, r, vec![mark(REFRESH_END), ev("d", 6, on)]).await;
        assert_eq!(s.steps().await, want(&[("a", "-"), ("c", "-"), ("b", "lost"), ("d", "raised")]));
        let left: Vec<String> = a.list().await.into_iter().map(|o| o.alarm).collect();
        assert_eq!(left, ["ns=7;s=a", "ns=7;s=c", "ns=7;s=d"]);
    }

    #[tokio::test]
    async fn severity_and_other_events() {
        let s = setup().await;
        let a = s.alarms(Record::Alarms, 600).await;
        let r = &mut Refresh::default();
        let at = |mut e: Fields, n: u16| {
            e.v.insert("severity", Variant::from(n));
            e
        };
        let on = [true, false, true];
        take(&a, r, vec![at(ev("low", 1, on), 599), at(ev("a", 1, on), 600)]).await;
        // Followed to its end although it is less severe now.
        take(&a, r, vec![at(ev("a", 2, [false, true, false]), 100)]).await;
        assert_eq!(s.steps().await, want(&[("a", "raised"), ("a", "cleared")]));
        let mut plain = at(ev("x", 3, on), 900);
        plain.v.remove("alarm");
        plain.kind = "AuditEventType".into();
        take(&a, r, vec![plain.clone()]).await;
        assert_eq!(s.steps().await, []);
        let a = s.alarms(Record::All, 600).await;
        take(&a, r, vec![plain]).await;
        until(|| s.outbox.waiting.load(Relaxed) == 0).await;
        let e = s.got.lock().1[0].1.clone();
        assert_eq!((&e["category"], &e["type"]), (&json!("audit"), &json!("AuditEventType")));
        assert!(e.get("state").is_none());
    }

    #[tokio::test]
    async fn switching_off_or_renaming_closes_the_old_stream() {
        let s = setup().await;
        let a = s.alarms(Record::Alarms, 1).await;
        take(&a, &mut Refresh::default(), vec![ev("a", 1, [true, false, true])]).await;
        a.want(Plan { stream: "p.new".into(), alarms: a.using.read().alarms.clone() });
        assert!(a.changed());
        a.follow().await;
        assert_eq!(s.steps().await, want(&[("a", "raised"), ("a", "lost")]));
        assert!(a.list().await.is_empty() && !a.changed());
        take(&a, &mut Refresh::default(), vec![ev("a", 1, [true, false, true])]).await;
        a.leave().await;
        until(|| s.outbox.waiting.load(Relaxed) == 0).await;
        assert!(s.got.lock().1.iter().all(|(stream, _)| stream == "p.new"));
        assert_eq!(s.steps().await.len(), 2);
        assert_eq!(a.status().state, "off");
    }

    #[test]
    fn odd_values_stay_acceptable() {
        let mut e = ev(&"x".repeat(600), 1, [true, false, true]);
        e.v.insert("time", Variant::from(DateTime::null()));
        e.v.insert("source", Variant::from(UAString::from("Tank\n1")));
        e.v.insert("severity", Variant::from(0u16));
        let key = (e.node("alarm").unwrap(), None);
        let (v, _) = e.step(&key, None, false, &|_| None);
        assert!(v["alarm"].as_str().unwrap().len() < 100);
        assert_eq!((&v["source"], &v["severity"]), (&json!("Tank 1"), &json!(1)));
        assert!((v["time"].as_i64().unwrap() - crate::now_ms() * 1000).abs() < 5_000_000);
    }
}
