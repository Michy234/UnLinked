#include "xr_hooks.h"

#include "hook_state.h"
#include "xr_abi.h"

#include <MinHook.h>

#include <cstdarg>
#include <cstdio>
#include <cstring>
#include <mutex>
#include <shared_mutex>
#include <unordered_map>
#include <unordered_set>

namespace linkpred::hook {
namespace {

std::mutex                   g_xr_mutex;
std::unordered_map<void*, void*> g_xr_raw_to_resolved;
std::unordered_set<void*>    g_xr_hooked_targets;
std::atomic<void*>           g_in_place_gipa_target{nullptr};

std::mutex                g_diag_mutex;
std::atomic<bool>         g_logged_first_action_space{false};

std::shared_mutex           g_spaces_mutex;
std::unordered_set<XrSpace> g_action_spaces;

// Runtime-layer originals
PFN_xrNegotiateLoaderRuntimeInterface g_orig_xrNegotiateLoaderRuntimeInterface = nullptr;
PFN_xrGetInstanceProcAddr             g_orig_xrGetInstanceProcAddr = nullptr;

PFN_xrCreateActionSpace g_orig_xrCreateActionSpace = nullptr;
PFN_xrDestroySpace      g_orig_xrDestroySpace = nullptr;
PFN_xrLocateSpace       g_orig_xrLocateSpace = nullptr;
PFN_xrLocateSpaces      g_orig_xrLocateSpaces = nullptr;
PFN_xrLocateSpaces      g_orig_xrLocateSpacesKHR = nullptr;

// Direct loader-export originals
PFN_xrGetInstanceProcAddr g_loader_orig_xrGetInstanceProcAddr = nullptr;
PFN_xrCreateActionSpace   g_loader_orig_xrCreateActionSpace = nullptr;
PFN_xrDestroySpace        g_loader_orig_xrDestroySpace = nullptr;
PFN_xrLocateSpace         g_loader_orig_xrLocateSpace = nullptr;
PFN_xrLocateSpaces        g_loader_orig_xrLocateSpaces = nullptr;

// Loader GIPA-returned originals (dedicated set so zero collision with direct/runtime hooks)
PFN_xrCreateActionSpace g_loader_gipa_orig_xrCreateActionSpace = nullptr;
PFN_xrDestroySpace      g_loader_gipa_orig_xrDestroySpace = nullptr;
PFN_xrLocateSpace       g_loader_gipa_orig_xrLocateSpace = nullptr;
PFN_xrLocateSpaces      g_loader_gipa_orig_xrLocateSpaces = nullptr;
PFN_xrLocateSpaces      g_loader_gipa_orig_xrLocateSpacesKHR = nullptr;

void WriteDiagLog(const char* fmt, ...) {
    if (!g_log_telemetry.load(std::memory_order_relaxed)) {
        return;
    }

    char tempDir[MAX_PATH]{};
    const DWORD tlen = GetTempPathA(static_cast<DWORD>(sizeof(tempDir)), tempDir);
    if (tlen == 0 || tlen >= sizeof(tempDir)) {
        return;
    }

    char logPath[MAX_PATH + 64]{};
    std::snprintf(logPath, sizeof(logPath), "%slinkpred_diag_%lu.log",
                  tempDir, static_cast<unsigned long>(GetCurrentProcessId()));

    SYSTEMTIME st{};
    GetLocalTime(&st);

    char body[512]{};
    va_list args;
    va_start(args, fmt);
    std::vsnprintf(body, sizeof(body), fmt, args);
    va_end(args);

    char line[600]{};
    const int n = std::snprintf(
        line, sizeof(line), "[%02u:%02u:%02u.%03u] %s\r\n",
        st.wHour, st.wMinute, st.wSecond, st.wMilliseconds, body);
    if (n <= 0) {
        return;
    }

    std::lock_guard<std::mutex> lock(g_diag_mutex);
    HANDLE hFile = CreateFileA(
        logPath, FILE_APPEND_DATA, FILE_SHARE_READ | FILE_SHARE_WRITE,
        nullptr, OPEN_ALWAYS, FILE_ATTRIBUTE_NORMAL, nullptr);
    if (hFile != INVALID_HANDLE_VALUE) {
        DWORD written = 0;
        WriteFile(hFile, line, static_cast<DWORD>(n), &written, nullptr);
        CloseHandle(hFile);
    }
}

void* ResolveJumpStub(void* p) {
    auto* cur = static_cast<uint8_t*>(p);
    for (int hop = 0; hop < 4 && cur != nullptr; ++hop) {
        MEMORY_BASIC_INFORMATION mbi{};
        if (VirtualQuery(cur, &mbi, sizeof(mbi)) == 0) {
            break;
        }
        if (mbi.State != MEM_COMMIT || (mbi.Protect & (PAGE_NOACCESS | PAGE_GUARD)) != 0) {
            break;
        }
        const auto regionEnd = reinterpret_cast<uintptr_t>(mbi.BaseAddress) + mbi.RegionSize;
        if (reinterpret_cast<uintptr_t>(cur) + 5 > regionEnd) {
            break;
        }
        if (cur[0] != 0xE9) {
            break;
        }
        int32_t disp = 0;
        std::memcpy(&disp, cur + 1, sizeof(disp));
        cur = cur + 5 + disp;
    }
    return cur;
}

bool IsPatchStillPresent(void* target) {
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
bool CreateAndEnableXrHookLocked(const char* label, void* rawTarget, void* detour, FnPtr* outOriginal) {
    if (!rawTarget || rawTarget == detour) {
        return false;
    }

    // Look up cached resolution so we never follow MinHook's own 0xE9 patch.
    void* target = nullptr;
    auto rawIt = g_xr_raw_to_resolved.find(rawTarget);
    if (rawIt != g_xr_raw_to_resolved.end()) {
        target = rawIt->second;
    } else {
        target = ResolveJumpStub(rawTarget);
    }

    if (!target || target == detour) {
        return false;
    }

    if (g_xr_hooked_targets.find(target) != g_xr_hooked_targets.end()) {
        if (IsPatchStillPresent(target)) {
            return true;
        }
        // DLL was unloaded and reloaded cleanly from disk; remove stale hook and re-patch.
        WriteDiagLog("Reload detected for %s at %p; removing stale MinHook entry and re-hooking", label, target);
        MH_RemoveHook(target);
        g_xr_hooked_targets.erase(target);
        if (g_in_place_gipa_target.load(std::memory_order_relaxed) == target) {
            g_in_place_gipa_target.store(nullptr, std::memory_order_relaxed);
        }
    }

    void* orig = nullptr;
    const MH_STATUS createStatus = MH_CreateHook(target, detour, &orig);
    if (createStatus != MH_OK && createStatus != MH_ERROR_ALREADY_CREATED) {
        WriteDiagLog("MH_CreateHook(%s) raw=%p resolved=%p FAILED status=%d",
                     label, rawTarget, target, static_cast<int>(createStatus));
        return false;
    }
    if (orig) {
        *outOriginal = reinterpret_cast<FnPtr>(orig);
    }
    const MH_STATUS enableStatus = MH_EnableHook(target);
    if (enableStatus != MH_OK && enableStatus != MH_ERROR_ENABLED) {
        WriteDiagLog("MH_EnableHook(%s) raw=%p resolved=%p FAILED status=%d",
                     label, rawTarget, target, static_cast<int>(enableStatus));
        return false;
    }
    g_xr_hooked_targets.insert(target);
    g_xr_raw_to_resolved[rawTarget] = target;
    WriteDiagLog("Hooked %s raw=%p resolved=%p orig=%p", label, rawTarget, target, orig);
    return true;
}

inline bool IsTrackedActionSpace(XrSpace space) {
    std::shared_lock<std::shared_mutex> lock(g_spaces_mutex);
    return g_action_spaces.find(space) != g_action_spaces.end();
}

inline XrTime ShiftXrTime(XrTime time, int64_t offsetNs) noexcept {
    if (offsetNs > 0 && time > INT64_MAX - offsetNs) {
        return INT64_MAX;
    }
    const XrTime shifted = time + offsetNs;
    return shifted > 0 ? shifted : 1;
}

inline XrSpaceVelocities* FindSpaceVelocities(void* nextChain) noexcept {
    auto* cur = reinterpret_cast<XrBaseOutStructure*>(nextChain);
    while (cur) {
        if (cur->type == XR_TYPE_SPACE_VELOCITIES) {
            return reinterpret_cast<XrSpaceVelocities*>(cur);
        }
        cur = cur->next;
    }
    return nullptr;
}

XrResult ExecuteCreateActionSpace(
    const char*                    source,
    PFN_xrCreateActionSpace        orig,
    XrSession                      session,
    const XrActionSpaceCreateInfo* createInfo,
    XrSpace*                       space)
{
    const XrResult res = orig(session, createInfo, space);
    if (XR_SUCCEEDED(res) && space && *space != 0) {
        uint32_t count = 0;
        {
            std::unique_lock<std::shared_mutex> lock(g_spaces_mutex);
            g_action_spaces.insert(*space);
            count = static_cast<uint32_t>(g_action_spaces.size());
            g_xr_action_space_count.store(count, std::memory_order_relaxed);
        }
        if (!g_logged_first_action_space.exchange(true, std::memory_order_relaxed)) {
            WriteDiagLog("First xrCreateActionSpace via %s: space=0x%llx count=%u",
                         source, static_cast<unsigned long long>(*space), count);
        }
    }
    return res;
}

XrResult ExecuteDestroySpace(PFN_xrDestroySpace orig, XrSpace space) {
    if (space != 0) {
        std::unique_lock<std::shared_mutex> lock(g_spaces_mutex);
        g_action_spaces.erase(space);
        g_xr_action_space_count.store(static_cast<uint32_t>(g_action_spaces.size()), std::memory_order_relaxed);
    }
    return orig(space);
}

XrResult ExecuteLocateSpace(
    PFN_xrLocateSpace orig,
    XrSpace           space,
    XrSpace           baseSpace,
    XrTime            time,
    XrSpaceLocation*  location)
{
    if (g_offset_applied_on_thread) {
        return orig(space, baseSpace, time, location);
    }

    g_xr_locate_total.fetch_add(1, std::memory_order_relaxed);

    const int64_t offsetNs = g_offset_ns.load(std::memory_order_relaxed);
    if (!IsHookActive() || offsetNs == 0 || time <= 0 || !IsTrackedActionSpace(space)) {
        return orig(space, baseSpace, time, location);
    }

    ScopedThreadFlag guard(g_offset_applied_on_thread);
    g_xr_locate_calls.fetch_add(1, std::memory_order_relaxed);
    return orig(space, baseSpace, ShiftXrTime(time, offsetNs), location);
}

XrResult ExecuteLocateSpacesHook(
    PFN_xrLocateSpaces        orig,
    XrSession                 session,
    const XrSpacesLocateInfo* locateInfo,
    XrSpaceLocations*         spaceLocations)
{
    if (g_offset_applied_on_thread) {
        return orig(session, locateInfo, spaceLocations);
    }

    g_xr_locate_total.fetch_add(1, std::memory_order_relaxed);

    const int64_t offsetNs = g_offset_ns.load(std::memory_order_relaxed);
    if (!IsHookActive() || offsetNs == 0 || !locateInfo || !spaceLocations ||
        locateInfo->time <= 0 || locateInfo->spaceCount == 0 ||
        !locateInfo->spaces || !spaceLocations->locations) {
        return orig(session, locateInfo, spaceLocations);
    }

    uint32_t actionCount = 0;
    {
        std::shared_lock<std::shared_mutex> lock(g_spaces_mutex);
        for (uint32_t i = 0; i < locateInfo->spaceCount; ++i) {
            if (g_action_spaces.find(locateInfo->spaces[i]) != g_action_spaces.end()) {
                ++actionCount;
            }
        }
    }

    if (actionCount == 0) {
        return orig(session, locateInfo, spaceLocations);
    }

    const XrTime shiftedTime = ShiftXrTime(locateInfo->time, offsetNs);

    if (actionCount == locateInfo->spaceCount) {
        XrSpacesLocateInfo shiftedInfo = *locateInfo;
        shiftedInfo.time = shiftedTime;

        ScopedThreadFlag guard(g_offset_applied_on_thread);
        g_xr_locate_calls.fetch_add(1, std::memory_order_relaxed);
        return orig(session, &shiftedInfo, spaceLocations);
    }

    const XrResult res = orig(session, locateInfo, spaceLocations);
    if (!XR_SUCCEEDED(res)) {
        return res;
    }

    XrSpaceVelocities* dstVel = FindSpaceVelocities(spaceLocations->next);
    const bool hasVel = dstVel && dstVel->velocities && dstVel->velocityCount >= locateInfo->spaceCount;

    constexpr uint32_t kChunkSize = 16;
    XrSpace             chunkSpaces[kChunkSize];
    uint32_t            chunkIndices[kChunkSize];
    XrSpaceLocationData chunkLocations[kChunkSize];
    XrSpaceVelocityData chunkVelocities[kChunkSize];
    uint32_t            chunkCount = 0;

    auto flushChunk = [&]() {
        if (chunkCount == 0) {
            return;
        }
        XrSpacesLocateInfo subInfo{};
        subInfo.type       = locateInfo->type;
        subInfo.next       = locateInfo->next;
        subInfo.baseSpace  = locateInfo->baseSpace;
        subInfo.time       = shiftedTime;
        subInfo.spaceCount = chunkCount;
        subInfo.spaces     = chunkSpaces;

        XrSpaceVelocities subVel{};
        XrSpaceLocations  subOut{};
        subOut.type          = XR_TYPE_SPACE_LOCATIONS;
        subOut.next          = nullptr;
        subOut.locationCount = chunkCount;
        subOut.locations     = chunkLocations;

        if (hasVel) {
            subVel.type          = XR_TYPE_SPACE_VELOCITIES;
            subVel.next          = nullptr;
            subVel.velocityCount = chunkCount;
            subVel.velocities    = chunkVelocities;
            subOut.next          = &subVel;
        }

        if (XR_SUCCEEDED(orig(session, &subInfo, &subOut))) {
            for (uint32_t k = 0; k < chunkCount; ++k) {
                const uint32_t idx = chunkIndices[k];
                if (idx < spaceLocations->locationCount) {
                    spaceLocations->locations[idx] = chunkLocations[k];
                }
                if (hasVel && idx < dstVel->velocityCount) {
                    dstVel->velocities[idx] = chunkVelocities[k];
                }
            }
        }
        chunkCount = 0;
    };

    ScopedThreadFlag guard(g_offset_applied_on_thread);
    for (uint32_t i = 0; i < locateInfo->spaceCount; ++i) {
        if (!IsTrackedActionSpace(locateInfo->spaces[i])) {
            continue;
        }
        chunkSpaces[chunkCount] = locateInfo->spaces[i];
        chunkIndices[chunkCount] = i;
        ++chunkCount;

        if (chunkCount == kChunkSize) {
            flushChunk();
        }
    }
    flushChunk();

    g_xr_locate_calls.fetch_add(1, std::memory_order_relaxed);
    return res;
}

// --- Runtime-layer detours ---
XrResult XRAPI_CALL Hook_xrCreateActionSpace(
    XrSession                      session,
    const XrActionSpaceCreateInfo* createInfo,
    XrSpace*                       space)
{
    return ExecuteCreateActionSpace("runtime", g_orig_xrCreateActionSpace, session, createInfo, space);
}

XrResult XRAPI_CALL Hook_xrDestroySpace(XrSpace space) {
    return ExecuteDestroySpace(g_orig_xrDestroySpace, space);
}

XrResult XRAPI_CALL Hook_xrLocateSpace(
    XrSpace          space,
    XrSpace          baseSpace,
    XrTime           time,
    XrSpaceLocation* location)
{
    return ExecuteLocateSpace(g_orig_xrLocateSpace, space, baseSpace, time, location);
}

XrResult XRAPI_CALL Hook_xrLocateSpaces(
    XrSession                 session,
    const XrSpacesLocateInfo* locateInfo,
    XrSpaceLocations*         spaceLocations)
{
    return ExecuteLocateSpacesHook(g_orig_xrLocateSpaces, session, locateInfo, spaceLocations);
}

XrResult XRAPI_CALL Hook_xrLocateSpacesKHR(
    XrSession                 session,
    const XrSpacesLocateInfo* locateInfo,
    XrSpaceLocations*         spaceLocations)
{
    return ExecuteLocateSpacesHook(g_orig_xrLocateSpacesKHR, session, locateInfo, spaceLocations);
}

// --- Direct loader-export detours ---
XrResult XRAPI_CALL Hook_Loader_xrCreateActionSpace(
    XrSession                      session,
    const XrActionSpaceCreateInfo* createInfo,
    XrSpace*                       space)
{
    return ExecuteCreateActionSpace("loader", g_loader_orig_xrCreateActionSpace, session, createInfo, space);
}

XrResult XRAPI_CALL Hook_Loader_xrDestroySpace(XrSpace space) {
    return ExecuteDestroySpace(g_loader_orig_xrDestroySpace, space);
}

XrResult XRAPI_CALL Hook_Loader_xrLocateSpace(
    XrSpace          space,
    XrSpace          baseSpace,
    XrTime           time,
    XrSpaceLocation* location)
{
    return ExecuteLocateSpace(g_loader_orig_xrLocateSpace, space, baseSpace, time, location);
}

XrResult XRAPI_CALL Hook_Loader_xrLocateSpaces(
    XrSession                 session,
    const XrSpacesLocateInfo* locateInfo,
    XrSpaceLocations*         spaceLocations)
{
    return ExecuteLocateSpacesHook(g_loader_orig_xrLocateSpaces, session, locateInfo, spaceLocations);
}

// --- Loader GIPA-returned detours ---
XrResult XRAPI_CALL Hook_LoaderGipa_xrCreateActionSpace(
    XrSession                      session,
    const XrActionSpaceCreateInfo* createInfo,
    XrSpace*                       space)
{
    return ExecuteCreateActionSpace("loader_gipa", g_loader_gipa_orig_xrCreateActionSpace, session, createInfo, space);
}

XrResult XRAPI_CALL Hook_LoaderGipa_xrDestroySpace(XrSpace space) {
    return ExecuteDestroySpace(g_loader_gipa_orig_xrDestroySpace, space);
}

XrResult XRAPI_CALL Hook_LoaderGipa_xrLocateSpace(
    XrSpace          space,
    XrSpace          baseSpace,
    XrTime           time,
    XrSpaceLocation* location)
{
    return ExecuteLocateSpace(g_loader_gipa_orig_xrLocateSpace, space, baseSpace, time, location);
}

XrResult XRAPI_CALL Hook_LoaderGipa_xrLocateSpaces(
    XrSession                 session,
    const XrSpacesLocateInfo* locateInfo,
    XrSpaceLocations*         spaceLocations)
{
    return ExecuteLocateSpacesHook(g_loader_gipa_orig_xrLocateSpaces, session, locateInfo, spaceLocations);
}

XrResult XRAPI_CALL Hook_LoaderGipa_xrLocateSpacesKHR(
    XrSession                 session,
    const XrSpacesLocateInfo* locateInfo,
    XrSpaceLocations*         spaceLocations)
{
    return ExecuteLocateSpacesHook(g_loader_gipa_orig_xrLocateSpacesKHR, session, locateInfo, spaceLocations);
}

bool IsOwnXrDetour(PFN_xrVoidFunction fn) noexcept {
    const void* p = reinterpret_cast<const void*>(fn);
    return p == reinterpret_cast<const void*>(&Hook_xrCreateActionSpace) ||
           p == reinterpret_cast<const void*>(&Hook_xrDestroySpace) ||
           p == reinterpret_cast<const void*>(&Hook_xrLocateSpace) ||
           p == reinterpret_cast<const void*>(&Hook_xrLocateSpaces) ||
           p == reinterpret_cast<const void*>(&Hook_xrLocateSpacesKHR) ||
           p == reinterpret_cast<const void*>(&Hook_Loader_xrCreateActionSpace) ||
           p == reinterpret_cast<const void*>(&Hook_Loader_xrDestroySpace) ||
           p == reinterpret_cast<const void*>(&Hook_Loader_xrLocateSpace) ||
           p == reinterpret_cast<const void*>(&Hook_Loader_xrLocateSpaces) ||
           p == reinterpret_cast<const void*>(&Hook_LoaderGipa_xrCreateActionSpace) ||
           p == reinterpret_cast<const void*>(&Hook_LoaderGipa_xrDestroySpace) ||
           p == reinterpret_cast<const void*>(&Hook_LoaderGipa_xrLocateSpace) ||
           p == reinterpret_cast<const void*>(&Hook_LoaderGipa_xrLocateSpaces) ||
           p == reinterpret_cast<const void*>(&Hook_LoaderGipa_xrLocateSpacesKHR);
}

XrResult XRAPI_CALL Hook_Loader_xrGetInstanceProcAddr(
    XrInstance          instance,
    const char*         name,
    PFN_xrVoidFunction* function)
{
    const auto orig = g_loader_orig_xrGetInstanceProcAddr;
    const XrResult res = orig(instance, name, function);
    if (!XR_SUCCEEDED(res) || !name || !function || !*function) {
        return res;
    }

    const bool interesting =
        std::strcmp(name, "xrCreateActionSpace") == 0 ||
        std::strcmp(name, "xrDestroySpace") == 0 ||
        std::strcmp(name, "xrLocateSpace") == 0 ||
        std::strcmp(name, "xrLocateSpaces") == 0 ||
        std::strcmp(name, "xrLocateSpacesKHR") == 0;
    if (!interesting) {
        return res;
    }

    if (IsOwnXrDetour(*function)) {
        return res;
    }

    void* resolved = ResolveJumpStub(reinterpret_cast<void*>(*function));
    bool alreadyHooked = false;
    {
        std::lock_guard<std::mutex> lock(g_xr_mutex);
        auto rawIt = g_xr_raw_to_resolved.find(reinterpret_cast<void*>(*function));
        if (rawIt != g_xr_raw_to_resolved.end()) {
            resolved = rawIt->second;
        }
        alreadyHooked = (g_xr_hooked_targets.find(resolved) != g_xr_hooked_targets.end()) &&
                        IsPatchStillPresent(resolved);
    }

    if (alreadyHooked) {
        WriteDiagLog("loader_gipa(%s): already hooked in-place target=%p", name, resolved);
        return res;
    }

    if (std::strcmp(name, "xrCreateActionSpace") == 0) {
        if (*function != reinterpret_cast<PFN_xrVoidFunction>(&Hook_LoaderGipa_xrCreateActionSpace)) {
            g_loader_gipa_orig_xrCreateActionSpace = reinterpret_cast<PFN_xrCreateActionSpace>(*function);
            *function = reinterpret_cast<PFN_xrVoidFunction>(&Hook_LoaderGipa_xrCreateActionSpace);
            WriteDiagLog("loader_gipa wrapped %s raw=%p resolved=%p", name, g_loader_gipa_orig_xrCreateActionSpace, resolved);
        }
    } else if (std::strcmp(name, "xrDestroySpace") == 0) {
        if (*function != reinterpret_cast<PFN_xrVoidFunction>(&Hook_LoaderGipa_xrDestroySpace)) {
            g_loader_gipa_orig_xrDestroySpace = reinterpret_cast<PFN_xrDestroySpace>(*function);
            *function = reinterpret_cast<PFN_xrVoidFunction>(&Hook_LoaderGipa_xrDestroySpace);
            WriteDiagLog("loader_gipa wrapped %s raw=%p resolved=%p", name, g_loader_gipa_orig_xrDestroySpace, resolved);
        }
    } else if (std::strcmp(name, "xrLocateSpace") == 0) {
        if (*function != reinterpret_cast<PFN_xrVoidFunction>(&Hook_LoaderGipa_xrLocateSpace)) {
            g_loader_gipa_orig_xrLocateSpace = reinterpret_cast<PFN_xrLocateSpace>(*function);
            *function = reinterpret_cast<PFN_xrVoidFunction>(&Hook_LoaderGipa_xrLocateSpace);
            WriteDiagLog("loader_gipa wrapped %s raw=%p resolved=%p", name, g_loader_gipa_orig_xrLocateSpace, resolved);
        }
    } else if (std::strcmp(name, "xrLocateSpaces") == 0) {
        if (*function != reinterpret_cast<PFN_xrVoidFunction>(&Hook_LoaderGipa_xrLocateSpaces)) {
            g_loader_gipa_orig_xrLocateSpaces = reinterpret_cast<PFN_xrLocateSpaces>(*function);
            *function = reinterpret_cast<PFN_xrVoidFunction>(&Hook_LoaderGipa_xrLocateSpaces);
            WriteDiagLog("loader_gipa wrapped %s raw=%p resolved=%p", name, g_loader_gipa_orig_xrLocateSpaces, resolved);
        }
    } else if (std::strcmp(name, "xrLocateSpacesKHR") == 0) {
        if (*function != reinterpret_cast<PFN_xrVoidFunction>(&Hook_LoaderGipa_xrLocateSpacesKHR)) {
            g_loader_gipa_orig_xrLocateSpacesKHR = reinterpret_cast<PFN_xrLocateSpaces>(*function);
            *function = reinterpret_cast<PFN_xrVoidFunction>(&Hook_LoaderGipa_xrLocateSpacesKHR);
            WriteDiagLog("loader_gipa wrapped %s raw=%p resolved=%p", name, g_loader_gipa_orig_xrLocateSpacesKHR, resolved);
        }
    }

    return res;
}

XrResult XRAPI_CALL Hook_xrGetInstanceProcAddr(
    XrInstance          instance,
    const char*         name,
    PFN_xrVoidFunction* function)
{
    const auto orig = g_orig_xrGetInstanceProcAddr;
    const XrResult res = orig(instance, name, function);
    if (!XR_SUCCEEDED(res) || !name || !function || !*function) {
        return res;
    }

    if (std::strcmp(name, "xrGetInstanceProcAddr") == 0) {
        void* rawFn = reinterpret_cast<void*>(*function);
        if (rawFn != reinterpret_cast<void*>(&Hook_xrGetInstanceProcAddr)) {
            std::lock_guard<std::mutex> lock(g_xr_mutex);
            void* target = rawFn;
            auto it = g_xr_raw_to_resolved.find(rawFn);
            if (it != g_xr_raw_to_resolved.end()) {
                target = it->second;
            }
            if (target != g_in_place_gipa_target.load(std::memory_order_relaxed)) {
                if (CreateAndEnableXrHookLocked(
                        "runtime.gipa_self",
                        rawFn,
                        reinterpret_cast<void*>(&Hook_xrGetInstanceProcAddr),
                        &g_orig_xrGetInstanceProcAddr)) {
                    auto resolvedIt = g_xr_raw_to_resolved.find(rawFn);
                    if (resolvedIt != g_xr_raw_to_resolved.end()) {
                        g_in_place_gipa_target.store(resolvedIt->second, std::memory_order_relaxed);
                    }
                } else {
                    g_orig_xrGetInstanceProcAddr = reinterpret_cast<PFN_xrGetInstanceProcAddr>(*function);
                    *function = reinterpret_cast<PFN_xrVoidFunction>(&Hook_xrGetInstanceProcAddr);
                    WriteDiagLog("runtime_gipa wrapped xrGetInstanceProcAddr (fallback)");
                }
            }
        }
    } else if (std::strcmp(name, "xrCreateActionSpace") == 0) {
        if (!IsOwnXrDetour(*function)) {
            std::lock_guard<std::mutex> lock(g_xr_mutex);
            if (!CreateAndEnableXrHookLocked(
                    "rt.xrCreateActionSpace",
                    reinterpret_cast<void*>(*function),
                    reinterpret_cast<void*>(&Hook_xrCreateActionSpace),
                    &g_orig_xrCreateActionSpace)) {
                g_orig_xrCreateActionSpace = reinterpret_cast<PFN_xrCreateActionSpace>(*function);
                *function = reinterpret_cast<PFN_xrVoidFunction>(&Hook_xrCreateActionSpace);
                WriteDiagLog("runtime_gipa wrapped xrCreateActionSpace (fallback) orig=%p", g_orig_xrCreateActionSpace);
            }
        }
    } else if (std::strcmp(name, "xrDestroySpace") == 0) {
        if (!IsOwnXrDetour(*function)) {
            std::lock_guard<std::mutex> lock(g_xr_mutex);
            if (!CreateAndEnableXrHookLocked(
                    "rt.xrDestroySpace",
                    reinterpret_cast<void*>(*function),
                    reinterpret_cast<void*>(&Hook_xrDestroySpace),
                    &g_orig_xrDestroySpace)) {
                g_orig_xrDestroySpace = reinterpret_cast<PFN_xrDestroySpace>(*function);
                *function = reinterpret_cast<PFN_xrVoidFunction>(&Hook_xrDestroySpace);
                WriteDiagLog("runtime_gipa wrapped xrDestroySpace (fallback) orig=%p", g_orig_xrDestroySpace);
            }
        }
    } else if (std::strcmp(name, "xrLocateSpace") == 0) {
        if (!IsOwnXrDetour(*function)) {
            std::lock_guard<std::mutex> lock(g_xr_mutex);
            if (!CreateAndEnableXrHookLocked(
                    "rt.xrLocateSpace",
                    reinterpret_cast<void*>(*function),
                    reinterpret_cast<void*>(&Hook_xrLocateSpace),
                    &g_orig_xrLocateSpace)) {
                g_orig_xrLocateSpace = reinterpret_cast<PFN_xrLocateSpace>(*function);
                *function = reinterpret_cast<PFN_xrVoidFunction>(&Hook_xrLocateSpace);
                WriteDiagLog("runtime_gipa wrapped xrLocateSpace (fallback) orig=%p", g_orig_xrLocateSpace);
            }
        }
    } else if (std::strcmp(name, "xrLocateSpaces") == 0) {
        if (!IsOwnXrDetour(*function)) {
            std::lock_guard<std::mutex> lock(g_xr_mutex);
            if (!CreateAndEnableXrHookLocked(
                    "rt.xrLocateSpaces",
                    reinterpret_cast<void*>(*function),
                    reinterpret_cast<void*>(&Hook_xrLocateSpaces),
                    &g_orig_xrLocateSpaces)) {
                g_orig_xrLocateSpaces = reinterpret_cast<PFN_xrLocateSpaces>(*function);
                *function = reinterpret_cast<PFN_xrVoidFunction>(&Hook_xrLocateSpaces);
                WriteDiagLog("runtime_gipa wrapped xrLocateSpaces (fallback) orig=%p", g_orig_xrLocateSpaces);
            }
        }
    } else if (std::strcmp(name, "xrLocateSpacesKHR") == 0) {
        if (!IsOwnXrDetour(*function)) {
            std::lock_guard<std::mutex> lock(g_xr_mutex);
            if (!CreateAndEnableXrHookLocked(
                    "rt.xrLocateSpacesKHR",
                    reinterpret_cast<void*>(*function),
                    reinterpret_cast<void*>(&Hook_xrLocateSpacesKHR),
                    &g_orig_xrLocateSpacesKHR)) {
                g_orig_xrLocateSpacesKHR = reinterpret_cast<PFN_xrLocateSpaces>(*function);
                *function = reinterpret_cast<PFN_xrVoidFunction>(&Hook_xrLocateSpacesKHR);
                WriteDiagLog("runtime_gipa wrapped xrLocateSpacesKHR (fallback) orig=%p", g_orig_xrLocateSpacesKHR);
            }
        }
    }

    return res;
}

XrResult XRAPI_CALL Hook_xrNegotiateLoaderRuntimeInterface(
    const XrNegotiateLoaderInfo* loaderInfo,
    XrNegotiateRuntimeRequest*   runtimeRequest)
{
    const auto orig = g_orig_xrNegotiateLoaderRuntimeInterface;
    const XrResult res = orig(loaderInfo, runtimeRequest);
    WriteDiagLog("xrNegotiateLoaderRuntimeInterface fired res=%d gipa=%p",
                 static_cast<int>(res),
                 runtimeRequest ? reinterpret_cast<void*>(runtimeRequest->getInstanceProcAddr) : nullptr);

    if (XR_SUCCEEDED(res) && runtimeRequest && runtimeRequest->getInstanceProcAddr) {
        // Pass raw pointer directly so CreateAndEnableXrHookLocked checks g_xr_raw_to_resolved
        // and never follows MinHook's own 0xE9 patch on repeated negotiation calls.
        void* rawGipa = reinterpret_cast<void*>(runtimeRequest->getInstanceProcAddr);
        if (rawGipa != reinterpret_cast<void*>(&Hook_xrGetInstanceProcAddr)) {
            std::lock_guard<std::mutex> lock(g_xr_mutex);
            if (CreateAndEnableXrHookLocked(
                    "runtime.getInstanceProcAddr",
                    rawGipa,
                    reinterpret_cast<void*>(&Hook_xrGetInstanceProcAddr),
                    &g_orig_xrGetInstanceProcAddr)) {
                auto it = g_xr_raw_to_resolved.find(rawGipa);
                if (it != g_xr_raw_to_resolved.end()) {
                    g_in_place_gipa_target.store(it->second, std::memory_order_relaxed);
                }
            } else {
                g_orig_xrGetInstanceProcAddr = runtimeRequest->getInstanceProcAddr;
                runtimeRequest->getInstanceProcAddr = &Hook_xrGetInstanceProcAddr;
                WriteDiagLog("Fallback: replaced runtimeRequest->getInstanceProcAddr directly");
            }
        }
    }
    return res;
}

} // namespace

bool InstallXrHooksFromModule(HMODULE mod) {
    if (!mod) {
        return false;
    }

    std::lock_guard<std::mutex> lock(g_xr_mutex);

    bool anyHooked = g_xr_hooked.load(std::memory_order_relaxed);

    auto pNegotiate = reinterpret_cast<void*>(
        GetProcAddress(mod, "xrNegotiateLoaderRuntimeInterface"));
    if (pNegotiate) {
        if (CreateAndEnableXrHookLocked(
                "rt.xrNegotiateLoaderRuntimeInterface",
                pNegotiate,
                reinterpret_cast<void*>(&Hook_xrNegotiateLoaderRuntimeInterface),
                &g_orig_xrNegotiateLoaderRuntimeInterface)) {
            anyHooked = true;
        }
    }

    auto pGetProc = reinterpret_cast<void*>(
        GetProcAddress(mod, "xrGetInstanceProcAddr"));
    if (pGetProc) {
        void* resolved = ResolveJumpStub(pGetProc);
        if (CreateAndEnableXrHookLocked(
                "rt.xrGetInstanceProcAddr",
                resolved,
                reinterpret_cast<void*>(&Hook_xrGetInstanceProcAddr),
                &g_orig_xrGetInstanceProcAddr)) {
            g_in_place_gipa_target.store(resolved, std::memory_order_relaxed);
            anyHooked = true;
        }
    }

    g_xr_hooked.store(anyHooked, std::memory_order_relaxed);
    return anyHooked;
}

bool InstallXrLoaderHooksFromModule(HMODULE loaderMod) {
    if (!loaderMod) {
        return false;
    }

    std::lock_guard<std::mutex> lock(g_xr_mutex);

    bool anyHooked = g_xr_loader_hooked.load(std::memory_order_relaxed);

    if (void* pGipa = reinterpret_cast<void*>(GetProcAddress(loaderMod, "xrGetInstanceProcAddr"))) {
        if (CreateAndEnableXrHookLocked(
                "loader.xrGetInstanceProcAddr",
                pGipa,
                reinterpret_cast<void*>(&Hook_Loader_xrGetInstanceProcAddr),
                &g_loader_orig_xrGetInstanceProcAddr)) {
            anyHooked = true;
        }
    }
    if (void* pCreate = reinterpret_cast<void*>(GetProcAddress(loaderMod, "xrCreateActionSpace"))) {
        if (CreateAndEnableXrHookLocked(
                "loader.xrCreateActionSpace",
                pCreate,
                reinterpret_cast<void*>(&Hook_Loader_xrCreateActionSpace),
                &g_loader_orig_xrCreateActionSpace)) {
            anyHooked = true;
        }
    }
    if (void* pDestroy = reinterpret_cast<void*>(GetProcAddress(loaderMod, "xrDestroySpace"))) {
        if (CreateAndEnableXrHookLocked(
                "loader.xrDestroySpace",
                pDestroy,
                reinterpret_cast<void*>(&Hook_Loader_xrDestroySpace),
                &g_loader_orig_xrDestroySpace)) {
            anyHooked = true;
        }
    }
    if (void* pLocate = reinterpret_cast<void*>(GetProcAddress(loaderMod, "xrLocateSpace"))) {
        if (CreateAndEnableXrHookLocked(
                "loader.xrLocateSpace",
                pLocate,
                reinterpret_cast<void*>(&Hook_Loader_xrLocateSpace),
                &g_loader_orig_xrLocateSpace)) {
            anyHooked = true;
        }
    }
    if (void* pLocateSpaces = reinterpret_cast<void*>(GetProcAddress(loaderMod, "xrLocateSpaces"))) {
        if (CreateAndEnableXrHookLocked(
                "loader.xrLocateSpaces",
                pLocateSpaces,
                reinterpret_cast<void*>(&Hook_Loader_xrLocateSpaces),
                &g_loader_orig_xrLocateSpaces)) {
            anyHooked = true;
        }
    }

    g_xr_loader_hooked.store(anyHooked, std::memory_order_relaxed);
    return anyHooked;
}

bool TryInstallXrHooks() {
    // Always check loaded modules: InstallXr* are fast O(1) no-ops when 0xE9 patches are intact,
    // and automatically re-patch if Unity/OpenXR unloaded and reloaded a DLL cleanly from disk.
    bool rtOk = false;
    if (HMODULE impl = GetModuleHandleW(L"LibOVRRTImpl64_1.dll")) {
        rtOk = InstallXrHooksFromModule(impl);
    }
    if (!rtOk) {
        if (HMODULE fwd = GetModuleHandleW(L"LibOVRRT64_1.dll")) {
            rtOk = InstallXrHooksFromModule(fwd);
        }
    }

    bool loaderOk = false;
    if (HMODULE loader = GetModuleHandleW(L"openxr_loader.dll")) {
        loaderOk = InstallXrLoaderHooksFromModule(loader);
    }

    return rtOk || loaderOk;
}

void ResetXrHookState() {
    std::lock_guard<std::mutex> lock(g_xr_mutex);
    g_xr_raw_to_resolved.clear();
    g_xr_hooked_targets.clear();
    g_in_place_gipa_target.store(nullptr, std::memory_order_relaxed);
    g_logged_first_action_space.store(false, std::memory_order_relaxed);

    g_orig_xrNegotiateLoaderRuntimeInterface = nullptr;
    g_orig_xrGetInstanceProcAddr = nullptr;
    g_orig_xrCreateActionSpace = nullptr;
    g_orig_xrDestroySpace = nullptr;
    g_orig_xrLocateSpace = nullptr;
    g_orig_xrLocateSpaces = nullptr;
    g_orig_xrLocateSpacesKHR = nullptr;

    g_loader_orig_xrGetInstanceProcAddr = nullptr;
    g_loader_orig_xrCreateActionSpace = nullptr;
    g_loader_orig_xrDestroySpace = nullptr;
    g_loader_orig_xrLocateSpace = nullptr;
    g_loader_orig_xrLocateSpaces = nullptr;

    g_loader_gipa_orig_xrCreateActionSpace = nullptr;
    g_loader_gipa_orig_xrDestroySpace = nullptr;
    g_loader_gipa_orig_xrLocateSpace = nullptr;
    g_loader_gipa_orig_xrLocateSpaces = nullptr;
    g_loader_gipa_orig_xrLocateSpacesKHR = nullptr;

    g_xr_hooked.store(false, std::memory_order_relaxed);
    g_xr_loader_hooked.store(false, std::memory_order_relaxed);

    std::unique_lock<std::shared_mutex> slock(g_spaces_mutex);
    g_action_spaces.clear();
    g_xr_action_space_count.store(0, std::memory_order_relaxed);
}

} // namespace linkpred::hook
