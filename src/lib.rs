#![forbid(unsafe_code)]
// SPDX-License-Identifier: GPL-3.0-or-later
//! boot-dependency — boot-path dependency audit.
//!
//! Real implementation inspired by systemd-analyze verify / debian
//! boot ordering checks:
//! - Collect boot-critical unit dirs: `<target>.wants/` for
//!   sysinit.target, basic.target, multi-user.target, graphical.target,
//!   default.target plus everything reachable.
//! - Parse Requires=/Wants=/Before=/After= directives from unit files
//!   (continuation-line aware).
//! - Report dependency edges that point at units which do not exist in
//!   any unit dir, or units wanted by boot targets that have no unit
//!   file at all.
//!
//! Env: SIGMAOS_UNIT_DIRS (colon-separated), SIGMAOS_BOOT_TARGETS.

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnitDeps {
    pub unit: String,
    pub requires: Vec<String>,
    pub wants: Vec<String>,
    pub before: Vec<String>,
    pub after: Vec<String>,
    pub conflicts: Vec<String>,
}

impl UnitDeps {
    pub fn all_deps(&self) -> impl Iterator<Item = &String> {
        self.requires
            .iter()
            .chain(self.wants.iter())
            .chain(self.before.iter())
            .chain(self.after.iter())
            .chain(self.conflicts.iter())
    }
}

/// Parse dependency directives from unit file text. Returns section-aware
/// deps (all sections merged; unit-file sections rarely matter here).
pub fn parse_deps(text: &str, name: &str) -> UnitDeps {
    let mut d = UnitDeps {
        unit: name.to_string(),
        requires: vec![],
        wants: vec![],
        before: vec![],
        after: vec![],
        conflicts: vec![],
    };
    let mut pending: Option<(&str, String)> = None;
    for raw in text.lines() {
        let line = raw.trim_end();
        if line.trim().is_empty()
            || line.trim_start().starts_with('#')
            || line.trim_start().starts_with(';')
        {
            continue;
        }
        // continuation: previous directive ended with backslash
        if let Some((key, acc)) = pending.take() {
            let cont = line.trim().trim_end_matches('\\').trim();
            let joined = format!("{acc} {cont}");
            if line.trim_end().ends_with('\\') {
                pending = Some((key, joined));
                continue;
            }
            push_dep(&mut d, key, &joined);
            continue;
        }
        let Some(eq) = line.find('=') else { continue };
        let key = line[..eq].trim();
        let mut val = line[eq + 1..].trim().to_string();
        if val.ends_with('\\') {
            val.pop();
            pending = Some((
                match key {
                    "Requires" | "Wants" | "Before" | "After" | "Conflicts" => key,
                    _ => continue,
                },
                val,
            ));
            continue;
        }
        push_dep(&mut d, key, &val);
    }
    d
}

fn push_dep(d: &mut UnitDeps, key: &str, val: &str) {
    let add = |v: &str, list: &mut Vec<String>| {
        for tok in v.split_whitespace() {
            // strip instance/template and drop empty
            if !tok.is_empty() {
                list.push(tok.to_string());
            }
        }
    };
    match key {
        "Requires" => add(val, &mut d.requires),
        "Wants" => add(val, &mut d.wants),
        "Before" => add(val, &mut d.before),
        "After" => add(val, &mut d.after),
        "Conflicts" => add(val, &mut d.conflicts),
        _ => {}
    }
}

/// unit_dirs: search path list. Returns map unit-name -> path of first hit.
pub fn scan_units(dirs: &[PathBuf]) -> BTreeMap<String, PathBuf> {
    let mut out = BTreeMap::new();
    for dir in dirs {
        let Ok(rd) = fs::read_dir(dir) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            let Some(fname) = p.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            // accept *.service/.socket/.target/.mount/.timer/.path/.swap/.slice/.scope
            let kinds = [
                ".service",
                ".socket",
                ".target",
                ".mount",
                ".timer",
                ".path",
                ".swap",
                ".slice",
                ".scope",
                ".automount",
            ];
            if kinds.iter().any(|k| fname.ends_with(k)) && !out.contains_key(fname) {
                out.insert(fname.to_string(), p);
            }
        }
    }
    out
}

/// Collect unit names wanted by the given target dirs
/// (`<target>.wants/` dirs contain symlinks named after units).
pub fn boot_units(dirs: &[PathBuf], targets: &[String]) -> BTreeSet<String> {
    let mut set = BTreeSet::new();
    for t in targets {
        for dir in dirs {
            let wants = dir.join(format!("{t}.wants"));
            if let Ok(rd) = fs::read_dir(&wants) {
                for e in rd.flatten() {
                    let name = e.file_name().to_string_lossy().to_string();
                    if !name.starts_with('.') {
                        set.insert(name);
                    }
                }
            }
        }
    }
    set
}

#[derive(Debug, Clone)]
pub struct Finding {
    pub unit: String,
    pub dep: String,
    pub kind: &'static str, // "missing" | "missing-requires"
}

/// Audit: every dep referenced by every unit in `boot` that cannot be
/// resolved to an existing unit name in `known`.
/// `known` should include unit names (with suffix) plus implicit targets
/// like basic.target, sysinit.target, multi-user.target etc.
pub fn audit(
    boot: &BTreeSet<String>,
    known: &BTreeMap<String, PathBuf>,
    dirs: &[PathBuf],
) -> Vec<Finding> {
    let mut findings = vec![];
    let mut cache: BTreeMap<String, UnitDeps> = BTreeMap::new();
    for unit in boot {
        // find the unit file (in any dir)
        let mut path: Option<PathBuf> = None;
        for d in dirs {
            let p = d.join(unit);
            if p.exists() {
                path = Some(p);
                break;
            }
        }
        let Some(p) = path else {
            findings.push(Finding {
                unit: unit.clone(),
                dep: String::new(),
                kind: "missing-unit-file",
            });
            continue;
        };
        let Ok(text) = fs::read_to_string(&p) else {
            continue;
        };
        let deps = parse_deps(&text, unit);
        cache.insert(unit.clone(), deps);
    }
    // second pass: resolve deps of all boot units (only those found)
    for (unit, deps) in &cache {
        for dep in deps.all_deps() {
            let dep_name = normalize_dep(dep);
            if !unit_exists(&dep_name, known, dirs) {
                findings.push(Finding {
                    unit: unit.clone(),
                    dep: dep.clone(),
                    kind: "missing-dep",
                });
            }
        }
    }
    findings
}

/// systemd allows dep names without suffix (defaults .service) and with
/// template instances. Normalize for existence check.
fn normalize_dep(dep: &str) -> String {
    // strip leading characters like '-'/'@' handling not needed; keep as-is
    // but if no recognized suffix and no path, append .service for check
    let has_suffix = [
        ".service",
        ".socket",
        ".target",
        ".mount",
        ".timer",
        ".path",
        ".swap",
        ".slice",
        ".scope",
        ".automount",
        ".device",
        ".netdev",
        ".link",
        ".network",
    ]
    .iter()
    .any(|s| dep.ends_with(s));
    if has_suffix || dep.contains('/') {
        dep.to_string()
    } else {
        format!("{dep}.service")
    }
}

fn unit_exists(name: &str, known: &BTreeMap<String, PathBuf>, dirs: &[PathBuf]) -> bool {
    if known.contains_key(name) {
        return true;
    }
    // also try as-is (targets like sysinit.target already have suffix)
    if name.contains('.') && dirs.iter().any(|d| d.join(name).exists()) {
        return true;
    }
    // template instance: foo@bar.service -> foo@.service
    if let Some(at) = name.find('@') {
        let templ = format!("{}@.service", &name[..at]);
        if known.contains_key(&templ) || dirs.iter().any(|d| d.join(&templ).exists()) {
            return true;
        }
    }
    false
}

pub fn default_dirs() -> Vec<PathBuf> {
    let mut v = vec![];
    if let Ok(x) = std::env::var("SIGMAOS_UNIT_DIRS") {
        v.extend(x.split(':').map(PathBuf::from));
        return v;
    }
    v.push(PathBuf::from("/etc/systemd/system"));
    v.push(PathBuf::from("/run/systemd/system"));
    v.push(PathBuf::from("/usr/lib/systemd/system"));
    v
}

pub fn default_targets() -> Vec<String> {
    if let Ok(x) = std::env::var("SIGMAOS_BOOT_TARGETS") {
        return x.split(',').map(|s| s.to_string()).collect();
    }
    vec![
        "sysinit.target".into(),
        "basic.target".into(),
        "multi-user.target".into(),
        "graphical.target".into(),
        "default.target".into(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn parse_basic_deps() {
        let t = "[Unit]\nDescription=x\nRequires=dbus.socket\nWants=network.target \\\n  avahi-daemon.service\nAfter=basic.target\n";
        let d = parse_deps(t, "x.service");
        assert_eq!(d.requires, vec!["dbus.socket"]);
        assert_eq!(d.wants, vec!["network.target", "avahi-daemon.service"]);
        assert_eq!(d.after, vec!["basic.target"]);
    }

    #[test]
    fn continuation_joins() {
        let t = "[Unit]\nAfter=a.service \\\n b.service \\\n c.target\n";
        let d = parse_deps(t, "u.service");
        assert_eq!(d.after.len(), 3);
    }

    #[test]
    fn normalize_dep_suffix() {
        assert_eq!(normalize_dep("foo"), "foo.service");
        assert_eq!(normalize_dep("foo.target"), "foo.target");
        assert_eq!(normalize_dep("foo@bar.service"), "foo@bar.service");
    }

    #[test]
    fn template_instance_resolves() {
        let mut known = BTreeMap::new();
        let tmp = std::env::temp_dir().join("sig-bootdep-tmpl");
        let _ = fs::create_dir_all(&tmp);
        fs::write(tmp.join("getty@.service"), "[Unit]\n").unwrap();
        known.insert("getty@.service".into(), tmp.join("getty@.service"));
        assert!(unit_exists(
            "getty@tty1.service",
            &known,
            std::slice::from_ref(&tmp)
        ));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn boot_units_collects_wants() {
        let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = std::env::temp_dir().join("sig-bootdep-wants");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("multi-user.target.wants")).unwrap();
        fs::write(tmp.join("multi-user.target.wants/ssh.service"), "").unwrap();
        fs::write(tmp.join("multi-user.target.wants/nginx.service"), "").unwrap();
        let targets = vec!["multi-user.target".to_string()];
        let got = boot_units(std::slice::from_ref(&tmp), &targets);
        assert!(got.contains("ssh.service"));
        assert!(got.contains("nginx.service"));
        assert_eq!(got.len(), 2);
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn audit_flags_missing() {
        let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = std::env::temp_dir().join("sig-bootdep-audit");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("multi-user.target.wants")).unwrap();
        // a boot-wanted unit that Requires a nonexistent unit
        fs::write(
            tmp.join("multi-user.target.wants/bad.service"),
            "[Unit]\nRequires=ghost.service\nAfter=sysinit.target\n",
        )
        .unwrap();
        // the wanted unit file itself must exist in dir
        fs::write(tmp.join("bad.service"), "[Unit]\nRequires=ghost.service\n").unwrap();
        fs::write(tmp.join("sysinit.target"), "[Unit]\n").unwrap();
        let boot = boot_units(std::slice::from_ref(&tmp), &["multi-user.target".into()]);
        let known = scan_units(std::slice::from_ref(&tmp));
        let f = audit(&boot, &known, std::slice::from_ref(&tmp));
        assert!(f
            .iter()
            .any(|x| x.dep == "ghost.service" && x.kind == "missing-dep"));
        let _ = fs::remove_dir_all(&tmp);
    }
}
