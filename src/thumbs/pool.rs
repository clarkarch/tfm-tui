//! The priority worker pool.
//!
//! ## States
//!
//! - `Idle` has an empty queue and no runnable work.
//! - `Running` has queued work or a worker in flight.
//! - `Stopped` refuses new work and lets the workers exit.
//!
//! ## Events
//!
//! - `enqueue` pushes one request and wakes one worker.
//! - `clear` drops queued requests but keeps the workers alive.
//! - `shutdown` stops the queue, wakes all workers, and joins them.
//!
//! ## Invariants
//!
//! - A `Visible` request outranks every `Backlog` request.
//! - Requests of the same rank keep their enqueue order.
//! - The cache mutex is never held across a decode or a spawn.
//! - A worker that reads a cache hit still checks the failure sentinel first.

use super::cache::ThumbnailCache;
use super::{ThumbnailBox, ThumbnailKey, ThumbnailKind, ThumbnailPixels, ThumbnailSlot, decode, modified_from, video};
use std::cmp::Ordering;
use std::collections::BinaryHeap;
use std::fs;
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex};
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
    fn rank(self) -> (u8, u32) {
        match self {
            Self::Backlog => (0, u32::MAX),
            Self::Visible(index) => (1, u32::MAX.saturating_sub(index)),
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
    /// The rank.
    pub priority: ThumbnailPriority,
    /// The remaining cool-off before the run.
    pub delay: Duration,
    /// The eligible source cap in bytes.
    pub cap_bytes: u64,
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

/// A result sink. It runs on a worker thread.
pub type ThumbnailSink = Arc<dyn Fn(ThumbnailResult) + Send + Sync>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Idle,
    Running,
    Stopped,
}

struct Queued {
    seq: u64,
    request: ThumbnailRequest,
}

impl PartialEq for Queued {
    fn eq(&self, other: &Self) -> bool {
        self.seq == other.seq
    }
}

impl Eq for Queued {}

impl PartialOrd for Queued {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Queued {
    fn cmp(&self, other: &Self) -> Ordering {
        self.request.priority.rank().cmp(&other.request.priority.rank()).then_with(|| other.seq.cmp(&self.seq))
    }
}

struct Queue {
    jobs: BinaryHeap<Queued>,
    /// Workers that popped a request and have not settled it.
    working: usize,
    phase: Phase,
}

struct Shared {
    queue: Mutex<Queue>,
    wake: Condvar,
}

/// The worker pool and its shared queue.
pub struct ThumbnailPool {
    shared: Arc<Shared>,
    ffmpeg: Option<PathBuf>,
    handles: Vec<std::thread::JoinHandle<()>>,
    next_seq: u64,
}

impl std::fmt::Debug for ThumbnailPool {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ThumbnailPool")
            .field("workers", &self.handles.len())
            .field("ffmpeg", &self.ffmpeg)
            .finish_non_exhaustive()
    }
}

impl ThumbnailPool {
    /// Spawn a pool with `workers` threads.
    #[must_use]
    pub fn new(
        workers: usize,
        cache: &Arc<Mutex<ThumbnailCache>>,
        ffmpeg: Option<PathBuf>,
        sink: &ThumbnailSink,
    ) -> Self {
        let shared = Arc::new(Shared {
            queue: Mutex::new(Queue { jobs: BinaryHeap::new(), working: 0, phase: Phase::Idle }),
            wake: Condvar::new(),
        });
        let mut handles = Vec::with_capacity(workers.max(1));
        for index in 0..workers.max(1) {
            let worker_shared = Arc::clone(&shared);
            let worker_cache = Arc::clone(cache);
            let worker_ffmpeg = ffmpeg.clone();
            let worker_sink = Arc::clone(sink);
            if let Ok(handle) = std::thread::Builder::new()
                .name(format!("tfm-thumb-{index}"))
                .spawn(move || work(&worker_shared, &worker_cache, worker_ffmpeg.as_deref(), &worker_sink))
            {
                handles.push(handle);
            }
        }
        Self { shared, ffmpeg, handles, next_seq: 0 }
    }

    /// The running phase.
    #[must_use]
    pub fn phase(&self) -> PhaseView {
        match self.shared.queue.lock().map(|queue| queue.phase) {
            Ok(Phase::Running) => PhaseView::Running,
            Ok(Phase::Stopped) => PhaseView::Stopped,
            Ok(Phase::Idle) | Err(_) => PhaseView::Idle,
        }
    }

    /// The queued request count.
    #[must_use]
    pub fn queued(&self) -> usize {
        self.shared.queue.lock().map_or(0, |queue| queue.jobs.len())
    }

    /// Push one request.
    pub fn enqueue(&mut self, request: ThumbnailRequest) {
        let Ok(mut queue) = self.shared.queue.lock() else {
            return;
        };
        if queue.phase == Phase::Stopped {
            return;
        }
        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1);
        queue.jobs.push(Queued { seq, request });
        queue.phase = Phase::Running;
        drop(queue);
        self.shared.wake.notify_one();
    }

    /// Drop every queued request. In-flight results still settle.
    pub fn clear(&self) {
        let Ok(mut queue) = self.shared.queue.lock() else {
            return;
        };
        queue.jobs.clear();
        if queue.working == 0 && queue.phase == Phase::Running {
            queue.phase = Phase::Idle;
        }
    }

    /// Stop the queue, wake every worker, and join them.
    pub fn shutdown(&mut self) {
        if let Ok(mut queue) = self.shared.queue.lock() {
            queue.phase = Phase::Stopped;
            queue.jobs.clear();
        }
        self.shared.wake.notify_all();
        for handle in self.handles.drain(..) {
            let _ = handle.join();
        }
    }
}

impl Drop for ThumbnailPool {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// The public phase view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhaseView {
    /// No runnable work.
    Idle,
    /// Work is queued or in flight.
    Running,
    /// The pool will not accept work.
    Stopped,
}

fn work(
    shared: &Arc<Shared>,
    cache: &Arc<Mutex<ThumbnailCache>>,
    ffmpeg: Option<&std::path::Path>,
    sink: &ThumbnailSink,
) {
    loop {
        let job = {
            let Ok(mut queue) = shared.queue.lock() else {
                return;
            };
            loop {
                if queue.phase == Phase::Stopped {
                    return;
                }
                if let Some(job) = queue.jobs.pop() {
                    queue.working = queue.working.saturating_add(1);
                    break job;
                }
                if queue.working == 0 {
                    queue.phase = Phase::Idle;
                }
                let Ok(next) = shared.wake.wait(queue) else {
                    return;
                };
                queue = next;
            }
        };
        process(job.request, cache, ffmpeg, sink);
        if let Ok(mut queue) = shared.queue.lock() {
            queue.working = queue.working.saturating_sub(1);
            if queue.working == 0 && queue.jobs.is_empty() && queue.phase != Phase::Stopped {
                queue.phase = Phase::Idle;
            }
        }
    }
}

#[allow(clippy::too_many_lines, reason = "one request's cache, disk, decode, and settle path in order")]
fn process(
    request: ThumbnailRequest,
    cache: &Arc<Mutex<ThumbnailCache>>,
    ffmpeg: Option<&std::path::Path>,
    sink: &SenderSink,
) {
    if !request.delay.is_zero() {
        std::thread::sleep(request.delay);
    }
    let fail_key = |key: ThumbnailKey| {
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
    };

    let Ok(metadata) = fs::metadata(&request.path) else {
        fail_key(request.planned_key.clone());
        return;
    };
    let size = metadata.len();
    if size == 0 || size > request.cap_bytes {
        fail_key(request.planned_key.clone());
        return;
    }
    let key = ThumbnailKey::new(
        request.path.clone(),
        modified_from(metadata.modified().ok()),
        size,
        request.box_pixels,
        request.kind,
    );

    let (disk, mode) =
        cache.lock().map_or((None, super::CacheMode::Off), |cache| (cache.disk().cloned(), cache.mode()));
    {
        let Ok(mut cache) = cache.lock() else {
            return;
        };
        if cache.is_failed(&key) {
            drop(cache);
            (sink)(ThumbnailResult {
                token: request.token,
                slot: request.slot,
                path: request.path.clone(),
                planned_key: request.planned_key.clone(),
                box_pixels: request.box_pixels,
                outcome: ThumbnailOutcome::Failed { key },
            });
            return;
        }
        if let Some(pixels) = cache.get(&key) {
            drop(cache);
            (sink)(ThumbnailResult {
                token: request.token,
                slot: request.slot,
                path: request.path.clone(),
                planned_key: request.planned_key.clone(),
                box_pixels: request.box_pixels,
                outcome: ThumbnailOutcome::Ready { key, pixels },
            });
            return;
        }
    }
    if mode == super::CacheMode::Disk
        && let Some(disk) = disk.as_ref()
        && let Ok(Some(pixels)) = disk.read(&key)
    {
        let pixels = Arc::new(pixels);
        if let Ok(mut cache) = cache.lock() {
            cache.insert(key.clone(), Arc::clone(&pixels));
        }
        (sink)(ThumbnailResult {
            token: request.token,
            slot: request.slot,
            path: request.path.clone(),
            planned_key: request.planned_key.clone(),
            box_pixels: request.box_pixels,
            outcome: ThumbnailOutcome::Ready { key, pixels },
        });
        return;
    }

    let bytes = match fs::read(&request.path) {
        Ok(bytes) if u64::try_from(bytes.len()).unwrap_or(u64::MAX) <= request.cap_bytes => bytes,
        _ => {
            fail_key(key);
            return;
        }
    };
    let decoded = match request.kind {
        ThumbnailKind::Image => decode::decode(&bytes, request.box_pixels).map_err(|error| error.reason().to_owned()),
        ThumbnailKind::Video => match ffmpeg {
            Some(ffmpeg) => video::extract(ffmpeg, &request.path, request.box_pixels, video::VIDEO_DEADLINE)
                .map_err(|error| error.reason().to_owned())
                .and_then(|frame| {
                    decode::decode(&frame, request.box_pixels).map_err(|error| error.reason().to_owned())
                }),
            None => Err("ffmpeg is unavailable".to_owned()),
        },
    };
    match decoded {
        Ok(pixels) => {
            let pixels = Arc::new(pixels);
            if let Ok(mut cache) = cache.lock() {
                cache.insert(key.clone(), Arc::clone(&pixels));
            }
            if mode == super::CacheMode::Disk
                && let Some(disk) = disk.as_ref()
            {
                let _ = disk.write(&key, &pixels);
            }
            (sink)(ThumbnailResult {
                token: request.token,
                slot: request.slot,
                path: request.path,
                planned_key: request.planned_key,
                box_pixels: request.box_pixels,
                outcome: ThumbnailOutcome::Ready { key, pixels },
            });
        }
        Err(_) => fail_key(key),
    }
}

/// The sink type alias as a reference to avoid repeating the long bound.
type SenderSink = ThumbnailSink;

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
    use super::{Queued, ThumbnailPriority, ThumbnailRequest};
    use crate::thumbs::{ThumbnailBox, ThumbnailKey, ThumbnailKind};
    use std::collections::BinaryHeap;
    use std::path::PathBuf;
    use std::time::Duration;

    fn request(token: u64, priority: ThumbnailPriority) -> ThumbnailRequest {
        let key = ThumbnailKey::new(
            PathBuf::from(format!("{token}.png")),
            Some(Duration::ZERO),
            1,
            ThumbnailBox::clamped(2, 2),
            ThumbnailKind::Image,
        );
        ThumbnailRequest {
            token,
            slot: crate::thumbs::ThumbnailSlot { view: crate::browser::ViewMode::Grid, index: 0 },
            path: key.path().to_owned(),
            kind: ThumbnailKind::Image,
            planned_key: key,
            box_pixels: ThumbnailBox::clamped(2, 2),
            priority,
            delay: Duration::ZERO,
            cap_bytes: 1024,
        }
    }

    fn drain(request: Vec<ThumbnailRequest>) -> Vec<u64> {
        let mut heap = BinaryHeap::new();
        for (seq, request) in request.into_iter().enumerate() {
            heap.push(Queued { seq: u64::try_from(seq).expect("small"), request });
        }
        let mut order = Vec::new();
        while let Some(job) = heap.pop() {
            order.push(job.request.token);
        }
        order
    }

    #[test]
    fn visible_requests_outrank_the_backlog() {
        let order = drain(vec![
            request(1, ThumbnailPriority::Backlog),
            request(2, ThumbnailPriority::Visible(4)),
            request(3, ThumbnailPriority::Visible(0)),
            request(4, ThumbnailPriority::Backlog),
        ]);
        assert_eq!(order, vec![3, 2, 1, 4]);
    }

    #[test]
    fn shutdown_stops_the_queue_and_joins_the_workers() {
        use super::{PhaseView, ThumbnailPool, channel_sink};
        use crate::thumbs::cache::ThumbnailCache;
        use std::sync::{Arc, Mutex};

        let cache = Arc::new(Mutex::new(ThumbnailCache::new(1024, 4, None)));
        let (sink, _receiver) = channel_sink();
        let mut pool = ThumbnailPool::new(2, &cache, None, &sink);
        assert_eq!(pool.phase(), PhaseView::Idle);
        let mut job = request(1, ThumbnailPriority::Visible(0));
        job.delay = Duration::from_millis(150);
        pool.enqueue(job);
        assert_eq!(pool.phase(), PhaseView::Running, "queued or in-flight work is running");
        pool.shutdown();
        assert_eq!(pool.phase(), PhaseView::Stopped);
        pool.enqueue(request(2, ThumbnailPriority::Backlog));
        assert_eq!(pool.queued(), 0, "a stopped pool refuses work");
    }

    #[test]
    fn the_same_rank_stays_stable() {
        let order = drain(vec![
            request(1, ThumbnailPriority::Visible(2)),
            request(2, ThumbnailPriority::Visible(2)),
            request(3, ThumbnailPriority::Visible(2)),
        ]);
        assert_eq!(order, vec![1, 2, 3], "equal ranks keep enqueue order");
    }
}
