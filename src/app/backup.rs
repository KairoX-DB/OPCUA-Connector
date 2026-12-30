//! All settings in one file, to keep a copy or to move to another connector.
//!
//! The file holds no secrets: no passwords, API key or private keys. An import
//! replaces the settings as a whole, or changes nothing when anything in the
//! file is wrong.

use super::*;

const FORMAT: &str = "kairox-opcua-settings";
const VERSION: u32 = 1;
const BEFORE: &str = "before-import.json";
const MAX_PROBLEMS: usize = 20;

#[derive(Serialize, Deserialize)]
pub struct Backup {
    format: String,
    version: u32,
    exported_ms: i64,
    name: String,
    prefix: String,
    kairox: Option<Target>,
    groups: Vec<Group>,
    servers: Vec<Server>,
}

/// KairoX without its key.
#[derive(Serialize, Deserialize)]
struct Target {
    url: String,
    #[serde(default)]
    ca_pem: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Server {
    connection: Connection,
    #[serde(flatten)]
    picked: Picked,
}

/// What an import does, or did.
#[derive(Debug, Default, Serialize)]
pub struct Restored {
    exported_ms: i64,
    /// Before and after.
    name: [String; 2],
    prefix: [String; 2],
    groups_changed: bool,
    servers: Vec<ServerChange>,
    /// What to type again, because the file has no secrets.
    needs: Vec<String>,
}

#[derive(Debug, Serialize)]
struct ServerChange {
    name: String,
    url: String,
    /// `new`, `changed`, `same` or `removed`.
    change: &'static str,
    variables: usize,
    added: usize,
    changed: usize,
    removed: usize,
}

struct Plan {
    cfg: Config,
    picked: HashMap<String, Picked>,
    target: Option<Target>,
    report: Restored,
}

fn without_secrets(c: &Connection) -> Connection {
    let mut c = c.clone();
    match &mut c.login {
        Login::Anonymous => {}
        Login::User { password, .. } => password.clear(),
        Login::Certificate { key_pem, .. } => key_pem.clear(),
    }
    c
}

fn lacks_secret(l: &Login) -> bool {
    match l {
        Login::Anonymous => false,
        Login::User { password, .. } => password.is_empty(),
        Login::Certificate { key_pem, .. } => key_pem.is_empty(),
    }
}

/// The secret of `old`, when it is the same login on the same server.
fn keep_secret(new: &mut Connection, old: &Connection) {
    if new.url == old.url && without_secrets(old).login == new.login {
        new.login = old.login.clone();
    }
}

impl App {
    pub fn backup(&self) -> Backup {
        let _one = self.editing.lock();
        let (c, picked) = (self.cfg.read(), self.picked.read());
        Backup {
            format: FORMAT.into(),
            version: VERSION,
            exported_ms: now_ms(),
            name: c.name.clone(),
            prefix: c.prefix.clone(),
            kairox: c.kairox.as_ref().map(|k| Target { url: k.url.clone(), ca_pem: k.ca_pem.clone() }),
            groups: c.groups.clone(),
            servers: c
                .connections
                .iter()
                .map(|c| Server {
                    connection: without_secrets(c),
                    picked: picked.get(&c.id).cloned().unwrap_or_default(),
                })
                .collect(),
        }
    }

    pub fn was_imported(&self) -> bool {
        self.store.dir.join(BEFORE).exists()
    }

    pub fn before_import(&self) -> Res<Backup> {
        self.store.load(BEFORE).map_err(|e| e.to_string())?.ok_or("No settings were imported yet.".into())
    }

    /// Check a file, and replace the settings with it when `apply` is set.
    pub async fn restore(self: &Arc<Self>, text: &str, apply: bool) -> Res<Restored> {
        let plan = self.plan(text)?;
        if !apply {
            return Ok(plan.report);
        }
        if plan.cfg.prefix != self.cfg.read().prefix {
            self.prefix_ready(&plan.cfg.prefix).await?;
        }
        let before = self.backup();
        // Planned again under the lock, so a change made meanwhile is not lost unseen.
        let (mut report, target, gone) = {
            let _one = self.editing.lock();
            let Plan { cfg, picked, target, report } = self.plan(text)?;
            self.store.save(BEFORE, &before).map_err(|e| format!("The old settings could not be kept: {e}"))?;
            for (id, p) in &picked {
                self.save_picked(id, p)?;
            }
            let gone: Vec<String> = self
                .cfg
                .read()
                .connections
                .iter()
                .map(|c| c.id.clone())
                .filter(|id| !picked.contains_key(id))
                .collect();
            self.change_locked(|c| {
                *c = cfg;
                Ok(())
            })?;
            *self.picked.write() = picked;
            self.pending.write().clear();
            (report, target, gone)
        };
        for id in &gone {
            let link = self.links.write().remove(id);
            if let Some(l) = link {
                l.shut_down().await;
                l.alarms.leave().await;
            }
            for f in ["tags", "last", "alive", "alarms"] {
                self.store.remove(&format!("{f}-{id}.json"));
            }
        }
        let ids: Vec<String> = self.cfg.read().connections.iter().map(|c| c.id.clone()).collect();
        ids.iter().for_each(|id| self.apply(id));
        // A KairoX without logins needs no key, so it may just work.
        if let Some(t) = target
            && self.set_kairox(Kairox { url: t.url.clone(), key: String::new(), ca_pem: t.ca_pem }).await.is_ok()
        {
            report.needs.retain(|n| !n.starts_with("KairoX"));
        }
        Ok(report)
    }

    fn plan(&self, text: &str) -> Res<Plan> {
        let head: serde_json::Value = serde_json::from_str(text.trim_start_matches('\u{feff}'))
            .map_err(|_| "This is not a settings file of the OPC UA connector.")?;
        if head["format"] != FORMAT {
            return Err("This is not a settings file of the OPC UA connector.".into());
        }
        if head["version"].as_u64().is_none_or(|v| v > VERSION.into()) {
            return Err("This file is from a newer connector. Upgrade this one first.".into());
        }
        let b: Backup = serde_json::from_value(head).map_err(|e| format!("The file is damaged: {e}"))?;
        let mut bad = Vec::new();
        let mut check = |at: &str, r: Res<()>| {
            if let Err(e) = r {
                bad.push(if at.is_empty() { e } else { format!("{at}: {e}") });
            }
        };
        let (old, old_picked) = (self.cfg(), self.picked.read());
        let name = b.name.trim().to_string();
        let named = !name.is_empty() && name.len() <= 100;
        check("", if named { Ok(()) } else { Err("The connector's name is missing.".into()) });
        check("Metric prefix", naming::check_prefix(&b.prefix));
        check("Speed groups", check_groups(&b.groups));
        let group = |g: &str| {
            if b.groups.iter().any(|x| x.id == g) { Ok(()) } else { Err(format!("there is no speed group {g}.")) }
        };

        let mut report = Restored {
            exported_ms: b.exported_ms,
            name: [old.name.clone(), name.clone()],
            prefix: [old.prefix.clone(), b.prefix.clone()],
            groups_changed: old.groups != b.groups,
            ..Default::default()
        };
        let (mut connections, mut picked) = (Vec::<Connection>::new(), HashMap::new());
        let (mut metrics, mut total) = (HashSet::new(), 0);
        for Server { connection: mut c, picked: p } in b.servers {
            check(&c.name.clone(), check_connection(&mut c));
            if connections.iter().any(|o| naming::clean(&o.name) == naming::clean(&c.name)) {
                check(&c.name, Err("two servers have this name.".into()));
            }
            // The same server here: the one with this id, or else this name.
            let free = |o: &&Connection| !picked.contains_key(&o.id);
            let was = old.connections.iter().filter(free).find(|o| o.id == c.id).or_else(|| {
                old.connections.iter().filter(free).find(|o| naming::clean(&o.name) == naming::clean(&c.name))
            });
            // An id becomes a file name, so it never comes from the file.
            c.id = was.map_or_else(|| random_id(8), |o| o.id.clone());
            if let Some(o) = was {
                keep_secret(&mut c, o);
            }
            for f in &c.folders {
                check(&c.name, group(&f.group).and_then(|_| check_tags(&f.tags)));
            }
            let mut nodes = HashSet::new();
            for v in &p.variables {
                let r = if v.node.parse::<opcua::types::NodeId>().is_err() || v.path.is_empty() {
                    Err("this is not a variable.".into())
                } else if !nodes.insert(&v.node) || !metrics.insert(v.metric.clone()) {
                    Err(format!("{} is in the file twice.", v.metric))
                } else {
                    group(&v.group).and_then(|_| check_tags(&v.tags)).and_then(|_| check_metric(&v.metric, &b.prefix))
                };
                check(&v.node, r);
            }
            total += p.variables.len();
            report.servers.push(compare(&c, &p, was, was.and_then(|o| old_picked.get(&o.id))));
            if lacks_secret(&c.login) && !was.is_some_and(|o| o.login == c.login) {
                // Trying without it could lock the user on the server.
                c.enabled = false;
                let what = if matches!(c.login, Login::User { .. }) { "password" } else { "login certificate" };
                report.needs.push(format!("The {what} of {}. It is paused until then.", c.name));
            }
            picked.insert(c.id.clone(), p);
            connections.push(c);
        }
        if total > MAX_VARIABLES {
            check("", Err(format!("One connector records up to {MAX_VARIABLES} variables.")));
        }
        if !bad.is_empty() {
            let more = bad.len().saturating_sub(MAX_PROBLEMS);
            bad.truncate(MAX_PROBLEMS);
            if more > 0 {
                bad.push(format!("and {more} more."));
            }
            return Err(format!("Nothing was changed, because the file has problems. {}", bad.join(" ")));
        }
        for o in old.connections.iter().filter(|o| !picked.contains_key(&o.id)) {
            let removed = old_picked.get(&o.id).map_or(0, |p| p.variables.len());
            report.servers.push(ServerChange {
                name: o.name.clone(),
                url: o.url.clone(),
                change: "removed",
                variables: 0,
                added: 0,
                changed: 0,
                removed,
            });
        }
        // A KairoX that is set here stays: its key works.
        let target = b.kairox.filter(|_| old.kairox.is_none());
        if let Some(t) = &target {
            report.needs.push(format!(
                "KairoX at {}: connect to it under KairoX server, unless it works without logins.",
                t.url
            ));
        }
        let cfg = Config { name, prefix: b.prefix, groups: b.groups, connections, ..old };
        Ok(Plan { cfg, picked, target, report })
    }
}

fn compare(c: &Connection, p: &Picked, was: Option<&Connection>, had: Option<&Picked>) -> ServerChange {
    let old: HashMap<&str, &Variable> =
        had.map_or(HashMap::new(), |h| h.variables.iter().map(|v| (v.node.as_str(), v)).collect());
    let added = p.variables.iter().filter(|v| !old.contains_key(v.node.as_str())).count();
    let changed = p.variables.iter().filter(|v| old.get(v.node.as_str()).is_some_and(|o| *o != *v)).count();
    let removed = old.len() - (p.variables.len() - added);
    let change = match was {
        None => "new",
        Some(o) if o == c && added + changed + removed == 0 => "same",
        Some(_) => "changed",
    };
    ServerChange {
        name: c.name.clone(),
        url: c.url.clone(),
        change,
        variables: p.variables.len(),
        added,
        changed,
        removed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start() -> (tempfile::TempDir, Arc<App>) {
        let d = tempfile::tempdir().unwrap();
        let app = App::start(Store::open(d.path()).unwrap(), 1 << 30).unwrap();
        (d, app)
    }

    fn filled() -> (tempfile::TempDir, Arc<App>, String) {
        let (d, app) = start();
        let c = serde_json::json!({
            "id": "", "name": "dcs1", "url": "127.0.0.1:1", "policy": "None", "mode": "None", "enabled": false,
            "login": { "kind": "user", "username": "op", "password": "secret-1" }, "tags": { "site": "kolkata" },
        });
        let id = app.save_connection(serde_json::from_value(c).unwrap()).unwrap();
        let f = |n: &str| Found { node: format!("ns=2;s={n}"), path: vec!["Area1".into(), n.into()] };
        app.add(&id, vec![f("a"), f("b")], "slow", [("unit".to_string(), "bar".to_string())].into()).unwrap();
        app.change(|c| {
            c.admin_hash = Some("hash-1".into());
            c.kairox = Some(Kairox { url: "http://127.0.0.1:1".into(), key: "key-1".into(), ca_pem: None });
            Ok(())
        })
        .unwrap();
        (d, app, id)
    }

    fn text(app: &App) -> String {
        serde_json::to_string(&app.backup()).unwrap()
    }

    #[tokio::test]
    async fn moves_to_another_connector_without_secrets() {
        let (_a, app, id) = filled();
        let file = text(&app);
        for secret in ["secret-1", "hash-1", "key-1"] {
            assert!(!file.contains(secret), "{secret} is in the file");
        }
        let (_b, new) = start();
        let seen = new.restore(&file, false).await.unwrap();
        assert_eq!((seen.servers[0].change, seen.servers[0].added, seen.needs.len()), ("new", 2, 2));
        assert!(new.cfg().connections.is_empty(), "looking changed something");
        new.restore(&file, true).await.unwrap();
        let c = new.cfg();
        assert_ne!(c.connections[0].id, id);
        assert!(!c.connections[0].enabled && c.admin_hash.is_none());
        let old = app.picked.read()[&id].variables.clone();
        assert_eq!(new.picked.read()[&c.connections[0].id].variables, old);
        // Saved, not only in memory.
        let kept: Picked = new.store.load(&tags_file(&c.connections[0].id)).unwrap().unwrap();
        assert_eq!(kept.variables, old);
    }

    #[tokio::test]
    async fn goes_back_and_keeps_the_secrets_here() {
        let (_a, app, id) = filled();
        let file = text(&app);
        let same = app.restore(&file, false).await.unwrap();
        assert_eq!((same.servers[0].change, same.needs.len(), same.groups_changed), ("same", 0, false));
        app.remove_variables(&id, &Filter { nodes: Some(["ns=2;s=a".to_string()].into()), ..Default::default() })
            .unwrap();
        let extra = Connection { id: String::new(), name: "extra".into(), ..app.connection(&id).unwrap() };
        app.save_connection(extra).unwrap();
        let r = app.restore(&file, true).await.unwrap();
        let changes: Vec<_> = r.servers.iter().map(|s| (s.change, s.added)).collect();
        assert_eq!(changes, [("changed", 1), ("removed", 0)]);
        let c = app.cfg();
        assert_eq!((c.connections.len(), c.connections[0].id.as_str()), (1, id.as_str()));
        assert!(matches!(&c.connections[0].login, Login::User { password, .. } if password == "secret-1"));
        assert_eq!((c.admin_hash.as_deref(), c.kairox.unwrap().key.as_str()), (Some("hash-1"), "key-1"));
        assert_eq!(app.before_import().unwrap().servers.len(), 2);
    }

    #[tokio::test]
    async fn a_password_never_goes_to_another_address() {
        let (_a, app, _) = filled();
        let file = text(&app).replace("127.0.0.1:1\",\"policy", "10.9.9.9:4840\",\"policy");
        assert!(file.contains("10.9.9.9"));
        let r = app.restore(&file, true).await.unwrap();
        assert_eq!(r.needs.len(), 1);
        assert!(lacks_secret(&app.cfg().connections[0].login));
    }

    #[tokio::test]
    async fn a_wrong_file_changes_nothing() {
        let (_a, app, _) = filled();
        let (good, before) = (text(&app), serde_json::to_string(&app.cfg()).unwrap());
        for (from, to) in [
            ("kairox-opcua-settings", "other"),
            ("\"version\":1", "\"version\":2"),
            ("ns=2;s=a", "nonsense"),
            ("opcua.dcs1.Area1.b", "opcua.dcs1.Area1.a"),
            ("opcua.dcs1.Area1.b", "other.b"),
            ("\"group\":\"slow\"", "\"group\":\"none\""),
            ("{pattern}", ""),
        ] {
            let file = if from == "{pattern}" { "not json".into() } else { good.replace(from, to) };
            assert_ne!(file, good, "{from}");
            assert!(app.restore(&file, true).await.is_err(), "{from}");
        }
        assert_eq!(serde_json::to_string(&app.cfg()).unwrap(), before);
    }
}
