//! One OPC UA server: keeps the connection up, keeps the subscriptions in
//! step with what the admin picked and hands readings to the sender.

use crate::alarms::{self, Alarms};
use crate::config::{Connection, Group, Mode, Store};
use crate::opc::{self, CertInfo, ConnectError, Identity, Limits};
use crate::recorder::{Reading, Rule, State};
use crate::sender::{Sender, Series};
use futures::StreamExt;
use kairox_core::{Point, Quality, Value};

use opcua::client::{
    MonitoredItemMap, OnSubscriptionNotificationCore, Session, SessionActivity, SessionPollResult, SubscriptionActivity,
};
use opcua::types::{
    DataChangeNotification, DataValue, MonitoredItemCreateRequest, MonitoringMode, MonitoringParameters, NodeId,
    NotificationMessage, StatusChangeNotification, TimestampsToReturn,
};
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering::Relaxed};
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

const ITEMS_PER_SUBSCRIPTION: usize = 5000;
/// How often "still running" is written to disk.
const ALIVE_EVERY: Duration = Duration::from_secs(2);
/// No answer for this long means the connection is lost.
const SILENT: Duration = Duration::from_secs(15);
const SNAPSHOT_EVERY: Duration = Duration::from_secs(30);

pub struct PlanItem {
    pub node: NodeId,
    pub series: Arc<Series>,
    pub group: String,
}

struct Item {
    series: Arc<Series>,
    group: String,
    speed_ms: u64,
    rule: Rule,
    state: State,
    error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Status {
    /// `off`, `connecting`, `connected`, `needs_trust` or `problem`.
    pub state: &'static str,
    pub problem: Option<String>,
    pub cert: Option<CertInfo>,
    pub since_ms: i64,
    /// The speed the server really checks at, per speed asked for, when it differs.
    pub real_speed_ms: BTreeMap<u64, u64>,
}

/// The last value of a variable, for the variables page.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Last {
    pub value: Option<Value>,
    pub quality: Option<&'static str>,
    pub ts: Option<i64>,
    pub problem: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Saved {
    node: String,
    metric: String,
    ts: i64,
    value: Value,
    bad: bool,
    gap: bool,
}

#[derive(Serialize, Deserialize)]
struct Alive {
    ts: i64,
}

pub struct Link {
    pub id: String,
    identity: Arc<Identity>,
    sender: Arc<Sender>,
    store: Arc<Store>,
    pub alarms: Arc<Alarms>,
    conn: RwLock<Connection>,
    items: Mutex<HashMap<NodeId, Item>>,
    changed: watch::Sender<u64>,
    stop: watch::Sender<bool>,
    pub status: RwLock<Status>,
    session: RwLock<Option<(Arc<Session>, Limits)>>,
    /// Counts connections, so late readings of an old one are ignored.
    epoch: AtomicU64,
    /// When the server last answered, on its clock.
    alive: AtomicI64,
    /// The server's clock minus ours.
    skew: AtomicI64,
    pub received: AtomicU64,
    /// Last values of an earlier run, until the first plan arrives.
    earlier: Mutex<HashMap<String, Saved>>,
}

enum End {
    Changed,
    Stop,
    Lost(String),
    Untrusted(Box<CertInfo>, String),
}

enum Event {
    Up,
    Alive,
    Down(String),
}

impl Link {
    pub fn new(
        conn: Connection,
        identity: Arc<Identity>,
        sender: Arc<Sender>,
        store: Arc<Store>,
        alarms: Arc<Alarms>,
    ) -> Arc<Link> {
        let id = conn.id.clone();
        // After a crash the last value is known up to 30 s back, and the
        // moment it stopped to 2 s.
        let alive = store.load::<Alive>(&format!("alive-{id}.json")).ok().flatten();
        let saved: Vec<Saved> = store.load(&format!("last-{id}.json")).ok().flatten().unwrap_or_default();
        let earlier = saved
            .into_iter()
            .map(|mut s| {
                if !s.gap {
                    let stopped = alive.as_ref().map_or(s.ts, |a| a.ts + ALIVE_EVERY.as_millis() as i64);
                    s.ts = stopped.max(s.ts + 1);
                }
                (s.node.clone(), s)
            })
            .collect();
        Arc::new(Link {
            id,
            identity,
            sender,
            store,
            alarms,
            conn: RwLock::new(conn),
            items: Default::default(),
            changed: watch::channel(0).0,
            stop: watch::channel(false).0,
            status: RwLock::new(Status { state: "connecting", since_ms: crate::now_ms(), ..Default::default() }),
            session: RwLock::new(None),
            epoch: AtomicU64::new(0),
            alive: AtomicI64::new(0),
            skew: AtomicI64::new(0),
            received: AtomicU64::new(0),
            earlier: Mutex::new(earlier),
        })
    }

    /// Record exactly these variables from now on.
    pub fn apply(&self, conn: Connection, plan: Vec<PlanItem>, groups: &[Group], alarms: alarms::Plan) {
        let now = self.server_now();
        let mut out = Vec::new();
        {
            let mut items = self.items.lock();
            let mut old = std::mem::take(&mut *items);
            let mut earlier = std::mem::take(&mut *self.earlier.lock());
            for p in plan {
                let Some(g) = groups.iter().find(|g| g.id == p.group).or(groups.first()) else { continue };
                let rule = Rule {
                    mode: g.mode,
                    speed_ms: g.speed_ms as i64,
                    deadband: g.deadband,
                    repeat_ms: g.repeat_s as i64 * 1000,
                };
                let mut item = match old.remove(&p.node) {
                    Some(i) => i,
                    None => {
                        let state = match earlier.remove(&p.node.to_string()) {
                            Some(s) if s.metric == p.series.metric => {
                                let last = Point::with_quality(s.ts, s.value, Quality::Bad);
                                if !s.gap {
                                    out.push((p.series.clone(), last.clone()));
                                }
                                State::after_gap(last)
                            }
                            _ => State::default(),
                        };
                        Item { series: p.series.clone(), group: String::new(), speed_ms: 0, rule, state, error: None }
                    }
                };
                if item.series != p.series {
                    // A new name or tag: close the old history and open the new one.
                    let last = item.state.last().cloned();
                    let live = self.session.read().is_some();
                    end(&mut item, now, &mut out);
                    item.state = State::default();
                    item.series = p.series;
                    if let Some(l) = last.filter(|_| live) {
                        let r = Reading { source_ts: None, server_ts: None, value: Some(l.value), quality: l.quality };
                        feed(&mut item, |s, rule, o| s.reading(r, rule, now, o), &mut out);
                    }
                }
                item.group = g.id.clone();
                item.speed_ms = g.speed_ms;
                item.rule = rule;
                items.insert(p.node, item);
            }
            for (_, mut i) in old {
                end(&mut i, now, &mut out);
            }
        }
        self.sender.push(out);
        self.alarms.want(alarms);
        *self.conn.write() = conn;
        self.changed.send_modify(|v| *v += 1);
    }

    pub fn session(&self) -> Result<(Arc<Session>, Limits), String> {
        self.session.read().clone().ok_or_else(|| {
            let s = self.status.read();
            s.problem.clone().unwrap_or_else(|| "Not connected to the OPC UA server.".into())
        })
    }

    pub fn last(&self, node: &str) -> Last {
        let Ok(id) = node.parse::<NodeId>() else { return Last::default() };
        let items = self.items.lock();
        let Some(i) = items.get(&id) else { return Last::default() };
        let l = i.state.last();
        Last {
            value: l.map(|p| p.value.clone()),
            quality: l.map(|p| p.quality.as_str()),
            ts: l.map(|p| p.ts),
            problem: i.error.clone(),
        }
    }

    /// `(recorded, with a problem)`.
    pub fn counts(&self) -> (usize, usize) {
        let i = self.items.lock();
        (i.len(), i.values().filter(|i| i.error.is_some()).count())
    }

    fn server_now(&self) -> i64 {
        crate::now_ms() + self.skew.load(Relaxed)
    }

    fn set_status(&self, state: &'static str, problem: Option<String>, cert: Option<CertInfo>) {
        let mut s = self.status.write();
        if s.state != state {
            s.since_ms = crate::now_ms();
        }
        s.state = state;
        s.problem = problem;
        s.cert = cert;
    }

    /// Stop for good, leaving a mark where the data ends.
    pub async fn shut_down(&self) {
        self.stop.send_replace(true);
        for _ in 0..50 {
            if self.session.read().is_none() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        self.lost();
        self.save_last();
    }

    /// Mark the gap for every variable, once.
    fn lost(&self) {
        self.epoch.fetch_add(1, Relaxed);
        *self.session.write() = None;
        let alive = self.alive.load(Relaxed);
        let mut out = Vec::new();
        for i in self.items.lock().values_mut() {
            feed(i, |s, _, o| s.lost(alive, o), &mut out);
        }
        self.sender.push(out);
    }

    fn save_last(&self) {
        let v: Vec<Saved> = {
            let items = self.items.lock();
            items
                .iter()
                .filter_map(|(n, i)| {
                    let p = i.state.last()?;
                    Some(Saved {
                        node: n.to_string(),
                        metric: i.series.metric.clone(),
                        ts: p.ts,
                        value: p.value.clone(),
                        bad: p.quality == Quality::Bad,
                        gap: i.state.in_gap(),
                    })
                })
                .collect()
        };
        if let Err(e) = self.store.save(&format!("last-{}.json", self.id), &v) {
            tracing::error!("saving the last values: {e}");
        }
    }

    pub async fn run(self: Arc<Self>) {
        let mut changed = self.changed.subscribe();
        let mut stop = self.stop.subscribe();
        let mut wait = Duration::from_secs(1);
        loop {
            changed.borrow_and_update();
            if *stop.borrow() {
                return;
            }
            self.alarms.follow().await;
            let conn = self.conn.read().clone();
            if !conn.enabled {
                self.set_status("off", None, None);
                tokio::select! { _ = changed.changed() => {}, _ = stop.changed() => {} }
                continue;
            }
            let started = Instant::now();
            let end = self.connection(&conn, &mut changed, &mut stop).await;
            self.lost();
            match end {
                End::Stop => return,
                End::Changed => {
                    wait = Duration::from_secs(1);
                    continue;
                }
                End::Lost(why) => {
                    tracing::warn!(connection = conn.name, "{why}");
                    self.set_status("problem", Some(why), None);
                }
                End::Untrusted(cert, why) => self.set_status("needs_trust", Some(why), Some(*cert)),
            }
            if started.elapsed() > Duration::from_secs(60) {
                wait = Duration::from_secs(1);
            }
            tokio::select! {
                _ = tokio::time::sleep(wait) => {}
                _ = changed.changed() => {}
                _ = stop.changed() => {}
            }
            wait = (wait * 2).min(Duration::from_secs(30));
        }
    }

    async fn connection(
        self: &Arc<Self>,
        conn: &Connection,
        changed: &mut watch::Receiver<u64>,
        stop: &mut watch::Receiver<bool>,
    ) -> End {
        if !matches!(self.status.read().state, "needs_trust" | "problem") {
            self.set_status("connecting", None, None);
        }
        let (session, stream) = match opc::open(&self.identity, conn).await {
            Ok(x) => x,
            Err(ConnectError::Other(e)) => return End::Lost(e),
            Err(ConnectError::Untrusted(c, why)) => return End::Untrusted(c, why),
        };
        let (tx, mut events) = mpsc::unbounded_channel();
        let pump_tx = tx.clone();
        let pump = tokio::spawn(async move {
            tokio::pin!(stream);
            loop {
                let ev = match stream.next().await {
                    Some(Ok(SessionPollResult::Reconnected(_))) => Event::Up,
                    Some(Ok(
                        SessionPollResult::SessionActivity(SessionActivity::KeepAliveSucceeded)
                        | SessionPollResult::Subscription(SubscriptionActivity::Publish),
                    )) => Event::Alive,
                    Some(Ok(SessionPollResult::ConnectionLost(s) | SessionPollResult::ReconnectFailed(s))) => {
                        Event::Down(opc::explain(s))
                    }
                    Some(Err(s)) => Event::Down(opc::explain(s)),
                    None => Event::Down("The connection was closed.".into()),
                    Some(Ok(_)) => continue,
                };
                let down = matches!(ev, Event::Down(_));
                if pump_tx.send(ev).is_err() || down {
                    return;
                }
            }
        });
        let mut collector = None;
        let end = self.connected(conn, &session, &tx, &mut events, changed, stop, &mut collector).await;
        if let Some(c) = collector {
            alarms::Collector::stop(c).await;
        }
        // Nothing more is taken from this session.
        self.epoch.fetch_add(1, Relaxed);
        if !matches!(end, End::Lost(_)) {
            let _ = tokio::time::timeout(Duration::from_secs(3), session.disconnect()).await;
        }
        pump.abort();
        end
    }

    #[allow(clippy::too_many_arguments)]
    async fn connected(
        self: &Arc<Self>,
        conn: &Connection,
        session: &Arc<Session>,
        tx: &mpsc::UnboundedSender<Event>,
        events: &mut mpsc::UnboundedReceiver<Event>,
        changed: &mut watch::Receiver<u64>,
        stop: &mut watch::Receiver<bool>,
        collector: &mut Option<alarms::Collector>,
    ) -> End {
        loop {
            tokio::select! {
                e = tokio::time::timeout(Duration::from_secs(40), events.recv()) => match e {
                    Ok(Some(Event::Up)) => break,
                    Ok(Some(Event::Alive)) => {}
                    Ok(Some(Event::Down(e))) => return End::Lost(e),
                    Ok(None) | Err(_) => return End::Lost("The server did not finish the connection.".into()),
                },
                _ = stop.changed() => return End::Stop,
            }
        }
        let limits = Limits::of(session).await;
        self.read_clock(session).await;
        self.alive.store(self.server_now(), Relaxed);
        let epoch = self.epoch.fetch_add(1, Relaxed) + 1;
        *self.session.write() = Some((session.clone(), limits));
        self.set_status("connected", None, None);
        tracing::info!(connection = conn.name, "connected");

        let mut subs = Subscriptions::default();
        if let Err(e) = self.subscribe(session, &limits, epoch, tx, &mut subs).await {
            return End::Lost(e);
        }
        *collector = self.collect_alarms(session, tx);
        let mut tick = tokio::time::interval(Duration::from_millis(100));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut last_tick = self.server_now();
        let mut clock = tokio::time::interval(Duration::from_secs(60));
        let mut retry = tokio::time::interval(Duration::from_secs(300));
        let mut alive = tokio::time::interval(ALIVE_EVERY);
        let mut snapshot = tokio::time::interval_at(Instant::now() + Duration::from_secs(5), SNAPSHOT_EVERY);
        retry.reset();
        let mut answered = Instant::now();
        loop {
            tokio::select! {
                e = events.recv() => match e {
                    Some(Event::Alive) => {
                        answered = Instant::now();
                        self.alive.store(self.server_now(), Relaxed);
                    }
                    Some(Event::Up) => {}
                    Some(Event::Down(e)) => return End::Lost(e),
                    None => return End::Lost("The connection was closed.".into()),
                },
                _ = stop.changed() => return End::Stop,
                _ = changed.changed() => {
                    changed.borrow_and_update();
                    let new = self.conn.read().clone();
                    if reconnects(conn, &new) {
                        return End::Changed;
                    }
                    if let Err(e) = self.subscribe(session, &limits, epoch, tx, &mut subs).await {
                        return End::Lost(e);
                    }
                    if self.alarms.changed() {
                        if let Some(c) = collector.take() {
                            c.stop().await;
                        }
                        self.alarms.follow().await;
                        *collector = self.collect_alarms(session, tx);
                    }
                    snapshot.reset_after(Duration::from_secs(5));
                }
                _ = tick.tick() => {
                    let now = self.server_now();
                    self.tick(last_tick, now);
                    last_tick = now;
                    // It is asked every 5 s. Without this a server that hangs
                    // with its connection open would look alive for longer.
                    if events.is_empty() && answered.elapsed() > SILENT {
                        return End::Lost("The server stopped answering.".into());
                    }
                }
                _ = clock.tick() => self.read_clock(session).await,
                _ = retry.tick() => {
                    // Variables the server refused may be back.
                    if let Err(e) = self.subscribe(session, &limits, epoch, tx, &mut subs).await {
                        return End::Lost(e);
                    }
                }
                _ = alive.tick() => {
                    let ts = self.alive.load(Relaxed).max(self.server_now() - 1000);
                    if let Err(e) = self.store.save(&format!("alive-{}.json", self.id), &Alive { ts }) {
                        tracing::error!("saving the time: {e}");
                    }
                }
                _ = snapshot.tick() => {
                    let me = self.clone();
                    let _ = tokio::task::spawn_blocking(move || me.save_last()).await;
                }
            }
        }
    }

    fn collect_alarms(
        self: &Arc<Self>,
        session: &Arc<Session>,
        tx: &mpsc::UnboundedSender<Event>,
    ) -> Option<alarms::Collector> {
        let (me, tx) = (self.clone(), tx.clone());
        let metric = move |n: &NodeId| me.items.lock().get(n).map(|i| i.series.metric.clone());
        let ended = move |s| {
            let _ = tx.send(Event::Down(format!("The server stopped sending alarms ({s}).")));
        };
        self.alarms.collect(session.clone(), self.skew.load(Relaxed), Box::new(metric), Box::new(ended))
    }

    async fn read_clock(&self, session: &Session) {
        let sent = crate::now_ms();
        if let Some(t) = opc::server_time(session).await {
            let mid = (sent + crate::now_ms()) / 2;
            // Small differences are the network, not the clock.
            let skew = t - mid;
            self.skew.store(if skew.abs() < 1000 { 0 } else { skew }, Relaxed);
        }
    }

    pub fn clock_skew_ms(&self) -> i64 {
        self.skew.load(Relaxed)
    }

    fn tick(&self, before: i64, now: i64) {
        let alive = self.alive.load(Relaxed);
        let mut out = Vec::new();
        // Unchanged values are only as sure as the server's last answer.
        let second = before / 1000 != now / 1000;
        let answering = now - alive < SILENT.as_millis() as i64;
        for i in self.items.lock().values_mut() {
            match i.rule.mode {
                Mode::OnChange if second => feed(i, |s, r, o| s.tick(r, alive, o), &mut out),
                Mode::EveryCheck if answering => {
                    let step = i.rule.speed_ms.max(1);
                    if before / step != now / step {
                        feed(i, |s, r, o| s.tick(r, now / step * step, o), &mut out);
                    }
                }
                _ => {}
            }
        }
        self.sender.push(out);
    }

    fn readings(&self, epoch: u64, values: Vec<(NodeId, DataValue)>) {
        if self.epoch.load(Relaxed) != epoch {
            return;
        }
        let now = self.server_now();
        self.received.fetch_add(values.len() as u64, Relaxed);
        let mut out = Vec::with_capacity(values.len());
        let mut items = self.items.lock();
        for (node, v) in values {
            let Some(item) = items.get_mut(&node) else { continue };
            let (source_ts, server_ts) = opc::times(&v);
            let mut quality = opc::quality(v.status);
            let mut error = v.status.filter(|s| s.is_bad()).map(opc::explain);
            let value = match v.value.map(opc::to_value) {
                Some(Ok(v)) => v,
                Some(Err(e)) => {
                    error = Some(e.into());
                    None
                }
                None => None,
            };
            if value.is_none() {
                quality = Quality::Bad;
            }
            item.error = error;
            let r = Reading { source_ts, server_ts, value, quality };
            feed(item, |s, rule, o| s.reading(r, rule, now, o), &mut out);
        }
        drop(items);
        self.sender.push(out);
    }

    /// Make the server's subscriptions match the plan, touching only what differs.
    async fn subscribe(
        self: &Arc<Self>,
        session: &Session,
        limits: &Limits,
        epoch: u64,
        tx: &mpsc::UnboundedSender<Event>,
        subs: &mut Subscriptions,
    ) -> Result<(), String> {
        let wanted: HashMap<NodeId, u64> = self.items.lock().iter().map(|(n, i)| (n.clone(), i.speed_ms)).collect();
        // Out: no longer wanted, or at another speed.
        let mut gone: HashMap<u32, Vec<u32>> = HashMap::new();
        subs.active.retain(|n, a| {
            let keep = wanted.get(n) == Some(&a.speed_ms);
            if !keep {
                gone.entry(a.sub).or_default().push(a.item);
            }
            keep
        });
        for (sub, items) in gone {
            if let Some(s) = subs.list.iter_mut().find(|s| s.id == sub) {
                s.used -= items.len();
            }
            for chunk in items.chunks(limits.monitor) {
                session.delete_monitored_items(sub, chunk).await.map_err(|e| opc::explain(e.status()))?;
            }
        }
        // In: grouped by speed.
        let mut add: BTreeMap<u64, Vec<NodeId>> = BTreeMap::new();
        for (n, speed) in wanted {
            if !subs.active.contains_key(&n) {
                add.entry(speed).or_default().push(n);
            }
        }
        for (speed, nodes) in add {
            let mut rest = &nodes[..];
            while !rest.is_empty() {
                let at = match subs.list.iter().position(|s| s.speed_ms == speed && s.used < ITEMS_PER_SUBSCRIPTION) {
                    Some(i) => i,
                    None => {
                        // Collect often, check at the group's own speed.
                        let every = Duration::from_millis(speed.clamp(100, 2000));
                        let per = |s: u64| (s * 1000 / every.as_millis() as u64) as u32;
                        let cb = Callback { link: self.clone(), epoch, tx: tx.clone() };
                        let id = session
                            .create_subscription(every, per(60), per(10), 0, 0, true, cb)
                            .await
                            .map_err(|e| opc::explain(e.status()))?;
                        subs.list.push(Subscription { id, speed_ms: speed, used: 0 });
                        subs.list.len() - 1
                    }
                };
                let n = rest.len().min(limits.monitor).min(ITEMS_PER_SUBSCRIPTION - subs.list[at].used);
                let (chunk, more) = rest.split_at(n);
                rest = more;
                let ask = chunk
                    .iter()
                    .map(|n| {
                        let p = MonitoringParameters {
                            sampling_interval: speed as f64,
                            queue_size: 10,
                            discard_oldest: true,
                            ..Default::default()
                        };
                        MonitoredItemCreateRequest::new(n.clone().into(), MonitoringMode::Reporting, p)
                    })
                    .collect();
                let sub = subs.list[at].id;
                let res = session
                    .create_monitored_items(sub, TimestampsToReturn::Both, ask)
                    .await
                    .map_err(|e| opc::explain(e.status()))?;
                let mut items = self.items.lock();
                for (node, r) in chunk.iter().zip(res) {
                    let code = r.result.status_code;
                    if code.is_good() {
                        subs.list[at].used += 1;
                        let a = Active { sub, item: r.result.monitored_item_id, speed_ms: speed };
                        subs.active.insert(node.clone(), a);
                        let real = r.result.revised_sampling_interval.round() as u64;
                        if real > speed {
                            let mut st = self.status.write();
                            let e = st.real_speed_ms.entry(speed).or_default();
                            *e = real.max(*e);
                        }
                    } else if let Some(i) = items.get_mut(node) {
                        i.error = Some(opc::explain(code));
                    }
                }
            }
        }
        Ok(())
    }
}

/// Whether the change needs a new connection.
fn reconnects(a: &Connection, b: &Connection) -> bool {
    (&a.url, &a.policy, &a.mode, &a.login, &a.trusted, a.enabled)
        != (&b.url, &b.policy, &b.mode, &b.login, &b.trusted, b.enabled)
}

fn feed(i: &mut Item, f: impl FnOnce(&mut State, &Rule, &mut Vec<Point>), out: &mut Vec<(Arc<Series>, Point)>) {
    let mut pts = Vec::new();
    f(&mut i.state, &i.rule, &mut pts);
    out.extend(pts.into_iter().map(|p| (i.series.clone(), p)));
}

/// Recording of this series stops here.
fn end(i: &mut Item, now: i64, out: &mut Vec<(Arc<Series>, Point)>) {
    feed(i, |s, _, o| s.lost(now, o), out);
}

#[derive(Default)]
struct Subscriptions {
    list: Vec<Subscription>,
    active: HashMap<NodeId, Active>,
}

struct Subscription {
    id: u32,
    speed_ms: u64,
    used: usize,
}

struct Active {
    sub: u32,
    item: u32,
    speed_ms: u64,
}

struct Callback {
    link: Arc<Link>,
    epoch: u64,
    tx: mpsc::UnboundedSender<Event>,
}

impl OnSubscriptionNotificationCore for Callback {
    fn on_subscription_notification(&mut self, n: NotificationMessage, items: MonitoredItemMap<'_>) {
        let mut values = Vec::new();
        for o in n.notification_data.into_iter().flatten() {
            if let Some(s) = o.inner_as::<StatusChangeNotification>() {
                // The server ended the subscription: start again.
                let _ = self.tx.send(Event::Down(format!("The server stopped sending values ({}).", s.status)));
            } else if let Some(d) = o.into_inner_as::<DataChangeNotification>() {
                for m in d.monitored_items.into_iter().flatten() {
                    if let Some(i) = items.get(m.client_handle) {
                        values.push((i.item_to_monitor().node_id.clone(), m.value));
                    }
                }
            }
        }
        if !values.is_empty() {
            self.link.readings(self.epoch, values);
        }
    }
}
