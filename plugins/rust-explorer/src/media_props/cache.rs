//! Bounded thread-safe metadata cache and 2-worker async COM pool for Details-view extra columns.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{Condvar, Mutex, OnceLock},
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};

use super::{MediaMeta, is_media_file, read_media_meta};

type CacheKey = (String, u64, u64); // (norm_path, size, mtime)

const MAX_CACHE: usize = 4096;

struct MetaCache {
    map: HashMap<CacheKey, MediaMeta>,
    order: VecDeque<CacheKey>,
    created_map: HashMap<String, u64>,
}

impl MetaCache {
    fn new() -> Self {
        Self { map: HashMap::new(), order: VecDeque::new(), created_map: HashMap::new() }
    }

    fn insert(&mut self, key: CacheKey, meta: MediaMeta) {
        if let Some(c) = meta.created {
            self.created_map.insert(key.0.clone(), c);
        }
        if !self.map.contains_key(&key) {
            if self.order.len() >= MAX_CACHE
                && let Some(old) = self.order.pop_front() { self.map.remove(&old); }
            self.order.push_back(key.clone());
        }
        self.map.insert(key, meta);
    }
}

static CACHE: OnceLock<Mutex<MetaCache>> = OnceLock::new();

fn cache() -> &'static Mutex<MetaCache> {
    CACHE.get_or_init(|| Mutex::new(MetaCache::new()))
}

fn norm(path: &Path) -> String {
    path.to_string_lossy().trim_end_matches(['\\', '/']).to_lowercase()
}

/// Records file creation time observed cheaply during directory listing (`read_sorted`).
pub(crate) fn note_created(path: &Path, created: u64) {
    if created == 0 { return; }
    let mut c = cache().lock().unwrap_or_else(|e| e.into_inner());
    if c.created_map.len() > 32_768 { c.created_map.clear(); }
    c.created_map.insert(norm(path), created);
}

/// Fast non-blocking lookup of creation time from cache (or reads `fs::metadata` if `allow_stat`).
pub(crate) fn created_of(path: &Path, allow_stat: bool) -> u64 {
    let key = norm(path);
    if let Some(&t) = cache().lock().unwrap_or_else(|e| e.into_inner()).created_map.get(&key) {
        return t;
    }
    if !allow_stat { return 0; }
    let t = std::fs::metadata(path).map_or(0, |m| m.creation_time());
    if t > 0 {
        cache().lock().unwrap_or_else(|e| e.into_inner()).created_map.insert(key, t);
    }
    t
}

/// Non-blocking cache lookup for `path` at `(size, time)`.
pub(crate) fn get_cached(path: &Path, size: u64, time: u64) -> Option<MediaMeta> {
    let key = (norm(path), size, time);
    cache().lock().unwrap_or_else(|e| e.into_inner()).map.get(&key).cloned()
}

/// Blocking cache-or-read helper for background workers (e.g. Details pane preview worker).
pub(crate) fn get_or_read(path: &Path, size: u64, time: u64) -> MediaMeta {
    if let Some(hit) = get_cached(path, size, time) { return hit; }
    let meta = read_media_meta(path);
    let key = (norm(path), size, time);
    cache().lock().unwrap_or_else(|e| e.into_inner()).insert(key, meta.clone());
    meta
}

struct MetaAsk {
    era: u32,
    hwnd: isize,
    row: usize,
    path: PathBuf,
    size: u64,
    time: u64,
}

struct MetaQueue {
    asks: VecDeque<MetaAsk>,
    in_flight: HashSet<CacheKey>,
    last_era: u32,
}

struct WorkerState {
    q: Mutex<MetaQueue>,
    cv: Condvar,
}

struct ReadyInbox {
    rows: Vec<(u32, usize)>,
    wake_posted: bool,
}

static WORKER: OnceLock<WorkerState> = OnceLock::new();
static READY: Mutex<ReadyInbox> = Mutex::new(ReadyInbox { rows: Vec::new(), wake_posted: false });

fn start_workers() -> &'static WorkerState {
    WORKER.get_or_init(|| WorkerState {
        q: Mutex::new(MetaQueue { asks: VecDeque::new(), in_flight: HashSet::new(), last_era: 0 }),
        cv: Condvar::new(),
    })
}

fn ensure_threads_running() {
    static SPAWNED: OnceLock<()> = OnceLock::new();
    SPAWNED.get_or_init(|| {
        let ws = start_workers();
        for _ in 0..2 {
            std::thread::spawn(move || unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                loop {
                    let ask = {
                        let mut g = ws.q.lock().unwrap_or_else(|e| e.into_inner());
                        loop {
                            let cur = crate::wm::LISTING.current();
                            if g.last_era != cur {
                                g.asks.retain(|a| a.era == cur);
                                g.in_flight.clear();
                                g.last_era = cur;
                            }
                            if let Some(a) = g.asks.pop_front() { break a; }
                            g = ws.cv.wait(g).unwrap_or_else(|e| e.into_inner());
                        }
                    };
                    if !crate::wm::LISTING.is_live(ask.era) { continue; }
                    let _meta = get_or_read(&ask.path, ask.size, ask.time);
                    let key = (norm(&ask.path), ask.size, ask.time);
                    ws.q.lock().unwrap_or_else(|e| e.into_inner()).in_flight.remove(&key);
                    if crate::wm::LISTING.is_live(ask.era) && ask.hwnd != 0 {
                        let post = {
                            let mut r = READY.lock().unwrap_or_else(|e| e.into_inner());
                            r.rows.push((ask.era, ask.row));
                            if !r.wake_posted { r.wake_posted = true; true } else { false }
                        };
                        if post {
                            windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(
                                ask.hwnd as _,
                                crate::wm::WM_MEDIA_META,
                                0,
                                0,
                            );
                        }
                    }
                }
            });
        }
    });
}

const MAX_QUEUE: usize = 256;

impl MetaQueue {
    fn enqueue(&mut self, era: u32, ask: MetaAsk) -> bool {
        if self.last_era != era {
            self.asks.retain(|a| a.era == era);
            self.in_flight.clear();
            self.last_era = era;
        }
        let key = (norm(&ask.path), ask.size, ask.time);
        if !self.in_flight.insert(key) { return false; }
        if self.asks.len() >= MAX_QUEUE
            && let Some(evicted) = self.asks.pop_front() {
            self.in_flight.remove(&(norm(&evicted.path), evicted.size, evicted.time));
        }
        self.asks.push_back(ask);
        true
    }
}

/// Queues async `IPropertyStore` loading for a visible Details row if not already cached or in flight.
pub(crate) fn request_async(hwnd: isize, row: usize, path: PathBuf, size: u64, time: u64) {
    if hwnd == 0 || !is_media_file(&path) { return; }
    let key = (norm(&path), size, time);
    if cache().lock().unwrap_or_else(|e| e.into_inner()).map.contains_key(&key) { return; }
    ensure_threads_running();
    let ws = start_workers();
    let era = crate::wm::LISTING.current();
    let mut g = ws.q.lock().unwrap_or_else(|e| e.into_inner());
    if g.enqueue(era, MetaAsk { era, hwnd, row, path, size, time }) {
        ws.cv.notify_one();
    }
}

/// Drains finished row indices on `WM_MEDIA_META` and repaints the affected Details rows.
pub(crate) unsafe fn drain(h: windows_sys::Win32::Foundation::HWND) {
    let rows = {
        let mut r = READY.lock().unwrap_or_else(|e| e.into_inner());
        r.wake_posted = false;
        std::mem::take(&mut r.rows)
    };
    if rows.is_empty() { return; }
    let era = crate::wm::LISTING.current();
    let list = crate::ST.with_borrow(|st| st.list);
    if list.is_null() { return; }
    let mut any = false;
    for (e, row) in rows {
        if e != era { continue; }
        any = true;
        crate::put(list, crate::LVM_REDRAWITEMS, row, row as isize);
    }
    if any {
        crate::details::refresh();
        let _ = h;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_eviction_releases_in_flight_key_for_requeue() {
        let mut q = MetaQueue { asks: VecDeque::new(), in_flight: HashSet::new(), last_era: 1 };
        let mk = |i: usize| MetaAsk {
            era: 1,
            hwnd: 1,
            row: i,
            path: PathBuf::from(format!(r"C:\media\clip_{i}.mp4")),
            size: 100,
            time: 10,
        };
        for i in 0..=MAX_QUEUE {
            assert!(q.enqueue(1, mk(i)));
        }
        assert_eq!(q.asks.len(), MAX_QUEUE);
        assert_eq!(q.in_flight.len(), MAX_QUEUE);
        // Item 0 was evicted when item MAX_QUEUE arrived, so it must be accepted again instead of staying stuck in_flight.
        assert!(q.enqueue(1, mk(0)));
        assert!(!q.enqueue(1, mk(0)), "active queued item must remain deduplicated");
    }
}
