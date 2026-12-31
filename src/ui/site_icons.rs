//! Website icon cache and worker for user-added AI links.
//!
//! Network and WIC decoding happen on one background thread. The UI thread
//! uploads the decoded pixels, stores the bitmap in its own cache and asks for
//! a redraw. Built-in brand marks and local app icons are untouched.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::time::Instant;

use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant, WICBitmapPaletteTypeMedianCut,
    WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};

use crate::ai::favicon::{self, SiteOrigin, WinHttpFetcher};
use crate::events::{AppEvent, EventSender};
use crate::log;
use crate::render::device::RenderDevice;
use crate::render::image::upload_pbgra;

const PX: u32 = 64;
const MAX_SOURCE_SIDE: u32 = 1024;

static ENABLED: AtomicBool = AtomicBool::new(false);
static EPOCH: AtomicU64 = AtomicU64::new(0);
static SESSION: AtomicU64 = AtomicU64::new(0);

struct Job {
    origin: SiteOrigin,
    epoch: u64,
    session: u64,
}

enum Cached {
    Loading,
    Failed(Instant),
    Ready(ID2D1Bitmap1),
}

struct Entry {
    value: Cached,
    bytes: usize,
    used: u64,
}

struct Cache {
    epoch: u64,
    icons: HashMap<String, Entry>,
    clock: u64,
}

impl Cache {
    fn next_use(&mut self) -> u64 {
        self.clock = self.clock.wrapping_add(1);
        if self.clock == 0 {
            self.clock = 1;
        }
        self.clock
    }

    fn insert(&mut self, key: String, value: Cached, bytes: usize) {
        let used = self.next_use();
        self.icons.insert(key, Entry { value, bytes, used });
        self.evict();
    }

    fn evict(&mut self) {
        let mut total: usize = self.icons.values().map(|entry| entry.bytes).sum();
        while self.icons.len() > favicon::MAX_CACHE_FILES || total > favicon::MAX_CACHE_BYTES as usize {
            let victim = self
                .icons
                .iter()
                .filter(|(_, entry)| !matches!(entry.value, Cached::Loading))
                .min_by_key(|(_, entry)| entry.used)
                .or_else(|| self.icons.iter().min_by_key(|(_, entry)| entry.used))
                .map(|(key, _)| key.clone());
            let Some(key) = victim else { break };
            if let Some(removed) = self.icons.remove(&key) {
                total = total.saturating_sub(removed.bytes);
            }
        }
    }
}

thread_local! {
    static CACHE: RefCell<Cache> = RefCell::new(Cache { epoch: EPOCH.load(Ordering::SeqCst), icons: HashMap::new(), clock: 0 });
    static ASK: RefCell<Option<Sender<Job>>> = const { RefCell::new(None) };
}

fn sync_epoch(cache: &mut Cache) {
    let epoch = EPOCH.load(Ordering::SeqCst);
    if cache.epoch != epoch {
        cache.icons.clear();
        cache.clock = 0;
        cache.epoch = epoch;
    }
}

/// The setting controls new requests. Existing in-memory pictures can still
/// be shown after the switch is turned off.
pub fn set_enabled(enabled: bool) {
    if !enabled {
        SESSION.fetch_add(1, Ordering::SeqCst);
    }
    ENABLED.store(enabled, Ordering::SeqCst);
}

#[cfg(test)]
pub fn requests_enabled() -> bool {
    ENABLED.load(Ordering::SeqCst)
}

fn job_is_current(job: &Job, enabled: bool, session: u64, epoch: u64) -> bool {
    enabled && session == job.session && epoch == job.epoch
}

/// A decoded website picture if ready. The first request is sent only when
/// the setting is on; failed lookups wait before being tried again.
pub fn get(origin: &SiteOrigin, enabled: bool) -> Option<ID2D1Bitmap1> {
    let key = origin.key();
    CACHE.with_borrow_mut(|cache| {
        sync_epoch(cache);
        let now = Instant::now();
        let used = cache.next_use();
        if let Some(entry) = cache.icons.get_mut(&key) {
            entry.used = used;
            match &mut entry.value {
                Cached::Ready(bitmap) => return Some(bitmap.clone()),
                Cached::Loading => return None,
                Cached::Failed(at) if !enabled || !favicon::should_retry(now, Some(*at)) => return None,
                Cached::Failed(_) => {
                    entry.value = Cached::Loading;
                    entry.bytes = 0;
                }
            }
        } else {
            if !enabled {
                return None;
            }
            cache.insert(key.clone(), Cached::Loading, 0);
        }
        let job = Job {
            origin: origin.clone(),
            epoch: EPOCH.load(Ordering::SeqCst),
            session: SESSION.load(Ordering::SeqCst),
        };
        let sent = ASK.with_borrow(|ask| ask.as_ref().is_some_and(|ask| ask.send(job).is_ok()));
        if !sent {
            cache.icons.remove(&key);
        }
        None
    })
}

/// Starts the single website icon worker, once.
pub fn start(tx: EventSender) {
    if ASK.with_borrow(Option::is_some) {
        return;
    }
    let (ask, asked) = channel::<Job>();
    let spawned = std::thread::Builder::new().name("site-icons".into()).spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        while let Ok(job) = asked.recv() {
            let mut current = || {
                job_is_current(
                    &job,
                    ENABLED.load(Ordering::SeqCst),
                    SESSION.load(Ordering::SeqCst),
                    EPOCH.load(Ordering::SeqCst),
                )
            };
            if !current() {
                tx.send(AppEvent::SiteIconUnavailable { origin: job.origin.key(), epoch: job.epoch, retry: true });
                continue;
            }
            let mut decoded = favicon::read_cache(&job.origin).and_then(|bytes| decode_favicon(&bytes));
            if decoded.is_none() {
                if !current() {
                    tx.send(AppEvent::SiteIconUnavailable { origin: job.origin.key(), epoch: job.epoch, retry: true });
                    continue;
                }
                if favicon::cache_path(&job.origin).exists() {
                    let _ = std::fs::remove_file(favicon::cache_path(&job.origin));
                }
                decoded = WinHttpFetcher::new().and_then(|mut fetcher| {
                    let fetched = favicon::fetch_site_icon(&job.origin, &mut fetcher, &mut current, decode_favicon)?;
                    if !current() {
                        return None;
                    }
                    if !favicon::write_cache_if(&job.origin, &fetched.bytes, current) {
                        return None;
                    }
                    Some(fetched.value)
                });
            }
            match decoded {
                Some((w, h, pixels)) if current() => {
                    tx.send(AppEvent::SiteIcon {
                        origin: job.origin.key(),
                        epoch: job.epoch,
                        size: (w, h),
                        pixels,
                    });
                }
                _ => {
                    tx.send(AppEvent::SiteIconUnavailable {
                        origin: job.origin.key(),
                        epoch: job.epoch,
                        retry: !current(),
                    });
                }
            }
        }
    });
    match spawned {
        Ok(_) => ASK.with_borrow_mut(|slot| *slot = Some(ask)),
        Err(e) => log::debug(&format!("site icon thread failed: {e}")),
    }
}

/// Uploads a decoded icon on the UI thread and remembers it in memory.
pub fn add(dev: &RenderDevice, origin: String, epoch: u64, size: (u32, u32), pixels: &[u8]) {
    if epoch != EPOCH.load(Ordering::SeqCst) {
        return;
    }
    let result = upload_pbgra(dev, size.0, size.1, pixels);
    CACHE.with_borrow_mut(|cache| {
        sync_epoch(cache);
        if epoch != cache.epoch {
            return;
        }
        match result {
            Ok(bitmap) => {
                cache.insert(origin, Cached::Ready(bitmap), pixels.len());
            }
            Err(e) => {
                log::debug(&format!("site icon failed: {e}"));
                cache.insert(origin, Cached::Failed(Instant::now()), 0);
            }
        }
    });
}

pub fn unavailable(origin: String, epoch: u64, retry: bool) {
    CACHE.with_borrow_mut(|cache| {
        sync_epoch(cache);
        if epoch == cache.epoch && matches!(cache.icons.get(&origin), Some(entry) if matches!(entry.value, Cached::Loading)) {
            if retry {
                cache.icons.remove(&origin);
            } else {
                let used = cache.next_use();
                cache.icons.insert(
                    origin,
                    Entry {
                        value: Cached::Failed(Instant::now()),
                        bytes: 0,
                        used,
                    },
                );
            }
        }
    });
}

/// Clears both the on-disk cache and the in-memory pictures. An in-flight
/// answer from before the clear is discarded by the epoch check.
pub fn clear_cache() {
    EPOCH.fetch_add(1, Ordering::SeqCst);
    let _ = favicon::clear_cache();
    CACHE.with_borrow_mut(|cache| sync_epoch(cache));
}

/// Decodes PNG, ICO or another WIC-supported image on a background thread.
/// Dimensions are checked before scaling or allocating the output.
pub fn decode_favicon(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    if bytes.is_empty() || bytes.len() > favicon::MAX_ICON_BYTES {
        return None;
    }
    unsafe {
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let stream = wic.CreateStream().ok()?;
        stream.InitializeFromMemory(bytes).ok()?;
        let decoder = wic.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand).ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let (mut w, mut h) = (0u32, 0u32);
        frame.GetSize(&mut w, &mut h).ok()?;
        if w == 0 || h == 0 || w > MAX_SOURCE_SIDE || h > MAX_SOURCE_SIDE {
            return None;
        }
        let scale = (PX as f32 / w.max(h) as f32).min(1.0);
        let (tw, th) = (((w as f32 * scale) as u32).max(1), ((h as f32 * scale) as u32).max(1));
        let scaler = wic.CreateBitmapScaler().ok()?;
        scaler.Initialize(&frame, tw, th, WICBitmapInterpolationModeFant).ok()?;
        let conv = wic.CreateFormatConverter().ok()?;
        conv.Initialize(
            &scaler,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeMedianCut,
        )
        .ok()?;
        let stride = tw * 4;
        let mut px = vec![0u8; (stride * th) as usize];
        conv.CopyPixels(std::ptr::null(), stride, &mut px).ok()?;
        Some((tw, th, px))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_and_oversized_bytes_are_rejected_before_decoding() {
        assert!(decode_favicon(&[]).is_none());
        assert!(decode_favicon(b"not an image").is_none());
        assert!(decode_favicon(&vec![0u8; favicon::MAX_ICON_BYTES + 1]).is_none());
    }

    #[test]
    fn a_closed_setting_does_not_queue_an_unknown_site() {
        let origin = SiteOrigin::parse("https://closed.example/").unwrap();
        assert!(get(&origin, false).is_none());
    }

    #[test]
    fn a_cancelled_lookup_can_retry_but_a_real_failure_waits() {
        let origin = SiteOrigin::parse("https://retry.example/").unwrap();
        let key = origin.key();
        let epoch = EPOCH.load(Ordering::SeqCst);
        CACHE.with_borrow_mut(|cache| {
            cache.insert(key.clone(), Cached::Loading, 0);
        });
        unavailable(key.clone(), epoch, true);
        CACHE.with_borrow(|cache| assert!(!cache.icons.contains_key(&key)));

        CACHE.with_borrow_mut(|cache| {
            cache.insert(key.clone(), Cached::Loading, 0);
        });
        unavailable(key.clone(), epoch, false);
        CACHE.with_borrow(|cache| assert!(matches!(cache.icons.get(&key), Some(Entry { value: Cached::Failed(_), .. }))));
    }

    #[test]
    fn a_missing_worker_does_not_start_the_failure_cooldown() {
        let origin = SiteOrigin::parse("https://no-worker.example/").unwrap();
        assert!(get(&origin, true).is_none());
        CACHE.with_borrow(|cache| assert!(!cache.icons.contains_key(&origin.key())));
    }

    #[test]
    fn closing_the_page_invalidates_requests_from_the_previous_session() {
        let job = Job {
            origin: SiteOrigin::parse("https://closed-page.example/").unwrap(),
            epoch: 4,
            session: 7,
        };
        assert!(job_is_current(&job, true, 7, 4));
        assert!(!job_is_current(&job, false, 7, 4));
        assert!(!job_is_current(&job, true, 8, 4));
        assert!(!job_is_current(&job, true, 7, 5));
    }

    #[test]
    fn memory_cache_evicts_the_least_recently_used_entry() {
        let mut cache = Cache { epoch: 0, icons: HashMap::new(), clock: 0 };
        for i in 0..favicon::MAX_CACHE_FILES {
            cache.insert(format!("site-{i}"), Cached::Failed(Instant::now()), 0);
        }
        let kept = "site-0".to_string();
        cache.icons.get_mut(&kept).unwrap().used = cache.next_use();
        cache.insert("new-site".into(), Cached::Failed(Instant::now()), 0);
        assert_eq!(cache.icons.len(), favicon::MAX_CACHE_FILES);
        assert!(cache.icons.contains_key("site-0"));
        assert!(!cache.icons.contains_key("site-1"));
        assert!(cache.icons.contains_key("new-site"));
    }

    #[test]
    fn memory_cache_evicts_entries_to_stay_within_the_byte_budget() {
        let mut cache = Cache { epoch: 0, icons: HashMap::new(), clock: 0 };
        cache.insert("old".into(), Cached::Failed(Instant::now()), favicon::MAX_CACHE_BYTES as usize);
        cache.insert("new".into(), Cached::Failed(Instant::now()), 1024);
        assert!(!cache.icons.contains_key("old"));
        assert!(cache.icons.contains_key("new"));
        assert!(cache.icons.values().map(|entry| entry.bytes).sum::<usize>() <= favicon::MAX_CACHE_BYTES as usize);
    }
}
