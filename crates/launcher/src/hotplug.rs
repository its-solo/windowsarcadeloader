//! Input devices plugged during the game (Linux): the event nodes that appear in `/dev/input`.

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;

use evdev::{Device, KeyCode};

/// How often `/dev/input` is listed.
pub const POLL: Duration = Duration::from_millis(500);

/// A node and its inode: an `eventN` name is used again by the next device.
type Node = (PathBuf, u64);

/// The event nodes, to tell the new ones.
pub struct Watch {
    seen: HashSet<Node>,
    pending: HashSet<Node>,
}

fn nodes() -> HashSet<Node> {
    use std::os::unix::fs::DirEntryExt;
    let Ok(dir) = std::fs::read_dir("/dev/input") else { return HashSet::new() };
    dir.flatten().filter(|e| e.file_name().to_string_lossy().starts_with("event")).map(|e| (e.path(), e.ino())).collect()
}

impl Watch {
    /// The nodes there now are not new.
    pub fn new() -> Watch {
        Watch { seen: nodes(), pending: HashSet::new() }
    }

    /// The devices plugged since, opened: one call after their node appeared (udev has set its
    /// tags and rights by then), again at each call while it cannot be opened.
    pub fn plugged(&mut self) -> Vec<(PathBuf, Device)> {
        let mut out = Vec::new();
        for (path, node) in self.step(nodes()) {
            match Device::open(&path) {
                Ok(dev) => out.push((path, dev)),
                Err(_) => {
                    self.seen.remove(&(path.clone(), node));
                    self.pending.insert((path, node));
                }
            }
        }
        out
    }

    /// The nodes new in the last listing and still in this one.
    fn step(&mut self, now: HashSet<Node>) -> Vec<Node> {
        self.seen.retain(|n| now.contains(n));
        let mut ready: Vec<Node> = self.pending.drain().filter(|n| now.contains(n)).collect();
        ready.sort();
        self.seen.extend(ready.iter().cloned());
        self.pending = now.difference(&self.seen).cloned().collect();
        ready
    }
}

/// The keys a device held when it was unplugged: its reader releases them.
pub fn held(dev: &Device) -> Vec<KeyCode> {
    dev.cached_state().key_vals().map(|k| k.iter().collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_nodes() {
        let set = |l: &[(&str, u64)]| l.iter().map(|(p, i)| (PathBuf::from(p), *i)).collect::<HashSet<Node>>();
        let mut w = Watch { seen: set(&[("event1", 1), ("event2", 2)]), pending: HashSet::new() };
        assert!(w.step(set(&[("event1", 1), ("event2", 2)])).is_empty());
        // unplugged and plugged between two listings: the same name, another node
        assert!(w.step(set(&[("event1", 1), ("event2", 3)])).is_empty());
        assert_eq!(w.step(set(&[("event1", 1), ("event2", 3)])), [("event2".into(), 3)]);
        assert!(w.step(set(&[("event1", 1), ("event2", 3)])).is_empty());
        // gone before it was ready
        assert!(w.step(set(&[("event1", 1), ("event4", 4)])).is_empty());
        assert!(w.step(set(&[("event1", 1)])).is_empty());
    }
}
