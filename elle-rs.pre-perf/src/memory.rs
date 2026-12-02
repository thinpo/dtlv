//! Safe, deterministic mirror of the documented elle memory-management subsystem
//! (FR-MEM-01..09, NFR-02/05/06).
//!
//! This module models the *observable* behaviour of the native allocator without
//! performing any of its raw-pointer work.  In the original runtime
//! `_ktn` (`0x1000fb458`) carves objects out of segregated-fit LIFO bins,
//! `_sn` (`0x1000fca90`) interns symbols through CRC32C and a 64-bucket table,
//! and `_r0`/`_r1` maintain dual-path atomic reference counts.  Here the same
//! bin arithmetic, element-size lookup, CRC32C hash, bucket layout and
//! immortal-refcount sentinel are reproduced with `usize`/`AtomicI32` and
//! `Vec`, so no `unsafe`, no `mmap`, and no alignment arithmetic is required.
//!
//! Requirement map:
//! * [`SIZE_TABLE`], [`elem_size`] — FR-MEM-02 (76 entry element-size table, else 8).
//! * [`BUCKET_COUNT`], [`bucket_for`] — FR-MEM-01 (`bin = 0x3c - clz(...)` clamped to 0..12).
//! * [`AllocStats`], [`Arena::stats`] — FR-MEM-01/FR-MEM-07 statistics slots.
//! * [`Arena::alloc`] — FR-MEM-01/02/03/04 (bin selection, generic-list zeroing
//!   intent and large-block accounting; physical zeroing is implicit in `Vec`).
//! * [`Arena::free`] — FR-MEM-04/07 (recycle accounting instead of real `munmap`).
//! * [`Arena::intern`] — FR-MEM-09 (CRC32C + 64 buckets).
//! * [`is_refcounted`], [`RefCount`] — FR-MEM-06, NFR-02 (atomic updates),
//!   NFR-05 (`INT32_MIN`/-1 static objects are never freed).
//!
//! FR-MEM-04/05 and NFR-06 (real `mmap` reservations / trimming) are *modelled*:
//! large allocations are counted in [`AllocStats::large`] but no address space
//! is reserved.  See `elle-rs/README.md` for the full scope statement.

use crate::value::{Type, REFCOUNT_MASK};
use std::collections::HashSet;
use std::sync::atomic::{AtomicI32, Ordering};

/// FR-MEM-02: the 76 element sizes dumped from `size_table_1001dc99c`
/// (`elle/source/elle_recovered_tables.c`).  Native `_ktn` indexes this table
/// at `type - 1` and falls back to 8 when the type is out of range.
pub const SIZE_TABLE: [usize; 76] = [
    0, 0, 1, 2, 16, 6, 0, 0, 1, 1, 2, 0,
    4, 0, 8, 0, 4, 3, 8, 4, 1, 1, 8, 5,
    8, 0, 4, 0, 4, 0, 8, 4, 8, 0, 4, 0,
    4, 0, 4, 0, 4, 0, 4, 0, 4, 0, 4, 0,
    4, 0, 4, 0, 4, 0, 4, 0, 4, 0, 4, 0,
    4, 0, 4, 0, 4, 0, 4, 0, 4, 0, 4, 0,
    4, 0, 4, 0,
];

/// FR-MEM-01: the runtime has 13 segregated bins, numbered 0..=12.
pub const BUCKET_COUNT: usize = 13;

/// FR-MEM-01/FR-MEM-07: allocation statistics.
///
/// `allocated`/`freed` count successful `alloc`/`free` calls; `buckets[i]` is
/// the number of live allocations currently in bin `i`; `interned` counts
/// distinct interned strings; `large` counts allocations that would have taken
/// the native `sub_1000fd5b4` (mmap/aligned_alloc) path.
#[derive(Clone, Debug)]
pub struct AllocStats {
    pub allocated: u64,
    pub freed: u64,
    pub buckets: [u64; BUCKET_COUNT],
    pub interned: u64,
    pub large: u64,
}

impl Default for AllocStats {
    fn default() -> Self {
        AllocStats {
            allocated: 0,
            freed: 0,
            buckets: [0; BUCKET_COUNT],
            interned: 0,
            large: 0,
        }
    }
}

/// FR-MEM-02: `elem = (type - 1 <= 0x4b) ? size_table[type - 1] : 8`.
///
/// The safe `Type` enum is first mapped back to its q type code via
/// [`Type::code`]; a code outside the table, or a zero table entry (which the
/// native table uses for "no fixed size"), resolves to the documented default
/// of 8 bytes.
pub fn elem_size(t: Type) -> usize {
    let code = t.code();
    let idx = code - 1; // native: size_table[type - 1]
    if idx >= 0 && (idx as usize) < SIZE_TABLE.len() {
        let v = SIZE_TABLE[idx as usize];
        if v != 0 {
            return v;
        }
    }
    8
}

/// FR-MEM-01: `bin = 0x3c - clz((elem_bytes * count + 0x27) | 0xf)`, clamped
/// into `0..BUCKET_COUNT` (0..=12).
///
/// `leading_zeros` on `u64` is the ARM64/Ghidra `__builtin_clzll` used by the
/// recovered code.  The intermediate uses saturating arithmetic so oversized
/// requests clamp to the largest bin instead of wrapping around.
pub fn bucket_for(elem_bytes: usize, count: usize) -> usize {
    let total = (elem_bytes as u64).saturating_mul(count as u64);
    let adj = total.saturating_add(0x27) | 0xf;
    let clz = adj.leading_zeros() as i64;
    let bin = 0x3c_i64 - clz;
    bin.clamp(0, (BUCKET_COUNT - 1) as i64) as usize
}

/// FR-MEM-06: only types selected by mask `0x19284` carry a reference count.
///
/// `1 << qtype` is undefined for a 32-bit shift of 32 or more, so out-of-range
/// and negative type codes are rejected before shifting.
pub fn is_refcounted(qtype: i32) -> bool {
    if qtype < 0 || qtype >= 32 {
        return false;
    }
    ((1u32 << qtype) & REFCOUNT_MASK) != 0
}

/// A small, value-semantic handle returned by [`Arena::alloc`].
///
/// The native runtime returns a user pointer whose header lives 32 bytes
/// before it; this model substitutes an integer `id`, the chosen `bucket` and
/// the byte count so `free` can be checked without raw pointers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AllocRef {
    pub id: u64,
    pub bucket: usize,
    pub bytes: usize,
}

/// Safe model of the native segregated-fit arena (FR-MEM-01..04, 07, 09).
///
/// Internally: a statistics block, a 64-way `Vec<Vec<(String, u64)>>` symbol
/// table, monotonically assigned ids and a set of live allocation ids used to
/// make [`Arena::free`] idempotent and forgiving of unknown handles.
pub struct Arena {
    stats: AllocStats,
    intern_buckets: Vec<Vec<(String, u64)>>,
    next_intern_id: u64,
    next_alloc_id: u64,
    live: HashSet<u64>,
}

impl Arena {
    /// Create an empty arena (no OS resources are acquired).
    pub fn new() -> Self {
        Arena {
            stats: AllocStats::default(),
            intern_buckets: (0..64).map(|_| Vec::new()).collect(),
            next_intern_id: 1,
            next_alloc_id: 1,
            live: HashSet::new(),
        }
    }

    /// FR-MEM-01/02/03/04: model one `_ktn(type, count)` allocation.
    ///
    /// Selects the element size ([`elem_size`]), computes the bin
    /// ([`bucket_for`]), records the chunk in that bin, and flags requests
    /// whose adjusted size exceeds the native bin cutoff (0x1a) as `large`.
    /// Generic lists (`type == 0`) are logically zero-initialised already
    /// because this model stores bytes as counts, not raw memory (FR-MEM-03).
    pub fn alloc(&mut self, t: Type, count: usize) -> AllocRef {
        let elem = elem_size(t);
        let bytes = elem.saturating_mul(count);
        let bucket = bucket_for(elem, count);

        self.stats.allocated = self.stats.allocated.saturating_add(1);
        self.stats.buckets[bucket] = self.stats.buckets[bucket].saturating_add(1);
        let adj = (bytes as u64).saturating_add(0x27);
        if (adj >> 0x1a) != 0 {
            self.stats.large = self.stats.large.saturating_add(1);
        }

        let id = self.next_alloc_id;
        self.next_alloc_id = self.next_alloc_id.saturating_add(1);
        self.live.insert(id);

        AllocRef { id, bucket, bytes }
    }

    /// FR-MEM-04/07: model recycling one allocation.
    ///
    /// A handle that was never allocated here, or that was already freed, is
    /// silently ignored so callers cannot corrupt the accounting by double
    /// frees (the native `_r0` guards its immortal sentinels similarly).
    pub fn free(&mut self, r: AllocRef) {
        if self.live.remove(&r.id) {
            self.stats.freed = self.stats.freed.saturating_add(1);
            if r.bucket < BUCKET_COUNT {
                self.stats.buckets[r.bucket] = self.stats.buckets[r.bucket].saturating_sub(1);
            }
        }
    }

    /// FR-MEM-09: CRC32C (Castagnoli) + 64-bucket intern table.
    ///
    /// The recovered `_sn` uses hardware `crc32cb`; the reflected bitwise form
    /// with polynomial `0x82F6_3B78` produces the identical deterministic
    /// hash.  Bucket `h >> 26` selects one of 64 vectors.  Repeated insertion
    /// of the same string yields the same stable id, mirroring pointer
    /// interning.
    pub fn intern(&mut self, s: &str) -> u64 {
        let h = crc32c(s.as_bytes());
        let bucket = (h >> 26) as usize & 63;
        if let Some((_, id)) = self.intern_buckets[bucket]
            .iter()
            .find(|(existing, _)| existing == s)
        {
            return *id;
        }
        let id = self.next_intern_id;
        self.next_intern_id = self.next_intern_id.saturating_add(1);
        self.intern_buckets[bucket].push((s.to_owned(), id));
        self.stats.interned = self.stats.interned.saturating_add(1);
        id
    }

    /// FR-MEM-01/FR-MEM-07: read-only view of the accumulated statistics.
    pub fn stats(&self) -> &AllocStats {
        &self.stats
    }
}

impl Default for Arena {
    fn default() -> Self {
        Self::new()
    }
}

/// Bitwise reflected CRC32C (Castagnoli), identical to ARM64 `crc32cb` byte
/// accumulation.  Used only by [`Arena::intern`] (FR-MEM-09).
fn crc32c(bytes: &[u8]) -> u32 {
    const POLY: u32 = 0x82F6_3B78;
    let mut crc = 0xFFFF_FFFFu32;
    for &b in bytes {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ POLY } else { crc >> 1 };
        }
    }
    !crc
}

/// FR-MEM-06 / NFR-02 / NFR-05: atomic reference-count mirror.
///
/// A fresh object starts with one reference.  [`RefCount::new_static`] returns
/// the `INT32_MIN` sentinel used for immortal/static objects (the tagged
/// native path also treats `-1` as immortal); both values are preserved by
/// `retain`/`release` and are never freed.
pub struct RefCount {
    value: AtomicI32,
}

impl RefCount {
    /// A normal, heap-like object with a single initial reference.
    pub fn new() -> Self {
        RefCount { value: AtomicI32::new(1) }
    }

    /// NFR-05: an immortal/static object (`INT32_MIN` sentinel).
    pub fn new_static() -> Self {
        RefCount { value: AtomicI32::new(i32::MIN) }
    }

    /// NFR-02: atomically acquire one reference.
    ///
    /// Returns `false` for immortal/static objects (which are never modified),
    /// otherwise `true`.
    pub fn retain(&self) -> bool {
        let mut cur = self.value.load(Ordering::Relaxed);
        loop {
            if cur == i32::MIN || cur == -1 {
                return false;
            }
            let next = cur.saturating_add(1);
            match self.value.compare_exchange_weak(
                cur, next, Ordering::Relaxed, Ordering::Relaxed,
            ) {
                Ok(_) => return true,
                Err(actual) => cur = actual,
            }
        }
    }

    /// NFR-02/NFR-05: atomically drop one reference.
    ///
    /// Returns `true` only when this release transitions the count from 1 to 0
    /// (the point at which the native `_r0` would recycle the object).
    /// Immortal/static objects, already-dead objects and negative sentinels
    /// always return `false` and are never freed.
    pub fn release(&self) -> bool {
        let mut cur = self.value.load(Ordering::Acquire);
        loop {
            if cur == i32::MIN || cur == -1 || cur <= 0 {
                return false;
            }
            match self.value.compare_exchange_weak(
                cur, cur - 1, Ordering::AcqRel, Ordering::Relaxed,
            ) {
                Ok(_) => return cur == 1,
                Err(actual) => cur = actual,
            }
        }
    }

    /// Current raw count (mainly useful for diagnostics/tests).
    pub fn get(&self) -> i32 {
        self.value.load(Ordering::Relaxed)
    }
}

impl Default for RefCount {
    fn default() -> Self {
        Self::new()
    }
}
