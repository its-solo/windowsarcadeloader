//! The card binders' pictures (JPEG or PNG files, or a picture inside a game file), decoded on
//! a thread of their own, reduced to the size asked for and kept: the binder's page, the card
//! looked at.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

use super::{Picture, load_image};

/// A picture's state.
#[derive(Clone)]
pub enum Art {
    Loading,
    Ready(Arc<Picture>),
    Missing,
}

type Key = (PathBuf, u32, u32);

/// The picture's bytes inside the file's, and whether its red and blue are swapped (Unreal
/// Engine 3 keeps a texture's source art as a PNG of its BGRA pixels).
pub type Extract = fn(&[u8]) -> Option<(&[u8], bool)>;

/// The picture made from the file's bytes, at the size asked for (a game's own texture format).
pub type Decode = fn(&[u8], u32, u32) -> Option<Picture>;

#[derive(Clone, Copy)]
enum How {
    Whole,
    Part(Extract),
    Own(Decode),
}

struct Loader {
    cache: HashMap<Key, Art>,
    queue: VecDeque<(Key, How)>,
}

static LOADER: Mutex<Option<Loader>> = Mutex::new(None);
static WAKE: Condvar = Condvar::new();
/// Called when a picture is ready (the overlay redraws).
static ON_READY: OnceLock<fn()> = OnceLock::new();

/// The picture of that file at that size: ready, or asked for (`Loading`), or no picture.
pub fn get(path: &Path, w: u32, h: u32) -> Art {
    request(path, w, h, How::Whole)
}

/// The picture `extract` finds in that file, at that size (one extractor per file).
pub fn get_in(path: &Path, w: u32, h: u32, extract: Extract) -> Art {
    request(path, w, h, How::Part(extract))
}

/// The picture `decode` makes of that file, at that size (one decoder per file).
pub fn get_with(path: &Path, w: u32, h: u32, decode: Decode) -> Art {
    request(path, w, h, How::Own(decode))
}

fn request(path: &Path, w: u32, h: u32, how: How) -> Art {
    let key = (path.to_path_buf(), w.max(1), h.max(1));
    let mut guard = LOADER.lock().unwrap();
    let loader = guard.get_or_insert_with(|| {
        std::thread::spawn(load_loop);
        Loader { cache: HashMap::new(), queue: VecDeque::new() }
    });
    if let Some(art) = loader.cache.get(&key) {
        return art.clone();
    }
    loader.cache.insert(key.clone(), Art::Loading);
    // the latest asked first: the page shown now
    loader.queue.push_front((key.clone(), how));
    // a bounded cache: the oldest pictures of other sizes dropped
    if loader.cache.len() > 600 {
        let stale: Vec<Key> = loader.cache.keys().filter(|k| k.1 != key.1).take(200).cloned().collect();
        for k in stale {
            loader.cache.remove(&k);
        }
    }
    WAKE.notify_one();
    Art::Loading
}

/// `f` is called each time a picture is ready.
pub fn on_ready(f: fn()) {
    let _ = ON_READY.set(f);
}

fn load_loop() {
    loop {
        let (key, how) = {
            let mut guard = LOADER.lock().unwrap();
            loop {
                if let Some(k) = guard.as_mut().and_then(|l| l.queue.pop_front()) {
                    break k;
                }
                guard = WAKE.wait(guard).unwrap();
            }
        };
        let bytes = std::fs::read(&key.0).ok();
        let decoded = bytes.as_deref().and_then(|b| {
            let (b, swapped) = match how {
                How::Whole => (b, false),
                How::Part(f) => f(b)?,
                How::Own(f) => return f(b, key.1, key.2),
            };
            let mut p = load_image(b, key.1, key.2)?;
            if swapped {
                p.bgra.chunks_exact_mut(4).for_each(|px| px.swap(0, 2));
            }
            Some(p)
        });
        let art = match decoded {
            Some(p) => Art::Ready(Arc::new(p)),
            None => Art::Missing,
        };
        if let Some(l) = LOADER.lock().unwrap().as_mut() {
            l.cache.insert(key, art);
        }
        if let Some(f) = ON_READY.get() {
            f();
        }
    }
}
