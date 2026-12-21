#include "ovr_hooks.h"

#include "hook_state.h"
#include "ovr_abi.h"

#include <MinHook.h>

#include <cmath>
#include <mutex>
#include <unordered_set>

namespace linkpred::hook {
namespace {

std::mutex                 g_ovr_mutex;
std::unordered_set<void*>  g_hooked_targets;

PFN_ovr_GetTrackingState        g_orig_GetTrackingState = nullptr;
PFN_ovr_GetDevicePoses          g_orig_GetDevicePoses = nullptr;
PFN_ovr_GetPredictedDisplayTime g_orig_GetPredictedDisplayTime = nullptr;
PFN_ovr_GetTimeInSeconds        g_orig_GetTimeInSeconds = nullptr;

inline bool IsControllerDevice(ovrTrackedDeviceType t) noexcept {
    return t == ovrTrackedDevice_LTouch || t == ovrTrackedDevice_RTouch;
}

ovrTrackingState __cdecl Hook_ovr_GetTrackingState(
    ovrSession session,
    double     absTime,
    ovrBool    latencyMarker)
{
    const auto orig = g_orig_GetTrackingState;
    const double offsetSec = g_offset_sec.load(std::memory_order_relaxed);

    // Do NOT shift absTime == 0.0 ("most recent unpredicted state"),
    // and skip if disabled, re-entrant, or already shifted on the OpenXR layer.
    if (!IsHookActive() || offsetSec == 0.0 || absTime <= 0.0 ||
        g_in_ovr_hook || g_offset_applied_on_thread) {
        return orig(session, absTime, latencyMarker);
    }

    ScopedThreadFlag guard(g_in_ovr_hook);

    // Call 1: native 120 Hz head pose, status flags, and latency marker.
    ovrTrackingState state = orig(session, absTime, latencyMarker);

    // Call 2: shifted future sample strictly for hand/controller poses and status flags.
    double futureTime = absTime + offsetSec;
    if (futureTime <= 0.0) {
        futureTime = 1e-6;
    }
    const ovrTrackingState future = orig(session, futureTime, ovrFalse);

    state.HandPoses[ovrHand_Left]        = future.HandPoses[ovrHand_Left];
    state.HandPoses[ovrHand_Right]       = future.HandPoses[ovrHand_Right];
    state.HandStatusFlags[ovrHand_Left]  = future.HandStatusFlags[ovrHand_Left];
    state.HandStatusFlags[ovrHand_Right] = future.HandStatusFlags[ovrHand_Right];

    g_tracking_calls.fetch_add(1, std::memory_order_relaxed);
    return state;
}

ovrResult __cdecl Hook_ovr_GetDevicePoses(
    ovrSession            session,
    ovrTrackedDeviceType* deviceTypes,
    int                   deviceCount,
    double                absTime,
    ovrPoseStatef*        outDevicePoses)
{
    const auto orig = g_orig_GetDevicePoses;
    const double offsetSec = g_offset_sec.load(std::memory_order_relaxed);

    if (!IsHookActive() || offsetSec == 0.0 || absTime <= 0.0 ||
        !deviceTypes || !outDevicePoses || deviceCount <= 0 ||
        g_in_ovr_hook || g_offset_applied_on_thread) {
        return orig(session, deviceTypes, deviceCount, absTime, outDevicePoses);
    }

    ScopedThreadFlag guard(g_in_ovr_hook);

    // Call 1: preserve HMD and all non-controller devices at native absTime.
    const ovrResult res = orig(session, deviceTypes, deviceCount, absTime, outDevicePoses);
    if (res < 0) {
        return res;
    }

    double futureTime = absTime + offsetSec;
    if (futureTime <= 0.0) {
        futureTime = 1e-6;
    }

    // Query controller devices in stack-allocated chunks (zero heap allocation).
    constexpr int kChunkSize = 16;
    ovrTrackedDeviceType chunkTypes[kChunkSize];
    ovrPoseStatef        chunkPoses[kChunkSize];
    int                  chunkIndices[kChunkSize];
    int                  chunkCount = 0;

    bool anyController = false;
    for (int i = 0; i < deviceCount; ++i) {
        if (!IsControllerDevice(deviceTypes[i])) {
            continue;
        }
        anyController = true;
        chunkTypes[chunkCount] = deviceTypes[i];
        chunkIndices[chunkCount] = i;
        ++chunkCount;

        if (chunkCount == kChunkSize) {
            if (orig(session, chunkTypes, chunkCount, futureTime, chunkPoses) >= 0) {
                for (int k = 0; k < chunkCount; ++k) {
                    outDevicePoses[chunkIndices[k]] = chunkPoses[k];
                }
            }
            chunkCount = 0;
        }
    }

    if (chunkCount > 0) {
        if (orig(session, chunkTypes, chunkCount, futureTime, chunkPoses) >= 0) {
            for (int k = 0; k < chunkCount; ++k) {
                outDevicePoses[chunkIndices[k]] = chunkPoses[k];
            }
        }
    }

    if (anyController) {
        g_device_pose_calls.fetch_add(1, std::memory_order_relaxed);
    }
    return res;
}

double __cdecl Hook_ovr_GetPredictedDisplayTime(ovrSession session, long long frameIndex) {
    // Read-only telemetry: never alter returned display time.
    const double predicted = g_orig_GetPredictedDisplayTime(session, frameIndex);

    if (g_log_telemetry.load(std::memory_order_relaxed) &&
        !g_host_shutdown.load(std::memory_order_relaxed) &&
        g_orig_GetTimeInSeconds != nullptr) {
        const double now = g_orig_GetTimeInSeconds();
        const double leadMs = (predicted - now) * 1000.0;
        if (std::isfinite(leadMs) && leadMs > -500.0 && leadMs < 500.0) {
            const int64_t leadUs = static_cast<int64_t>(std::llround(leadMs * 1000.0));
            g_telemetry_lead_us_sum.fetch_add(leadUs, std::memory_order_relaxed);
            g_telemetry_samples.fetch_add(1, std::memory_order_relaxed);
        }
    }
    return predicted;
}

bool IsOvrPatchStillPresent(void* target) {
    if (!target) {
        return false;
    }
    MEMORY_BASIC_INFORMATION mbi{};
    if (VirtualQuery(target, &mbi, sizeof(mbi)) == 0) {
        return false;
    }
    if (mbi.State != MEM_COMMIT || (mbi.Protect & (PAGE_NOACCESS | PAGE_GUARD)) != 0) {
        return false;
    }
    return *static_cast<const uint8_t*>(target) == 0xE9;
}

template <typename FnPtr>
bool CreateAndEnableHookLocked(void* target, void* detour, FnPtr* outOriginal) {
    if (!target || target == detour) {
        return false;
    }
    if (g_hooked_targets.find(target) != g_hooked_targets.end()) {
        if (IsOvrPatchStillPresent(target)) {
            return true;
        }
        // DLL was unloaded and reloaded cleanly from disk; remove stale entry and re-hook.
        MH_RemoveHook(target);
        g_hooked_targets.erase(target);
    }
    void* orig = nullptr;
    const MH_STATUS createStatus = MH_CreateHook(target, detour, &orig);
    if (createStatus != MH_OK && createStatus != MH_ERROR_ALREADY_CREATED) {
        return false;
    }
    if (orig) {
        *outOriginal = reinterpret_cast<FnPtr>(orig);
    }
    const MH_STATUS enableStatus = MH_EnableHook(target);
    if (enableStatus != MH_OK && enableStatus != MH_ERROR_ENABLED) {
        return false;
    }
    g_hooked_targets.insert(target);
    return true;
}

} // namespace

bool InstallOvrHooksFromModule(HMODULE mod) {
    if (!mod) {
        return false;
    }

    std::lock_guard<std::mutex> lock(g_ovr_mutex);

    // GetProcAddress automatically resolves export forwarders (e.g., LibOVRRT64_1 -> LibOVRRTImpl64_1).
    auto pTime = reinterpret_cast<PFN_ovr_GetTimeInSeconds>(
        GetProcAddress(mod, "ovr_GetTimeInSeconds"));
    if (pTime && !g_orig_GetTimeInSeconds) {
        g_orig_GetTimeInSeconds = pTime;
    }

    bool anyHooked = g_ovr_hooked.load(std::memory_order_relaxed);

    auto pGetTrackingState = reinterpret_cast<void*>(
        GetProcAddress(mod, "ovr_GetTrackingState"));
    if (pGetTrackingState) {
        if (CreateAndEnableHookLocked(
                pGetTrackingState,
                reinterpret_cast<void*>(&Hook_ovr_GetTrackingState),
                &g_orig_GetTrackingState)) {
            anyHooked = true;
        }
    }

    auto pGetDevicePoses = reinterpret_cast<void*>(
        GetProcAddress(mod, "ovr_GetDevicePoses"));
    if (pGetDevicePoses) {
        if (CreateAndEnableHookLocked(
                pGetDevicePoses,
                reinterpret_cast<void*>(&Hook_ovr_GetDevicePoses),
                &g_orig_GetDevicePoses)) {
            anyHooked = true;
        }
    }

    auto pGetPredictedDisplayTime = reinterpret_cast<void*>(
        GetProcAddress(mod, "ovr_GetPredictedDisplayTime"));
    if (pGetPredictedDisplayTime) {
        CreateAndEnableHookLocked(
            pGetPredictedDisplayTime,
            reinterpret_cast<void*>(&Hook_ovr_GetPredictedDisplayTime),
            &g_orig_GetPredictedDisplayTime);
    }

    g_ovr_hooked.store(anyHooked, std::memory_order_relaxed);
    return anyHooked;
}

bool TryInstallOvrHooks() {
    if (g_ovr_hooked.load(std::memory_order_relaxed)) {
        return true;
    }

    // Prefer the real implementation DLL; fall back to the forwarder DLL.
    if (HMODULE impl = GetModuleHandleW(L"LibOVRRTImpl64_1.dll")) {
        if (InstallOvrHooksFromModule(impl)) {
            return true;
        }
    }
    if (HMODULE fwd = GetModuleHandleW(L"LibOVRRT64_1.dll")) {
        if (InstallOvrHooksFromModule(fwd)) {
            return true;
        }
    }
    return false;
}

void ResetOvrHookState() {
    std::lock_guard<std::mutex> lock(g_ovr_mutex);
    g_hooked_targets.clear();
    g_orig_GetTrackingState = nullptr;
    g_orig_GetDevicePoses = nullptr;
    g_orig_GetPredictedDisplayTime = nullptr;
    g_orig_GetTimeInSeconds = nullptr;
    g_ovr_hooked.store(false, std::memory_order_relaxed);
}

} // namespace linkpred::hook
