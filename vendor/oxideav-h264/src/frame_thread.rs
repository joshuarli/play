//! Frame-level threading support.
//!
//! With a worker budget above one the decoder overlaps the decoding of
//! several pictures (§8 decoding process, applied per picture in
//! decoding order):
//!
//! * the decoder thread runs everything that later pictures' decoding
//!   depends on in decoding order — §8.2.1 POC, §8.2.4 reference lists,
//!   §8.2.5 marking, §C.4 output ordering — and inserts each picture
//!   into the reference store as its slices finish arriving, so later
//!   decoding-order work proceeds while samples complete;
//! * the picture's job on the pool then runs one fused walk per slice:
//!   the §7.3.4 entropy parse of each macroblock, its §8.4.1 motion
//!   derivation, its §8.4.2 / §8.5 reconstruction and the §8.7
//!   deblocking, row band by row band. A finished row band is
//!   published ([`SharedPlanes`]) for the pictures that reference it:
//!   a row of a later picture waits only for the reference rows its
//!   motion vectors actually reach.
//!
//! Every picture is reconstructed by the same per-macroblock processes
//! as the single-threaded decoder, so the output is identical for every
//! budget.

use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

#[cfg(feature = "registry")]
use oxideav_core::VideoFrame;

use crate::mc::PlaneSrc;
use crate::picture::MotionGrids;
use crate::sample_plane::Samples;

/// How a picture's frame-threaded job ended. The closed set was
/// previously encoded through `done: bool` and output presence, which
/// made a content-dropped picture indistinguishable from a succeeded
/// one anywhere the output frame was not the question — reference
/// materialization above all.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum JobOutcome {
    /// The picture reconstructed fully and carries its output frame.
    Succeeded,
    /// The picture's content could not be fully reconstructed (a slice
    /// or a reference picture failed): the coverage-drop semantics
    /// serial pictures apply at finalize — silent, no error.
    ContentDropped,
    /// The worker itself failed (a panic) — not stream content.
    Failed,
}

/// One macroblock row of a picture's derived motion (§8.4.1 output),
/// published progressively at row granularity. Temporal-direct
/// dependents consume the co-located row as soon as it exists instead
/// of waiting for the reference picture's whole derivation — the
/// whole-picture `motion` OnceLock remains for the finalize path.
pub(crate) struct MotionBand {
    /// `mv_l0` / `mv_l1` hold 16 entries per macroblock of the row in
    /// raster order; the ref-index grids 4 and `is_intra` 1.
    pub(crate) mv_l0: Vec<(i16, i16)>,
    pub(crate) mv_l1: Vec<(i16, i16)>,
    pub(crate) ref_l0: Vec<i8>,
    pub(crate) ref_l1: Vec<i8>,
    pub(crate) is_intra: Vec<bool>,
}

/// The sample planes of a picture being reconstructed on the worker
/// pool, published one macroblock row (16 luma rows, `MbHeightC`
/// chroma rows) at a time, plus its finished output frame.
#[doc(hidden)] // internal — frame-threading plumbing
pub struct SharedPlanes {
    width: usize,
    height: usize,
    chroma_width: usize,
    chroma_height: usize,
    /// Chroma rows per macroblock row (0 for monochrome).
    chroma_band_rows: usize,
    luma: Vec<OnceLock<Samples>>,
    cb: Vec<OnceLock<Samples>>,
    cr: Vec<OnceLock<Samples>>,
    /// Number of bands published, or `usize::MAX` once the job failed.
    progress: Mutex<usize>,
    cond: Condvar,
    /// Per-row motion publication parallel to `luma` (band `b` is set
    /// before `progress` passes it, so [`Self::wait_band`] implies it).
    motion_bands: Vec<OnceLock<MotionBand>>,
    /// The §C.4 output frame, set when the whole picture is done.
    #[cfg(feature = "registry")]
    output: Mutex<Option<VideoFrame>>,
    done: OnceLock<JobOutcome>,
    /// The picture's §8.4.1 motion, set once the job derived it (the
    /// co-located motion of later B slices).
    motion: OnceLock<Arc<MotionGrids>>,
}

impl SharedPlanes {
    pub(crate) fn new(
        width: usize,
        height: usize,
        chroma_width: usize,
        chroma_height: usize,
        chroma_band_rows: usize,
    ) -> Self {
        let bands = height.div_ceil(16);
        let mk = || (0..bands).map(|_| OnceLock::new()).collect::<Vec<_>>();
        Self {
            width,
            height,
            chroma_width,
            chroma_height,
            chroma_band_rows,
            luma: mk(),
            cb: mk(),
            cr: mk(),
            motion_bands: (0..bands).map(|_| OnceLock::new()).collect(),
            progress: Mutex::new(0),
            cond: Condvar::new(),
            #[cfg(feature = "registry")]
            output: Mutex::new(None),
            done: OnceLock::new(),
            motion: OnceLock::new(),
        }
    }

    /// Publish the picture's motion.
    pub(crate) fn set_motion(&self, m: MotionGrids) {
        let _ = self.motion.set(Arc::new(m));
        let _g = self.progress.lock().unwrap_or_else(|e| e.into_inner());
        self.cond.notify_all();
    }

    /// Block until the picture's motion is published; `None` when the
    /// job producing it failed.
    pub(crate) fn wait_motion(&self) -> Option<Arc<MotionGrids>> {
        let mut g = self.progress.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(m) = self.motion.get() {
                return Some(m.clone());
            }
            if *g == usize::MAX || self.done.get().is_some() {
                return self.motion.get().cloned();
            }
            g = self.cond.wait(g).unwrap_or_else(|e| e.into_inner());
        }
    }

    /// Number of macroblock-row bands.
    pub(crate) fn bands(&self) -> usize {
        self.luma.len()
    }

    /// The luma plane (every band read must be published).
    pub(crate) fn luma_src(&self) -> PlaneSrc<'_> {
        PlaneSrc::Banded {
            bands: &self.luma,
            band_rows: 16,
            width: self.width,
            height: self.height,
        }
    }

    /// Chroma plane `plane` (0 = Cb, 1 = Cr).
    pub(crate) fn chroma_src(&self, plane: u8) -> PlaneSrc<'_> {
        PlaneSrc::Banded {
            bands: if plane == 0 { &self.cb } else { &self.cr },
            band_rows: self.chroma_band_rows.max(1),
            width: self.chroma_width,
            height: self.chroma_height,
        }
    }

    /// Publish band `b` from the picture's planes (`luma` /
    /// `cb` / `cr` are whole row-major planes).
    pub(crate) fn publish(&self, b: usize, luma: &Samples, cb: &Samples, cr: &Samples) {
        let w = self.width;
        let l0 = (16 * b).min(self.height);
        let l1 = (16 * b + 16).min(self.height);
        let _ = self.luma[b].set(luma.slice(l0 * w..l1 * w).to_plane());
        if self.chroma_band_rows > 0 {
            let cw = self.chroma_width;
            let c0 = (self.chroma_band_rows * b).min(self.chroma_height);
            let c1 = (self.chroma_band_rows * (b + 1)).min(self.chroma_height);
            let _ = self.cb[b].set(cb.slice(c0 * cw..c1 * cw).to_plane());
            let _ = self.cr[b].set(cr.slice(c0 * cw..c1 * cw).to_plane());
        }
        let mut p = self.progress.lock().unwrap_or_else(|e| e.into_inner());
        if *p != usize::MAX && *p < b + 1 {
            *p = b + 1;
        }
        drop(p);
        self.cond.notify_all();
    }

    /// Publish row `b`'s derived motion. Must precede the matching
    /// pixel-band publication so a passed [`Self::wait_band`] implies
    /// the motion row is visible.
    pub(crate) fn set_motion_band(&self, b: usize, band: MotionBand) {
        let _ = self.motion_bands[b].set(band);
    }

    /// Row `b`'s motion once published (acquire-fast path, no lock).
    pub(crate) fn motion_band(&self, b: usize) -> Option<&MotionBand> {
        self.motion_bands.get(b)?.get()
    }

    /// The luma-plane width in macroblocks.
    pub(crate) fn width_in_mbs(&self) -> usize {
        self.width.div_ceil(16)
    }

    /// Block until bands `0..=b` are published. `false` when the job
    /// producing them failed.
    pub(crate) fn wait_band(&self, b: usize) -> bool {
        let b = b.min(self.bands().saturating_sub(1));
        let mut p = self.progress.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if *p == usize::MAX {
                return false;
            }
            if *p > b {
                return true;
            }
            p = self.cond.wait(p).unwrap_or_else(|e| e.into_inner());
        }
    }

    /// Mark the job failed (a worker panicked): wakes every waiter.
    pub(crate) fn abort(&self) {
        *self.progress.lock().unwrap_or_else(|e| e.into_inner()) = usize::MAX;
        let _ = self.done.set(JobOutcome::Failed);
        self.cond.notify_all();
    }

    /// The picture's content could not be fully reconstructed (a slice
    /// or a reference picture failed): every waiter fails as with
    /// [`Self::abort`], but the output verdict is the coverage drop
    /// serial pictures apply at finalize — the picture is skipped
    /// silently rather than reported as a reconstruction error.
    pub(crate) fn fail_content(&self) {
        *self.progress.lock().unwrap_or_else(|e| e.into_inner()) = usize::MAX;
        let _ = self.done.set(JobOutcome::ContentDropped);
        self.cond.notify_all();
    }

    /// Store the finished output frame and mark the picture done.
    #[cfg(feature = "registry")]
    pub(crate) fn finish(&self, frame: VideoFrame) {
        *self.output.lock().unwrap_or_else(|e| e.into_inner()) = Some(frame);
        let _ = self.done.set(JobOutcome::Succeeded);
        let _g = self.progress.lock().unwrap_or_else(|e| e.into_inner());
        self.cond.notify_all();
    }

    /// `Some(outcome)` once the job ended.
    pub(crate) fn is_done(&self) -> Option<JobOutcome> {
        self.done.get().copied()
    }

    /// Block until the job ended; how it ended.
    pub(crate) fn wait_done(&self) -> JobOutcome {
        let mut g = self.progress.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(&outcome) = self.done.get() {
                return outcome;
            }
            g = self.cond.wait(g).unwrap_or_else(|e| e.into_inner());
        }
    }

    /// Take the output frame (after [`Self::wait_done`]).
    #[cfg(feature = "registry")]
    pub(crate) fn take_output(&self) -> Option<VideoFrame> {
        self.output.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    /// Assemble the whole picture's planes (after [`Self::wait_done`]).
    /// `None` for a plane none of whose bands was published.
    pub(crate) fn assemble(&self) -> (Option<Samples>, Option<Samples>, Option<Samples>) {
        let cat = |v: &[OnceLock<Samples>]| {
            let mut out: Option<Samples> = None;
            for b in v {
                if let Some(b) = b.get() {
                    out.get_or_insert_with(|| b.empty_like())
                        .extend_from(b.as_ref());
                }
            }
            out
        };
        (cat(&self.luma), cat(&self.cb), cat(&self.cr))
    }
}

/// A count of finished picture jobs the decoder thread can wait on (it
/// waits for any picture slot to free, not for one in particular).
#[derive(Default)]
pub(crate) struct JobsFinished {
    count: Mutex<u64>,
    cond: Condvar,
}

impl JobsFinished {
    /// The current count.
    pub(crate) fn get(&self) -> u64 {
        *self.count.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Record a finished job.
    pub(crate) fn bump(&self) {
        *self.count.lock().unwrap_or_else(|e| e.into_inner()) += 1;
        self.cond.notify_all();
    }

    /// Block until the count differs from `seen`.
    pub(crate) fn wait_past(&self, seen: u64) {
        let mut c = self.count.lock().unwrap_or_else(|e| e.into_inner());
        while *c == seen {
            c = self.cond.wait(c).unwrap_or_else(|e| e.into_inner());
        }
    }
}


type Task = Box<dyn FnOnce() + Send>;

struct PoolQueue {
    /// Picture reconstruction jobs.
    tasks: VecDeque<Task>,
    shutdown: bool,
}

struct PoolShared {
    queue: Mutex<PoolQueue>,
    cond: Condvar,
}

/// A fixed set of worker threads running queued tasks in submission
/// order. A picture job only ever waits on pictures submitted before
/// it, so the pool cannot deadlock.
pub(crate) struct Pool {
    shared: Arc<PoolShared>,
    workers: Vec<std::thread::JoinHandle<()>>,
}

// The pool's state is its task queue (behind a mutex) and the worker
// handles; nothing a caller observes can be left half-updated by a panic
// unwinding through the decoder, which kept the decoder unwind-safe
// before it owned a pool.
impl std::panic::UnwindSafe for Pool {}
impl std::panic::RefUnwindSafe for Pool {}

impl Pool {
    pub(crate) fn new(threads: usize) -> Self {
        let shared = Arc::new(PoolShared {
            queue: Mutex::new(PoolQueue {
                tasks: VecDeque::new(),
                shutdown: false,
            }),
            cond: Condvar::new(),
        });
        let workers = (0..threads.max(1))
            .map(|i| {
                let shared = shared.clone();
                std::thread::Builder::new()
                    .name(format!("h264-dec-{i}"))
                    .spawn(move || {
                        loop {
                            let task = {
                                let mut q = shared.queue.lock().unwrap_or_else(|e| e.into_inner());
                                loop {
                                    if let Some(t) = q.tasks.pop_front() {
                                        break Some(t);
                                    }
                                    if q.shutdown {
                                        break None;
                                    }
                                    q = shared.cond.wait(q).unwrap_or_else(|e| e.into_inner());
                                }
                            };
                            match task {
                                Some(t) => t(),
                                None => return,
                            }
                        }
                    })
                    .expect("spawn h264 decode worker")
            })
            .collect();
        Self { shared, workers }
    }

    pub(crate) fn threads(&self) -> usize {
        self.workers.len()
    }

    /// Queue a picture job.
    pub(crate) fn spawn(&self, f: impl FnOnce() + Send + 'static) {
        let mut q = self.shared.queue.lock().unwrap_or_else(|e| e.into_inner());
        q.tasks.push_back(Box::new(f));
        drop(q);
        self.shared.cond.notify_one();
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        self.shared
            .queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .shutdown = true;
        self.shared.cond.notify_all();
        for w in self.workers.drain(..) {
            let _ = w.join();
        }
    }
}

/// Run `f` as the job producing `planes`: a panic marks the planes
/// failed (waking their waiters) instead of leaving them hanging.
pub(crate) fn run_job(planes: &SharedPlanes, f: impl FnOnce()) {
    if catch_unwind(AssertUnwindSafe(f)).is_err() {
        planes.abort();
    }
}

// ---------------------------------------------------------------------
// The sample stage of a picture
// ---------------------------------------------------------------------

use crate::picture::Picture;
use crate::ref_store::RefPicProvider;

/// One reference-list entry for the sample stage: the picture (its
/// metadata, and its samples unless `planes` is set) and, for a
/// picture still being reconstructed, its published planes.
#[derive(Clone)]
pub(crate) struct FtRef {
    pub(crate) pic: Arc<Picture>,
    pub(crate) planes: Option<Arc<SharedPlanes>>,
}

/// The reference lists of one slice, owned, for the sample stage on a
/// pool worker. Mirrors what the decoder thread's provider answers for
/// the queries §8.4.2 makes.
/// The (top, bottom) stored fields of a complementary field pair.
pub(crate) type FieldPair = (Arc<Picture>, Arc<Picture>);

#[derive(Default)]
pub(crate) struct FtProvider {
    pub(crate) refs: [Vec<Option<FtRef>>; 2],
    pub(crate) parities: [Vec<Option<u8>>; 2],
    pub(crate) focs: [Vec<(i32, i32)>; 2],
    /// §8.4.1.2 metadata of the lists (as the decoder thread's provider
    /// answers it): list-0 order counts, long-term flags, DPB keys and
    /// frame-unit keys, and the two fields of a complementary field
    /// pair entry.
    pub(crate) pocs_0: Vec<i32>,
    pub(crate) longterm: [Vec<bool>; 2],
    pub(crate) keys: [Vec<u32>; 2],
    pub(crate) unit_keys: [Vec<u32>; 2],
    pub(crate) pair_fields: [Vec<Option<FieldPair>>; 2],
    /// Set when a progressive co-located motion wait fails — the
    /// reference picture's job content-failed, so the slices deriving
    /// from it cannot be faithful. The fused walk observes this per
    /// macroblock and fails the slice, the same coverage drop as a
    /// pixel-band wait failure. Per-job state: the provider never
    /// leaves its worker thread.
    pub(crate) colocated_failed: std::cell::Cell<bool>,
}

impl FtProvider {
    /// Give `RefPicList1[ 0 ]` — the co-located picture of §8.4.1.2 —
    /// its motion when it is a picture of the pool (waiting for its job
    /// to derive it). `false` when that job failed.
    pub(crate) fn resolve_colocated_motion(&mut self) -> bool {
        let Some(Some(r)) = self.refs[1].first_mut() else {
            return true;
        };
        let Some(planes) = r.planes.as_ref() else {
            return true;
        };
        match planes.wait_motion() {
            Some(m) => {
                let mut pic = (*r.pic).clone();
                pic.set_motion(&m);
                r.pic = Arc::new(pic);
                true
            }
            None => false,
        }
    }
}

impl RefPicProvider for FtProvider {
    fn ref_pic(&self, list: u8, idx: u32) -> Option<&Picture> {
        let l = self.refs.get(list as usize)?;
        l.get(idx as usize)?.as_ref().map(|r| &*r.pic)
    }

    fn ref_field_parity(&self, list: u8, idx: u32) -> Option<u8> {
        self.parities
            .get(list as usize)?
            .get(idx as usize)
            .copied()
            .flatten()
    }

    fn ref_entry_unit_focs(&self, list: u8, idx: u32) -> Option<(i32, i32)> {
        self.focs.get(list as usize)?.get(idx as usize).copied()
    }

    fn ref_planes(&self, list: u8, idx: u32) -> Option<&SharedPlanes> {
        let l = self.refs.get(list as usize)?;
        l.get(idx as usize)?.as_ref()?.planes.as_deref()
    }

    fn ref_list_0_pocs(&self) -> &[i32] {
        &self.pocs_0
    }

    fn ref_list_0_longterm(&self) -> &[bool] {
        &self.longterm[0]
    }

    fn ref_list_1_longterm(&self) -> &[bool] {
        &self.longterm[1]
    }

    fn ref_list_0_keys(&self) -> &[u32] {
        &self.keys[0]
    }

    fn ref_list_0_unit_keys(&self) -> &[u32] {
        &self.unit_keys[0]
    }

    fn ref_list_0_parities(&self) -> &[Option<u8>] {
        &self.parities[0]
    }

    fn ref_entry_identity(&self, list: u8, idx: u32) -> Option<(u32, Option<u8>, u32)> {
        let l = list as usize;
        let key = *self.keys.get(l)?.get(idx as usize)?;
        let parity = self.parities[l].get(idx as usize).copied().flatten();
        let unit = self.unit_keys[l].get(idx as usize).copied().unwrap_or(key);
        Some((key, parity, unit))
    }

    fn ref_pair_field(&self, list: u8, idx: u32, bottom: bool) -> Option<&Picture> {
        let (top, bot) = self
            .pair_fields
            .get(list as usize)?
            .get(idx as usize)?
            .as_ref()?;
        Some(if bottom { bot } else { top })
    }

    fn colocated_motion(
        &self,
        col_pic: &Picture,
        l1: bool,
        mb_addr: u32,
        blk4: usize,
    ) -> Option<((i16, i16), i8, bool)> {
        // Progressive resolution applies when colPic is the
        // frame-threaded RefPicList1[0] picture itself — identity by
        // allocation address. FT-eligible content is frame-only, so
        // colPic never resolves to a pair field here; anything else
        // falls back to the clone's grids (empty in the progressive
        // design — the conservative failure path).
        let ft = self
            .refs
            .get(1)?
            .first()?
            .as_ref()
            .filter(|r| r.planes.is_some() && std::ptr::eq(&*r.pic, col_pic));
        let Some(r) = ft else {
            return if l1 {
                col_pic.colocated_l1(mb_addr, blk4)
            } else {
                col_pic.colocated_l0(mb_addr, blk4)
            };
        };
        let planes = r.planes.as_ref()?;
        let mbw = planes.width_in_mbs();
        if mbw == 0 {
            return None;
        }
        let band = (mb_addr as usize) / mbw;
        // Fast path first: a published band never unpublishes, so the
        // OnceLock read needs no lock. The slow path blocks until the
        // reference picture's row completes — row-granular instead of
        // the whole-picture wait this replaces.
        if planes.motion_band(band).is_none() && !planes.wait_band(band) {
            self.colocated_failed.set(true);
            return None;
        }
        let m = planes.motion_band(band)?;
        let local = (mb_addr as usize) - band * mbw;
        let (mvs, refs) = if l1 { (&m.mv_l1, &m.ref_l1) } else { (&m.mv_l0, &m.ref_l0) };
        let mv = *mvs.get(local * 16 + blk4)?;
        let ri = *refs.get(local * 4 + blk4 / 4)?;
        let is_intra = m.is_intra.get(local).copied().unwrap_or(false);
        Some((mv, ri, is_intra))
    }

    fn ft_colocated_failed(&self) -> bool {
        self.colocated_failed.get()
    }
}
