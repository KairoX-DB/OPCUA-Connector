//! Settings kept on disk as JSON in the data folder.
//!
//! `config.json` holds the settings, passwords and the API key; `tags-<id>.json`
//! holds the variables picked on one OPC UA server. Both are written to a
//! temporary file first, so a crash never leaves half a file, and only their
//! owner can read them.

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

pub type Tags = BTreeMap<String, String>;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// This connector's name, a tag on its heartbeat.
    pub name: String,
    /// In front of every metric name.
    pub prefix: String,
    pub admin_hash: Option<String>,
    pub viewer_hash: Option<String>,
    pub kairox: Option<Kairox>,
    pub groups: Vec<Group>,
    pub connections: Vec<Connection>,
}

impl Default for Config {
    fn default() -> Self {
        let g = |id: &str, name: &str, speed_ms| Group {
            id: id.into(),
            name: name.into(),
            speed_ms,
            mode: Mode::OnChange,
            deadband: 0.0,
            repeat_s: 600,
        };
        Config {
            name: "opcua".into(),
            prefix: "opcua".into(),
            admin_hash: None,
            viewer_hash: None,
            kairox: None,
            groups: vec![g("critical", "Critical", 1000), g("normal", "Normal", 10_000), g("slow", "Slow", 60_000)],
            connections: Vec::new(),
        }
    }
}

/// Where readings go.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Kairox {
    pub url: String,
    pub key: String,
    /// Certificate (PEM) to trust when KairoX uses its own.
    #[serde(default)]
    pub ca_pem: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Store a value when it changes, and again after `repeat_s` without a change.
    OnChange,
    /// Store the value at every check, changed or not.
    EveryCheck,
}

/// Variables read at the same speed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Group {
    pub id: String,
    pub name: String,
    pub speed_ms: u64,
    pub mode: Mode,
    /// Smallest change stored, in the variable's own unit. 0 stores every change.
    pub deadband: f64,
    /// Longest time an unchanged value goes without being stored again.
    pub repeat_s: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Login {
    Anonymous,
    User { username: String, password: String },
    Certificate { cert_pem: String, key_pem: String },
}

/// One OPC UA server.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Connection {
    pub id: String,
    pub name: String,
    pub url: String,
    /// Short policy name such as `Basic256Sha256`, or `None`.
    pub policy: String,
    /// `None`, `Sign` or `SignAndEncrypt`.
    pub mode: String,
    pub login: Login,
    /// SHA-256 of the server certificate the admin trusted.
    #[serde(default)]
    pub trusted: Option<String>,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Pattern of metric names: `{prefix}`, `{connection}`, `{path}`, `{name}`.
    #[serde(default = "default_pattern")]
    pub pattern: String,
    #[serde(default)]
    pub tags: Tags,
    /// Ticked folders, checked now and then for new variables.
    #[serde(default)]
    pub folders: Vec<Folder>,
    #[serde(default)]
    pub alarms: Alarms,
}

/// What is recorded beside the readings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Alarms {
    pub record: Record,
    /// Lowest severity recorded, 1 to 1000.
    pub min_severity: u16,
}

impl Default for Alarms {
    fn default() -> Self {
        Alarms { record: Record::Off, min_severity: 1 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Record {
    Off,
    /// Alarms and their steps.
    Alarms,
    /// Alarms, and every other event the server sends.
    All,
}

fn yes() -> bool {
    true
}

pub fn default_pattern() -> String {
    crate::naming::DEFAULT_PATTERN.into()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Folder {
    pub node: String,
    pub path: Vec<String>,
    /// Only variables with these names, such as PV and SP. Empty takes all.
    #[serde(default)]
    pub endings: Vec<String>,
    pub group: String,
    /// Record new variables at once instead of asking.
    #[serde(default)]
    pub auto_add: bool,
    #[serde(default)]
    pub tags: Tags,
}

/// One recorded variable. Its metric name never changes by itself.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Variable {
    pub node: String,
    pub path: Vec<String>,
    pub metric: String,
    pub group: String,
    #[serde(default)]
    pub tags: Tags,
    #[serde(default = "yes")]
    pub enabled: bool,
}

pub struct Store {
    pub dir: PathBuf,
}

impl Store {
    pub fn open(dir: impl Into<PathBuf>) -> anyhow::Result<Store> {
        let dir = dir.into();
        std::fs::create_dir_all(&dir)?;
        Ok(Store { dir })
    }

    pub fn load<T: DeserializeOwned>(&self, file: &str) -> anyhow::Result<Option<T>> {
        match std::fs::read(self.dir.join(file)) {
            Ok(b) => Ok(Some(serde_json::from_slice(&b).map_err(|e| anyhow::anyhow!("{file}: {e}"))?)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    pub fn save<T: Serialize>(&self, file: &str, value: &T) -> anyhow::Result<()> {
        write_private(&self.dir.join(file), &serde_json::to_vec(value)?)?;
        Ok(())
    }

    pub fn remove(&self, file: &str) {
        let _ = std::fs::remove_file(self.dir.join(file));
    }
}

/// Replace `path` in one step with a file only its owner can read.
pub fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut f = o.open(&tmp)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_and_loads_privately() {
        let d = tempfile::tempdir().unwrap();
        let s = Store::open(d.path().join("data")).unwrap();
        assert!(s.load::<Config>("config.json").unwrap().is_none());
        let mut c = Config { prefix: "acme.kolkata".into(), ..Default::default() };
        c.groups[0].deadband = 0.5;
        s.save("config.json", &c).unwrap();
        let back: Config = s.load("config.json").unwrap().unwrap();
        assert_eq!((back.prefix.as_str(), back.groups[0].deadband), ("acme.kolkata", 0.5));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let m = std::fs::metadata(s.dir.join("config.json")).unwrap().permissions().mode();
            assert_eq!(m & 0o777, 0o600);
        }
    }
}
