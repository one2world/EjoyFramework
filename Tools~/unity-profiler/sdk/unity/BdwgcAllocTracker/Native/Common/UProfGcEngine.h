#pragma once
// =============================================================================
// UProfGcEngine.h
// Shared Zero-Malloc Live-Object Ledger, Stack/Type Interner, Poisson Sampler,
// and `.gca` Binary Ring-Buffer Stream Writer used by BOTH:
//   - Plan A (`Native/PlanA_Plugin/UProfBdwgcPlanA.cpp`, unmodified engine plugin)
//   - Plan B (`Native/PlanB_BdwgcPatch/UProfBdwgcPlanBHooks.cpp`, BDWGC source hooks)
//
// ZERO Unity / IL2CPP / BDWGC headers required.
// =============================================================================

#include "UProfGcPlatform.h"
#include <math.h>

namespace uprof_gc {

// -----------------------------------------------------------------------------
// FNV-1a / SplitMix64 Hashing Utilities
// -----------------------------------------------------------------------------
inline uint64_t MixAddr64(uint64_t x) noexcept {
    x ^= x >> 30;
    x *= 0xbf58476d1ce4e5b9ULL;
    x ^= x >> 27;
    x *= 0x94d049bb133111ebULL;
    x ^= x >> 31;
    return x ? x : 1ULL;
}

inline uint64_t HashFrames64(const uint64_t* frames, uint16_t count) noexcept {
    uint64_t h = 0xcbf29ce484222325ULL;
    for (uint16_t i = 0; i < count; ++i) {
        h ^= frames[i];
        h *= 0x100000001b3ULL;
    }
    return h ? h : 1ULL;
}

// -----------------------------------------------------------------------------
// Thread-Local Byte-Weighted Poisson Sampler (Perfetto `heapprofd` style)
//   sample_bytes == 0 -> 100% deterministic exact tracking
//   sample_bytes >  0 -> geometric/exponential byte countdown, unbiased for size
// -----------------------------------------------------------------------------
class PoissonByteSampler {
public:
    void Configure(uint64_t mean_bytes) noexcept {
        mean_bytes_.store(mean_bytes, std::memory_order_relaxed);
    }

    uint64_t MeanBytes() const noexcept {
        return mean_bytes_.load(std::memory_order_relaxed);
    }

    bool ShouldSample(size_t alloc_bytes) noexcept {
        const uint64_t mean = mean_bytes_.load(std::memory_order_relaxed);
        if (mean == 0 || alloc_bytes >= mean) {
            return true;
        }
        // Fast thread-local xorshift64* PRNG + exponential byte countdown
        static thread_local uint64_t tl_rng = 0;
        static thread_local int64_t  tl_countdown = -1;
        if (tl_rng == 0) {
            tl_rng = MixAddr64(MonotonicMicros() ^ (static_cast<uint64_t>(CurrentThreadShortId()) << 24));
        }
        if (tl_countdown < 0) {
            tl_countdown = NextExponentialBytes(tl_rng, mean);
        }
        tl_countdown -= static_cast<int64_t>(alloc_bytes);
        if (tl_countdown <= 0) {
            tl_countdown = NextExponentialBytes(tl_rng, mean);
            return true;
        }
        return false;
    }

private:
    static int64_t NextExponentialBytes(uint64_t& state, uint64_t mean) noexcept {
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        uint64_t r = state * 0x2545F4914F6CDD1DULL;
        // Uniform u in (0, 1] with 53-bit precision
        double u = (static_cast<double>((r >> 11) | 1ULL)) * (1.0 / 9007199254740992.0);
        double sample = -log(u) * static_cast<double>(mean);
        if (sample < 1.0) sample = 1.0;
        if (sample > 1e12) sample = 1e12;
        return static_cast<int64_t>(sample);
    }

    std::atomic<uint64_t> mean_bytes_{0};
};

// -----------------------------------------------------------------------------
// Pre-allocated Open-Addressing Live Object Table (Power-of-2 slots, backward-shift delete)
// Maps `obj_addr` -> `{seq, slot_size, req_size, type_id, stack_id, alloc_gc_no, kind}`
// -----------------------------------------------------------------------------
struct LiveSlot {
    uint64_t addr;       // 0 = empty, 1 = tombstone (or backward-shift)
    uint64_t seq;
    uint32_t slot_size;
    uint32_t req_size;
    uint32_t type_id;
    uint32_t stack_id;
    uint32_t alloc_gc_no;
    uint8_t  alloc_kind;
    uint8_t  flags;
    uint16_t reserved;
};

class PreallocatedLiveTable {
public:
    static constexpr uint64_t kEmptyKey     = 0ULL;
    static constexpr uint64_t kTombstoneKey = 1ULL;

    bool Init(uint32_t capacity_pow2) noexcept {
        Destroy();
        // Enforce power of 2 >= 4096
        uint32_t cap = 4096;
        while (cap < capacity_pow2 && cap < (1u << 26)) {
            cap <<= 1;
        }
        size_t bytes = static_cast<size_t>(cap) * sizeof(LiveSlot);
        LiveSlot* mem = static_cast<LiveSlot*>(OsAllocPages(bytes));
        if (!mem) return false;
        memset(mem, 0, bytes);
        slots_ = mem;
        bytes_ = bytes;
        cap_ = cap;
        mask_ = cap - 1;
        live_count_ = 0;
        tombstone_count_ = 0;
        live_slot_bytes_ = 0;
        return true;
    }

    void Destroy() noexcept {
        if (slots_) {
            OsFreePages(slots_, bytes_);
            slots_ = nullptr;
            bytes_ = 0;
            cap_ = 0;
            mask_ = 0;
            live_count_ = 0;
            tombstone_count_ = 0;
            live_slot_bytes_ = 0;
        }
    }

    void Clear() noexcept {
        if (slots_) {
            memset(slots_, 0, bytes_);
            live_count_ = 0;
            tombstone_count_ = 0;
            live_slot_bytes_ = 0;
        }
    }

    uint32_t Capacity() const noexcept { return cap_; }
    uint32_t LiveCount() const noexcept { return live_count_; }
    uint64_t LiveBytes() const noexcept { return live_slot_bytes_; }

    // Inserts or replaces existing address (if lazy-swept slot reused before sweep hook).
    // If previous occupant existed, outputs `out_displaced` and returns `true` in `had_displaced`.
    bool Upsert(const LiveSlot& entry, LiveSlot* out_displaced, bool* had_displaced) noexcept {
        if (had_displaced) *had_displaced = false;
        if (!slots_ || entry.addr <= kTombstoneKey) return false;

        // Rehash compact in-place if tombstones + live exceed 75% load factor
        if ((live_count_ + tombstone_count_) * 4 >= cap_ * 3) {
            if (live_count_ * 4 >= cap_ * 3) {
                // Table genuinely full (>75% live objects)
                return false;
            }
            CompactTombstones();
        }

        uint32_t idx = static_cast<uint32_t>(MixAddr64(entry.addr)) & mask_;
        uint32_t first_tomb = UINT32_MAX;

        for (uint32_t probe = 0; probe < cap_; ++probe) {
            LiveSlot& s = slots_[idx];
            if (s.addr == entry.addr) {
                if (out_displaced) *out_displaced = s;
                if (had_displaced) *had_displaced = true;
                live_slot_bytes_ -= s.slot_size;
                s = entry;
                live_slot_bytes_ += entry.slot_size;
                return true;
            }
            if (s.addr == kEmptyKey) {
                uint32_t dst = (first_tomb != UINT32_MAX) ? first_tomb : idx;
                if (first_tomb != UINT32_MAX) {
                    --tombstone_count_;
                }
                slots_[dst] = entry;
                ++live_count_;
                live_slot_bytes_ += entry.slot_size;
                return true;
            }
            if (s.addr == kTombstoneKey && first_tomb == UINT32_MAX) {
                first_tomb = idx;
            }
            idx = (idx + 1) & mask_;
        }

        if (first_tomb != UINT32_MAX) {
            --tombstone_count_;
            slots_[first_tomb] = entry;
            ++live_count_;
            live_slot_bytes_ += entry.slot_size;
            return true;
        }
        return false;
    }

    bool Find(uint64_t addr, LiveSlot* out_slot) const noexcept {
        if (!slots_ || addr <= kTombstoneKey) return false;
        uint32_t idx = static_cast<uint32_t>(MixAddr64(addr)) & mask_;
        for (uint32_t probe = 0; probe < cap_; ++probe) {
            const LiveSlot& s = slots_[idx];
            if (s.addr == addr) {
                if (out_slot) *out_slot = s;
                return true;
            }
            if (s.addr == kEmptyKey) return false;
            idx = (idx + 1) & mask_;
        }
        return false;
    }

    bool Remove(uint64_t addr, LiveSlot* out_removed) noexcept {
        if (!slots_ || addr <= kTombstoneKey) return false;
        uint32_t idx = static_cast<uint32_t>(MixAddr64(addr)) & mask_;
        for (uint32_t probe = 0; probe < cap_; ++probe) {
            LiveSlot& s = slots_[idx];
            if (s.addr == addr) {
                if (out_removed) *out_removed = s;
                live_slot_bytes_ -= s.slot_size;
                --live_count_;
                s.addr = kTombstoneKey;
                ++tombstone_count_;
                return true;
            }
            if (s.addr == kEmptyKey) return false;
            idx = (idx + 1) & mask_;
        }
        return false;
    }

    // Plan A Sweep at `RECLAIM_END`: iterates every live entry, removes if `pred(slot)` returns true
    template <typename Predicate>
    void RemoveIf(Predicate&& should_remove) noexcept {
        if (!slots_) return;
        for (uint32_t i = 0; i < cap_; ++i) {
            LiveSlot& s = slots_[i];
            if (s.addr > kTombstoneKey) {
                if (should_remove(s)) {
                    live_slot_bytes_ -= s.slot_size;
                    --live_count_;
                    s.addr = kTombstoneKey;
                    ++tombstone_count_;
                }
            }
        }
        // Keep probe chains O(1) across long sessions by clearing tombstones when dense
        if (tombstone_count_ > (cap_ >> 2)) {
            CompactTombstones();
        }
    }

private:
    // Zero-allocation in-place Robin-Hood / Knuth R deletion compaction
    void CompactTombstones() noexcept {
        if (!slots_ || tombstone_count_ == 0) return;
        // Clear all tombstones to Empty first, then re-insert displaced clusters in-place
        for (uint32_t i = 0; i < cap_; ++i) {
            if (slots_[i].addr == kTombstoneKey) {
                slots_[i].addr = kEmptyKey;
            }
        }
        tombstone_count_ = 0;
        for (uint32_t i = 0; i < cap_; ++i) {
            if (slots_[i].addr > kTombstoneKey) {
                LiveSlot cur = slots_[i];
                uint32_t ideal = static_cast<uint32_t>(MixAddr64(cur.addr)) & mask_;
                if (ideal != i) {
                    slots_[i].addr = kEmptyKey;
                    uint32_t dst = ideal;
                    while (slots_[dst].addr > kTombstoneKey) {
                        dst = (dst + 1) & mask_;
                    }
                    slots_[dst] = cur;
                }
            }
        }
        // Second pass for wrap-around clusters
        for (uint32_t i = 0; i < cap_; ++i) {
            if (slots_[i].addr > kTombstoneKey) {
                uint32_t ideal = static_cast<uint32_t>(MixAddr64(slots_[i].addr)) & mask_;
                uint32_t probe = ideal;
                bool reachable = false;
                for (uint32_t step = 0; step < cap_; ++step) {
                    if (probe == i) { reachable = true; break; }
                    if (slots_[probe].addr == kEmptyKey) break;
                    probe = (probe + 1) & mask_;
                }
                if (!reachable) {
                    LiveSlot cur = slots_[i];
                    slots_[i].addr = kEmptyKey;
                    uint32_t dst = ideal;
                    while (slots_[dst].addr > kTombstoneKey) {
                        dst = (dst + 1) & mask_;
                    }
                    slots_[dst] = cur;
                }
            }
        }
    }

    LiveSlot* slots_{nullptr};
    size_t    bytes_{0};
    uint32_t  cap_{0};
    uint32_t  mask_{0};
    uint32_t  live_count_{0};
    uint32_t  tombstone_count_{0};
    uint64_t  live_slot_bytes_{0};
};

// -----------------------------------------------------------------------------
// Pre-allocated Pointer -> TypeID Intern Table (`Il2CppClass*` -> `uint32_t`)
// -----------------------------------------------------------------------------
struct TypeInternSlot {
    uint64_t klass_ptr;
    uint32_t type_id;
    uint32_t instance_size;
};

class PreallocatedTypeTable {
public:
    static constexpr uint32_t kCap = 32768; // Power of 2, supports up to ~24k distinct C# classes
    static constexpr uint32_t kMask = kCap - 1;

    bool Init() noexcept {
        Destroy();
        size_t bytes = sizeof(TypeInternSlot) * kCap;
        slots_ = static_cast<TypeInternSlot*>(OsAllocPages(bytes));
        if (!slots_) return false;
        memset(slots_, 0, bytes);
        next_id_ = 1;
        return true;
    }

    void Destroy() noexcept {
        if (slots_) {
            OsFreePages(slots_, sizeof(TypeInternSlot) * kCap);
            slots_ = nullptr;
        }
    }

    void Clear() noexcept {
        if (slots_) {
            memset(slots_, 0, sizeof(TypeInternSlot) * kCap);
            next_id_ = 1;
        }
    }

    // Looks up `klass_ptr`; if unseen, assigns a new `type_id` and sets `*out_is_new = true`
    uint32_t LookupOrReserve(uint64_t klass_ptr, uint32_t* out_inst_size, bool* out_is_new) noexcept {
        if (out_is_new) *out_is_new = false;
        if (!slots_ || klass_ptr == 0) return 0;
        uint32_t idx = static_cast<uint32_t>(MixAddr64(klass_ptr)) & kMask;
        for (uint32_t step = 0; step < kCap; ++step) {
            TypeInternSlot& s = slots_[idx];
            if (s.klass_ptr == klass_ptr) {
                if (out_inst_size) *out_inst_size = s.instance_size;
                return s.type_id;
            }
            if (s.klass_ptr == 0) {
                if (next_id_ >= (kCap * 3) / 4) return 0; // Table full
                uint32_t id = next_id_++;
                s.klass_ptr = klass_ptr;
                s.type_id = id;
                s.instance_size = 0;
                if (out_is_new) *out_is_new = true;
                return id;
            }
            idx = (idx + 1) & kMask;
        }
        return 0;
    }

    void SetInstanceSize(uint64_t klass_ptr, uint32_t inst_size) noexcept {
        if (!slots_ || klass_ptr == 0) return;
        uint32_t idx = static_cast<uint32_t>(MixAddr64(klass_ptr)) & kMask;
        for (uint32_t step = 0; step < kCap; ++step) {
            TypeInternSlot& s = slots_[idx];
            if (s.klass_ptr == klass_ptr) {
                s.instance_size = inst_size;
                return;
            }
            if (s.klass_ptr == 0) return;
            idx = (idx + 1) & kMask;
        }
    }

private:
    TypeInternSlot* slots_{nullptr};
    uint32_t        next_id_{1};
};

// -----------------------------------------------------------------------------
// Pre-allocated Callstack Interner (Deduplicates stacks to compact 32-bit IDs)
// -----------------------------------------------------------------------------
struct StackInternSlot {
    uint64_t hash;
    uint32_t stack_id;
    uint16_t depth;
    uint16_t reserved;
    uint64_t frames[32];
};

class PreallocatedStackTable {
public:
    static constexpr uint32_t kCap = 16384; // 16K unique callstacks (~4.3 MiB OS pages)
    static constexpr uint32_t kMask = kCap - 1;
    static constexpr uint16_t kMaxFrames = 32;

    bool Init() noexcept {
        Destroy();
        size_t bytes = sizeof(StackInternSlot) * kCap;
        slots_ = static_cast<StackInternSlot*>(OsAllocPages(bytes));
        if (!slots_) return false;
        memset(slots_, 0, bytes);
        next_id_ = 1;
        return true;
    }

    void Destroy() noexcept {
        if (slots_) {
            OsFreePages(slots_, sizeof(StackInternSlot) * kCap);
            slots_ = nullptr;
        }
    }

    void Clear() noexcept {
        if (slots_) {
            memset(slots_, 0, sizeof(StackInternSlot) * kCap);
            next_id_ = 1;
        }
    }

    uint32_t Intern(const uint64_t* frames, uint16_t depth, bool* out_is_new) noexcept {
        if (out_is_new) *out_is_new = false;
        if (!slots_ || !frames || depth == 0) return 0;
        if (depth > kMaxFrames) depth = kMaxFrames;
        const uint64_t h = HashFrames64(frames, depth);
        uint32_t idx = static_cast<uint32_t>(h) & kMask;
        for (uint32_t step = 0; step < 64; ++step) { // Bounded probe keeps STW O(1)
            StackInternSlot& s = slots_[idx];
            if (s.hash == h && s.depth == depth &&
                memcmp(s.frames, frames, depth * sizeof(uint64_t)) == 0) {
                return s.stack_id;
            }
            if (s.hash == 0) {
                uint32_t id = next_id_++;
                s.hash = h;
                s.stack_id = id;
                s.depth = depth;
                memcpy(s.frames, frames, depth * sizeof(uint64_t));
                if (out_is_new) *out_is_new = true;
                return id;
            }
            idx = (idx + 1) & kMask;
        }
        return 0;
    }

private:
    StackInternSlot* slots_{nullptr};
    uint32_t         next_id_{1};
};

// -----------------------------------------------------------------------------
// Pre-allocated Byte Stream Buffer -> Disk Flusher
// Writes `.gca` records into a 4 MiB mmap/VirtualAlloc staging buffer under spinlock;
// drains outside hot paths (or when chunk reaches high-water mark, or via `Flush()`).
// -----------------------------------------------------------------------------
class GcaStreamBuffer {
public:
    bool Init(size_t capacity_bytes = 4 * 1024 * 1024) noexcept {
        Destroy();
        buf_ = static_cast<uint8_t*>(OsAllocPages(capacity_bytes));
        if (!buf_) return false;
        cap_ = capacity_bytes;
        used_ = 0;
        dropped_ = 0;
        return true;
    }

    void Destroy() noexcept {
        CloseFile();
        if (buf_) {
            OsFreePages(buf_, cap_);
            buf_ = nullptr;
            cap_ = 0;
            used_ = 0;
        }
    }

    bool OpenOutput(const char* path, const UProfGcaFileHeader& hdr) noexcept {
        CloseFile();
        used_ = 0;
        dropped_ = 0;
        if (!file_.OpenWriteTruncate(path)) return false;
        return file_.WriteAll(&hdr, sizeof(hdr));
    }

    void CloseFile() noexcept {
        FlushToOS();
        file_.Flush();
        file_.Close();
    }

    bool IsOpen() const noexcept { return file_.IsOpen(); }
    void RecordDrop() noexcept { ++dropped_; }
    uint64_t DroppedEvents() const noexcept { return dropped_; }

    bool EmitRecord(uint8_t tag, uint8_t subkind, const void* payload1, uint16_t len1,
                    const void* payload2 = nullptr, uint16_t len2 = 0) noexcept {
        if (!buf_ || !file_.IsOpen()) return false;
        const size_t total = sizeof(UProfGcaRecordHeader) + static_cast<size_t>(len1) + static_cast<size_t>(len2);
        if (used_ + total > cap_) {
            if (!FlushToOS() || used_ + total > cap_) {
                ++dropped_;
                return false;
            }
        }
        UProfGcaRecordHeader rh;
        rh.tag = tag;
        rh.subkind = subkind;
        rh.payload_len = static_cast<uint16_t>(len1 + len2);
        memcpy(buf_ + used_, &rh, sizeof(rh));
        used_ += sizeof(rh);
        if (len1 > 0 && payload1) {
            memcpy(buf_ + used_, payload1, len1);
            used_ += len1;
        }
        if (len2 > 0 && payload2) {
            memcpy(buf_ + used_, payload2, len2);
            used_ += len2;
        }
        return true;
    }

    bool FlushToOS() noexcept {
        if (!buf_ || used_ == 0) return true;
        if (!file_.IsOpen()) {
            used_ = 0;
            return false;
        }
        bool ok = file_.WriteAll(buf_, used_);
        used_ = 0;
        return ok;
    }

private:
    uint8_t*      buf_{nullptr};
    size_t        cap_{0};
    size_t        used_{0};
    uint64_t      dropped_{0};
    RawFileHandle file_;
};

// -----------------------------------------------------------------------------
// Unified Tracker Core Engine (Singleton instance shared by Plan A & Plan B)
// -----------------------------------------------------------------------------
struct TrackerCoreState {
    AtomicSpinLock         lock;
    std::atomic<bool>      initialized{false};
    std::atomic<bool>      active{false};
    std::atomic<uint8_t>   mode{UPROF_GCA_MODE_PLAN_A};
    std::atomic<bool>      capture_stacks{true};
    std::atomic<uint64_t>  next_seq{1};

    uint64_t               session_start_us{0};
    uint64_t               gc_cycle_start_us{0};
    uint64_t               resolved_symbols_mask{0};

    // Cumulative statistics
    uint64_t               total_alloc_count{0};
    uint64_t               total_alloc_bytes{0};
    uint64_t               total_free_count{0};
    uint64_t               total_free_bytes{0};
    uint64_t               peak_live_bytes{0};
    uint64_t               gc_cycle_count{0};

    PoissonByteSampler     sampler;
    PreallocatedLiveTable  live;
    PreallocatedTypeTable  types;
    PreallocatedStackTable stacks;
    GcaStreamBuffer        stream;

    bool EnsureInitialized(uint32_t max_live_pow2 = (1u << 20)) noexcept {
        if (initialized.load(std::memory_order_acquire)) return true;
        if (!live.Init(max_live_pow2)) return false;
        if (!types.Init()) return false;
        if (!stacks.Init()) return false;
        if (!stream.Init(4 * 1024 * 1024)) return false;
        initialized.store(true, std::memory_order_release);
        return true;
    }

    uint64_t RelativeMicros() const noexcept {
        uint64_t now = MonotonicMicros();
        return (now >= session_start_us) ? (now - session_start_us) : 0ULL;
    }

    // Must be called with `lock` held
    uint32_t CaptureAndEmitStackLocked(uint16_t skip_frames) noexcept {
        if (!capture_stacks.load(std::memory_order_relaxed)) return 0;
        uint64_t frames[PreallocatedStackTable::kMaxFrames];
        uint16_t depth = CaptureFastBacktrace(frames, PreallocatedStackTable::kMaxFrames, skip_frames);
        if (depth == 0) return 0;
        bool is_new = false;
        uint32_t sid = stacks.Intern(frames, depth, &is_new);
        if (is_new && sid != 0) {
            UProfGcaStackDefPayload sp{};
            sp.stack_id = sid;
            sp.frame_count = depth;
            stream.EmitRecord(
                UPROF_REC_STACK_DEF, 0,
                &sp, sizeof(sp),
                frames, static_cast<uint16_t>(depth * sizeof(uint64_t)));
        }
        return sid;
    }

    // Must be called with `lock` held
    void RecordAllocLocked(
        uint64_t addr,
        uint32_t req_size,
        uint32_t slot_size,
        uint32_t type_id,
        uint32_t stack_id,
        uint32_t gc_no,
        uint8_t  alloc_kind) noexcept
    {
        if (slot_size == 0) slot_size = req_size;
        const uint64_t now_us = RelativeMicros();
        const uint64_t seq = next_seq.fetch_add(1, std::memory_order_relaxed);

        LiveSlot entry{};
        entry.addr = addr;
        entry.seq = seq;
        entry.slot_size = slot_size;
        entry.req_size = req_size;
        entry.type_id = type_id;
        entry.stack_id = stack_id;
        entry.alloc_gc_no = gc_no;
        entry.alloc_kind = alloc_kind;

        LiveSlot displaced{};
        bool had_displaced = false;
        if (!live.Upsert(entry, &displaced, &had_displaced)) {
            stream.RecordDrop();
            return;
        }

        // If an address was reused before sweep notification (e.g. explicit GC_free or hybrid),
        // synthesize a paired FREE for the displaced occupant first so `malloc/free` pairing stays 100% airtight!
        if (had_displaced) {
            EmitFreeLocked(displaced.seq, displaced.addr, displaced.slot_size, gc_no, now_us, UPROF_FREE_RECLAIM_SWEEP);
        }

        total_alloc_count += 1;
        total_alloc_bytes += slot_size;
        if (live.LiveBytes() > peak_live_bytes) {
            peak_live_bytes = live.LiveBytes();
        }

        UProfGcaAllocPayload ap{};
        ap.seq = seq;
        ap.timestamp_us = now_us;
        ap.obj_addr = addr;
        ap.req_size = req_size;
        ap.slot_size = slot_size;
        ap.type_id = type_id;
        ap.stack_id = stack_id;
        ap.thread_id = CurrentThreadShortId();
        ap.gc_no = gc_no;
        stream.EmitRecord(UPROF_REC_ALLOC, alloc_kind, &ap, sizeof(ap));
    }

    // Must be called with `lock` held
    void EmitFreeLocked(
        uint64_t seq,
        uint64_t addr,
        uint32_t slot_size,
        uint32_t gc_no,
        uint64_t ts_us,
        uint8_t  reason) noexcept
    {
        total_free_count += 1;
        total_free_bytes += slot_size;

        UProfGcaFreePayload fp{};
        fp.seq = seq;
        fp.timestamp_us = ts_us;
        fp.obj_addr = addr;
        fp.slot_size = slot_size;
        fp.gc_no = gc_no;
        stream.EmitRecord(UPROF_REC_FREE, reason, &fp, sizeof(fp));
    }
};

inline TrackerCoreState& GlobalTracker() noexcept {
    static TrackerCoreState s_core;
    return s_core;
}

} // namespace uprof_gc
