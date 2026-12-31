//! Everything the web page can do, without the web.

mod backup;

use crate::alarms::{self, Alarms};
use crate::config::{self, Config, Connection, Folder, Group, Kairox, Login, Store, Tags, Variable};
use crate::link::{Link, PlanItem};
use crate::opc::{self, Found, Identity, Progress, Scan};
use crate::outbox::Outbox;
use crate::sender::{self, PostError, Sender, Series};
use crate::{naming, now_ms};
use anyhow::Context;
use kairox_core::{Point, Value, WriteBatch};
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

/// How often ticked folders are checked for new variables.
const RESCAN: Duration = Duration::from_secs(600);
const MAX_VARIABLES: usize = 200_000;

type Res<T> = Result<T, String>;

/// `tags-<id>.json`: what is recorded from one server.
#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default)]
struct Picked {
    variables: Vec<Variable>,
    /// Found under a ticked folder but not wanted.
    ignored: HashSet<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Pending {
    pub node: String,
    pub path: Vec<String>,
    pub metric: String,
    #[serde(skip)]
    folder: usize,
}

pub struct Job {
    connection: String,
    folder: String,
    path: Vec<String>,
    progress: Progress,
    result: RwLock<Option<Res<Scan>>>,
}

pub struct App {
    pub store: Arc<Store>,
    pub identity: Arc<Identity>,
    pub sender: Arc<Sender>,
    pub outbox: Arc<Outbox>,
    cfg: RwLock<Config>,
    picked: RwLock<HashMap<String, Picked>>,
    links: RwLock<HashMap<String, Arc<Link>>>,
    pending: RwLock<HashMap<String, Vec<Pending>>>,
    jobs: Mutex<Vec<(String, Arc<Job>)>>,
    /// One change at a time, so two pages can't undo each other's.
    editing: Mutex<()>,
    pub started_ms: i64,
    pub asking: crate::finder::Asking,
}

fn tags_file(id: &str) -> String {
    format!("tags-{id}.json")
}

pub fn random_id(len: usize) -> String {
    const ABC: &[u8] = b"abcdefghijkmnpqrstuvwxyz23456789";
    (0..len).map(|_| ABC[rand::random_range(0..ABC.len())] as char).collect()
}

impl App {
    pub fn start(store: Store, buffer_bytes: u64) -> anyhow::Result<Arc<App>> {
        let store = Arc::new(store);
        let cfg: Config = store.load("config.json")?.unwrap_or_default();
        let identity = Arc::new(Identity::open(&store.dir)?);
        // A tenth of the disk space is for alarms and events.
        let sender = Sender::start(&store.dir.join("buffer"), buffer_bytes / 10 * 9, cfg.kairox.clone())
            .context("opening the disk buffer")?;
        let outbox = Outbox::start(&store.dir.join("alarm-buffer"), buffer_bytes / 10, cfg.kairox.clone())
            .context("opening the disk buffer of alarms")?;
        let mut picked = HashMap::new();
        for c in &cfg.connections {
            picked.insert(c.id.clone(), store.load::<Picked>(&tags_file(&c.id))?.unwrap_or_default());
        }
        let app = Arc::new(App {
            store,
            identity,
            sender,
            outbox,
            cfg: RwLock::new(cfg),
            picked: RwLock::new(picked),
            links: Default::default(),
            pending: Default::default(),
            jobs: Default::default(),
            editing: Default::default(),
            started_ms: now_ms(),
            asking: Default::default(),
        });
        let ids: Vec<String> = app.cfg.read().connections.iter().map(|c| c.id.clone()).collect();
        for id in ids {
            app.apply(&id);
        }
        tokio::spawn(app.clone().heartbeat());
        tokio::spawn(app.clone().watch_folders());
        Ok(app)
    }

    pub fn cfg(&self) -> Config {
        self.cfg.read().clone()
    }

    /// Change the settings: saved first, then used.
    pub fn change<T>(&self, f: impl FnOnce(&mut Config) -> Res<T>) -> Res<T> {
        let _one = self.editing.lock();
        self.change_locked(f)
    }

    fn change_locked<T>(&self, f: impl FnOnce(&mut Config) -> Res<T>) -> Res<T> {
        let mut c = self.cfg();
        let r = f(&mut c)?;
        self.store.save("config.json", &c).map_err(|e| format!("The settings could not be saved: {e}"))?;
        *self.cfg.write() = c;
        Ok(r)
    }

    pub async fn shut_down(&self) {
        let links: Vec<_> = self.links.read().values().cloned().collect();
        futures::future::join_all(links.iter().map(|l| l.shut_down())).await;
        self.sender.flush().await;
    }

    async fn heartbeat(self: Arc<Self>) {
        let mut every = tokio::time::interval(Duration::from_secs(60));
        loop {
            every.tick().await;
            let (s, p) = self.heartbeat_point();
            if self.cfg.read().kairox.is_some() {
                self.sender.push(vec![(Arc::new(s), p)]);
            }
        }
    }

    fn heartbeat_point(&self) -> (Series, Point) {
        let c = self.cfg.read();
        let tags = Tags::from([("connector".to_string(), c.name.clone())]);
        (Series { metric: format!("{}.connector.heartbeat", c.prefix), tags }, Point::new(now_ms(), Value::Long(1)))
    }

    // ---------------------------------------------------------- KairoX

    /// Write one heartbeat, the only honest test of the address and the key.
    pub async fn test_kairox(&self, k: &Kairox, prefix: &str) -> Res<()> {
        let (s, p) = self.heartbeat_point();
        let b = WriteBatch { name: format!("{prefix}.connector.heartbeat"), tags: s.tags, points: vec![p] };
        match sender::post(&sender::http_client(k)?, k, &[b]).await {
            Ok(()) => Ok(()),
            Err(PostError::Refused(e) | PostError::Retry(e)) => Err(e),
        }
    }

    pub async fn set_kairox(&self, mut k: Kairox) -> Res<()> {
        k.url = kairox_url(&k.url)?;
        k.key = k.key.trim().to_string();
        k.ca_pem = k.ca_pem.filter(|p| !p.trim().is_empty());
        if k.key.is_empty() {
            // The page never gets the key back, so empty means "as it was".
            if let Some(old) = self.cfg.read().kairox.as_ref().filter(|o| o.url == k.url) {
                k.key = old.key.clone();
            }
        }
        let prefix = self.cfg.read().prefix.clone();
        self.test_kairox(&k, &prefix).await?;
        self.change(|c| {
            c.kairox = Some(k.clone());
            Ok(())
        })?;
        self.outbox.set_target(Some(k.clone()));
        self.sender.set_target(Some(k));
        // The test above just stored a reading there.
        self.sender.set_reached();
        Ok(())
    }

    /// Whether KairoX takes metrics under a new prefix.
    async fn prefix_ready(&self, prefix: &str) -> Res<()> {
        let Some(k) = self.cfg().kairox else { return Ok(()) };
        let n = self.sender.waiting.load(Relaxed);
        if n > 0 && !self.sender.state.read().ok {
            return Err(format!(
                "{n} readings with the old prefix still wait for KairoX. Change the prefix once they are sent."
            ));
        }
        let n = self.outbox.waiting.load(Relaxed);
        if n > 0 {
            return Err(format!("{n} alarms or events still wait for KairoX. Change the prefix once they are sent."));
        }
        self.test_kairox(&k, prefix)
            .await
            .map_err(|e| format!("The API key can't write under {prefix} yet, so nothing was changed. {e}"))
    }

    pub async fn set_prefix(&self, prefix: &str) -> Res<()> {
        naming::check_prefix(prefix)?;
        let c = self.cfg();
        if c.prefix == prefix {
            return Ok(());
        }
        self.prefix_ready(prefix).await?;
        let _one = self.editing.lock();
        let (old, new) = (format!("{}.", c.prefix), format!("{prefix}."));
        let mut all = self.picked.read().clone();
        for p in all.values_mut() {
            for v in &mut p.variables {
                if let Some(rest) = v.metric.strip_prefix(&old) {
                    v.metric = format!("{new}{rest}");
                }
            }
        }
        for (id, p) in &all {
            self.save_picked(id, p)?;
        }
        self.change_locked(|c| {
            c.prefix = prefix.into();
            Ok(())
        })?;
        let ids: Vec<String> = all.keys().cloned().collect();
        *self.picked.write() = all;
        ids.iter().for_each(|id| self.apply(id));
        Ok(())
    }

    // ----------------------------------------------------- connections

    pub fn connection(&self, id: &str) -> Res<Connection> {
        self.cfg
            .read()
            .connections
            .iter()
            .find(|c| c.id == id)
            .cloned()
            .ok_or("This connection no longer exists.".into())
    }

    pub fn link(&self, id: &str) -> Res<Arc<Link>> {
        self.links.read().get(id).cloned().ok_or("This connection no longer exists.".into())
    }

    pub fn save_connection(&self, mut new: Connection) -> Res<String> {
        check_connection(&mut new)?;
        let prefix = self.cfg.read().prefix.clone();
        if new.alarms.record != config::Record::Off && prefix.len() + 1 + naming::clean(&new.name).len() > 100 {
            return Err(
                "To record alarms, the prefix and the short name together may have at most 99 characters.".into()
            );
        }
        let id = self.change(|c| {
            if c.connections.iter().any(|o| o.id != new.id && naming::clean(&o.name) == naming::clean(&new.name)) {
                return Err("Another connection has this name.".into());
            }
            if new.id.is_empty() {
                new.id = random_id(8);
                c.connections.push(new.clone());
            } else {
                let old =
                    c.connections.iter_mut().find(|o| o.id == new.id).ok_or("This connection no longer exists.")?;
                // The page never gets secrets back: empty means "as it was".
                if let (Login::User { password: p, username }, Login::User { password: o, username: ou }) =
                    (&mut new.login, &old.login)
                    && p.is_empty()
                    && username == ou
                {
                    *p = o.clone();
                }
                if let (Login::Certificate { cert_pem: c, key_pem: k }, l @ Login::Certificate { .. }) =
                    (&new.login, &old.login)
                    && c.is_empty()
                    && k.is_empty()
                {
                    new.login = l.clone();
                }
                new.folders = std::mem::take(&mut old.folders);
                *old = new.clone();
            }
            Ok(new.id.clone())
        })?;
        self.picked.write().entry(id.clone()).or_default();
        self.apply(&id);
        Ok(id)
    }

    pub fn trust(&self, id: &str, fingerprint: &str) -> Res<()> {
        self.edit_connection(id, |c| {
            c.trusted = Some(fingerprint.to_string());
            Ok(())
        })
    }

    pub fn set_enabled(&self, id: &str, on: bool) -> Res<()> {
        self.edit_connection(id, |c| {
            c.enabled = on;
            Ok(())
        })
    }

    fn edit_connection(&self, id: &str, f: impl FnOnce(&mut Connection) -> Res<()>) -> Res<()> {
        self.change(|c| {
            f(c.connections.iter_mut().find(|c| c.id == id).ok_or("This connection no longer exists.")?)
        })?;
        self.apply(id);
        Ok(())
    }

    pub async fn remove_connection(&self, id: &str) -> Res<()> {
        self.change(|c| {
            c.connections.retain(|c| c.id != id);
            Ok(())
        })?;
        let link = self.links.write().remove(id);
        if let Some(l) = link {
            l.shut_down().await;
            l.alarms.leave().await;
        }
        self.picked.write().remove(id);
        self.pending.write().remove(id);
        for f in ["tags", "last", "alive", "alarms"] {
            self.store.remove(&format!("{f}-{id}.json"));
        }
        Ok(())
    }

    /// Give the link of this connection its current list of variables.
    fn apply(&self, id: &str) {
        let cfg = self.cfg.read().clone();
        let Some(conn) = cfg.connections.iter().find(|c| c.id == id).cloned() else { return };
        let plan = self.picked.read().get(id).map_or(Vec::new(), |p| {
            p.variables
                .iter()
                .filter(|v| v.enabled)
                .filter_map(|v| {
                    Some(PlanItem {
                        node: v.node.parse().ok()?,
                        series: Arc::new(Series { metric: v.metric.clone(), tags: all_tags(&conn, v) }),
                        group: v.group.clone(),
                    })
                })
                .collect()
        });
        let stream = |c: &Connection| alarms::stream(&cfg.prefix, &c.name);
        *self.outbox.streams.write() = cfg.connections.iter().map(stream).collect();
        let want = alarms::Plan { stream: stream(&conn), alarms: conn.alarms.clone() };
        let link = self.links.read().get(id).cloned();
        match link {
            Some(l) => l.apply(conn, plan, &cfg.groups, want),
            None => {
                let a = Alarms::open(id, self.store.clone(), self.outbox.clone());
                let l = Link::new(conn.clone(), self.identity.clone(), self.sender.clone(), self.store.clone(), a);
                l.apply(conn, plan, &cfg.groups, want);
                self.links.write().insert(id.into(), l.clone());
                tokio::spawn(l.run());
            }
        }
    }

    pub fn save_groups(&self, groups: Vec<Group>) -> Res<()> {
        check_groups(&groups)?;
        let ids: HashSet<&String> = groups.iter().map(|g| &g.id).collect();
        for p in self.picked.read().values() {
            if let Some(v) = p.variables.iter().find(|v| !ids.contains(&v.group)) {
                let old =
                    self.cfg.read().groups.iter().find(|g| g.id == v.group).map_or(v.group.clone(), |g| g.name.clone());
                return Err(format!("Variables still use the group {old}. Move them to another group first."));
            }
        }
        self.change(|c| {
            for conn in &mut c.connections {
                for f in &mut conn.folders {
                    if !groups.iter().any(|g| g.id == f.group) {
                        f.group = groups[0].id.clone();
                    }
                }
            }
            c.groups = groups;
            Ok(())
        })?;
        let ids: Vec<String> = self.links.read().keys().cloned().collect();
        ids.iter().for_each(|id| self.apply(id));
        Ok(())
    }

    // -------------------------------------------------------- scanning

    pub fn start_scan(self: &Arc<Self>, id: &str, node: String, path: Vec<String>) -> Res<String> {
        let link = self.link(id)?;
        let (session, limits) = link.session()?;
        let job = Arc::new(Job {
            connection: id.into(),
            folder: node.clone(),
            path: path.clone(),
            progress: Progress::default(),
            result: RwLock::new(None),
        });
        let key = random_id(12);
        {
            let mut jobs = self.jobs.lock();
            // A person looks at one scan at a time.
            jobs.retain(|(_, j)| {
                let same = j.connection == id;
                if same {
                    j.progress.cancel.store(true, Relaxed);
                }
                !same
            });
            jobs.push((key.clone(), job.clone()));
            if jobs.len() > 10 {
                jobs.remove(0);
            }
        }
        tokio::spawn(async move {
            let r = opc::scan(&session, &limits, &node, &path, &job.progress).await;
            *job.result.write() = Some(r);
        });
        Ok(key)
    }

    fn job(&self, key: &str) -> Res<Arc<Job>> {
        let jobs = self.jobs.lock();
        jobs.iter().find(|(k, _)| k == key).map(|(_, j)| j.clone()).ok_or("This search is over. Start it again.".into())
    }

    pub fn scan_state(&self, key: &str, endings: &[String]) -> Res<serde_json::Value> {
        let job = self.job(key)?;
        let r = job.result.read();
        let Some(r) = r.as_ref() else {
            return Ok(serde_json::json!({ "done": false, "found": job.progress.found.load(Relaxed) }));
        };
        let scan = r.as_ref().map_err(Clone::clone)?;
        let mut kinds: HashMap<&str, usize> = HashMap::new();
        for f in &scan.found {
            *kinds.entry(ending(&f.path)).or_default() += 1;
        }
        let mut kinds: Vec<_> = kinds.into_iter().filter(|k| k.1 > 1).collect();
        kinds.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        kinds.truncate(40);
        let picked = self.picked.read();
        let known: HashSet<&str> = picked
            .get(&job.connection)
            .map_or(Default::default(), |p| p.variables.iter().map(|v| v.node.as_str()).collect());
        let matching: Vec<&Found> = scan.found.iter().filter(|f| ends_with(&f.path, endings)).collect();
        let fresh: Vec<Found> =
            matching.iter().filter(|f| !known.contains(f.node.as_str())).map(|f| (*f).clone()).collect();
        let conn = self.connection(&job.connection)?;
        let mut taken = self.taken_names(&picked);
        let names: Vec<_> = fresh
            .iter()
            .take(200)
            .map(|f| {
                let m = self.name(&conn, &f.path, &f.node, &mut taken);
                serde_json::json!({ "node": f.node, "path": f.path, "metric": m })
            })
            .collect();
        Ok(serde_json::json!({
            "done": true, "found": scan.found.len(), "unsupported": scan.unsupported, "truncated": scan.truncated,
            "matching": matching.len(), "new": fresh.len(), "endings": kinds, "names": names,
        }))
    }

    /// Record what a scan found, and optionally keep watching the folder.
    pub fn add_scanned(
        &self,
        key: &str,
        endings: Vec<String>,
        group: &str,
        tags: Tags,
        watch: Option<bool>,
    ) -> Res<usize> {
        let job = self.job(key)?;
        let found: Vec<Found> = match job.result.read().as_ref() {
            Some(Ok(s)) => s.found.iter().filter(|f| ends_with(&f.path, &endings)).cloned().collect(),
            Some(Err(e)) => return Err(e.clone()),
            None => return Err("The search is still running.".into()),
        };
        check_tags(&tags)?;
        let own = if watch.is_some() { Tags::new() } else { tags.clone() };
        if let Some(auto_add) = watch {
            let f = Folder {
                node: job.folder.clone(),
                path: job.path.clone(),
                endings,
                group: self.group(group)?,
                auto_add,
                tags,
            };
            self.change(|c| {
                let conn = c
                    .connections
                    .iter_mut()
                    .find(|c| c.id == job.connection)
                    .ok_or("This connection no longer exists.")?;
                conn.folders.retain(|o| o.node != f.node);
                conn.folders.push(f);
                Ok(())
            })?;
        }
        self.add(&job.connection, found, group, own)
    }

    pub fn remove_folder(&self, id: &str, node: &str) -> Res<()> {
        // Its tags stay on the variables already recorded.
        let conn = self.connection(id)?;
        let Some(f) = conn.folders.iter().find(|f| f.node == node).cloned() else { return Ok(()) };
        self.edit_picked(id, |_, p| {
            for v in p.variables.iter_mut().filter(|v| v.path.starts_with(&f.path)) {
                for (k, t) in &f.tags {
                    v.tags.entry(k.clone()).or_insert(t.clone());
                }
            }
            Ok(())
        })?;
        self.pending.write().remove(id);
        self.edit_connection(id, |c| {
            c.folders.retain(|f| f.node != node);
            Ok(())
        })
    }

    async fn watch_folders(self: Arc<Self>) {
        let mut due: HashMap<String, tokio::time::Instant> = HashMap::new();
        loop {
            tokio::time::sleep(Duration::from_secs(5)).await;
            for conn in self.cfg().connections {
                let Ok(link) = self.link(&conn.id) else { continue };
                let Ok((session, limits)) = link.session() else {
                    // Look again right after the next connect.
                    due.remove(&conn.id);
                    continue;
                };
                let now = tokio::time::Instant::now();
                if conn.folders.is_empty() || due.get(&conn.id).is_some_and(|d| *d > now) {
                    continue;
                }
                due.insert(conn.id.clone(), now + RESCAN);
                let mut waiting = Vec::new();
                for (i, f) in conn.folders.iter().enumerate() {
                    let found = match opc::scan(&session, &limits, &f.node, &f.path, &Progress::default()).await {
                        Ok(s) => s.found,
                        Err(e) => {
                            tracing::warn!(connection = conn.name, "looking for new variables: {e}");
                            continue;
                        }
                    };
                    let fresh =
                        self.fresh(&conn.id, found.into_iter().filter(|x| ends_with(&x.path, &f.endings)).collect());
                    if fresh.is_empty() {
                        continue;
                    }
                    if f.auto_add {
                        match self.add(&conn.id, fresh, &f.group, Tags::new()) {
                            Ok(n) => tracing::info!(connection = conn.name, "{n} new variables recorded"),
                            Err(e) => tracing::warn!("new variables: {e}"),
                        }
                    } else {
                        waiting.extend(fresh.into_iter().map(|x| (i, x)));
                    }
                }
                let mut taken = self.taken_names(&self.picked.read());
                let mut seen = HashSet::new();
                let list = waiting
                    .into_iter()
                    .filter(|(_, f)| seen.insert(f.node.clone()))
                    .map(|(folder, f)| Pending {
                        metric: self.name(&conn, &f.path, &f.node, &mut taken),
                        node: f.node,
                        path: f.path,
                        folder,
                    })
                    .collect();
                self.pending.write().insert(conn.id.clone(), list);
            }
        }
    }

    fn fresh(&self, id: &str, found: Vec<Found>) -> Vec<Found> {
        let picked = self.picked.read();
        let Some(p) = picked.get(id) else { return found };
        let known: HashSet<&str> = p.variables.iter().map(|v| v.node.as_str()).collect();
        found.into_iter().filter(|f| !known.contains(f.node.as_str()) && !p.ignored.contains(&f.node)).collect()
    }

    pub fn pending(&self, id: &str) -> Vec<Pending> {
        self.pending.read().get(id).cloned().unwrap_or_default()
    }

    /// Record or ignore new variables found under ticked folders.
    pub fn answer_pending(&self, id: &str, nodes: Option<Vec<String>>, record: bool) -> Res<usize> {
        let want: Option<HashSet<String>> = nodes.map(|n| n.into_iter().collect());
        let (yes, no): (Vec<_>, Vec<_>) =
            self.pending(id).into_iter().partition(|p| want.as_ref().is_none_or(|w| w.contains(&p.node)));
        let n = yes.len();
        if record {
            let folders = self.connection(id)?.folders;
            let mut by: BTreeMap<String, Vec<Found>> = BTreeMap::new();
            for p in yes {
                let g = folders.get(p.folder).map_or_else(String::new, |f| f.group.clone());
                by.entry(g).or_default().push(Found { node: p.node, path: p.path });
            }
            for (g, f) in by {
                self.add(id, f, &g, Tags::new())?;
            }
        } else {
            self.edit_picked(id, |_, p| {
                p.ignored.extend(yes.into_iter().map(|y| y.node));
                Ok(())
            })?;
        }
        self.pending.write().insert(id.into(), no);
        Ok(n)
    }

    // ------------------------------------------------------- variables

    fn save_picked(&self, id: &str, p: &Picked) -> Res<()> {
        self.store.save(&tags_file(id), p).map_err(|e| format!("The variables could not be saved: {e}"))
    }

    fn edit_picked<T>(&self, id: &str, f: impl FnOnce(&HashMap<String, Picked>, &mut Picked) -> Res<T>) -> Res<T> {
        let _one = self.editing.lock();
        let (r, p) = {
            let all = self.picked.read();
            let mut p = all.get(id).cloned().ok_or("This connection no longer exists.")?;
            (f(&all, &mut p)?, p)
        };
        self.save_picked(id, &p)?;
        self.picked.write().insert(id.into(), p);
        self.apply(id);
        Ok(r)
    }

    fn group(&self, id: &str) -> Res<String> {
        let c = self.cfg.read();
        c.groups.iter().find(|g| g.id == id).map(|g| g.id.clone()).ok_or("Choose a speed group.".into())
    }

    fn taken_names(&self, all: &HashMap<String, Picked>) -> HashSet<String> {
        all.values().flat_map(|p| p.variables.iter().map(|v| v.metric.clone())).collect()
    }

    fn name(&self, conn: &Connection, path: &[String], node: &str, taken: &mut HashSet<String>) -> String {
        let prefix = self.cfg.read().prefix.clone();
        naming::unique(naming::metric(&conn.pattern, &prefix, &conn.name, path), node, taken)
    }

    /// Start recording. Variables already recorded are left as they are.
    pub fn add(&self, id: &str, found: Vec<Found>, group: &str, tags: Tags) -> Res<usize> {
        let (conn, group) = (self.connection(id)?, self.group(group)?);
        check_tags(&tags)?;
        self.edit_picked(id, |all, p| {
            let mut taken = self.taken_names(all);
            let mut known: HashSet<String> = p.variables.iter().map(|v| v.node.clone()).collect();
            let before = p.variables.len();
            for f in found {
                if f.node.parse::<opcua::types::NodeId>().is_err() || f.path.is_empty() || !known.insert(f.node.clone())
                {
                    continue;
                }
                p.ignored.remove(&f.node);
                let metric = self.name(&conn, &f.path, &f.node, &mut taken);
                p.variables.push(Variable {
                    node: f.node,
                    path: f.path,
                    metric,
                    group: group.clone(),
                    tags: tags.clone(),
                    enabled: true,
                });
            }
            let total: usize = all.iter().filter(|(k, _)| *k != id).map(|(_, p)| p.variables.len()).sum();
            if total + p.variables.len() > MAX_VARIABLES {
                return Err(format!(
                    "One connector records up to {MAX_VARIABLES} variables. Split them over two connectors."
                ));
            }
            Ok(p.variables.len() - before)
        })
    }

    pub fn variables(&self, id: &str, q: &Filter, offset: usize, limit: usize) -> Res<serde_json::Value> {
        let (conn, link) = (self.connection(id)?, self.link(id)?);
        let picked = self.picked.read();
        let p = picked.get(id).ok_or("This connection no longer exists.")?;
        let hits: Vec<&Variable> = p.variables.iter().filter(|v| q.matches(v, &link)).collect();
        let rows: Vec<_> = hits
            .iter()
            .skip(offset)
            .take(limit)
            .map(|v| {
                serde_json::json!({
                    "node": v.node, "path": v.path, "metric": v.metric, "group": v.group, "enabled": v.enabled,
                    "own_tags": v.tags, "tags": all_tags(&conn, v), "last": link.last(&v.node),
                })
            })
            .collect();
        Ok(serde_json::json!({ "total": p.variables.len(), "matching": hits.len(), "rows": rows }))
    }

    /// What is recorded already, for the ticks in the tree: the nodes, and how
    /// many there are in each folder. A folder's key is its path, joined.
    pub fn recorded(&self, id: &str) -> serde_json::Value {
        let picked = self.picked.read();
        let all = picked.get(id).map_or(&[][..], |p| &p.variables);
        let nodes: Vec<&str> = all.iter().map(|v| v.node.as_str()).collect();
        serde_json::json!({ "nodes": nodes, "folders": folder_counts(all) })
    }

    /// Whether everything in a folder that can be recorded is recorded.
    pub async fn all_recorded(&self, id: &str, folder: &str) -> Res<Option<bool>> {
        let (session, limits) = self.link(id)?.session()?;
        let known: HashSet<String> =
            self.picked.read().get(id).map_or(HashSet::new(), |p| p.variables.iter().map(|v| v.node.clone()).collect());
        opc::all_recorded(&session, &limits, folder, &known).await
    }

    pub fn edit_variables(&self, id: &str, filter: &Filter, e: Edit) -> Res<usize> {
        let (conn, link) = (self.connection(id)?, self.link(id)?);
        if let Some(g) = &e.group {
            self.group(g)?;
        }
        check_tags(&e.set_tags)?;
        let prefix = self.cfg.read().prefix.clone();
        if let Some(m) = &e.metric {
            check_metric(m, &prefix)?;
        }
        self.edit_picked(id, |all, p| {
            let mut taken = self.taken_names(all);
            let mut n = 0;
            for v in p.variables.iter_mut().filter(|v| filter.matches(v, &link)) {
                n += 1;
                if let Some(g) = &e.group {
                    v.group = g.clone();
                }
                if let Some(on) = e.enabled {
                    v.enabled = on;
                }
                for k in &e.remove_tags {
                    v.tags.remove(k);
                }
                v.tags.extend(e.set_tags.clone());
                if e.rename {
                    taken.remove(&v.metric);
                    v.metric = self.name(&conn, &v.path, &v.node, &mut taken);
                }
                if let Some(m) = &e.metric
                    && *m != v.metric
                {
                    if n > 1 {
                        return Err("A name can be given to one variable only.".into());
                    }
                    if !taken.insert(m.clone()) {
                        return Err(format!("Another variable is already recorded as {m}."));
                    }
                    v.metric = m.clone();
                }
            }
            Ok(n)
        })
    }

    pub fn remove_variables(&self, id: &str, filter: &Filter) -> Res<usize> {
        let link = self.link(id)?;
        self.edit_picked(id, |_, p| {
            let (gone, keep): (Vec<_>, Vec<_>) =
                std::mem::take(&mut p.variables).into_iter().partition(|v| filter.matches(v, &link));
            p.variables = keep;
            // Or the next look at the folder would bring them back.
            p.ignored.extend(gone.iter().map(|v| v.node.clone()));
            Ok(gone.len())
        })
    }

    // ------------------------------------------------------------- CSV

    pub fn export_csv(&self, id: &str) -> Res<String> {
        let picked = self.picked.read();
        let p = picked.get(id).ok_or("This connection no longer exists.")?;
        let groups = self.cfg.read().groups.clone();
        let keys: Vec<String> = p
            .variables
            .iter()
            .flat_map(|v| v.tags.keys().cloned())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        let mut w = csv::Writer::from_writer(Vec::new());
        let mut head: Vec<String> = ["node", "path", "metric", "group", "enabled"].map(String::from).into();
        head.extend(keys.iter().map(|k| format!("tag:{k}")));
        w.write_record(&head).map_err(|e| e.to_string())?;
        for v in &p.variables {
            let g = groups.iter().find(|g| g.id == v.group).map_or(v.group.as_str(), |g| g.name.as_str());
            let mut row = vec![
                safe(&v.node),
                safe(&v.path.join("/")),
                safe(&v.metric),
                safe(g),
                if v.enabled { "yes" } else { "no" }.into(),
            ];
            row.extend(keys.iter().map(|k| safe(v.tags.get(k).map_or("", |t| t))));
            w.write_record(&row).map_err(|e| e.to_string())?;
        }
        String::from_utf8(w.into_inner().map_err(|e| e.to_string())?).map_err(|e| e.to_string())
    }

    /// Read a changed export back. Without `apply` it only says what would change.
    pub fn import_csv(&self, id: &str, text: &str, apply: bool) -> Res<Import> {
        let conn = self.connection(id)?;
        let (groups, prefix) = {
            let c = self.cfg.read();
            (c.groups.clone(), c.prefix.clone())
        };
        let mut r =
            csv::ReaderBuilder::new().flexible(true).from_reader(text.trim_start_matches('\u{feff}').as_bytes());
        let head: Vec<String> = r.headers().map_err(|e| e.to_string())?.iter().map(|h| h.trim().to_string()).collect();
        let col = |n: &str| head.iter().position(|h| h.eq_ignore_ascii_case(n));
        let Some(node_col) = col("node") else {
            return Err("The first line must name the columns, and one must be called node. Export the list first to see the layout.".into());
        };
        let cols = [col("path"), col("metric"), col("group"), col("enabled")];
        let tag_cols: Vec<(usize, String)> =
            head.iter().enumerate().filter_map(|(i, h)| Some((i, h.strip_prefix("tag:")?.to_string()))).collect();
        let mut out = Import::default();
        let mut work = |all: &HashMap<String, Picked>, p: &mut Picked| -> Res<()> {
            let mut taken = self.taken_names(all);
            let mut at: HashMap<String, usize> =
                p.variables.iter().enumerate().map(|(i, v)| (v.node.clone(), i)).collect();
            for (n, row) in r.records().enumerate() {
                let line = n + 2;
                let mut bad = |e: String| {
                    out.problem_count += 1;
                    if out.problems.len() < 50 {
                        out.problems.push(format!("Line {line}: {e}"));
                    }
                };
                let row = match row {
                    Ok(r) => r,
                    Err(e) => {
                        bad(e.to_string());
                        continue;
                    }
                };
                let get = |i: Option<usize>| i.and_then(|i| row.get(i)).map(|s| unsafe_(s.trim()).to_string());
                let node = get(Some(node_col)).unwrap_or_default();
                if node.is_empty() {
                    continue;
                }
                if node.parse::<opcua::types::NodeId>().is_err() {
                    bad(format!("{node} is not a node id such as ns=2;s=FIC101.PV."));
                    continue;
                }
                let old = at.get(&node).map(|i| p.variables[*i].clone());
                let path = get(cols[0]).filter(|p| !p.is_empty());
                let mut v = match &old {
                    Some(v) => v.clone(),
                    None => {
                        let path: Vec<String> = match &path {
                            Some(p) => p.split('/').map(String::from).collect(),
                            None => vec![naming::node_tag(&node)],
                        };
                        Variable {
                            node: node.clone(),
                            path,
                            metric: String::new(),
                            group: groups.iter().find(|g| g.id == "normal").unwrap_or(&groups[0]).id.clone(),
                            tags: Tags::new(),
                            enabled: true,
                        }
                    }
                };
                if let Some(g) = get(cols[2]).filter(|g| !g.is_empty()) {
                    match groups.iter().find(|x| x.name.eq_ignore_ascii_case(&g) || x.id == g) {
                        Some(x) => v.group = x.id.clone(),
                        None => {
                            bad(format!("there is no speed group called {g}."));
                            continue;
                        }
                    }
                }
                match get(cols[3]).unwrap_or_default().to_lowercase().as_str() {
                    "" => {}
                    "yes" | "true" | "1" => v.enabled = true,
                    "no" | "false" | "0" => v.enabled = false,
                    x => {
                        bad(format!("enabled must be yes or no, not {x}."));
                        continue;
                    }
                }
                for (i, k) in &tag_cols {
                    match get(Some(*i)).filter(|t| !t.is_empty()) {
                        Some(t) => {
                            v.tags.insert(k.clone(), t);
                        }
                        None => {
                            v.tags.remove(k);
                        }
                    }
                }
                if let Err(e) = check_tags(&v.tags) {
                    bad(e);
                    continue;
                }
                match get(cols[1]).filter(|m| !m.is_empty()) {
                    Some(m) if m != v.metric => {
                        if let Err(e) = check_metric(&m, &prefix) {
                            bad(e);
                            continue;
                        }
                        if !taken.insert(m.clone()) {
                            bad(format!("another variable is already recorded as {m}."));
                            continue;
                        }
                        v.metric = m;
                    }
                    None if v.metric.is_empty() => v.metric = self.name(&conn, &v.path, &v.node, &mut taken),
                    _ => {}
                }
                match (old, at.get(&node)) {
                    (Some(o), _) if o == v => out.unchanged += 1,
                    (Some(o), Some(i)) => {
                        out.changed += 1;
                        if out.examples.len() < 20 {
                            out.examples.push((o.clone(), v.clone()));
                        }
                        p.variables[*i] = v;
                    }
                    _ => {
                        out.added += 1;
                        p.ignored.remove(&node);
                        at.insert(node, p.variables.len());
                        p.variables.push(v);
                    }
                }
            }
            Ok(())
        };
        if apply {
            self.edit_picked(id, work)?;
        } else {
            let all = self.picked.read();
            let mut p = all.get(id).cloned().ok_or("This connection no longer exists.")?;
            work(&all, &mut p)?;
        }
        Ok(out)
    }

    pub fn status(&self) -> serde_json::Value {
        let cfg = self.cfg.read();
        let (s, o) = (&self.sender, &self.outbox);
        let links = self.links.read();
        let picked = self.picked.read();
        let conns: Vec<_> = cfg
            .connections
            .iter()
            .map(|c| {
                let l = links.get(&c.id);
                let (recording, problems) = l.map_or((0, 0), |l| l.counts());
                serde_json::json!({
                    "id": c.id, "name": c.name, "url": c.url, "enabled": c.enabled,
                    "status": l.map(|l| l.status.read().clone()),
                    "recording": recording, "problems": problems,
                    "variables": picked.get(&c.id).map_or(0, |p| p.variables.len()),
                    "received": l.map_or(0, |l| l.received.load(Relaxed)),
                    "clock_skew_ms": l.map_or(0, |l| l.clock_skew_ms()),
                    "pending": self.pending.read().get(&c.id).map_or(0, Vec::len),
                    "alarms": l.map(|l| l.alarms.status()),
                    "alarms_received": l.map_or(0, |l| l.alarms.received.load(Relaxed)),
                })
            })
            .collect();
        serde_json::json!({
            "version": env!("CARGO_PKG_VERSION"),
            "now_ms": now_ms(),
            "started_ms": self.started_ms,
            "kairox": {
                "url": cfg.kairox.as_ref().map(|k| &k.url),
                "state": *s.state.read(),
                "sent": s.sent.load(Relaxed),
                "waiting": s.waiting.load(Relaxed),
                "lost": s.lost.load(Relaxed),
                "last_refusal": *s.last_refusal.lock(),
                "disk_bytes": s.disk_bytes(),
            },
            "alarms": {
                "state": *o.state.read(),
                "sent": o.sent.load(Relaxed),
                "waiting": o.waiting.load(Relaxed),
                "lost": o.lost.load(Relaxed),
                "last_refusal": *o.last_refusal.lock(),
                "disk_bytes": o.disk_bytes(),
            },
            "connections": conns,
        })
    }
}

#[derive(Debug, Default, Serialize)]
pub struct Import {
    pub added: usize,
    pub changed: usize,
    pub unchanged: usize,
    pub problem_count: usize,
    pub problems: Vec<String>,
    /// Before and after.
    pub examples: Vec<(Variable, Variable)>,
}

/// Between the names of a folder's path in [`folder_counts`]. The page uses the same.
const PATH_SEP: &str = "\u{1f}";

fn folder_counts(all: &[Variable]) -> HashMap<String, usize> {
    let mut n = HashMap::new();
    for v in all {
        for depth in 0..v.path.len() {
            *n.entry(v.path[..depth].join(PATH_SEP)).or_default() += 1;
        }
    }
    n
}

/// Which variables an action is for: these nodes, or all that match.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Filter {
    pub nodes: Option<HashSet<String>>,
    pub search: String,
    pub group: String,
    /// Only those with a problem.
    pub problems: bool,
}

impl Filter {
    fn matches(&self, v: &Variable, link: &Link) -> bool {
        if let Some(n) = &self.nodes {
            return n.contains(&v.node);
        }
        let s = self.search.trim().to_lowercase();
        (self.group.is_empty() || v.group == self.group)
            && (s.is_empty()
                || v.metric.to_lowercase().contains(&s)
                || v.node.to_lowercase().contains(&s)
                || v.tags.values().any(|t| t.to_lowercase().contains(&s)))
            && (!self.problems || link.last(&v.node).problem.is_some())
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Edit {
    pub group: Option<String>,
    pub enabled: Option<bool>,
    pub set_tags: Tags,
    pub remove_tags: Vec<String>,
    /// For one variable only.
    pub metric: Option<String>,
    /// Name them again from the connection's pattern.
    pub rename: bool,
}

/// Tags of a reading: the connection's, then the folders' from the outside
/// in, then its own. The closest one wins.
fn all_tags(conn: &Connection, v: &Variable) -> Tags {
    let mut t = conn.tags.clone();
    let mut folders: Vec<&Folder> = conn.folders.iter().filter(|f| v.path.starts_with(&f.path)).collect();
    folders.sort_by_key(|f| f.path.len());
    for f in folders {
        t.extend(f.tags.clone());
    }
    t.extend(v.tags.clone());
    t.insert("node_id".into(), naming::node_tag(&v.node));
    t
}

/// The last part of a name: `PV` for `FIC101 / PV` and for `FIC101.PV`.
fn ending(path: &[String]) -> &str {
    let last = path.last().map_or("", String::as_str);
    last.rsplit('.').next().unwrap_or(last)
}

fn ends_with(path: &[String], endings: &[String]) -> bool {
    endings.is_empty() || endings.iter().any(|e| e.trim().eq_ignore_ascii_case(ending(path)))
}

fn check_connection(c: &mut Connection) -> Res<()> {
    c.name = c.name.trim().to_string();
    if c.name.is_empty() || c.name.len() > 100 {
        return Err("Give the connection a short name, for example dcs1.".into());
    }
    if !(1..=1000).contains(&c.alarms.min_severity) {
        return Err("The lowest severity must be 1 to 1000.".into());
    }
    c.url = opc::full_url(&c.url)?;
    naming::check_pattern(&c.pattern)?;
    check_tags(&c.tags)
}

fn check_groups(groups: &[Group]) -> Res<()> {
    let mut ids = HashSet::new();
    for g in groups {
        if g.name.trim().is_empty() || !ids.insert(&g.id) || g.id.is_empty() {
            return Err("Every group needs its own name.".into());
        }
        if !(100..=86_400_000).contains(&g.speed_ms) {
            return Err(format!("{}: the speed must be between 0.1 seconds and 1 day.", g.name));
        }
        if !(g.deadband.is_finite() && g.deadband >= 0.0) {
            return Err(format!("{}: the deadband can't be negative.", g.name));
        }
        if !(10..=86_400).contains(&g.repeat_s) || g.repeat_s * 1000 < g.speed_ms {
            return Err(format!(
                "{}: an unchanged value must be stored again after 10 seconds to 1 day, and not faster than it is checked.",
                g.name
            ));
        }
    }
    if groups.is_empty() {
        return Err("Keep at least one group.".into());
    }
    Ok(())
}

fn check_tags(t: &Tags) -> Res<()> {
    if t.len() > 50 {
        return Err("Use at most 50 tags.".into());
    }
    for (k, v) in t {
        if k.is_empty() || naming::clean(k) != *k || k.len() > 200 {
            return Err(format!("\"{k}\" can't be a tag name. Use letters, digits, _ and -, for example area."));
        }
        if k == "node_id" {
            return Err("The tag node_id is filled in by the connector.".into());
        }
        if v.trim().is_empty() || v.len() > 1000 {
            return Err(format!("The tag {k} needs a value."));
        }
    }
    Ok(())
}

fn check_metric(m: &str, prefix: &str) -> Res<()> {
    let ok = m.strip_prefix(prefix).and_then(|r| r.strip_prefix('.')).is_some_and(|r| !r.is_empty());
    if !ok {
        return Err(format!("The name must start with {prefix}. so the API key can write it."));
    }
    if m.len() > 4000 || naming::clean(m) != m {
        return Err(format!("{m} can't be a name. Use letters, digits, _ - and dots, without spaces."));
    }
    Ok(())
}

pub fn kairox_url(u: &str) -> Res<String> {
    let u = u.trim().trim_end_matches('/');
    let u = if u.contains("://") { u.to_string() } else { format!("http://{u}") };
    let ok = reqwest::Url::parse(&u).ok().filter(|p| matches!(p.scheme(), "http" | "https") && p.host().is_some());
    match ok {
        Some(p) if p.username().is_empty() && p.password().is_none() && p.query().is_none() => Ok(u),
        _ => Err("Enter the KairoX address, for example http://10.0.0.8:8080.".into()),
    }
}

/// Spreadsheets run cells that start with these as formulas.
fn safe(s: &str) -> String {
    if s.starts_with(['=', '+', '-', '@', '\'']) { format!("'{s}") } else { s.into() }
}

fn unsafe_(s: &str) -> &str {
    match s.strip_prefix('\'') {
        Some(r) if r.starts_with(['=', '+', '-', '@', '\'']) => r,
        _ => s,
    }
}

pub fn new_connection() -> Connection {
    Connection {
        id: String::new(),
        name: String::new(),
        url: String::new(),
        policy: "None".into(),
        mode: "None".into(),
        login: Login::Anonymous,
        trusted: None,
        enabled: true,
        pattern: config::default_pattern(),
        tags: Tags::new(),
        folders: Vec::new(),
        alarms: Default::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> (tempfile::TempDir, Arc<App>, String) {
        let d = tempfile::tempdir().unwrap();
        let app = App::start(Store::open(d.path()).unwrap(), 1 << 30).unwrap();
        let c = Connection { name: "dcs1".into(), url: "127.0.0.1:1".into(), enabled: false, ..new_connection() };
        let id = app.save_connection(c).unwrap();
        (d, app, id)
    }

    fn found(node: &str, path: &str) -> Found {
        Found { node: node.into(), path: path.split('/').map(String::from).collect() }
    }

    fn rows(app: &App, id: &str) -> Vec<serde_json::Value> {
        app.variables(id, &Filter::default(), 0, 100).unwrap()["rows"].as_array().unwrap().clone()
    }

    #[tokio::test]
    async fn names_tags_and_adding_later() {
        let (_d, app, id) = app();
        app.change(|c| {
            c.connections[0].tags = [("site".to_string(), "kolkata".to_string())].into();
            c.connections[0].folders = vec![Folder {
                node: "ns=2;s=A".into(),
                path: vec!["Area1".into()],
                endings: vec![],
                group: "normal".into(),
                auto_add: false,
                tags: [("site".to_string(), "area".to_string())].into(),
            }];
            Ok(())
        })
        .unwrap();
        let n = app
            .add(
                &id,
                vec![found("ns=2;s=F PV", "Area1/F PV"), found("ns=2;s=F/PV", "Area1/F/PV")],
                "normal",
                Tags::new(),
            )
            .unwrap();
        assert_eq!(n, 2);
        // The same variable again and a clash.
        let n = app
            .add(&id, vec![found("ns=2;s=F PV", "x"), found("ns=2;s=F$PV", "Area1/F$PV")], "critical", Tags::new())
            .unwrap();
        assert_eq!(n, 1);
        let r = rows(&app, &id);
        assert_eq!(r[0]["metric"], "opcua.dcs1.Area1.F_PV");
        assert_eq!(r[1]["metric"], "opcua.dcs1.Area1.F.PV");
        assert!(r[2]["metric"].as_str().unwrap().starts_with("opcua.dcs1.Area1.F_PV_"));
        assert_eq!(r[0]["tags"], serde_json::json!({ "node_id": "F PV", "site": "area" }));
        app.set_prefix("acme.kolkata").await.unwrap();
        assert_eq!(rows(&app, &id)[1]["metric"], "acme.kolkata.dcs1.Area1.F.PV");
        // Removed variables do not come back from the folder by themselves.
        let f = Filter { nodes: Some(["ns=2;s=F/PV".to_string()].into()), ..Default::default() };
        assert_eq!(app.remove_variables(&id, &f).unwrap(), 1);
        assert!(app.fresh(&id, vec![found("ns=2;s=F/PV", "Area1/F/PV")]).is_empty());
    }

    #[tokio::test]
    async fn csv_round_trip_and_preview() {
        let (_d, app, id) = app();
        app.add(
            &id,
            vec![found("ns=2;s==1+1", "A/=x"), found("ns=2;s=b", "A/b,\"q\"")],
            "normal",
            [("area".to_string(), "=cmd".to_string())].into(),
        )
        .unwrap();
        let csv = app.export_csv(&id).unwrap();
        assert!(csv.contains("'=cmd") && csv.starts_with("node,path,metric,group,enabled,tag:area"), "{csv}");
        let same = app.import_csv(&id, &csv, true).unwrap();
        assert_eq!((same.added, same.changed, same.unchanged, same.problem_count), (0, 0, 2, 0));
        let text = "node,metric,group,tag:area\nns=2;s=b,opcua.new.name,critical,north\nns=2;s=c,,slow,\nzz,,,\nns=2;s=d,wrong.name,,\nns=2;s=e,opcua.new.name,,\nns=2;s=f,,none,";
        let p = app.import_csv(&id, text, false).unwrap();
        assert_eq!((p.added, p.changed, p.problem_count), (1, 1, 4), "{:?}", p.problems);
        assert_eq!(rows(&app, &id).len(), 2);
        app.import_csv(&id, text, true).unwrap();
        let r = rows(&app, &id);
        assert_eq!((r.len(), r[1]["metric"].as_str().unwrap()), (3, "opcua.new.name"));
        assert_eq!((r[1]["own_tags"]["area"].as_str(), r[1]["group"].as_str()), (Some("north"), Some("critical")));
        assert_eq!(r[2]["metric"], "opcua.dcs1.c");
    }

    #[tokio::test]
    async fn edits_and_groups_are_checked() {
        let (_d, app, id) = app();
        app.add(&id, vec![found("i=1", "a"), found("i=2", "b")], "normal", Tags::new()).unwrap();
        let one = Filter { nodes: Some(["i=1".to_string()].into()), ..Default::default() };
        let e = |m: &str| Edit { metric: Some(m.into()), ..Default::default() };
        assert!(app.edit_variables(&id, &one, e("opcua.dcs1.b")).is_err());
        assert!(app.edit_variables(&id, &one, e("other.b")).is_err());
        assert!(app.edit_variables(&id, &Filter::default(), e("opcua.x")).is_err());
        assert_eq!(app.edit_variables(&id, &one, e("opcua.x")).unwrap(), 1);
        let mut g = app.cfg().groups;
        g.remove(1);
        assert!(app.save_groups(g.clone()).unwrap_err().contains("Normal"));
        app.edit_variables(&id, &Filter::default(), Edit { group: Some("slow".into()), ..Default::default() }).unwrap();
        app.save_groups(g).unwrap();
        assert!(
            kairox_url("10.0.0.8:8080").is_ok()
                && kairox_url("ftp://x").is_err()
                && kairox_url("http://a:b@c").is_err()
        );
        assert!(ends_with(&["FIC101.PV".into()], &["pv".into()]) && !ends_with(&["PV2".into()], &["PV".into()]));
    }

    #[test]
    fn folders_are_counted_with_all_above() {
        let v = |p: &[&str]| Variable {
            node: p.join("."),
            path: p.iter().map(|s| s.to_string()).collect(),
            metric: String::new(),
            group: String::new(),
            tags: Tags::new(),
            enabled: true,
        };
        let n = folder_counts(&[v(&["A", "B", "x"]), v(&["A", "y"]), v(&["AB", "z"])]);
        let at = |k: &str| n.get(k).copied();
        assert_eq!((at(""), at("A"), at("A\u{1f}B"), at("AB")), (Some(3), Some(2), Some(1), Some(1)));
        assert_eq!(n.len(), 4);
    }
}
