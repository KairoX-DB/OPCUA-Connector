//! Metric names made from the folder path on the OPC UA server.
//!
//! `Area1 / Unit 2 / FIC101 / PV` on the server `dcs1` with the prefix
//! `acme.kolkata` becomes `acme.kolkata.dcs1.Area1.Unit_2.FIC101.PV`.

use sha2::{Digest, Sha256};
use std::collections::HashSet;

pub const DEFAULT_PATTERN: &str = "{prefix}.{connection}.{path}";
/// KairoX takes 4096 bytes; the rest leaves room for a short code.
const MAX_NAME: usize = 4000;

/// One path part with everything but letters, digits, `_`, `-` and `.`
/// replaced by `_`: spaces break access rules and `$` breaks Grafana.
pub fn clean(part: &str) -> String {
    let s: String =
        part.trim().chars().map(|c| if c.is_alphanumeric() || "_-.".contains(c) { c } else { '_' }).collect();
    if s.is_empty() { "_".into() } else { s }
}

/// Why a prefix can't be used, if it can't.
pub fn check_prefix(prefix: &str) -> Result<(), String> {
    if prefix.is_empty() {
        return Err("Enter a prefix, for example acme.kolkata.".into());
    }
    if prefix.len() > 200 || prefix.split('.').any(|p| p.is_empty() || clean(p) != p) {
        return Err("Use letters, digits, _ and - with single dots between them, for example acme.kolkata.".into());
    }
    if matches!(prefix.split('.').next(), Some("kairox" | "_kairox")) {
        return Err("Names starting with kairox are kept for KairoX itself. Choose another prefix.".into());
    }
    Ok(())
}

pub fn check_pattern(pattern: &str) -> Result<(), String> {
    if !pattern.starts_with("{prefix}.") {
        return Err("The pattern must start with {prefix}. so the API key can write the names.".into());
    }
    if !pattern.contains("{path}") && !pattern.contains("{name}") {
        return Err("The pattern needs {path} or {name}, or all variables would get one name.".into());
    }
    let rest =
        ["{prefix}", "{connection}", "{path}", "{name}"].iter().fold(pattern.to_string(), |s, p| s.replace(p, "x"));
    if rest.split('.').any(|p| p.is_empty() || clean(p) != p) {
        return Err("Only {prefix}, {connection}, {path}, {name}, letters, digits, _ - and dots can be used.".into());
    }
    Ok(())
}

pub fn metric(pattern: &str, prefix: &str, connection: &str, path: &[String]) -> String {
    let parts: Vec<String> = path.iter().map(|p| clean(p)).collect();
    // The path goes in last: a folder may be called "{name}".
    let mut out = String::new();
    let mut rest = pattern;
    while let Some(i) = rest.find('{') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let end = rest.find('}').map_or(rest.len(), |e| e + 1);
        match &rest[..end] {
            "{prefix}" => out.push_str(prefix),
            "{connection}" => out.push_str(&clean(connection)),
            "{path}" => out.push_str(&parts.join(".")),
            "{name}" => out.push_str(parts.last().map_or("_", |s| s)),
            other => out.push_str(other),
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
    if out.len() > MAX_NAME {
        let code = short_code(&out, 8);
        let mut cut = MAX_NAME - 9;
        while !out.is_char_boundary(cut) {
            cut -= 1;
        }
        out.truncate(cut);
        out = format!("{out}_{code}");
    }
    out
}

fn short_code(s: &str, len: usize) -> String {
    let h = Sha256::digest(s.as_bytes());
    h.iter().map(|b| format!("{b:02x}")).collect::<String>()[..len].to_string()
}

/// `name`, or `name_7f3a` with a code from the node id when it is taken.
/// The same node always gets the same code.
pub fn unique(name: String, node: &str, taken: &mut HashSet<String>) -> String {
    if taken.insert(name.clone()) {
        return name;
    }
    for len in (4..=64).step_by(4) {
        let n = format!("{name}_{}", short_code(node, len));
        if taken.insert(n.clone()) {
            return n;
        }
    }
    unreachable!("two nodes with one id")
}

/// The `node_id` tag: the text after `s=`, or `i=1234` for other kinds of id.
pub fn node_tag(node: &str) -> String {
    let id = match node.strip_prefix("ns=").and_then(|r| r.split_once(';')) {
        Some((ns, id)) if ns.bytes().all(|b| b.is_ascii_digit()) => id,
        _ => node,
    };
    let tag = id.strip_prefix("s=").unwrap_or(id);
    if tag.is_empty() { id.to_string() } else { tag.to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(s: &str) -> Vec<String> {
        s.split('/').map(String::from).collect()
    }

    #[test]
    fn names_follow_the_folder_path() {
        let m = |p: &str| metric(DEFAULT_PATTERN, "acme.kolkata", "dcs1", &path(p));
        assert_eq!(m("Area1/Unit2/FIC101/PV"), "acme.kolkata.dcs1.Area1.Unit2.FIC101.PV");
        assert_eq!(m("Area 1/50%/a*b$c"), "acme.kolkata.dcs1.Area_1.50_.a_b_c");
        assert_eq!(m("Kühler/温度/x.y"), "acme.kolkata.dcs1.Kühler.温度.x.y");
        assert_eq!(m("{name}/{prefix}"), "acme.kolkata.dcs1._name_._prefix_");
        assert_eq!(metric("{prefix}.{name}", "acme", "dcs1", &path("A/FIC101.PV")), "acme.FIC101.PV");
    }

    #[test]
    fn clashes_get_a_steady_code() {
        let mut t = HashSet::new();
        let a = unique("p.Flow_PV".into(), "ns=2;s=Flow PV", &mut t);
        let b = unique("p.Flow_PV".into(), "ns=2;s=Flow/PV", &mut t);
        let c = unique("p.Flow_PV".into(), "ns=3;s=Flow/PV", &mut t);
        assert_eq!(a, "p.Flow_PV");
        assert!(b.starts_with("p.Flow_PV_") && b.len() == a.len() + 5, "{b}");
        assert_ne!(b, c);
    }

    #[test]
    fn long_names_fit() {
        let long = vec!["é".repeat(3000)];
        let a = metric(DEFAULT_PATTERN, "p", "c", &long);
        assert!(a.len() <= MAX_NAME);
    }

    #[test]
    fn node_tags() {
        assert_eq!(node_tag("ns=2;s=FIC101.PV"), "FIC101.PV");
        assert_eq!(node_tag("ns=2;s=a;s=b"), "a;s=b");
        assert_eq!(node_tag("ns=4;i=1234"), "i=1234");
        assert_eq!(node_tag("i=2258"), "i=2258");
        assert_eq!(node_tag("s=Boiler"), "Boiler");
    }

    #[test]
    fn prefixes_and_patterns() {
        assert!(check_prefix("acme.kolkata").is_ok());
        for p in ["", "a..b", ".a", "a b", "a*", "kairox.x", "_kairox"] {
            assert!(check_prefix(p).is_err(), "{p}");
        }
        assert!(check_pattern(DEFAULT_PATTERN).is_ok());
        assert!(check_pattern("{prefix}.plant-2.{name}").is_ok());
        for p in ["{path}", "{prefix}.x", "{prefix}.{path}.", "{prefix}.{foo}.{path}", "{prefix}..{path}"] {
            assert!(check_pattern(p).is_err(), "{p}");
        }
    }
}
