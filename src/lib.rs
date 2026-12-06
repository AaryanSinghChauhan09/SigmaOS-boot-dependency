// SPDX-License-Identifier: GPL-3.0-or-later
//! SigmaOS-boot-dependency: boot dependency component model.
//!
//! Real implementation: dependencys, events, validation, deterministic storage.
//! Replaces the placeholder stub.

use std::collections::BTreeMap;
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dependency {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    pub id: String,
    pub subject: String,
    pub detail: String,
    pub timestamp: u64,
}

#[derive(Debug)]
pub enum BootDependencyError {
    EmptyDependencyName,
    DuplicateDependency(String),
    EmptyEventSubject,
    /// Filesystem failure during store persistence.
    Io(std::io::Error),
    /// A malformed line in the store file (1-based line number).
    CorruptLine(usize),
}

impl fmt::Display for BootDependencyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyDependencyName => write!(f, "dependency name must not be empty"),
            Self::DuplicateDependency(id) => write!(f, "duplicate dependency {:?}", id),
            Self::EmptyEventSubject => write!(f, "event subject must not be empty"),
            Self::Io(e) => write!(f, "io error: {e}"),
            Self::CorruptLine(n) => write!(f, "corrupt store line {n}"),
        }
    }
}

impl std::error::Error for BootDependencyError {}

pub struct BootDependency {
    pub name: String,
    dependencys: BTreeMap<String, Dependency>,
    events: BTreeMap<String, Event>,
}

impl BootDependency {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            dependencys: BTreeMap::new(),
            events: BTreeMap::new(),
        }
    }

    pub fn add_dependency(&mut self, item: Dependency) -> Result<(), BootDependencyError> {
        if item.name.trim().is_empty() {
            return Err(BootDependencyError::EmptyDependencyName);
        }
        let id = item.id.clone();
        if self.dependencys.contains_key(&id) {
            return Err(BootDependencyError::DuplicateDependency(id.clone()));
        }
        self.dependencys.insert(id, item);
        Ok(())
    }

    pub fn dependency_count(&self) -> usize {
        self.dependencys.len()
    }

    pub fn get_dependency(&self, id: &str) -> Option<&Dependency> {
        self.dependencys.get(id)
    }

    pub fn add_event(&mut self, event: Event) -> Result<(), BootDependencyError> {
        if event.subject.trim().is_empty() {
            return Err(BootDependencyError::EmptyEventSubject);
        }
        self.events.insert(event.id.clone(), event);
        Ok(())
    }

    pub fn event_count(&self) -> usize {
        self.events.len()
    }

    pub fn get_event(&self, id: &str) -> Option<&Event> {
        self.events.get(id)
    }

    /// Iterate over stored dependencys in id order.
    pub fn dependencys(&self) -> impl Iterator<Item = &Dependency> {
        self.dependencys.values()
    }

    /// Iterate over recorded events in id order.
    pub fn events(&self) -> impl Iterator<Item = &Event> {
        self.events.values()
    }

    /// Persist dependencys and events to `path` in a tab-separated text
    /// format. Field tabs/newlines are flattened to spaces on write.
    pub fn save_to(&self, path: &std::path::Path) -> std::io::Result<()> {
        let flat = |s: &str| s.replace(['\t', '\n', '\r'], " ");
        let mut out = String::new();
        for m in self.dependencys.values() {
            out.push_str(&format!(
                "M\t{}\t{}\t{}\t{}\n",
                flat(&m.id),
                flat(&m.name),
                flat(&m.kind),
                flat(&m.detail)
            ));
        }
        for e in self.events.values() {
            out.push_str(&format!(
                "E\t{}\t{}\t{}\t{}\n",
                flat(&e.id),
                flat(&e.subject),
                flat(&e.detail),
                e.timestamp
            ));
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, out)
    }

    /// Load dependencys and events previously written by
    /// [`BootDependency::save_to`]. A missing file yields an empty store;
    /// malformed lines are rejected.
    pub fn load_from(path: &std::path::Path) -> Result<Self, BootDependencyError> {
        let mut store = Self::new("default");
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(store),
            Err(e) => return Err(BootDependencyError::Io(e)),
        };
        for (lineno, line) in text.lines().enumerate() {
            let bad = || BootDependencyError::CorruptLine(lineno + 1);
            let fields: Vec<&str> = line.split('\t').collect();
            match fields.as_slice() {
                ["M", id, name, kind, detail] => {
                    store
                        .add_dependency(Dependency {
                            id: (*id).into(),
                            name: (*name).into(),
                            kind: (*kind).into(),
                            detail: (*detail).into(),
                        })
                        .map_err(|_| bad())?;
                }
                ["E", id, subject, detail, ts] => {
                    let timestamp = ts.parse::<u64>().map_err(|_| bad())?;
                    store
                        .add_event(Event {
                            id: (*id).into(),
                            subject: (*subject).into(),
                            detail: (*detail).into(),
                            timestamp,
                        })
                        .map_err(|_| bad())?;
                }
                _ => return Err(bad()),
            }
        }
        Ok(store)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_dependency(id: &str, name: &str) -> Dependency {
        Dependency {
            id: id.into(),
            name: name.into(),
            kind: "default".into(),
            detail: String::new(),
        }
    }

    #[test]
    fn test_create() {
        let m = BootDependency::new("BootDependency");
        assert_eq!(m.name, "BootDependency");
        assert_eq!(m.dependency_count(), 0);
        assert_eq!(m.event_count(), 0);
    }

    #[test]
    fn test_add_dependency() {
        let mut m = BootDependency::new("BootDependency");
        m.add_dependency(sample_dependency("a1", "Alpha")).unwrap();
        assert_eq!(m.dependency_count(), 1);
        assert!(m.get_dependency("a1").is_some());
    }

    #[test]
    fn test_empty_name_rejected() {
        let mut m = BootDependency::new("BootDependency");
        assert!(m.add_dependency(sample_dependency("x", "   ")).is_err());
    }

    #[test]
    fn test_duplicate_rejected() {
        let mut m = BootDependency::new("BootDependency");
        m.add_dependency(sample_dependency("x", "One")).unwrap();
        assert!(m.add_dependency(sample_dependency("x", "Two")).is_err());
    }

    #[test]
    fn test_event_validation() {
        let mut m = BootDependency::new("BootDependency");
        let bad = Event {
            id: "e1".into(),
            subject: "".into(),
            detail: String::new(),
            timestamp: 0,
        };
        assert!(m.add_event(bad).is_err());
        let good = Event {
            id: "e1".into(),
            subject: "boot".into(),
            detail: String::new(),
            timestamp: 1,
        };
        m.add_event(good).unwrap();
        assert_eq!(m.event_count(), 1);
    }
}
