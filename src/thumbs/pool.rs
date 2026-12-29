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
//! - A cooling request is re-enqueued with its measured remaining delay.
//! - `clear` drops queued requests but keeps the workers alive.
//! - `shutdown` stops the queue and joins the workers.
//!
//! ## Invariants
//!
//! - A `Window` request outranks every `Backlog` request.
//! - Requests of the same rank keep their enqueue order.
//! - The cache mutex is never held across a decode, a spawn, or a disk write.
//! - A worker that reads a cache hit still checks the failure sentinel first.
//! - Every read is capped at the request's source cap.
//! - The pool sleeps out a re-queued cool-off; the processor never sleeps.
//! - Only a cache miss takes a decode permit, and the permit is released once
//!   the decode settles.
//! - A cache hit or a failure stays on the work-pool thread.
//! - A failed decode writes no disk entry.
//! - A cancelled request reads nothing, decodes nothing, writes no cache entry,
//!   and enqueues no persist.
//! - One key is read and decoded once at a time: a second request waits for the
//!   first and retries from the cache.
//! - At most one persist is queued per key, and the persist backlog is bounded,
//!   so queued rasters cannot outlive the cache byte cap without limit.
//! - The source read holds an exact byte reservation, so resident source
//!   buffers stay under `SOURCE_BUDGET`, not one per worker; a cancelled waiter
//!   returns without reserving, and a video reserves its frame cap.
//! - A panicking CPU decode settles as a normal failure and releases its permit,
//!   source reservation, and in-flight claim.

use super::cache::ThumbnailCache;
use super::{
    CacheMode, Live, ThumbnailBox, ThumbnailKey, ThumbnailKind, ThumbnailPixels, ThumbnailPlan, ThumbnailSlot,
    cool_off_remaining, decode, modified_from, video,
};
use crate::sys;
use crate::work::cpu::CpuPool;
use crate::work::gate::Gate;
use crate::work::{Priority, WorkPool};
use std::collections::HashSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, SystemTime};

/// How soon a request should run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ThumbnailPriority {
    /// Behind every window slot.
    Backlog,
    /// A mounted slot inside the visible window.
    Window,
}

impl ThumbnailPriority {
    fn work_priority(self) -> Priority {
        match self {
            Self::Backlog => Priority::Backlog,
            Self::Window => Priority::Visible(0),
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
    /// The slot's key intent.
    pub plan: ThumbnailPlan,
    /// The output box.
    pub box_pixels: ThumbnailBox,
    /// The rank the pool stores with the job.
    pub priority: ThumbnailPriority,
    /// The cool-off the pool stores with the job.
    pub delay: Duration,
    /// The eligible source cap in bytes.
    pub cap_bytes: u64,
    /// The slot's cancellation guard.
    pub live: Live,
}

/// One job for the thumbnail pool.
#[derive(Debug)]
pub enum ThumbJob {
    /// The I/O stage: stat, cache, read, then hand the bytes to the CPU pool.
    Decode(ThumbnailRequest),
    /// The persist stage: write one decoded raster to the disk tier.
    Persist(PersistJob),
}

/// One queued persist: the raster, the clear guard, and the key claim.
///
/// The claim is released when the job runs or when it is dropped unrun (a
/// stopped or cleared pool), so a key is never left claimed forever.
#[derive(Debug)]
pub struct PersistJob {
    pixels: Arc<ThumbnailPixels>,
    live: Live,
    claim: PersistClaim,
}

impl PersistJob {
    /// Build one persist job, or `None` when its key is already queued or the
    /// backlog is full by count or by pinned bytes.
    fn new(key: &ThumbnailKey, pixels: Arc<ThumbnailPixels>, live: Live, persists: &PersistQueue) -> Option<Self> {
        let bytes = u64::try_from(pixels.bytes().len()).unwrap_or(u64::MAX);
        let claim = persists.claim(key, bytes)?;
        Some(Self { pixels, live, claim })
    }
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
        /// The sentinel key, when the plan was keyed.
        sentinel: Option<ThumbnailKey>,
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
    /// The source kind.
    pub kind: ThumbnailKind,
    /// The slot's key intent at enqueue time.
    pub plan: ThumbnailPlan,
    /// The output box the request named.
    pub box_pixels: ThumbnailBox,
    /// The outcome.
    pub outcome: ThumbnailOutcome,
}

/// The keys currently being decoded.
///
/// A second request for the same key waits for the first instead of reading and
/// decoding the same source twice.
#[derive(Clone, Debug, Default)]
struct InFlight(Arc<(Mutex<HashSet<ThumbnailKey>>, Condvar)>);

impl InFlight {
    /// Claim one key, or return `None` when another worker already owns it.
    fn begin(&self, key: &ThumbnailKey) -> Option<InFlightGuard> {
        let (lock, _) = &*self.0;
        let mut set = lock.lock().unwrap_or_else(PoisonError::into_inner);
        set.insert(key.clone()).then(|| InFlightGuard { shared: self.clone(), key: key.clone() })
    }

    /// Block until no worker owns `key`.
    #[cfg(test)]
    fn wait(&self, key: &ThumbnailKey) {
        self.wait_until(key, &Live::new(super::SlotToken::new()));
    }

    /// Block until no worker owns `key` or the waiter is cancelled.
    fn wait_until(&self, key: &ThumbnailKey, live: &Live) {
        let (lock, released) = &*self.0;
        let mut set = lock.lock().unwrap_or_else(PoisonError::into_inner);
        while set.contains(key) && !live.is_cancelled() {
            let (next, _) =
                released.wait_timeout(set, Duration::from_millis(5)).unwrap_or_else(PoisonError::into_inner);
            set = next;
        }
    }
}

/// Releases one in-flight claim on drop.
struct InFlightGuard {
    shared: InFlight,
    key: ThumbnailKey,
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        let (lock, released) = &*self.shared.0;
        let mut set = lock.lock().unwrap_or_else(PoisonError::into_inner);
        set.remove(&self.key);
        drop(set);
        released.notify_all();
    }
}

/// A result sink. It runs on a worker or CPU thread.
pub type ThumbnailSink = Arc<dyn Fn(ThumbnailResult) + Send + Sync>;

/// The resident source-byte budget.
///
/// The decode gate bounds how many jobs run at once, but a handful of large
/// sources can still hold hundreds of MiB. This bounds the bytes themselves.
const SOURCE_BUDGET: u64 = 128 * 1024 * 1024;

/// A counting byte budget for resident source buffers.
#[derive(Debug)]
struct ByteBudget {
    used: Mutex<u64>,
    released: Condvar,
    bound: u64,
}

impl ByteBudget {
    fn new(bound: u64) -> Arc<Self> {
        Arc::new(Self { used: Mutex::new(0), released: Condvar::new(), bound: bound.max(1) })
    }

    /// Reserve `bytes`, waiting while that would exceed the bound.
    ///
    /// One request larger than the whole bound is allowed when nothing is
    /// resident, so a big source cannot deadlock against an empty budget. The
    /// full byte count is tracked, so a large source stays accounted for while
    /// it is resident.
    #[cfg(test)]
    fn acquire(self: &Arc<Self>, bytes: u64) -> BytePermit {
        let mut used = self.used.lock().unwrap_or_else(PoisonError::into_inner);
        while *used > 0 && used.saturating_add(bytes) > self.bound {
            used = self.released.wait(used).unwrap_or_else(PoisonError::into_inner);
        }
        *used = used.saturating_add(bytes);
        BytePermit { budget: Arc::clone(self), bytes }
    }

    /// Reserve `bytes`, returning `None` when the waiter is cancelled first.
    fn acquire_live(self: &Arc<Self>, bytes: u64, live: &Live) -> Option<BytePermit> {
        let mut used = self.used.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if *used == 0 || used.saturating_add(bytes) <= self.bound {
                *used = used.saturating_add(bytes);
                return Some(BytePermit { budget: Arc::clone(self), bytes });
            }
            if live.is_cancelled() {
                return None;
            }
            let (next, _) =
                self.released.wait_timeout(used, Duration::from_millis(5)).unwrap_or_else(PoisonError::into_inner);
            used = next;
        }
    }
}

/// One held byte reservation, released on drop.
#[derive(Debug)]
struct BytePermit {
    budget: Arc<ByteBudget>,
    bytes: u64,
}

impl Drop for BytePermit {
    fn drop(&mut self) {
        let mut used = self.budget.used.lock().unwrap_or_else(PoisonError::into_inner);
        *used = used.saturating_sub(self.bytes);
        drop(used);
        self.budget.released.notify_all();
    }
}

/// The most persists queued at once.
///
/// Each queued persist pins one decoded raster past the cache's byte cap, so
/// the backlog is bounded by count as well as coalesced by key: a slow disk
/// worker under a steady decode stream drops new persists instead of growing.
const PERSIST_BACKLOG: usize = 64;

/// The most raster bytes the persist backlog may pin.
///
/// The count bound alone lets 64 huge rasters pin hundreds of MiB, so the
/// pinned bytes are tracked and a persist past this budget is refused.
const PERSIST_BACKLOG_BYTES: u64 = 64 * 1024 * 1024;

/// The queued persist keys and the raster bytes they pin.
#[derive(Debug, Default)]
struct PersistQueueState {
    keys: HashSet<ThumbnailKey>,
    bytes: u64,
}

/// The keys whose persist is already queued.
///
/// Coalescing per key keeps the backlog bounded by distinct keys instead of by
/// every decode that finished for the same key, and the byte total keeps the
/// pinned rasters bounded too.
#[derive(Clone, Debug, Default)]
struct PersistQueue(Arc<Mutex<PersistQueueState>>);

impl PersistQueue {
    fn lock(&self) -> MutexGuard<'_, PersistQueueState> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Claim one key for a persist of `bytes` raster bytes.
    ///
    /// Returns `None` when the key is already queued or the backlog is full by
    /// count or by pinned bytes.
    fn claim(&self, key: &ThumbnailKey, bytes: u64) -> Option<PersistClaim> {
        let mut queued = self.lock();
        if queued.keys.len() >= PERSIST_BACKLOG
            || queued.bytes.saturating_add(bytes) > PERSIST_BACKLOG_BYTES
            || !queued.keys.insert(key.clone())
        {
            return None;
        }
        queued.bytes = queued.bytes.saturating_add(bytes);
        drop(queued);
        Some(PersistClaim { queue: self.clone(), key: key.clone(), bytes })
    }

    /// Release one key after its persist ran or was dropped.
    fn release(&self, key: &ThumbnailKey, bytes: u64) {
        let mut queued = self.lock();
        if queued.keys.remove(key) {
            queued.bytes = queued.bytes.saturating_sub(bytes);
        }
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.lock().keys.len()
    }

    #[cfg(test)]
    fn pinned_bytes(&self) -> u64 {
        self.lock().bytes
    }
}

/// One queued persist's claim on its key, released on drop.
#[derive(Debug)]
struct PersistClaim {
    queue: PersistQueue,
    key: ThumbnailKey,
    bytes: u64,
}

impl Drop for PersistClaim {
    fn drop(&mut self) {
        self.queue.release(&self.key, self.bytes);
    }
}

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
    let persists = PersistQueue::default();
    let inflight = InFlight::default();
    let source_budget = ByteBudget::new(SOURCE_BUDGET);
    Arc::new_cyclic(move |weak| {
        let weak = Weak::clone(weak);
        let persists = persists.clone();
        let inflight = inflight.clone();
        let source_budget = Arc::clone(&source_budget);
        let processor: Arc<dyn Fn(ThumbJob) + Send + Sync> = Arc::new(move |job| {
            process(job, &cache, ffmpeg.as_deref(), &cpu, &gate, &sink, &weak, &persists, &inflight, &source_budget);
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

#[allow(clippy::too_many_arguments, reason = "each stage dependency is injected, not global")]
fn process(
    job: ThumbJob,
    cache: &Arc<Mutex<ThumbnailCache>>,
    ffmpeg: Option<&Path>,
    cpu: &Arc<CpuPool>,
    gate: &Arc<Gate>,
    sink: &ThumbnailSink,
    pool: &Weak<WorkPool<ThumbJob>>,
    persists: &PersistQueue,
    inflight: &InFlight,
    source_budget: &Arc<ByteBudget>,
) {
    match job {
        ThumbJob::Decode(request) => {
            process_decode(request, cache, ffmpeg, cpu, gate, sink, pool, persists, inflight, source_budget);
        }
        ThumbJob::Persist(job) => persist(&job, cache),
    }
}

/// Stage C: write one raster to the disk tier unless its slot went stale.
fn persist(job: &PersistJob, cache: &Arc<Mutex<ThumbnailCache>>) {
    // The claim travels with the job, so it is released when the write runs or
    // when a stopped or cleared pool drops the job unrun.
    let key = &job.claim.key;
    // Check liveness before touching the cache or materializing the entry
    // bytes; the guarded write re-checks under the disk gate for a clear that
    // races this persist.
    if job.live.is_cancelled() {
        return;
    }
    // The cache lock is released before the disk gate is taken, so a clear
    // holding the gate can never wait on a worker that holds the cache.
    let (disk, mode) = cache.lock().map_or((None, CacheMode::Off), |cache| (cache.disk().cloned(), cache.mode()));
    if mode == CacheMode::Disk
        && let Some(disk) = disk.as_ref()
    {
        let _ = disk.write_guarded(key, &job.pixels, || !job.live.is_cancelled());
    }
}

#[allow(clippy::too_many_arguments, reason = "each stage dependency is injected, not global")]
#[allow(clippy::too_many_lines, reason = "the staged early returns keep one request's path readable")]
fn process_decode(
    request: ThumbnailRequest,
    cache: &Arc<Mutex<ThumbnailCache>>,
    ffmpeg: Option<&Path>,
    cpu: &Arc<CpuPool>,
    gate: &Arc<Gate>,
    sink: &ThumbnailSink,
    pool: &Weak<WorkPool<ThumbJob>>,
    persists: &PersistQueue,
    inflight: &InFlight,
    source_budget: &Arc<ByteBudget>,
) {
    if request.live.is_cancelled() {
        return;
    }
    let Ok(metadata) = sys::stat::stat(&request.path) else {
        if !request.live.is_cancelled() {
            settle_failed(&request, request.plan.sentinel(), cache, sink);
        }
        return;
    };
    let Ok(size) = u64::try_from(metadata.st_size) else {
        if !request.live.is_cancelled() {
            settle_failed(&request, request.plan.sentinel(), cache, sink);
        }
        return;
    };
    let key = ThumbnailKey::new(
        request.path.clone(),
        modified_from(sys::stat::modified_time(&metadata)),
        size,
        request.box_pixels,
        request.kind,
    );
    if size == 0 || size > request.cap_bytes {
        if !request.live.is_cancelled() {
            settle_failed(&request, Some(key), cache, sink);
        }
        return;
    }

    let (disk, mode) = cache.lock().map_or((None, CacheMode::Off), |cache| (cache.disk().cloned(), cache.mode()));
    {
        let Ok(mut held) = cache.lock() else {
            return;
        };
        if mode != CacheMode::Off && held.is_failed(&key) {
            drop(held);
            if !request.live.is_cancelled() {
                settle_failed(&request, Some(key), cache, sink);
            }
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
    {
        match disk.read(&key) {
            Ok(Some(pixels)) => {
                let pixels = Arc::new(pixels);
                let cached = match cache.lock() {
                    Ok(mut cache) => {
                        if request.live.is_cancelled() {
                            false
                        } else {
                            cache.insert(key.clone(), Arc::clone(&pixels));
                            true
                        }
                    }
                    Err(_) => false,
                };
                if cached {
                    settle_ready(&request, key, pixels, sink);
                }
                return;
            }
            Ok(None) => {}
            Err(_) => {
                // A corrupt or unreadable entry is removed once instead of
                // being re-read and re-decoded on every later visit.
                disk.remove(&key);
            }
        }
    }
    if request.live.is_cancelled() {
        return;
    }

    // Only a cache miss waits out the cool-off. A later pass re-stats the
    // source and finds the delay at zero.
    let delay = cool_off_remaining(sys::stat::modified_time(&metadata), SystemTime::now(), super::COOL_OFF);
    if !delay.is_zero()
        && let Some(pool) = pool.upgrade()
    {
        let mut again = request.clone();
        again.delay = delay;
        enqueue(&pool, again);
        return;
    }

    // A second request for the same key waits for the first instead of
    // reading and decoding the source twice. The claim is held until the CPU
    // closure settles, and the waiter re-enqueues to retry from the cache.
    let Some(inflight_guard) = inflight.begin(&key) else {
        inflight.wait_until(&key, &request.live);
        if !request.live.is_cancelled()
            && let Some(pool) = pool.upgrade()
        {
            enqueue(&pool, request);
        }
        return;
    };

    // Video extraction is I/O, so it stays on this worker and is bounded by
    // the child gate and the frame cap, not by the decode permit. Only the CPU
    // decode takes a permit, so a slow ffmpeg never starves image decodes.
    // Reserve the source bytes before reading them, so resident buffers stay
    // under one budget instead of one per worker. A video reserves its frame
    // cap, not its much larger source file.
    let reservation = match request.kind {
        ThumbnailKind::Video => u64::try_from(video::FRAME_MAX).unwrap_or(u64::MAX),
        ThumbnailKind::Image | ThumbnailKind::Svg => size,
    };
    let Some(source) = source_budget.acquire_live(reservation, &request.live) else {
        return;
    };
    if request.live.is_cancelled() {
        return;
    }
    // The stat size is the read cap, so the read never allocates past the bytes
    // the budget reserved, even when the file grew meanwhile.
    let bytes = match request.kind {
        ThumbnailKind::Image | ThumbnailKind::Svg => read_source(&request.path, size),
        ThumbnailKind::Video => ffmpeg.and_then(|ffmpeg| {
            video::extract(ffmpeg, &request.path, request.box_pixels, video::VIDEO_DEADLINE)
                .map_err(|error| error.reason().to_owned())
                .ok()
        }),
    };
    let Some(bytes) = bytes else {
        if !request.live.is_cancelled() {
            settle_failed(&request, Some(key), cache, sink);
        }
        return;
    };
    // The permit is taken only for the CPU decode, and a request cancelled
    // while it waited must still decode nothing.
    let permit = gate.acquire();
    if request.live.is_cancelled() {
        return;
    }
    let sink = Arc::clone(sink);
    let cache = Arc::clone(cache);
    let pool = Weak::clone(pool);
    let persists = persists.clone();
    cpu.spawn(move || {
        let _inflight = inflight_guard;
        let _permit = permit;
        let _source = source;
        if request.live.is_cancelled() {
            return;
        }
        let decoded = catch_unwind(AssertUnwindSafe(|| decode::decode(&bytes, request.box_pixels)));
        let result = match decoded {
            Ok(result) => result.map_err(|error| error.reason().to_owned()),
            Err(payload) => {
                crate::log::error("thumbs", &format!("decode panicked: {}", crate::log::panic_message(&*payload)));
                Err("decode panicked".to_owned())
            }
        };
        match result {
            Ok(pixels) => {
                if request.live.is_cancelled() {
                    return;
                }
                let pixels = Arc::new(pixels);
                let persist = match cache.lock() {
                    Ok(mut cache) => {
                        if request.live.is_cancelled() {
                            None
                        } else {
                            cache.insert(key.clone(), Arc::clone(&pixels));
                            Some((mode == CacheMode::Disk).then(|| cache.persist_guard()))
                        }
                    }
                    Err(_) => None,
                };
                let Some(persist) = persist else {
                    return;
                };
                settle_ready(&request, key.clone(), Arc::clone(&pixels), &sink);
                if let Some(live) = persist
                    && let Some(pool) = pool.upgrade()
                    && let Some(job) = PersistJob::new(&key, pixels, live, &persists)
                {
                    pool.enqueue(ThumbJob::Persist(job), Priority::Backlog, Duration::ZERO);
                }
            }
            Err(_) => {
                if !request.live.is_cancelled() {
                    settle_failed(&request, Some(key), &cache, &sink);
                }
            }
        }
    });
}

/// Settle one ready outcome.
fn settle_ready(request: &ThumbnailRequest, key: ThumbnailKey, pixels: Arc<ThumbnailPixels>, sink: &ThumbnailSink) {
    (sink)(ThumbnailResult {
        token: request.token,
        slot: request.slot,
        path: request.path.clone(),
        kind: request.kind,
        plan: request.plan.clone(),
        box_pixels: request.box_pixels,
        outcome: ThumbnailOutcome::Ready { key, pixels },
    });
}

/// Mark one sentinel failed and settle it.
fn settle_failed(
    request: &ThumbnailRequest,
    sentinel: Option<ThumbnailKey>,
    cache: &Arc<Mutex<ThumbnailCache>>,
    sink: &ThumbnailSink,
) {
    let message = if sentinel.is_some() { "a thumbnail failed to decode" } else { "a thumbnail had no source" };
    crate::log::debug("thumbs", message);
    if let Some(key) = &sentinel
        && let Ok(mut cache) = cache.lock()
    {
        cache.mark_failed(key.clone());
    }
    (sink)(ThumbnailResult {
        token: request.token,
        slot: request.slot,
        path: request.path.clone(),
        kind: request.kind,
        plan: request.plan.clone(),
        box_pixels: request.box_pixels,
        outcome: ThumbnailOutcome::Failed { sentinel },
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
    use super::{
        ThumbJob, ThumbnailOutcome, ThumbnailPriority, ThumbnailRequest, channel_sink, enqueue, modified_from,
    };
    use crate::browser::ViewMode;
    use crate::thumbs::cache::{DISK_BUDGET, DiskTier, ThumbnailCache};
    use crate::thumbs::{
        CacheMode, Live, SlotToken, ThumbnailBox, ThumbnailKey, ThumbnailKind, ThumbnailPixels, ThumbnailPlan,
        ThumbnailSlot,
    };
    use crate::work::cpu::CpuPool;
    use crate::work::gate::Gate;
    use std::fs::FileTimes;
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant, SystemTime};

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
            slot: ThumbnailSlot::file(crate::panes::layout::PaneSide::First, ViewMode::List, 0),
            path: path.to_owned(),
            kind: ThumbnailKind::Image,
            plan: ThumbnailPlan::Listed(key),
            box_pixels,
            priority: ThumbnailPriority::Window,
            delay: Duration::ZERO,
            cap_bytes: 25 * 1024 * 1024,
            live: Live::new(SlotToken::new()),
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
    fn an_off_cache_ignores_a_stale_sentinel() {
        let root = temp_root("off-sentinel");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("the fixture dir");
        let path = root.join("a.png");
        std::fs::write(&path, png(40)).expect("the fixture writes");
        let mut cache = ThumbnailCache::new(1 << 20, 8, None);
        cache.set_mode(CacheMode::Off);
        let request = request(&path, 1);
        cache.mark_failed(request.plan.key().cloned().expect("the request is keyed"));
        let cache = Arc::new(Mutex::new(cache));
        let (sink, receiver) = channel_sink();
        let cpu = Arc::new(CpuPool::new(1));
        let gate = Arc::new(Gate::new(1));
        let pool = super::new(1, &cache, None, &cpu, &gate, &sink);
        enqueue(&pool, request);
        let result = receiver.recv_timeout(Duration::from_secs(2)).expect("a result settles");
        assert!(
            matches!(result.outcome, ThumbnailOutcome::Ready { .. }),
            "an off cache decodes instead of trusting a sentinel"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_cancel_during_a_failing_decode_leaves_no_sentinel() {
        let root = temp_root("cancelled-fail");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("the fixture dir");
        let path = root.join("bad.png");
        std::fs::write(&path, b"not an image").expect("the fixture writes");
        set_old(&path);
        let cache = Arc::new(Mutex::new(ThumbnailCache::new(1 << 20, 8, None)));
        let cpu = Arc::new(CpuPool::new(1));
        let gate = Arc::new(Gate::new(1));
        let held = gate.acquire();
        let (sink, receiver) = channel_sink();
        let pool = super::new(1, &cache, None, &cpu, &gate, &sink);
        let request = request(&path, 1);
        let live = request.live.clone();
        enqueue(&pool, request);
        for _ in 0..500 {
            if pool.queued() == 0 && pool.phase() == crate::work::PhaseView::Running {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        live.cancel();
        drop(held);
        assert!(receiver.recv_timeout(Duration::from_millis(400)).is_err(), "the cancelled decode settles nothing");
        assert_eq!(cache.lock().expect("the cache locks").failures_len(), 0, "no sentinel is stored for a cancel");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_cancel_during_a_failed_read_leaves_no_sentinel() {
        let root = temp_root("cancelled-read");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("the fixture dir");
        // A directory stats like a file but its read returns EISDIR.
        let path = root.join("folder.png");
        std::fs::create_dir(&path).expect("the source directory");
        let file = std::fs::File::open(&path).expect("the directory opens");
        let old = SystemTime::now().checked_sub(Duration::from_secs(3600)).expect("an old time");
        file.set_times(FileTimes::new().set_modified(old)).expect("the old time writes");
        let cache = Arc::new(Mutex::new(ThumbnailCache::new(1 << 20, 8, None)));
        let cpu = Arc::new(CpuPool::new(1));
        let gate = Arc::new(Gate::new(1));
        let held = gate.acquire();
        let (sink, receiver) = channel_sink();
        let pool = super::new(1, &cache, None, &cpu, &gate, &sink);

        let guard = cache.lock().expect("the test holds the cache");
        let request = shape_request(&path, 1);
        let live = request.live.clone();
        enqueue(&pool, request);
        for _ in 0..500 {
            if pool.queued() == 0 && pool.phase() == crate::work::PhaseView::Running {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        // The worker is now blocked behind the cache lock, past its entry
        // check and before the failing read.
        std::thread::sleep(Duration::from_millis(20));
        live.cancel();
        drop(guard);
        drop(held);
        assert!(receiver.recv_timeout(Duration::from_millis(400)).is_err(), "the cancelled read settles nothing");
        assert_eq!(cache.lock().expect("the cache locks").failures_len(), 0, "no sentinel is stored for a cancel");
        let _ = std::fs::remove_dir_all(&root);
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
        let key = request.plan.key().cloned().expect("the request is keyed");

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

    #[test]
    fn the_decode_gate_is_free_during_video_extraction() {
        let root = temp_root("extract-without-gate");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("the fixture dir");
        let path = root.join("clip.mp4");
        std::fs::write(&path, b"not really a video").expect("the fixture writes");
        set_old(&path);
        let marker = root.join("started");
        let script = root.join("ffmpeg.sh");
        std::fs::write(&script, format!("#!/bin/sh\n: > '{}'\nsleep 0.4\nprintf frame\n", marker.display()))
            .expect("the script writes");
        let _ = std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755));

        let cache = Arc::new(Mutex::new(ThumbnailCache::new(1 << 20, 8, None)));
        let cpu = Arc::new(CpuPool::new(1));
        let gate = Arc::new(Gate::new(1));
        let (sink, receiver) = channel_sink();
        let pool = super::new(1, &cache, Some(script), &cpu, &gate, &sink);
        let mut request = shape_request(&path, 1);
        request.kind = ThumbnailKind::Video;
        enqueue(&pool, request);
        assert!(wait_for(|| marker.exists()), "the extraction started");

        let (sender, acquired) = std::sync::mpsc::channel();
        let waiting = Arc::clone(&gate);
        let worker = std::thread::spawn(move || {
            let _permit = waiting.acquire();
            let _ = sender.send(());
        });
        assert!(
            acquired.recv_timeout(Duration::from_millis(150)).is_ok(),
            "the decode permit is free while ffmpeg still extracts"
        );
        let _ = worker.join();
        let _ = receiver.recv_timeout(Duration::from_secs(5));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_poisoned_byte_budget_still_counts_and_releases() {
        let budget = super::ByteBudget::new(8);
        let poisoner = Arc::clone(&budget);
        let _ = std::thread::spawn(move || {
            let _guard = poisoner.used.lock().expect("the budget lock");
            panic!("poison the budget");
        })
        .join();

        let permit = budget.acquire(4);
        assert_eq!(
            *budget.used.lock().unwrap_or_else(std::sync::PoisonError::into_inner),
            4,
            "the acquire counts against the recovered total"
        );
        drop(permit);
        assert_eq!(
            *budget.used.lock().unwrap_or_else(std::sync::PoisonError::into_inner),
            0,
            "the release returns the bytes"
        );
    }

    fn shape_request(path: &Path, token: u64) -> ThumbnailRequest {
        let box_pixels = ThumbnailBox::from_cells(4, 2, 8, 16);
        ThumbnailRequest {
            token,
            slot: ThumbnailSlot::file(crate::panes::layout::PaneSide::First, ViewMode::List, 0),
            path: path.to_owned(),
            kind: ThumbnailKind::Image,
            plan: ThumbnailPlan::Shape,
            box_pixels,
            priority: ThumbnailPriority::Window,
            delay: Duration::ZERO,
            cap_bytes: 25 * 1024 * 1024,
            live: Live::new(SlotToken::new()),
        }
    }

    fn set_old(path: &Path) {
        let file = std::fs::OpenOptions::new().write(true).open(path).expect("the fixture opens");
        let old = SystemTime::now().checked_sub(Duration::from_secs(3600)).expect("an old time");
        file.set_times(FileTimes::new().set_modified(old)).expect("the old time writes");
    }

    #[test]
    fn a_fresh_file_requeues_once_with_a_measured_delay() {
        let root = temp_root("cool-off");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("the fixture dir");
        let path = root.join("a.png");
        std::fs::write(&path, png(20)).expect("the fixture writes");
        let cache = Arc::new(Mutex::new(ThumbnailCache::new(1 << 20, 8, None)));
        let cpu = Arc::new(CpuPool::new(1));
        let gate = Arc::new(Gate::new(1));
        let (sink, receiver) = channel_sink();
        let pool = super::new(1, &cache, None, &cpu, &gate, &sink);

        let started = Instant::now();
        enqueue(&pool, shape_request(&path, 1));
        let result = receiver.recv_timeout(Duration::from_secs(5)).expect("the requeued request settles");
        assert!(matches!(result.outcome, ThumbnailOutcome::Ready { .. }));
        assert!(
            started.elapsed() >= Duration::from_millis(500),
            "the cooling request waited out its measured delay: {:?}",
            started.elapsed()
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_cache_hit_under_the_same_key_settles_without_the_delay() {
        let root = temp_root("cool-off-hit");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("the fixture dir");
        let path = root.join("a.png");
        std::fs::write(&path, png(20)).expect("the fixture writes");
        let cache = Arc::new(Mutex::new(ThumbnailCache::new(1 << 20, 8, None)));
        let request = request(&path, 1);
        let key = request.plan.key().cloned().expect("the request is keyed");
        let pixels = Arc::new(ThumbnailPixels::from_rgba(2, 2, [1, 2, 3, 255].repeat(4)).expect("valid pixels"));
        cache.lock().expect("the cache locks").insert(key, pixels);
        let cpu = Arc::new(CpuPool::new(1));
        let gate = Arc::new(Gate::new(1));
        let (sink, receiver) = channel_sink();
        let pool = super::new(1, &cache, None, &cpu, &gate, &sink);

        let started = Instant::now();
        enqueue(&pool, request);
        let result = receiver.recv_timeout(Duration::from_secs(5)).expect("the hit settles");
        assert!(matches!(result.outcome, ThumbnailOutcome::Ready { .. }));
        assert!(started.elapsed() < Duration::from_millis(400), "a cache hit skips the cool-off");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_cancelled_request_settles_nothing_and_leaves_the_cache_empty() {
        let root = temp_root("cancelled");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("the fixture dir");
        let path = root.join("a.png");
        std::fs::write(&path, png(20)).expect("the fixture writes");
        set_old(&path);
        let cache = Arc::new(Mutex::new(ThumbnailCache::new(1 << 20, 8, None)));
        let cpu = Arc::new(CpuPool::new(1));
        let gate = Arc::new(Gate::new(1));
        let (sink, receiver) = channel_sink();
        let pool = super::new(1, &cache, None, &cpu, &gate, &sink);

        let request = request(&path, 1);
        let live = request.live.clone();
        live.cancel();
        enqueue(&pool, request);
        assert!(receiver.recv_timeout(Duration::from_millis(400)).is_err(), "a cancelled request settles nothing");
        let cache = cache.lock().expect("the cache locks");
        assert!(cache.is_empty(), "a cancelled request writes no pixels");
        assert_eq!(cache.failures_len(), 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_cancel_during_the_cpu_stage_writes_no_entry_and_enqueues_no_persist() {
        let root = temp_root("cancelled-cpu");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("the fixture dir");
        let path = root.join("a.png");
        std::fs::write(&path, png(1200)).expect("the fixture writes");
        set_old(&path);
        let cache_root = root.join("cache");
        let tier = DiskTier::open(cache_root.clone(), DISK_BUDGET).expect("the tier opens");
        let mut cache = ThumbnailCache::new(1 << 20, 8, Some(tier));
        cache.set_mode(CacheMode::Disk);
        let cache = Arc::new(Mutex::new(cache));
        let cpu = Arc::new(CpuPool::new(1));
        let gate = Arc::new(Gate::new(1));
        let held = gate.acquire();
        let (sink, receiver) = channel_sink();
        let pool = super::new(1, &cache, None, &cpu, &gate, &sink);

        let request = request(&path, 1);
        let live = request.live.clone();
        enqueue(&pool, request);
        for _ in 0..500 {
            if pool.queued() == 0 && pool.phase() == crate::work::PhaseView::Running {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        live.cancel();
        drop(held);
        assert!(receiver.recv_timeout(Duration::from_millis(400)).is_err(), "the cancelled decode settles nothing");
        assert!(cache.lock().expect("the cache locks").is_empty());
        assert!(
            wait_for(|| std::fs::read_dir(&cache_root).is_ok_and(|entries| entries.flatten().count() == 0)),
            "no persist runs"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_stat_failure_settles_without_a_sentinel() {
        let root = temp_root("missing");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("the fixture dir");
        let path = root.join("missing.png");
        let cache = Arc::new(Mutex::new(ThumbnailCache::new(1 << 20, 8, None)));
        let cpu = Arc::new(CpuPool::new(1));
        let gate = Arc::new(Gate::new(1));
        let (sink, receiver) = channel_sink();
        let pool = super::new(1, &cache, None, &cpu, &gate, &sink);

        let mut request = shape_request(&path, 1);
        request.cap_bytes = 25 * 1024 * 1024;
        enqueue(&pool, request);
        let result = receiver.recv_timeout(Duration::from_secs(5)).expect("the failure settles");
        let ThumbnailOutcome::Failed { sentinel } = result.outcome else {
            panic!("a missing source fails");
        };
        assert_eq!(sentinel, None, "an early stat failure has no key");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_over_cap_stat_failure_settles_with_the_fresh_key() {
        let root = temp_root("over-cap");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("the fixture dir");
        let path = root.join("a.png");
        std::fs::write(&path, png(20)).expect("the fixture writes");
        set_old(&path);
        let cache = Arc::new(Mutex::new(ThumbnailCache::new(1 << 20, 8, None)));
        let cpu = Arc::new(CpuPool::new(1));
        let gate = Arc::new(Gate::new(1));
        let (sink, receiver) = channel_sink();
        let pool = super::new(1, &cache, None, &cpu, &gate, &sink);

        let mut request = shape_request(&path, 1);
        request.cap_bytes = 8;
        enqueue(&pool, request);
        let result = receiver.recv_timeout(Duration::from_secs(5)).expect("the failure settles");
        let ThumbnailOutcome::Failed { sentinel } = result.outcome else {
            panic!("an over-cap source fails");
        };
        let sentinel = sentinel.expect("the fresh key is a sentinel");
        assert_eq!(sentinel.path(), path);
        assert!(cache.lock().expect("the cache locks").is_failed(&sentinel));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_zero_byte_listed_key_settles_with_that_sentinel() {
        let root = temp_root("zero");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("the fixture dir");
        let path = root.join("a.png");
        std::fs::write(&path, b"").expect("the empty fixture writes");
        let cache = Arc::new(Mutex::new(ThumbnailCache::new(1 << 20, 8, None)));
        let cpu = Arc::new(CpuPool::new(1));
        let gate = Arc::new(Gate::new(1));
        let (sink, receiver) = channel_sink();
        let pool = super::new(1, &cache, None, &cpu, &gate, &sink);

        let request = request(&path, 1);
        let key = request.plan.key().cloned().expect("the listed request is keyed");
        enqueue(&pool, request);
        let result = receiver.recv_timeout(Duration::from_secs(5)).expect("the failure settles");
        let ThumbnailOutcome::Failed { sentinel } = result.outcome else {
            panic!("a zero-byte source fails");
        };
        assert_eq!(sentinel, Some(key));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_source_is_read_before_the_decode_permit() {
        let root = temp_root("read-before-permit");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("the fixture dir");
        let path = root.join("a.png");
        std::fs::write(&path, png(40)).expect("the fixture writes");
        set_old(&path);
        let cache = Arc::new(Mutex::new(ThumbnailCache::new(1 << 20, 8, None)));
        let cpu = Arc::new(CpuPool::new(1));
        let gate = Arc::new(Gate::new(1));
        let held = gate.acquire();
        let (sink, receiver) = channel_sink();
        let pool = super::new(1, &cache, None, &cpu, &gate, &sink);

        enqueue(&pool, request(&path, 1));
        for _ in 0..500 {
            if pool.queued() == 0 && pool.phase() == crate::work::PhaseView::Running {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        // The worker can only be waiting on the held permit; it already read
        // the source.
        std::thread::sleep(Duration::from_millis(20));
        std::fs::remove_file(&path).expect("the source is removed while the permit is held");
        drop(held);
        let result = receiver.recv_timeout(Duration::from_secs(5)).expect("the request settles");
        assert!(
            matches!(result.outcome, ThumbnailOutcome::Ready { .. }),
            "the read happened before the permit, so the removed source still decodes"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_cancelled_persist_writes_no_disk_entry() {
        let root = temp_root("cancelled-persist");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("the fixture dir");
        let cache_root = root.join("cache");
        let tier = DiskTier::open(cache_root.clone(), DISK_BUDGET).expect("the cache tier opens");
        let mut cache = ThumbnailCache::new(1 << 20, 8, Some(tier));
        cache.set_mode(CacheMode::Disk);
        let cache = Arc::new(Mutex::new(cache));
        let cpu = Arc::new(CpuPool::new(1));
        let gate = Arc::new(Gate::new(1));
        let (sink, _receiver) = channel_sink();
        let pool = super::new(1, &cache, None, &cpu, &gate, &sink);

        let path = root.join("a.png");
        let key = ThumbnailKey::new(path, None, 10, ThumbnailBox::from_cells(4, 2, 8, 16), ThumbnailKind::Image);
        let pixels = Arc::new(ThumbnailPixels::from_rgba(2, 2, [1, 2, 3, 255].repeat(4)).expect("valid pixels"));
        let live = Live::new(SlotToken::new());
        live.cancel();
        let queue = super::PersistQueue::default();
        let job = super::PersistJob::new(&key, pixels, live, &queue).expect("the persist claims its key");
        pool.enqueue(ThumbJob::Persist(job), crate::work::Priority::Backlog, Duration::ZERO);
        pool.wait_idle();

        assert_eq!(
            std::fs::read_dir(&cache_root).expect("the cache lists").flatten().count(),
            0,
            "a cancelled persist materializes no entry"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_persist_key_is_coalesced_until_its_write_runs() {
        let queue = super::PersistQueue::default();
        let key = ThumbnailKey::new(
            PathBuf::from("a.png"),
            None,
            10,
            ThumbnailBox::from_cells(4, 2, 8, 16),
            ThumbnailKind::Image,
        );

        let first = queue.claim(&key, 1).expect("the first persist is queued");
        assert!(queue.claim(&key, 1).is_none(), "a second persist for the same key is coalesced");
        assert_eq!(queue.len(), 1);

        drop(first);
        assert!(queue.claim(&key, 1).is_some(), "a key can be persisted again after its write settled");
    }

    fn named_key(name: &str) -> ThumbnailKey {
        ThumbnailKey::new(PathBuf::from(name), None, 10, ThumbnailBox::from_cells(4, 2, 8, 16), ThumbnailKind::Image)
    }

    #[test]
    fn the_persist_backlog_is_bounded() {
        let queue = super::PersistQueue::default();
        let mut claims: Vec<_> = (0..super::PERSIST_BACKLOG)
            .map(|index| queue.claim(&named_key(&format!("{index}.png")), 1).expect("under the cap"))
            .collect();
        let extra = named_key("extra.png");
        assert!(queue.claim(&extra, 1).is_none(), "a full backlog refuses a new key instead of growing");

        claims.pop();
        assert!(queue.claim(&extra, 1).is_some(), "a released slot admits the next persist");
    }

    #[test]
    fn the_persist_backlog_is_bounded_by_pinned_bytes() {
        let queue = super::PersistQueue::default();
        let big = super::PERSIST_BACKLOG_BYTES;
        let first = queue.claim(&named_key("a.png"), big).expect("the whole budget is one persist");
        assert_eq!(queue.pinned_bytes(), big);
        assert!(
            queue.claim(&named_key("b.png"), 1).is_none(),
            "a full byte budget refuses a new key even with count room"
        );

        drop(first);
        assert_eq!(queue.pinned_bytes(), 0);
        assert!(queue.claim(&named_key("b.png"), 1).is_some(), "releasing the raster frees the budget");
    }

    #[test]
    fn a_dropped_persist_job_releases_its_key() {
        let queue = super::PersistQueue::default();
        let key = named_key("a.png");
        let pixels = Arc::new(ThumbnailPixels::from_rgba(2, 2, [1, 2, 3, 255].repeat(4)).expect("valid pixels"));
        let job =
            super::PersistJob::new(&key, pixels, Live::new(SlotToken::new()), &queue).expect("the job claims the key");
        assert!(queue.claim(&key, 1).is_none(), "the queued job owns the claim");

        drop(job);
        assert!(queue.claim(&key, 1).is_some(), "dropping the unrun job releases the key");
    }

    #[test]
    fn a_corrupt_disk_entry_is_removed_after_one_read() {
        let root = temp_root("corrupt-disk");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("the fixture dir");
        let path = root.join("bad.png");
        std::fs::write(&path, b"not an image").expect("the fixture writes");
        set_old(&path);
        let cache_root = root.join("cache");
        let tier = DiskTier::open(cache_root, DISK_BUDGET).expect("the cache tier opens");
        let mut cache = ThumbnailCache::new(1 << 20, 8, Some(tier));
        cache.set_mode(CacheMode::Disk);
        let cache = Arc::new(Mutex::new(cache));
        let request = request(&path, 1);
        let key = request.plan.key().cloned().expect("the request is keyed");
        let disk_path = cache.lock().expect("the cache locks").disk().expect("the tier stays").path_for(&key);
        std::fs::write(&disk_path, b"not a thumbnail").expect("the corrupt entry writes");
        let (sink, receiver) = channel_sink();
        let cpu = Arc::new(CpuPool::new(1));
        let gate = Arc::new(Gate::new(1));
        let pool = super::new(1, &cache, None, &cpu, &gate, &sink);

        enqueue(&pool, request);
        let result = receiver.recv_timeout(Duration::from_secs(10)).expect("the request settles");

        assert!(matches!(result.outcome, ThumbnailOutcome::Failed { .. }), "the corrupt source does not decode");
        assert!(!disk_path.exists(), "the corrupt disk entry is removed instead of re-read forever");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_in_flight_key_blocks_a_second_claim_until_it_settles() {
        let inflight = super::InFlight::default();
        let key = ThumbnailKey::new(
            PathBuf::from("a.png"),
            None,
            10,
            ThumbnailBox::from_cells(4, 2, 8, 16),
            ThumbnailKind::Image,
        );
        let guard = inflight.begin(&key).expect("the first request claims the key");
        assert!(inflight.begin(&key).is_none(), "the second request joins instead of decoding");

        let (sender, receiver) = std::sync::mpsc::channel();
        let waiting = inflight.clone();
        let waited_key = key.clone();
        let worker = std::thread::spawn(move || {
            waiting.wait(&waited_key);
            let _ = sender.send(());
        });
        assert!(receiver.recv_timeout(Duration::from_millis(100)).is_err(), "the waiter blocks");
        drop(guard);
        assert!(receiver.recv_timeout(Duration::from_secs(5)).is_ok(), "settling the key releases the waiter");
        let _ = worker.join();
    }

    #[test]
    fn a_cancelled_waiter_stops_waiting_for_an_in_flight_key() {
        let inflight = super::InFlight::default();
        let key = ThumbnailKey::new(
            PathBuf::from("a.png"),
            None,
            10,
            ThumbnailBox::from_cells(4, 2, 8, 16),
            ThumbnailKind::Image,
        );
        let guard = inflight.begin(&key).expect("the first request claims the key");
        let live = Live::new(SlotToken::new());
        let cancelled = live.clone();
        let waiting = inflight.clone();
        let waited_key = key.clone();
        let (sender, receiver) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            waiting.wait_until(&waited_key, &cancelled);
            let _ = sender.send(());
        });
        assert!(receiver.recv_timeout(Duration::from_millis(20)).is_err(), "the waiter blocks while owned");
        live.cancel();
        assert!(
            receiver.recv_timeout(Duration::from_secs(2)).is_ok(),
            "cancelling the waiter releases it before the holder settles"
        );
        drop(guard);
        let _ = worker.join();
    }

    #[test]
    fn a_cancelled_budget_waiter_returns_without_reserving() {
        let budget = super::ByteBudget::new(8);
        let _held = budget.acquire(8);
        let live = Live::new(SlotToken::new());
        live.cancel();
        assert!(budget.acquire_live(1, &live).is_none(), "a cancelled waiter takes no reservation");
        assert_eq!(*budget.used.lock().expect("the budget locks"), 8, "the held reservation is untouched");
    }

    #[test]
    fn a_large_source_is_accounted_at_its_full_size() {
        let budget = super::ByteBudget::new(8);
        let _big = budget.acquire(16);
        assert_eq!(
            *budget.used.lock().expect("the budget locks"),
            16,
            "a source larger than the bound is charged in full while resident"
        );
    }

    #[test]
    fn the_source_byte_budget_blocks_until_reserved_bytes_release() {
        let budget = super::ByteBudget::new(8);
        let first = budget.acquire(8);
        let (sender, receiver) = std::sync::mpsc::channel();
        let waiting = Arc::clone(&budget);
        let worker = std::thread::spawn(move || {
            let _second = waiting.acquire(1);
            let _ = sender.send(());
        });
        assert!(receiver.recv_timeout(Duration::from_millis(100)).is_err(), "the second reservation waits");
        drop(first);
        assert!(receiver.recv_timeout(Duration::from_secs(5)).is_ok(), "releasing the bytes unblocks it");
        let _ = worker.join();
    }

    #[test]
    fn one_source_larger_than_the_budget_runs_alone_instead_of_deadlocking() {
        let budget = super::ByteBudget::new(8);
        let big = budget.acquire(16);
        let (sender, receiver) = std::sync::mpsc::channel();
        let waiting = Arc::clone(&budget);
        let worker = std::thread::spawn(move || {
            let _second = waiting.acquire(1);
            let _ = sender.send(());
        });
        assert!(
            receiver.recv_timeout(Duration::from_millis(100)).is_err(),
            "a single over-budget request is admitted only when nothing is resident"
        );
        drop(big);
        assert!(receiver.recv_timeout(Duration::from_secs(5)).is_ok());
        let _ = worker.join();
    }

    #[test]
    fn a_source_that_grew_past_its_statted_size_is_refused() {
        let root = temp_root("grown");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("the fixture dir");
        let path = root.join("a.png");
        std::fs::write(&path, b"1234").expect("the fixture writes");
        let statted = std::fs::metadata(&path).expect("the fixture stats").len();
        std::fs::write(&path, b"12345678").expect("the fixture grows");
        assert!(
            super::read_source(&path, statted).is_none(),
            "a read never allocates past the stat size the source budget reserved"
        );
        assert!(super::read_source(&path, 8).is_some(), "the grown size reads whole");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_cancel_while_waiting_on_the_gate_settles_nothing() {
        let root = temp_root("cancel-gated");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("the fixture dir");
        let path = root.join("a.png");
        std::fs::write(&path, png(40)).expect("the fixture writes");
        set_old(&path);
        let cache = Arc::new(Mutex::new(ThumbnailCache::new(1 << 20, 8, None)));
        let cpu = Arc::new(CpuPool::new(1));
        let gate = Arc::new(Gate::new(1));
        let held = gate.acquire();
        let (sink, receiver) = channel_sink();
        let pool = super::new(1, &cache, None, &cpu, &gate, &sink);

        let request = request(&path, 1);
        let live = request.live.clone();
        enqueue(&pool, request);
        for _ in 0..500 {
            if pool.queued() == 0 && pool.phase() == crate::work::PhaseView::Running {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        // The worker is blocked on the held permit. Cancel it before it can read.
        std::thread::sleep(Duration::from_millis(20));
        live.cancel();
        drop(held);
        assert!(receiver.recv_timeout(Duration::from_millis(400)).is_err(), "the cancelled request settles nothing");
        let cache = cache.lock().expect("the cache locks");
        assert!(cache.is_empty(), "the cancelled request writes no pixels");
        assert_eq!(cache.failures_len(), 0, "the cancelled request stores no sentinel");
        let _ = std::fs::remove_dir_all(&root);
    }
}
