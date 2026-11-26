//! The thumbnail request processor: pool I/O, CPU decode, pool persist.
//!
//! ## States
//!
//! One request moves through three stages:
//!
//! - `Decode` owns a request until a work-pool worker has settled it, either
//!   from the failure sentinel, the cache, or by handing the bytes to the CPU
//!   pool. A settle that needs a decode therefore leaves the worker early.
//! - `Gated` is a CPU task that holds one decode permit and owns the bytes.
//! - `Persist` is a settled decode's disk write, queued back on the pool at
//!   `Backlog`.
//!
//! ## Events
//!
//! - `new` spawns the workers around the processor closure.
//! - `enqueue` pushes one request with its rank and cool-off delay.
//! - `clear` drops queued requests but keeps the workers alive.
//! - `shutdown` stops the queue and joins the workers.
//!
//! ## Invariants
//!
//! - A `Visible` request outranks every `Backlog` request.
//! - Requests of the same rank keep their enqueue order.
//! - The cache mutex is never held across a decode, a spawn, or a disk write.
//! - A worker that reads a cache hit still checks the failure sentinel first.
//! - Every read is capped at the request's source cap.
//! - The pool sleeps out the cool-off; the processor never sleeps.
//! - Only a cache miss takes a decode permit, and the permit is released once
//!   the decode settles.
//! - A cache hit or a failure stays on the work-pool thread.
//! - A failed decode writes no disk entry.

use super::cache::ThumbnailCache;
use super::{
    CacheMode, ThumbnailBox, ThumbnailKey, ThumbnailKind, ThumbnailPixels, ThumbnailSlot, decode, modified_from, video,
};
use crate::sys;
use crate::work::cpu::CpuPool;
use crate::work::gate::Gate;
use crate::work::{Priority, WorkPool};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

/// How soon a request should run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ThumbnailPriority {
    /// Behind every visible index.
    Backlog,
    /// One visible index; lower indices run first.
    Visible(u32),
}

impl ThumbnailPriority {
    fn work_priority(self) -> Priority {
        match self {
            Self::Backlog => Priority::Backlog,
            Self::Visible(index) => Priority::Visible(index),
        }
    }
}

/// One queued request.
#[derive(Clone, Debug)]
pub struct ThumbnailRequest {
    /// The slot owner's token.
    pub token: u64,
    /// The owning slot.
    pub slot: ThumbnailSlot,
    /// The source path.
    pub path: PathBuf,
    /// The source kind.
    pub kind: ThumbnailKind,
    /// The key planned from the listed stats.
    pub planned_key: ThumbnailKey,
    /// The output box.
    pub box_pixels: ThumbnailBox,
    /// The rank the pool stores with the job.
    pub priority: ThumbnailPriority,
    /// The cool-off the pool stores with the job.
    pub delay: Duration,
    /// The eligible source cap in bytes.
    pub cap_bytes: u64,
}

/// One job for the thumbnail pool.
#[derive(Debug)]
pub enum ThumbJob {
    /// The I/O stage: stat, cache, read, then hand the bytes to the CPU pool.
    Decode(ThumbnailRequest),
    /// The persist stage: write one decoded raster to the disk tier.
    Persist {
        /// The final key the raster was decoded under.
        key: ThumbnailKey,
        /// The decoded pixels.
        pixels: Arc<ThumbnailPixels>,
    },
}

/// One settled outcome.
#[derive(Clone, Debug)]
pub enum ThumbnailOutcome {
    /// The pixels decoded.
    Ready {
        /// The final key the cache holds.
        key: ThumbnailKey,
        /// The decoded pixels.
        pixels: Arc<ThumbnailPixels>,
    },
    /// The source failed.
    Failed {
        /// The final key the sentinel holds.
        key: ThumbnailKey,
    },
}

/// One result delivered to the runtime.
#[derive(Clone, Debug)]
pub struct ThumbnailResult {
    /// The slot owner's token.
    pub token: u64,
    /// The owning slot.
    pub slot: ThumbnailSlot,
    /// The source path.
    pub path: PathBuf,
    /// The key planned at enqueue time.
    pub planned_key: ThumbnailKey,
    /// The output box the request named.
    pub box_pixels: ThumbnailBox,
    /// The outcome.
    pub outcome: ThumbnailOutcome,
}

/// A result sink. It runs on a worker or CPU thread.
pub type ThumbnailSink = Arc<dyn Fn(ThumbnailResult) + Send + Sync>;

/// Spawn a thumbnail pool with `workers` threads and the shared CPU stage.
#[must_use]
#[allow(clippy::too_many_arguments, reason = "one pool bound plus each injected stage dependency")]
pub fn new(
    workers: usize,
    cache: &Arc<Mutex<ThumbnailCache>>,
    ffmpeg: Option<PathBuf>,
    cpu: &Arc<CpuPool>,
    gate: &Arc<Gate>,
    sink: &ThumbnailSink,
) -> Arc<WorkPool<ThumbJob>> {
    let cache = Arc::clone(cache);
    let sink = Arc::clone(sink);
    let cpu = Arc::clone(cpu);
    let gate = Arc::clone(gate);
    Arc::new_cyclic(move |weak| {
        let weak = Weak::clone(weak);
        let processor: Arc<dyn Fn(ThumbJob) + Send + Sync> = Arc::new(move |job| {
            process(job, &cache, ffmpeg.as_deref(), &cpu, &gate, &sink, &weak);
        });
        WorkPool::new(workers, processor)
    })
}

/// Submit one request to `pool` under its rank and cool-off.
pub fn enqueue(pool: &WorkPool<ThumbJob>, request: ThumbnailRequest) {
    let priority = request.priority.work_priority();
    let delay = request.delay;
    pool.enqueue(ThumbJob::Decode(request), priority, delay);
}

fn process(
    job: ThumbJob,
    cache: &Arc<Mutex<ThumbnailCache>>,
    ffmpeg: Option<&Path>,
    cpu: &Arc<CpuPool>,
    gate: &Arc<Gate>,
    sink: &ThumbnailSink,
    pool: &Weak<WorkPool<ThumbJob>>,
) {
    match job {
        ThumbJob::Decode(request) => process_decode(request, cache, ffmpeg, cpu, gate, sink, pool),
        ThumbJob::Persist { key, pixels } => persist(&key, &pixels, cache),
    }
}

/// Stage C: write one raster to the disk tier.
fn persist(key: &ThumbnailKey, pixels: &ThumbnailPixels, cache: &Arc<Mutex<ThumbnailCache>>) {
    let (disk, mode) = cache.lock().map_or((None, CacheMode::Off), |cache| (cache.disk().cloned(), cache.mode()));
    if mode == CacheMode::Disk
        && let Some(disk) = disk.as_ref()
    {
        let _ = disk.write(key, pixels);
    }
}

#[allow(clippy::too_many_arguments, reason = "each stage dependency is injected, not global")]
fn process_decode(
    request: ThumbnailRequest,
    cache: &Arc<Mutex<ThumbnailCache>>,
    ffmpeg: Option<&Path>,
    cpu: &Arc<CpuPool>,
    gate: &Arc<Gate>,
    sink: &ThumbnailSink,
    pool: &Weak<WorkPool<ThumbJob>>,
) {
    let Ok(metadata) = sys::stat::stat(&request.path) else {
        settle_failed(&request, request.planned_key.clone(), cache, sink);
        return;
    };
    let Ok(size) = u64::try_from(metadata.st_size) else {
        settle_failed(&request, request.planned_key.clone(), cache, sink);
        return;
    };
    if size == 0 || size > request.cap_bytes {
        settle_failed(&request, request.planned_key.clone(), cache, sink);
        return;
    }
    let key = ThumbnailKey::new(
        request.path.clone(),
        modified_from(sys::stat::modified_time(&metadata)),
        size,
        request.box_pixels,
        request.kind,
    );

    let (disk, mode) = cache.lock().map_or((None, CacheMode::Off), |cache| (cache.disk().cloned(), cache.mode()));
    {
        let Ok(mut held) = cache.lock() else {
            return;
        };
        if held.is_failed(&key) {
            drop(held);
            settle_failed(&request, key, cache, sink);
            return;
        }
        if let Some(pixels) = held.get(&key) {
            drop(held);
            settle_ready(&request, key, pixels, sink);
            return;
        }
    }
    if mode == CacheMode::Disk
        && let Some(disk) = disk.as_ref()
        && let Ok(Some(pixels)) = disk.read(&key)
    {
        let pixels = Arc::new(pixels);
        if let Ok(mut cache) = cache.lock() {
            cache.insert(key.clone(), Arc::clone(&pixels));
        }
        settle_ready(&request, key, pixels, sink);
        return;
    }

    // Video extraction is I/O, so it stays on this worker. Only the frame
    // decode below reaches the CPU pool.
    let bytes = match request.kind {
        ThumbnailKind::Image => read_source(&request.path, request.cap_bytes),
        ThumbnailKind::Video => ffmpeg.and_then(|ffmpeg| {
            video::extract(ffmpeg, &request.path, request.box_pixels, video::VIDEO_DEADLINE)
                .map_err(|error| error.reason().to_owned())
                .ok()
        }),
    };
    let Some(bytes) = bytes else {
        settle_failed(&request, key, cache, sink);
        return;
    };
    let sink = Arc::clone(sink);
    let cache = Arc::clone(cache);
    let gate = Arc::clone(gate);
    let pool = Weak::clone(pool);
    let permit = gate.acquire();
    cpu.spawn(move || {
        let _permit = permit;
        match decode::decode(&bytes, request.box_pixels).map_err(|error| error.reason().to_owned()) {
            Ok(pixels) => {
                let pixels = Arc::new(pixels);
                if let Ok(mut cache) = cache.lock() {
                    cache.insert(key.clone(), Arc::clone(&pixels));
                }
                settle_ready(&request, key.clone(), Arc::clone(&pixels), &sink);
                if mode == CacheMode::Disk
                    && let Some(pool) = pool.upgrade()
                {
                    pool.enqueue(ThumbJob::Persist { key, pixels }, Priority::Backlog, Duration::ZERO);
                }
            }
            Err(_) => settle_failed(&request, key, &cache, &sink),
        }
    });
}

/// Settle one ready outcome.
fn settle_ready(request: &ThumbnailRequest, key: ThumbnailKey, pixels: Arc<ThumbnailPixels>, sink: &ThumbnailSink) {
    (sink)(ThumbnailResult {
        token: request.token,
        slot: request.slot,
        path: request.path.clone(),
        planned_key: request.planned_key.clone(),
        box_pixels: request.box_pixels,
        outcome: ThumbnailOutcome::Ready { key, pixels },
    });
}

/// Mark one key failed and settle it.
fn settle_failed(
    request: &ThumbnailRequest,
    key: ThumbnailKey,
    cache: &Arc<Mutex<ThumbnailCache>>,
    sink: &ThumbnailSink,
) {
    if let Ok(mut cache) = cache.lock() {
        cache.mark_failed(key.clone());
    }
    (sink)(ThumbnailResult {
        token: request.token,
        slot: request.slot,
        path: request.path.clone(),
        planned_key: request.planned_key.clone(),
        box_pixels: request.box_pixels,
        outcome: ThumbnailOutcome::Failed { key },
    });
}

/// Read one source whole, refusing a file over `cap_bytes`.
fn read_source(path: &Path, cap_bytes: u64) -> Option<Vec<u8>> {
    let cap = usize::try_from(cap_bytes).unwrap_or(usize::MAX);
    let fd = sys::file::open_read(path).ok()?;
    let read = sys::file::read_capped(&fd, cap).ok()?;
    if read.truncated { None } else { Some(read.bytes) }
}

/// A channel-backed sink for tests and callers that poll.
#[must_use]
pub fn channel_sink() -> (ThumbnailSink, std::sync::mpsc::Receiver<ThumbnailResult>) {
    let (sender, receiver) = std::sync::mpsc::channel();
    let sender = Arc::new(Mutex::new(sender));
    let sink_sender = Arc::clone(&sender);
    let sink: ThumbnailSink = Arc::new(move |result| {
        if let Ok(sender) = sink_sender.lock() {
            let _ = sender.send(result);
        }
    });
    (sink, receiver)
}

/// A send wrapper kept for the `Sender` import.
#[allow(dead_code, reason = "the alias documents the sender type used by the channel sink")]
type SharedSender = Sender<ThumbnailResult>;

#[cfg(test)]
mod tests {
    use super::{ThumbnailOutcome, ThumbnailPriority, ThumbnailRequest, channel_sink, enqueue, modified_from};
    use crate::browser::ViewMode;
    use crate::thumbs::cache::{DISK_BUDGET, DiskTier, ThumbnailCache};
    use crate::thumbs::{CacheMode, ThumbnailBox, ThumbnailKey, ThumbnailKind, ThumbnailSlot};
    use crate::work::cpu::CpuPool;
    use crate::work::gate::Gate;
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    fn temp_root(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("tfm-thumb-pool-{}-{name}", std::process::id()))
    }

    /// A square RGBA PNG fixture.
    fn png(side: u32) -> Vec<u8> {
        use image::ImageEncoder;
        let mut bytes = Vec::new();
        let encoder = image::codecs::png::PngEncoder::new(&mut bytes);
        let pixels = vec![180_u8; usize::try_from(side.saturating_mul(side).saturating_mul(4)).expect("small")];
        encoder.write_image(&pixels, side, side, image::ExtendedColorType::Rgba8).expect("the fixture encodes");
        bytes
    }

    fn request(path: &Path, token: u64) -> ThumbnailRequest {
        let metadata = std::fs::metadata(path).expect("the fixture stats");
        let box_pixels = ThumbnailBox::from_cells(4, 2, 8, 16);
        let key = ThumbnailKey::new(
            path.to_owned(),
            modified_from(metadata.modified().ok()),
            metadata.len(),
            box_pixels,
            ThumbnailKind::Image,
        );
        ThumbnailRequest {
            token,
            slot: ThumbnailSlot { view: ViewMode::List, index: 0 },
            path: path.to_owned(),
            kind: ThumbnailKind::Image,
            planned_key: key,
            box_pixels,
            priority: ThumbnailPriority::Visible(0),
            delay: Duration::ZERO,
            cap_bytes: 25 * 1024 * 1024,
        }
    }

    fn wait_for(condition: impl Fn() -> bool) -> bool {
        for _ in 0..1000 {
            if condition() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        false
    }

    #[test]
    fn a_decode_settles_ready_and_writes_the_disk_entry() {
        let root = temp_root("ready");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("the fixture dir");
        let path = root.join("a.png");
        std::fs::write(&path, png(40)).expect("the fixture writes");
        let cache_root = root.join("cache");
        let tier = DiskTier::open(cache_root.clone(), DISK_BUDGET).expect("the cache tier opens");
        let mut cache = ThumbnailCache::new(1 << 20, 8, Some(tier));
        cache.set_mode(CacheMode::Disk);
        let cache = Arc::new(Mutex::new(cache));
        let (sink, receiver) = channel_sink();
        let cpu = Arc::new(CpuPool::new(1));
        let gate = Arc::new(Gate::new(1));
        let pool = super::new(1, &cache, None, &cpu, &gate, &sink);
        let request = request(&path, 1);
        let key = request.planned_key.clone();

        enqueue(&pool, request);
        let result = receiver.recv_timeout(Duration::from_secs(10)).expect("the decode settles");
        assert!(matches!(result.outcome, ThumbnailOutcome::Ready { .. }));
        let disk_path = cache_root.join(DiskTier::file_name(&key));
        assert!(wait_for(|| disk_path.exists()), "the persist stage writes the disk entry");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_failed_decode_settles_failed_without_a_disk_entry() {
        let root = temp_root("failed");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("the fixture dir");
        let path = root.join("broken.png");
        std::fs::write(&path, b"not an image").expect("the fixture writes");
        let cache_root = root.join("cache");
        let tier = DiskTier::open(cache_root.clone(), DISK_BUDGET).expect("the cache tier opens");
        let mut cache = ThumbnailCache::new(1 << 20, 8, Some(tier));
        cache.set_mode(CacheMode::Disk);
        let cache = Arc::new(Mutex::new(cache));
        let (sink, receiver) = channel_sink();
        let cpu = Arc::new(CpuPool::new(1));
        let gate = Arc::new(Gate::new(1));
        let pool = super::new(1, &cache, None, &cpu, &gate, &sink);

        enqueue(&pool, request(&path, 1));
        let result = receiver.recv_timeout(Duration::from_secs(10)).expect("the decode settles");
        assert!(matches!(result.outcome, ThumbnailOutcome::Failed { .. }));
        assert_eq!(std::fs::read_dir(&cache_root).expect("the cache lists").flatten().count(), 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_failed_decode_releases_its_permit() {
        let root = temp_root("failure-release");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("the fixture dir");
        let first = root.join("a.png");
        let second = root.join("b.png");
        std::fs::write(&first, b"not an image").expect("the first fixture writes");
        std::fs::write(&second, b"not an image either").expect("the second fixture writes");
        let cache = Arc::new(Mutex::new(ThumbnailCache::new(1 << 20, 8, None)));
        let cpu = Arc::new(CpuPool::new(1));
        let gate = Arc::new(Gate::new(1));
        let (sink, receiver) = channel_sink();
        let pool = super::new(1, &cache, None, &cpu, &gate, &sink);

        enqueue(&pool, request(&first, 1));
        enqueue(&pool, request(&second, 2));
        for _ in 0..2 {
            let result = receiver.recv_timeout(Duration::from_secs(10)).expect("both failures settle");
            assert!(matches!(result.outcome, ThumbnailOutcome::Failed { .. }));
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_exhausted_gate_holds_the_next_decode_until_a_release() {
        let root = temp_root("gate");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("the fixture dir");
        let first = root.join("a.png");
        let second = root.join("b.png");
        std::fs::write(&first, png(1200)).expect("the first fixture writes");
        std::fs::write(&second, png(1200)).expect("the second fixture writes");
        let cache = Arc::new(Mutex::new(ThumbnailCache::new(1 << 20, 8, None)));
        let cpu = Arc::new(CpuPool::new(1));
        let gate = Arc::new(Gate::new(1));
        let held = gate.acquire();
        let (sink, receiver) = channel_sink();
        let pool = super::new(2, &cache, None, &cpu, &gate, &sink);

        enqueue(&pool, request(&first, 1));
        enqueue(&pool, request(&second, 2));
        assert!(receiver.recv_timeout(Duration::from_millis(100)).is_err(), "both requests wait on the one permit");
        drop(held);
        receiver.recv_timeout(Duration::from_secs(10)).expect("the first decode settles");
        assert!(receiver.try_recv().is_err(), "the second waits until the first releases the permit");
        let settled = receiver.recv_timeout(Duration::from_secs(10)).expect("the second decode settles");
        assert!(matches!(settled.outcome, ThumbnailOutcome::Ready { .. }));
        let _ = std::fs::remove_dir_all(&root);
    }
}
