#pragma once

#include "config.h"

#include <atomic>
#include <cstdint>

namespace linkpred::hook {

inline std::atomic<bool>    g_enabled{true};
inline std::atomic<bool>    g_host_shutdown{false};
inline std::atomic<bool>    g_log_telemetry{true};
inline std::atomic<double>  g_offset_ms{kDefaultOffsetMs};
inline std::atomic<double>  g_offset_sec{kDefaultOffsetMs * 1e-3};
inline std::atomic<int64_t> g_offset_ns{static_cast<int64_t>(kDefaultOffsetMs * 1e6)};

inline std::atomic<int64_t>  g_telemetry_lead_us_sum{0};
inline std::atomic<uint64_t> g_telemetry_samples{0};
inline std::atomic<uint64_t> g_tracking_calls{0};
inline std::atomic<uint64_t> g_device_pose_calls{0};
inline std::atomic<uint64_t> g_xr_locate_calls{0};
inline std::atomic<uint64_t> g_xr_locate_total{0};
inline std::atomic<uint32_t> g_xr_action_space_count{0};

inline std::atomic<bool> g_ovr_hooked{false};
inline std::atomic<bool> g_xr_hooked{false};
inline std::atomic<bool> g_xr_loader_hooked{false};

// Re-entrancy and double-offset prevention guards
inline thread_local bool g_in_ovr_hook = false;
inline thread_local bool g_offset_applied_on_thread = false;

struct ScopedThreadFlag {
    bool& flag;
    bool  prev;

    explicit ScopedThreadFlag(bool& f) noexcept : flag(f), prev(f) {
        flag = true;
    }
    ~ScopedThreadFlag() noexcept {
        flag = prev;
    }

    ScopedThreadFlag(const ScopedThreadFlag&) = delete;
    ScopedThreadFlag& operator=(const ScopedThreadFlag&) = delete;
};

inline bool IsHookActive() noexcept {
    return g_enabled.load(std::memory_order_relaxed) &&
           !g_host_shutdown.load(std::memory_order_relaxed);
}

inline void ApplyConfigAtomics(const LinkPredConfig& cfg) noexcept {
    const double clampedMs = ClampOffsetMs(cfg.offset_ms);
    const double sec = clampedMs * 1e-3;
    const int64_t ns = static_cast<int64_t>(std::llround(clampedMs * 1e6));

    g_offset_ms.store(clampedMs, std::memory_order_relaxed);
    g_offset_sec.store(sec, std::memory_order_relaxed);
    g_offset_ns.store(ns, std::memory_order_relaxed);
    g_log_telemetry.store(cfg.log_telemetry, std::memory_order_relaxed);
    g_enabled.store(cfg.enabled, std::memory_order_relaxed);
}

} // namespace linkpred::hook
