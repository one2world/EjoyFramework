#pragma once
// =============================================================================
// UProfGcPlatform.h
// Zero-malloc, GC/STW-safe OS abstractions across:
//   - iOS (arm64 static link into Mach-O main executable / UnityFramework)
//   - Android (arm64-v8a / armeabi-v7a / x86_64 `libil2cpp.so` or plugin `.so`)
//   - Windows (x64 `GameAssembly.dll` + standalone plugin DLL or source plugin)
//   - macOS / Linux (host offline unit-testing & verification)
//
// CRITICAL INVARIANTS FOR BDWGC / IL2CPP HOOKS:
// 1. NO `malloc` / `new` / `std::vector` / `std::unordered_map` inside `OnAlloc`,
//    `OnGC`, `OnReclaim`, or `OnDisclaim`. During BDWGC stop-the-world or reclaim,
//    another suspended thread may hold the libc allocator lock -> instant deadlock.
//    All arenas are allocated directly from the OS via `VirtualAlloc` (Windows)
//    or `mmap(MAP_ANON)` (iOS / Android / macOS / Linux) at initialization time.
// 2. Spinlock uses pure C++11 `<atomic>` acquire/release TAS with CPU pause hint,
//    never entering OS kernel mutexes or PThread locks that could allocate or block
//    against suspended threads.
// 3. Callstack unwinding uses zero-allocation frame-pointer walking on arm64/x86_64
//    with address sanity guards, or `RtlCaptureStackBackTrace` on Windows x64
//    (where frame pointers are omitted by default in x64 PE ABI).
// =============================================================================

#include "UProfGcFormat.h"

#include <atomic>
#include <stdint.h>
#include <stddef.h>
#include <string.h>
#include <errno.h>
#if defined(__arm64e__)
#include <ptrauth.h>
#endif

#if defined(_WIN32) || defined(_WIN64)
  #ifndef WIN32_LEAN_AND_MEAN
    #define WIN32_LEAN_AND_MEAN
  #endif
  #ifndef NOMINMAX
    #define NOMINMAX
  #endif
  #include <windows.h>
  #include <psapi.h>
  #include <intrin.h>
#else
  #include <dlfcn.h>
  #include <fcntl.h>
  #include <pthread.h>
  #include <sys/mman.h>
  #include <sys/time.h>
  #include <time.h>
  #include <unistd.h>
  #if defined(__APPLE__)
    #include <TargetConditionals.h>
    #include <mach-o/dyld.h>
    #include <mach/mach_time.h>
  #elif defined(__ANDROID__) || defined(__linux__)
    #include <link.h>
    #include <sys/syscall.h>
  #endif
#endif

namespace uprof_gc {

// -----------------------------------------------------------------------------
// Compile-time platform tag
// -----------------------------------------------------------------------------
inline uint8_t CurrentPlatformTag() {
#if defined(_WIN32) || defined(_WIN64)
    return UPROF_GCA_PLAT_WINDOWS;
#elif defined(__APPLE__)
  #if defined(TARGET_OS_IPHONE) && TARGET_OS_IPHONE
    return UPROF_GCA_PLAT_IOS;
  #else
    return UPROF_GCA_PLAT_MACOS;
  #endif
#elif defined(__ANDROID__)
    return UPROF_GCA_PLAT_ANDROID;
#elif defined(__linux__)
    return UPROF_GCA_PLAT_LINUX;
#else
    return UPROF_GCA_PLAT_UNKNOWN;
#endif
}

// -----------------------------------------------------------------------------
// Zero-allocation atomic SpinLock (STW-safe, no libc / pthread mutex)
// -----------------------------------------------------------------------------
class AtomicSpinLock {
public:
    constexpr AtomicSpinLock() : flag_(false) {}

    inline void Lock() noexcept {
        for (;;) {
            if (!flag_.exchange(true, std::memory_order_acquire)) {
                return;
            }
            while (flag_.load(std::memory_order_relaxed)) {
#if defined(_MSC_VER) && (defined(_M_X64) || defined(_M_IX86))
                _mm_pause();
#elif defined(__x86_64__) || defined(__i386__)
                __builtin_ia32_pause();
#elif defined(__aarch64__) || defined(__arm__)
                __asm__ __volatile__("yield" ::: "memory");
#endif
            }
        }
    }

    inline bool TryLock() noexcept {
        return !flag_.exchange(true, std::memory_order_acquire);
    }

    inline void Unlock() noexcept {
        flag_.store(false, std::memory_order_release);
    }

private:
    std::atomic<bool> flag_;
};

class ScopedSpinLock {
public:
    explicit ScopedSpinLock(AtomicSpinLock& lock) noexcept : lock_(lock) { lock_.Lock(); }
    ~ScopedSpinLock() noexcept { lock_.Unlock(); }
    ScopedSpinLock(const ScopedSpinLock&) = delete;
    ScopedSpinLock& operator=(const ScopedSpinLock&) = delete;
private:
    AtomicSpinLock& lock_;
};

// -----------------------------------------------------------------------------
// Direct OS Virtual Memory Pages (bypasses libc malloc AND BDWGC heap!)
// -----------------------------------------------------------------------------
inline void* OsAllocPages(size_t size_bytes) noexcept {
    if (size_bytes == 0) return nullptr;
#if defined(_WIN32) || defined(_WIN64)
    return ::VirtualAlloc(nullptr, size_bytes, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE);
#else
    void* p = ::mmap(nullptr, size_bytes, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANON, -1, 0);
    return (p == MAP_FAILED) ? nullptr : p;
#endif
}

inline void OsFreePages(void* ptr, size_t size_bytes) noexcept {
    if (!ptr || size_bytes == 0) return;
#if defined(_WIN32) || defined(_WIN64)
    (void)size_bytes;
    ::VirtualFree(ptr, 0, MEM_RELEASE);
#else
    ::munmap(ptr, size_bytes);
#endif
}

// -----------------------------------------------------------------------------
// Monotonic Microsecond Clock & Unix Millisecond Wall Clock
// -----------------------------------------------------------------------------
inline uint64_t MonotonicMicros() noexcept {
#if defined(_WIN32) || defined(_WIN64)
    static LARGE_INTEGER freq = []() {
        LARGE_INTEGER f;
        ::QueryPerformanceFrequency(&f);
        return f;
    }();
    LARGE_INTEGER now;
    ::QueryPerformanceCounter(&now);
    return static_cast<uint64_t>(now.QuadPart / freq.QuadPart) * 1000000ULL
        + static_cast<uint64_t>(now.QuadPart % freq.QuadPart) * 1000000ULL / freq.QuadPart;
#elif defined(__APPLE__)
    static mach_timebase_info_data_t tb = []() {
        mach_timebase_info_data_t info;
        mach_timebase_info(&info);
        return info;
    }();
    uint64_t t = mach_absolute_time();
    // Divide before multiply overflow guard for long uptimes
    uint64_t ns = (t / tb.denom) * tb.numer + ((t % tb.denom) * tb.numer) / tb.denom;
    return ns / 1000ULL;
#else
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return static_cast<uint64_t>(ts.tv_sec) * 1000000ULL +
           static_cast<uint64_t>(ts.tv_nsec) / 1000ULL;
#endif
}

inline uint64_t WallClockUnixMillis() noexcept {
#if defined(_WIN32) || defined(_WIN64)
    FILETIME ft;
    ::GetSystemTimeAsFileTime(&ft);
    ULARGE_INTEGER uli;
    uli.LowPart = ft.dwLowDateTime;
    uli.HighPart = ft.dwHighDateTime;
    // Windows FILETIME epoch is 1601-01-01 in 100ns units
    const uint64_t EPOCH_DIFF_100NS = 116444736000000000ULL;
    return (uli.QuadPart > EPOCH_DIFF_100NS)
        ? ((uli.QuadPart - EPOCH_DIFF_100NS) / 10000ULL)
        : 0ULL;
#else
    struct timeval tv;
    gettimeofday(&tv, nullptr);
    return static_cast<uint64_t>(tv.tv_sec) * 1000ULL +
           static_cast<uint64_t>(tv.tv_usec) / 1000ULL;
#endif
}

inline uint32_t CurrentThreadShortId() noexcept {
#if defined(_WIN32) || defined(_WIN64)
    return static_cast<uint32_t>(::GetCurrentThreadId());
#elif defined(__APPLE__)
    uint64_t tid = 0;
    pthread_threadid_np(nullptr, &tid);
    return static_cast<uint32_t>(tid ^ (tid >> 32));
#elif defined(__ANDROID__) || defined(__linux__)
    return static_cast<uint32_t>(::gettid());
#else
    uintptr_t p = reinterpret_cast<uintptr_t>(pthread_self());
    return static_cast<uint32_t>(p ^ (p >> 32));
#endif
}

// -----------------------------------------------------------------------------
// Cross-platform Low-level Unbuffered File Writer (no FILE* / stdio heap alloc)
// -----------------------------------------------------------------------------
class RawFileHandle {
public:
#if defined(_WIN32) || defined(_WIN64)
    RawFileHandle() noexcept : handle_(INVALID_HANDLE_VALUE) {}
    bool IsOpen() const noexcept { return handle_ != INVALID_HANDLE_VALUE; }

    bool OpenWriteTruncate(const char* utf8_path) noexcept {
        Close();
        if (!utf8_path || !utf8_path[0]) return false;
        wchar_t wpath[1024];
        int n = ::MultiByteToWideChar(CP_UTF8, 0, utf8_path, -1, wpath, 1024);
        if (n <= 0) return false;
        handle_ = ::CreateFileW(
            wpath, GENERIC_WRITE, FILE_SHARE_READ, nullptr,
            CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL, nullptr);
        return handle_ != INVALID_HANDLE_VALUE;
    }

    bool WriteAll(const void* data, size_t len) noexcept {
        if (handle_ == INVALID_HANDLE_VALUE) return false;
        const uint8_t* p = static_cast<const uint8_t*>(data);
        size_t rem = len;
        while (rem > 0) {
            DWORD chunk = (rem > 0x40000000u) ? 0x40000000u : static_cast<DWORD>(rem);
            DWORD written = 0;
            if (!::WriteFile(handle_, p, chunk, &written, nullptr) || written == 0) {
                return false;
            }
            p += written;
            rem -= written;
        }
        return true;
    }

    void Flush() noexcept {
        if (handle_ != INVALID_HANDLE_VALUE) {
            ::FlushFileBuffers(handle_);
        }
    }

    void Close() noexcept {
        if (handle_ != INVALID_HANDLE_VALUE) {
            ::CloseHandle(handle_);
            handle_ = INVALID_HANDLE_VALUE;
        }
    }
private:
    HANDLE handle_;
#else
    RawFileHandle() noexcept : fd_(-1) {}
    bool IsOpen() const noexcept { return fd_ >= 0; }

    bool OpenWriteTruncate(const char* utf8_path) noexcept {
        Close();
        if (!utf8_path || !utf8_path[0]) return false;
        fd_ = ::open(utf8_path, O_CREAT | O_TRUNC | O_WRONLY, 0644);
        return fd_ >= 0;
    }

    bool WriteAll(const void* data, size_t len) noexcept {
        if (fd_ < 0) return false;
        const uint8_t* p = static_cast<const uint8_t*>(data);
        size_t rem = len;
        while (rem > 0) {
            ssize_t w = ::write(fd_, p, rem);
            if (w < 0 && errno == EINTR) continue;
            if (w <= 0) return false;
            p += static_cast<size_t>(w);
            rem -= static_cast<size_t>(w);
        }
        return true;
    }

    void Flush() noexcept {
        if (fd_ >= 0) {
            ::fsync(fd_);
        }
    }

    void Close() noexcept {
        if (fd_ >= 0) {
            ::close(fd_);
            fd_ = -1;
        }
    }
private:
    int fd_;
#endif
};

// -----------------------------------------------------------------------------
// Cross-platform Runtime Symbol Resolver (iOS / Android / Windows / macOS / Linux)
// Supports zero-header linking across:
//   - Windows: `GameAssembly.dll` (IL2CPP) or current EXE / loaded modules
//   - Android: `libil2cpp.so` via `dlopen(..., RTLD_NOLOAD)` or `RTLD_DEFAULT`
//   - iOS: Main Mach-O binary & `UnityFramework.framework/UnityFramework` via `RTLD_DEFAULT`
// -----------------------------------------------------------------------------
inline void* ResolveRuntimeSymbol(const char* symbol_name) noexcept {
    if (!symbol_name || !symbol_name[0]) return nullptr;
#if defined(_WIN32) || defined(_WIN64)
    // 1. Check GameAssembly.dll first (standard Unity Windows IL2CPP binary)
    HMODULE hGameAsm = ::GetModuleHandleW(L"GameAssembly.dll");
    if (hGameAsm) {
        FARPROC fp = ::GetProcAddress(hGameAsm, symbol_name);
        if (fp) return reinterpret_cast<void*>(fp);
    }
    // 2. Check main executable module (e.g. static link or mock test runner)
    HMODULE hMain = ::GetModuleHandleW(nullptr);
    if (hMain) {
        FARPROC fp = ::GetProcAddress(hMain, symbol_name);
        if (fp) return reinterpret_cast<void*>(fp);
    }
    // 3. Enumerate all loaded modules in process (covers custom embedders / UnityPlayer.dll)
    HMODULE mods[256];
    DWORD cbNeeded = 0;
    if (::EnumProcessModules(::GetCurrentProcess(), mods, sizeof(mods), &cbNeeded)) {
        size_t count = cbNeeded / sizeof(HMODULE);
        if (count > 256) count = 256;
        for (size_t i = 0; i < count; ++i) {
            FARPROC fp = ::GetProcAddress(mods[i], symbol_name);
            if (fp) return reinterpret_cast<void*>(fp);
        }
    }
    return nullptr;
#else
    // 1. RTLD_DEFAULT searches global symbol scope (iOS main executable, UnityFramework,
    //    or preloaded shared libraries on Android/macOS/Linux).
    void* sym = ::dlsym(RTLD_DEFAULT, symbol_name);
    if (sym) return sym;

  #if defined(__ANDROID__) || defined(__linux__)
    // 2. On Android, `libil2cpp.so` is loaded by `libunity.so` with `RTLD_LOCAL`,
    //    so `RTLD_DEFAULT` from a separate `.so` plugin will NOT see `il2cpp_*` or `GC_*`!
    //    Opening `libil2cpp.so` with `RTLD_NOLOAD` (or `RTLD_LAZY`) acquires its handle safely.
    static void* s_il2cpp_handle = nullptr;
    if (!s_il2cpp_handle) {
      #if defined(RTLD_NOLOAD)
        s_il2cpp_handle = ::dlopen("libil2cpp.so", RTLD_LAZY | RTLD_NOLOAD);
      #endif
        if (!s_il2cpp_handle) {
            s_il2cpp_handle = ::dlopen("libil2cpp.so", RTLD_LAZY);
        }
    }
    if (s_il2cpp_handle) {
        sym = ::dlsym(s_il2cpp_handle, symbol_name);
        if (sym) return sym;
    }
  #elif defined(__APPLE__)
    // 2. On iOS Unity-as-a-Library, symbols reside in UnityFramework
    static void* s_ufw_handle = nullptr;
    if (!s_ufw_handle) {
        s_ufw_handle = ::dlopen("@rpath/UnityFramework.framework/UnityFramework", RTLD_LAZY | RTLD_NOLOAD);
    }
    if (s_ufw_handle) {
        sym = ::dlsym(s_ufw_handle, symbol_name);
        if (sym) return sym;
    }
  #endif
    return nullptr;
#endif
}

// -----------------------------------------------------------------------------
// Fast, Zero-Malloc Stack Unwinding
//   - Windows x64: `RtlCaptureStackBackTrace` (works without frame pointers using PE `.pdata`)
//   - arm64 (iOS / Android arm64-v8a / Apple Silicon): AAPCS64 / Darwin FP chain `[fp, #0]`, `[fp, #8]`
//   - x86_64 POSIX: `[rbp, #0]`, `[rbp, #8]` with stack bounds guard
// -----------------------------------------------------------------------------
inline uint16_t CaptureFastBacktrace(uint64_t* out_frames, uint16_t max_frames, uint16_t skip) noexcept {
    if (!out_frames || max_frames == 0) return 0;
#if defined(_WIN32) || defined(_WIN64)
    void* raw[64];
    USHORT cap = (max_frames > 60) ? 60 : max_frames;
    USHORT got = ::CaptureStackBackTrace(static_cast<DWORD>(skip + 1), cap, raw, nullptr);
    for (USHORT i = 0; i < got; ++i) {
        out_frames[i] = static_cast<uint64_t>(reinterpret_cast<uintptr_t>(raw[i]));
    }
    return static_cast<uint16_t>(got);
#elif defined(__aarch64__) || defined(__x86_64__)
    // Safe bounded frame-pointer walk within current thread stack window (max 512 KiB span)
    const uintptr_t sp_approx = reinterpret_cast<uintptr_t>(&out_frames);
    const uintptr_t max_stack_hi = sp_approx + (512ULL * 1024ULL);
    uintptr_t fp = reinterpret_cast<uintptr_t>(__builtin_frame_address(0));

    uint16_t count = 0;
    uint16_t skipped = 0;
    for (uint16_t step = 0; step < 96 && count < max_frames; ++step) {
        if (fp < sp_approx || fp > max_stack_hi || (fp & (sizeof(uintptr_t) - 1)) != 0) {
            break;
        }
        const uintptr_t* frame = reinterpret_cast<const uintptr_t*>(fp);
        const uintptr_t next_fp = frame[0];
        uintptr_t pc = frame[1];
  #if defined(__arm64e__)
        pc = reinterpret_cast<uintptr_t>(ptrauth_strip(reinterpret_cast<void*>(pc), ptrauth_key_return_address));
  #endif
        if (pc < 0x1000u) break;
        if (skipped < skip) {
            ++skipped;
        } else {
            out_frames[count++] = static_cast<uint64_t>(pc);
        }
        if (next_fp <= fp) break;
        fp = next_fp;
    }
    return count;
#else
    (void)skip;
    return 0;
#endif
}

// -----------------------------------------------------------------------------
// Loaded Module Enumeration (emitted once at trace start for offline addr2line/atos/pdb)
// -----------------------------------------------------------------------------
typedef void (*ModuleEnumCallback)(uint64_t base_addr, uint64_t size_bytes, const char* path, void* user);

inline void EnumerateLoadedModules(ModuleEnumCallback cb, void* user) noexcept {
    if (!cb) return;
#if defined(_WIN32) || defined(_WIN64)
    HMODULE mods[256];
    DWORD cbNeeded = 0;
    HANDLE proc = ::GetCurrentProcess();
    if (!::EnumProcessModules(proc, mods, sizeof(mods), &cbNeeded)) return;
    size_t count = cbNeeded / sizeof(HMODULE);
    if (count > 256) count = 256;
    for (size_t i = 0; i < count; ++i) {
        MODULEINFO mi{};
        char path_utf8[512]{};
        wchar_t wpath[512]{};
        if (::GetModuleInformation(proc, mods[i], &mi, sizeof(mi))) {
            DWORD len = ::GetModuleFileNameW(mods[i], wpath, 512);
            if (len > 0) {
                ::WideCharToMultiByte(CP_UTF8, 0, wpath, -1, path_utf8, sizeof(path_utf8) - 1, nullptr, nullptr);
            }
            cb(static_cast<uint64_t>(reinterpret_cast<uintptr_t>(mi.lpBaseOfDll)),
               static_cast<uint64_t>(mi.SizeOfImage),
               path_utf8, user);
        }
    }
#elif defined(__APPLE__)
    uint32_t count = _dyld_image_count();
    for (uint32_t i = 0; i < count; ++i) {
        const struct mach_header* hdr = _dyld_get_image_header(i);
        const char* name = _dyld_get_image_name(i);
        if (hdr && name) {
            cb(static_cast<uint64_t>(reinterpret_cast<uintptr_t>(hdr)), 0, name, user);
        }
    }
#elif defined(__ANDROID__) || defined(__linux__)
    struct Ctx { ModuleEnumCallback cb; void* user; } ctx{cb, user};
    dl_iterate_phdr(
        [](struct dl_phdr_info* info, size_t, void* data) -> int {
            Ctx* c = static_cast<Ctx*>(data);
            const char* name = (info->dlpi_name && info->dlpi_name[0]) ? info->dlpi_name : "<main>";
            uint64_t max_end = 0;
            for (int i = 0; i < info->dlpi_phnum; ++i) {
                uint64_t end = static_cast<uint64_t>(info->dlpi_phdr[i].p_vaddr + info->dlpi_phdr[i].p_memsz);
                if (end > max_end) max_end = end;
            }
            c->cb(static_cast<uint64_t>(info->dlpi_addr), max_end, name, c->user);
            return 0;
        },
        &ctx);
#endif
}

} // namespace uprof_gc
