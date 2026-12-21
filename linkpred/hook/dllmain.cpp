#include "config.h"
#include "hook_state.h"
#include "ovr_hooks.h"
#include "xr_hooks.h"

#include <MinHook.h>

#include <windows.h>

#include <cmath>
#include <cstdio>
#include <cstring>
#include <cwchar>
#include <mutex>
#include <string>

namespace {

HMODULE               g_hModule = nullptr;
HANDLE                g_stopEvent = nullptr;
HANDLE                g_workerThread = nullptr;
std::atomic<bool>     g_preparedUnload{false};
std::mutex            g_mhInitMutex;
std::atomic<bool>     g_mhInitialized{false};

using PFN_LoadLibraryExW = HMODULE(WINAPI*)(LPCWSTR, HANDLE, DWORD);
std::atomic<PFN_LoadLibraryExW> g_orig_LoadLibraryExW{nullptr};
void*                 g_loadLibHookTarget = nullptr;
thread_local bool     g_in_loadlib_hook = false;

std::mutex            g_configPathMutex;
std::wstring          g_configPath;
std::atomic<bool>     g_forceConfigReload{false};

HANDLE                         g_shutdownEvent = nullptr;
HANDLE                         g_telemetryMapping = nullptr;
linkpred::SharedTelemetryState* g_telemetryState = nullptr;
linkpred::TelemetrySlot*       g_mySlot = nullptr;

std::string GetCurrentProcessBaseName() {
    wchar_t buf[MAX_PATH * 4]{};
    const DWORD len = GetModuleFileNameW(nullptr, buf, static_cast<DWORD>(std::size(buf)));
    if (len == 0 || len >= std::size(buf)) {
        return "unknown";
    }
    std::wstring path(buf, len);
    const size_t slash = path.find_last_of(L"\\/");
    const std::wstring base = (slash == std::wstring::npos) ? path : path.substr(slash + 1);
    return linkpred::WideToUtf8(base);
}

bool IsTargetRuntimeDllName(const wchar_t* path) noexcept {
    if (!path || path[0] == L'\0') {
        return false;
    }
    const wchar_t* base = path;
    for (const wchar_t* p = path; *p != L'\0'; ++p) {
        if (*p == L'\\' || *p == L'/') {
            base = p + 1;
        }
    }
    return _wcsicmp(base, L"LibOVRRTImpl64_1.dll") == 0 ||
           _wcsicmp(base, L"LibOVRRT64_1.dll") == 0 ||
           _wcsicmp(base, L"openxr_loader.dll") == 0 ||
           _wcsicmp(base, L"openxr_loader") == 0;
}

bool IsOpenXrLoaderDllName(const wchar_t* path) noexcept {
    if (!path || path[0] == L'\0') {
        return false;
    }
    const wchar_t* base = path;
    for (const wchar_t* p = path; *p != L'\0'; ++p) {
        if (*p == L'\\' || *p == L'/') {
            base = p + 1;
        }
    }
    return _wcsicmp(base, L"openxr_loader.dll") == 0 ||
           _wcsicmp(base, L"openxr_loader") == 0;
}

HMODULE WINAPI Hook_LoadLibraryExW(LPCWSTR lpLibFileName, HANDLE hFile, DWORD dwFlags) {
    const auto orig = g_orig_LoadLibraryExW.load(std::memory_order_acquire);
    if (!orig) {
        return nullptr;
    }
    HMODULE mod = orig(lpLibFileName, hFile, dwFlags);

    constexpr DWORD kNonExecFlags =
        LOAD_LIBRARY_AS_DATAFILE |
        LOAD_LIBRARY_AS_DATAFILE_EXCLUSIVE |
        LOAD_LIBRARY_AS_IMAGE_RESOURCE;

    if (!mod || !lpLibFileName || g_in_loadlib_hook ||
        !g_mhInitialized.load(std::memory_order_acquire) ||
        (dwFlags & kNonExecFlags) != 0) {
        return mod;
    }

    if (IsOpenXrLoaderDllName(lpLibFileName)) {
        linkpred::hook::ScopedThreadFlag guard(g_in_loadlib_hook);
        linkpred::hook::InstallXrLoaderHooksFromModule(mod);
    } else if (IsTargetRuntimeDllName(lpLibFileName)) {
        linkpred::hook::ScopedThreadFlag guard(g_in_loadlib_hook);
        linkpred::hook::InstallOvrHooksFromModule(mod);
        linkpred::hook::InstallXrHooksFromModule(mod);
    }
    return mod;
}

void InstallLoadLibraryHook() {
    std::lock_guard<std::mutex> lock(g_mhInitMutex);
    if (g_loadLibHookTarget || !g_mhInitialized.load(std::memory_order_acquire)) {
        return;
    }
    HMODULE hBase = GetModuleHandleW(L"kernelbase.dll");
    if (!hBase) {
        hBase = GetModuleHandleW(L"kernel32.dll");
    }
    if (!hBase) {
        return;
    }
    void* target = reinterpret_cast<void*>(GetProcAddress(hBase, "LoadLibraryExW"));
    if (!target) {
        return;
    }
    void* orig = nullptr;
    const MH_STATUS createStatus = MH_CreateHook(
        target, reinterpret_cast<void*>(&Hook_LoadLibraryExW), &orig);
    if (createStatus == MH_OK || createStatus == MH_ERROR_ALREADY_CREATED) {
        if (orig) {
            g_orig_LoadLibraryExW.store(
                reinterpret_cast<PFN_LoadLibraryExW>(orig),
                std::memory_order_release);
        }
        const MH_STATUS enableStatus = MH_EnableHook(target);
        if (enableStatus == MH_OK || enableStatus == MH_ERROR_ENABLED) {
            g_loadLibHookTarget = target;
        }
    }
}

void EnsureMinHookInitialized() {
    std::lock_guard<std::mutex> lock(g_mhInitMutex);
    if (!g_mhInitialized.load(std::memory_order_acquire)) {
        const MH_STATUS status = MH_Initialize();
        if (status == MH_OK || status == MH_ERROR_ALREADY_INITIALIZED) {
            g_mhInitialized.store(true, std::memory_order_release);
        }
    }
}

void TryOpenIpcHandles() {
    if (!g_shutdownEvent) {
        g_shutdownEvent = OpenEventW(SYNCHRONIZE, FALSE, linkpred::kShutdownEventName);
    }

    if (!g_telemetryMapping) {
        g_telemetryMapping = OpenFileMappingW(
            FILE_MAP_READ | FILE_MAP_WRITE, FALSE, linkpred::kSharedTelemetryName);
    }

    if (g_telemetryMapping && !g_telemetryState) {
        g_telemetryState = static_cast<linkpred::SharedTelemetryState*>(
            MapViewOfFile(g_telemetryMapping, FILE_MAP_READ | FILE_MAP_WRITE, 0, 0, sizeof(linkpred::SharedTelemetryState)));
        if (g_telemetryState &&
            (g_telemetryState->magic != linkpred::kSharedMagic ||
             g_telemetryState->version != linkpred::kSharedVersion)) {
            UnmapViewOfFile(g_telemetryState);
            g_telemetryState = nullptr;
        }
    }

    if (g_telemetryState && !g_mySlot) {
        const uint32_t myPid = GetCurrentProcessId();
        const uint64_t nowMs = GetTickCount64();

        // First try to reclaim a slot already belonging to this PID.
        for (size_t i = 0; i < linkpred::kMaxTelemetrySlots; ++i) {
            auto& slot = g_telemetryState->slots[i];
            if (slot.pid.load(std::memory_order_acquire) == myPid) {
                g_mySlot = &slot;
                break;
            }
        }

        // Otherwise claim a free slot (or stale slot older than 30s).
        if (!g_mySlot) {
            for (size_t i = 0; i < linkpred::kMaxTelemetrySlots; ++i) {
                auto& slot = g_telemetryState->slots[i];
                uint32_t expected = 0;
                if (slot.pid.compare_exchange_strong(expected, myPid, std::memory_order_acq_rel)) {
                    g_mySlot = &slot;
                    break;
                }
                const uint64_t lastMs = slot.last_update_ms.load(std::memory_order_relaxed);
                if (lastMs > 0 && nowMs > lastMs && (nowMs - lastMs) > 30000ULL) {
                    if (slot.pid.compare_exchange_strong(expected, myPid, std::memory_order_acq_rel)) {
                        g_mySlot = &slot;
                        break;
                    }
                }
            }
        }

        if (g_mySlot) {
            const std::string procName = GetCurrentProcessBaseName();
            std::memset(g_mySlot->process_name, 0, sizeof(g_mySlot->process_name));
            const size_t copyLen = (procName.size() < sizeof(g_mySlot->process_name) - 1)
                ? procName.size()
                : (sizeof(g_mySlot->process_name) - 1);
            if (copyLen > 0) {
                std::memcpy(g_mySlot->process_name, procName.data(), copyLen);
            }
            g_mySlot->last_update_ms.store(nowMs, std::memory_order_relaxed);
        }
    }
}

void ReleaseMySlot() noexcept {
    if (g_mySlot) {
        g_mySlot->hooks_active.store(0, std::memory_order_relaxed);
        g_mySlot->last_update_ms.store(0, std::memory_order_relaxed);
        g_mySlot->pid.store(0, std::memory_order_release);
        g_mySlot = nullptr;
    }
}

void CloseIpcHandles() noexcept {
    ReleaseMySlot();
    if (g_telemetryState) {
        UnmapViewOfFile(g_telemetryState);
        g_telemetryState = nullptr;
    }
    if (g_telemetryMapping) {
        CloseHandle(g_telemetryMapping);
        g_telemetryMapping = nullptr;
    }
    if (g_shutdownEvent) {
        CloseHandle(g_shutdownEvent);
        g_shutdownEvent = nullptr;
    }
}

bool GetFileLastWriteTime(const std::wstring& path, FILETIME& outTime) {
    WIN32_FILE_ATTRIBUTE_DATA data{};
    if (!GetFileAttributesExW(path.c_str(), GetFileExInfoStandard, &data)) {
        return false;
    }
    outTime = data.ftLastWriteTime;
    return true;
}

bool SameFileTime(const FILETIME& a, const FILETIME& b) noexcept {
    return a.dwLowDateTime == b.dwLowDateTime && a.dwHighDateTime == b.dwHighDateTime;
}

void ReloadConfigIfChanged(FILETIME& lastWriteTime, bool& hasLastWriteTime) {
    std::wstring path;
    {
        std::lock_guard<std::mutex> lock(g_configPathMutex);
        path = g_configPath;
    }
    if (path.empty()) {
        return;
    }

    const bool forced = g_forceConfigReload.exchange(false, std::memory_order_acq_rel);
    FILETIME ft{};
    if (!GetFileLastWriteTime(path, ft)) {
        return;
    }
    if (!forced && hasLastWriteTime && SameFileTime(ft, lastWriteTime)) {
        return;
    }

    linkpred::LinkPredConfig cfg;
    if (linkpred::LoadConfigFromFile(path, cfg)) {
        linkpred::hook::ApplyConfigAtomics(cfg);
        lastWriteTime = ft;
        hasLastWriteTime = true;
    }
}

DWORD WINAPI WorkerThreadProc(LPVOID) {
    EnsureMinHookInitialized();

    // Install LoadLibraryExW hook immediately before any config disk I/O.
    if (g_mhInitialized.load(std::memory_order_acquire)) {
        InstallLoadLibraryHook();
    }

    {
        std::lock_guard<std::mutex> lock(g_configPathMutex);
        if (g_configPath.empty()) {
            g_configPath = linkpred::ResolveConfigPath(g_hModule);
        }
    }

    FILETIME lastWriteTime{};
    bool hasLastWriteTime = false;
    ReloadConfigIfChanged(lastWriteTime, hasLastWriteTime);

    if (g_mhInitialized.load(std::memory_order_acquire)) {
        linkpred::hook::TryInstallOvrHooks();
        linkpred::hook::TryInstallXrHooks();
    }

    TryOpenIpcHandles();

    uint32_t tickCount = 0;
    double rollingLeadMs = 0.0;
    bool hasRolling = false;
    const std::string procName = GetCurrentProcessBaseName();

    for (;;) {
        const DWORD waitRes = g_stopEvent
            ? WaitForSingleObject(g_stopEvent, 500)
            : WAIT_TIMEOUT;
        if (waitRes == WAIT_OBJECT_0) {
            break;
        }

        // Lazy IPC reconnect in case host starts after DLL was loaded.
        TryOpenIpcHandles();

        // Poll host shutdown event.
        if (g_shutdownEvent) {
            const bool shutdownSignaled = (WaitForSingleObject(g_shutdownEvent, 0) == WAIT_OBJECT_0);
            linkpred::hook::g_host_shutdown.store(shutdownSignaled, std::memory_order_relaxed);
        }

        // Check config.ini last-write time every 500 ms.
        ReloadConfigIfChanged(lastWriteTime, hasLastWriteTime);

        // Always verify runtime & loader hooks (fast O(1) no-op if intact; catches reloads bypassing LoadLibraryExW).
        if (g_mhInitialized.load(std::memory_order_acquire)) {
            if (!linkpred::hook::g_ovr_hooked.load(std::memory_order_relaxed)) {
                linkpred::hook::TryInstallOvrHooks();
            }
            linkpred::hook::TryInstallXrHooks();
        }

        // Publish telemetry every ~2 seconds (4 * 500 ms).
        ++tickCount;
        if ((tickCount % 4u) == 0u) {
            const uint64_t samples = linkpred::hook::g_telemetry_samples.exchange(0, std::memory_order_relaxed);
            const int64_t leadSumUs = linkpred::hook::g_telemetry_lead_us_sum.exchange(0, std::memory_order_relaxed);

            int64_t avgLeadUs = 0;
            if (samples > 0) {
                const double avgLeadMs = (static_cast<double>(leadSumUs) / static_cast<double>(samples)) / 1000.0;
                if (!hasRolling) {
                    rollingLeadMs = avgLeadMs;
                    hasRolling = true;
                } else {
                    rollingLeadMs = 0.75 * rollingLeadMs + 0.25 * avgLeadMs;
                }
                avgLeadUs = static_cast<int64_t>(std::llround(avgLeadMs * 1000.0));
            } else if (hasRolling) {
                avgLeadUs = static_cast<int64_t>(std::llround(rollingLeadMs * 1000.0));
            }

            const int64_t rollingLeadUs = hasRolling
                ? static_cast<int64_t>(std::llround(rollingLeadMs * 1000.0))
                : 0;
            const double activeOffsetMs = linkpred::hook::g_offset_ms.load(std::memory_order_relaxed);
            const uint64_t trkCalls = linkpred::hook::g_tracking_calls.load(std::memory_order_relaxed);
            const uint64_t devCalls = linkpred::hook::g_device_pose_calls.load(std::memory_order_relaxed);
            const uint64_t xrCalls = linkpred::hook::g_xr_locate_calls.load(std::memory_order_relaxed);
            const uint64_t xrTotal = linkpred::hook::g_xr_locate_total.load(std::memory_order_relaxed);
            const uint32_t xrSpaces = linkpred::hook::g_xr_action_space_count.load(std::memory_order_relaxed);

            if (g_mySlot) {
                g_mySlot->seq.fetch_add(1, std::memory_order_acq_rel);
                g_mySlot->last_update_ms.store(GetTickCount64(), std::memory_order_relaxed);
                g_mySlot->avg_lead_us.store(avgLeadUs, std::memory_order_relaxed);
                g_mySlot->rolling_lead_us.store(rollingLeadUs, std::memory_order_relaxed);
                g_mySlot->window_samples.store(samples, std::memory_order_relaxed);
                g_mySlot->tracking_calls.store(trkCalls, std::memory_order_relaxed);
                g_mySlot->device_pose_calls.store(devCalls, std::memory_order_relaxed);
                g_mySlot->xr_locate_calls.store(xrCalls, std::memory_order_relaxed);
                g_mySlot->xr_locate_total.store(xrTotal, std::memory_order_relaxed);
                g_mySlot->active_offset_us.store(
                    static_cast<int64_t>(std::llround(activeOffsetMs * 1000.0)),
                    std::memory_order_relaxed);
                g_mySlot->hooks_active.store(
                    linkpred::hook::IsHookActive() ? 1u : 0u,
                    std::memory_order_relaxed);
                g_mySlot->ovr_hooked.store(
                    linkpred::hook::g_ovr_hooked.load(std::memory_order_relaxed) ? 1u : 0u,
                    std::memory_order_relaxed);
                g_mySlot->xr_hooked.store(
                    (linkpred::hook::g_xr_hooked.load(std::memory_order_relaxed) ||
                     linkpred::hook::g_xr_loader_hooked.load(std::memory_order_relaxed)) ? 1u : 0u,
                    std::memory_order_relaxed);
                g_mySlot->xr_action_spaces.store(xrSpaces, std::memory_order_relaxed);
                g_mySlot->seq.fetch_add(1, std::memory_order_release);
            }

            if (linkpred::hook::g_log_telemetry.load(std::memory_order_relaxed) && samples > 0) {
                char msg[256]{};
                std::snprintf(
                    msg, sizeof(msg),
                    "[LinkPred] %s (pid=%lu) avg_lead_ms=%.2f rolling_ms=%.2f offset_ms=%+.2f active=%d trk=%llu dev=%llu xr=%llu\n",
                    procName.c_str(),
                    static_cast<unsigned long>(GetCurrentProcessId()),
                    static_cast<double>(avgLeadUs) / 1000.0,
                    rollingLeadMs,
                    activeOffsetMs,
                    linkpred::hook::IsHookActive() ? 1 : 0,
                    static_cast<unsigned long long>(trkCalls),
                    static_cast<unsigned long long>(devCalls),
                    static_cast<unsigned long long>(xrCalls));
                OutputDebugStringA(msg);
            }
        }
    }

    return 0;
}

} // namespace

extern "C" __declspec(dllexport) void __cdecl LinkPred_PrepareUnload() {
    if (g_preparedUnload.exchange(true, std::memory_order_acq_rel)) {
        return;
    }

    linkpred::hook::g_host_shutdown.store(true, std::memory_order_relaxed);
    if (g_stopEvent) {
        SetEvent(g_stopEvent);
    }

    if (g_workerThread) {
        WaitForSingleObject(g_workerThread, 5000);
        CloseHandle(g_workerThread);
        g_workerThread = nullptr;
    }

    {
        std::lock_guard<std::mutex> lock(g_mhInitMutex);
        if (g_mhInitialized.exchange(false, std::memory_order_acq_rel)) {
            MH_DisableHook(MH_ALL_HOOKS);
            MH_Uninitialize();
        }
        g_orig_LoadLibraryExW.store(nullptr, std::memory_order_release);
        g_loadLibHookTarget = nullptr;
    }

    linkpred::hook::ResetOvrHookState();
    linkpred::hook::ResetXrHookState();
    CloseIpcHandles();

    if (g_stopEvent) {
        CloseHandle(g_stopEvent);
        g_stopEvent = nullptr;
    }
}

extern "C" __declspec(dllexport) int __cdecl LinkPred_HookModuleForTest(
    HMODULE        targetModule,
    const wchar_t* configPathOverride)
{
    EnsureMinHookInitialized();
    if (!g_mhInitialized.load(std::memory_order_acquire)) {
        return 0;
    }

    if (configPathOverride && configPathOverride[0] != L'\0') {
        {
            std::lock_guard<std::mutex> lock(g_configPathMutex);
            g_configPath = configPathOverride;
        }
        g_forceConfigReload.store(true, std::memory_order_release);

        linkpred::LinkPredConfig cfg;
        if (linkpred::LoadConfigFromFile(configPathOverride, cfg)) {
            linkpred::hook::ApplyConfigAtomics(cfg);
        }
    }

    // Ensure shutdown state mirrors the named event immediately.
    TryOpenIpcHandles();
    if (g_shutdownEvent) {
        linkpred::hook::g_host_shutdown.store(
            WaitForSingleObject(g_shutdownEvent, 0) == WAIT_OBJECT_0,
            std::memory_order_relaxed);
    }

    const bool ovrOk = linkpred::hook::InstallOvrHooksFromModule(targetModule);
    const bool xrOk  = linkpred::hook::InstallXrHooksFromModule(targetModule);
    return (ovrOk || xrOk) ? 1 : 0;
}

BOOL APIENTRY DllMain(HMODULE hModule, DWORD ul_reason_for_call, LPVOID lpvReserved) {
    if (ul_reason_for_call == DLL_PROCESS_ATTACH) {
        g_hModule = hModule;
        DisableThreadLibraryCalls(hModule);

        // No MinHook or blocking work under loader lock.
        g_stopEvent = CreateEventW(nullptr, TRUE, FALSE, nullptr);
        g_workerThread = CreateThread(nullptr, 0, &WorkerThreadProc, nullptr, 0, nullptr);
    } else if (ul_reason_for_call == DLL_PROCESS_DETACH) {
        if (lpvReserved != nullptr) {
            // Process terminating: best-effort telemetry cleanup only.
            ReleaseMySlot();
            return TRUE;
        }
        if (!g_preparedUnload.load(std::memory_order_acquire)) {
            // Dynamic FreeLibrary without LinkPred_PrepareUnload:
            // avoid blocking on worker thread under loader lock.
            linkpred::hook::g_host_shutdown.store(true, std::memory_order_relaxed);
            if (g_stopEvent) {
                SetEvent(g_stopEvent);
            }
            if (g_mhInitialized.exchange(false, std::memory_order_acq_rel)) {
                MH_DisableHook(MH_ALL_HOOKS);
            }
            CloseIpcHandles();
        }
    }
    return TRUE;
}
