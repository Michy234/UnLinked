#include "config.h"
#include "injector.h"

#include <windows.h>
#include <shellapi.h>
#include <tlhelp32.h>

#include <atomic>
#include <chrono>
#include <cstdio>
#include <cstring>
#include <string>
#include <unordered_map>
#include <unordered_set>
#include <vector>

namespace {

std::atomic<bool> g_running{true};
HANDLE            g_shutdownEvent = nullptr;

BOOL WINAPI ConsoleCtrlHandler(DWORD ctrlType) {
    switch (ctrlType) {
    case CTRL_C_EVENT:
    case CTRL_BREAK_EVENT:
    case CTRL_CLOSE_EVENT:
    case CTRL_SHUTDOWN_EVENT:
        g_running.store(false, std::memory_order_release);
        if (g_shutdownEvent) {
            SetEvent(g_shutdownEvent);
        }
        if (ctrlType == CTRL_CLOSE_EVENT || ctrlType == CTRL_SHUTDOWN_EVENT) {
            Sleep(700);
        }
        return TRUE;
    default:
        return FALSE;
    }
}

struct TrackedProcess {
    FILETIME                     creationTime{};
    std::wstring                 exeName;
    linkpred::host::InjectStatus status = linkpred::host::InjectStatus::Failed;
    bool                         deniedLogged = false;
    bool                         failedLogged = false;
    uint64_t                     lastAttemptMs = 0;
};

bool SameFileTime(const FILETIME& a, const FILETIME& b) noexcept {
    return a.dwLowDateTime == b.dwLowDateTime && a.dwHighDateTime == b.dwHighDateTime;
}

bool GetFileLastWriteTime(const std::wstring& path, FILETIME& outTime) {
    WIN32_FILE_ATTRIBUTE_DATA data{};
    if (!GetFileAttributesExW(path.c_str(), GetFileExInfoStandard, &data)) {
        return false;
    }
    outTime = data.ftLastWriteTime;
    return true;
}

bool IsConfiguredTarget(const std::wstring& exeName, const linkpred::LinkPredConfig& cfg) {
    const std::wstring lower = linkpred::ToLowerWide(exeName);
    if (lower == L"oculusdash.exe") {
        // Always target OculusDash.exe so Link Home/Dash reflects live prediction settings immediately.
        return true;
    }
    for (const auto& t : cfg.target_processes) {
        if (lower == linkpred::ToLowerWide(t)) {
            return true;
        }
    }
    return false;
}

std::string FormatTimestamp() {
    SYSTEMTIME st{};
    GetLocalTime(&st);
    char buf[32]{};
    std::snprintf(buf, sizeof(buf), "%02u:%02u:%02u", st.wHour, st.wMinute, st.wSecond);
    return buf;
}

void PrintConfigBanner(const linkpred::LinkPredConfig& cfg, bool initial) {
    std::string targets;
    for (size_t i = 0; i < cfg.target_processes.size(); ++i) {
        if (i > 0) {
            targets += ", ";
        }
        targets += linkpred::WideToUtf8(cfg.target_processes[i]);
    }
    if (targets.empty()) {
        targets = "(none; OculusDash.exe always targeted)";
    }

    std::printf("[%s] Config %s: enabled=%s offset_ms=%+.2f auto_detect_libovr=%s log_telemetry=%s targets=[%s]\n",
                FormatTimestamp().c_str(),
                initial ? "loaded" : "reloaded",
                cfg.enabled ? "true" : "false",
                cfg.offset_ms,
                cfg.auto_detect_libovr ? "true" : "false",
                cfg.log_telemetry ? "true" : "false",
                targets.c_str());
    std::fflush(stdout);
}

void PrintTelemetry(linkpred::SharedTelemetryState* shared) {
    if (!shared) {
        return;
    }
    const uint64_t nowMs = GetTickCount64();
    bool anyPrinted = false;

    for (size_t i = 0; i < linkpred::kMaxTelemetrySlots; ++i) {
        const auto& slot = shared->slots[i];
        const uint32_t pid = slot.pid.load(std::memory_order_acquire);
        if (pid == 0) {
            continue;
        }

        const uint64_t lastMs = slot.last_update_ms.load(std::memory_order_relaxed);
        if (lastMs == 0 || nowMs < lastMs || (nowMs - lastMs) > 10000ULL) {
            continue;
        }

        // Snapshot slot fields with lightweight seqlock retry.
        int64_t avgLeadUs = 0;
        int64_t rollingUs = 0;
        uint64_t samples = 0;
        uint64_t trkCalls = 0;
        uint64_t devCalls = 0;
        uint64_t xrCalls = 0;
        uint64_t xrTotal = 0;
        int64_t activeOffsetUs = 0;
        uint32_t hooksActive = 0;
        uint32_t ovrHooked = 0;
        uint32_t xrHooked = 0;
        uint32_t xrSpaces = 0;

        for (int retry = 0; retry < 3; ++retry) {
            const uint32_t s1 = slot.seq.load(std::memory_order_acquire);
            if ((s1 & 1u) != 0u) {
                continue;
            }
            avgLeadUs      = slot.avg_lead_us.load(std::memory_order_relaxed);
            rollingUs      = slot.rolling_lead_us.load(std::memory_order_relaxed);
            samples        = slot.window_samples.load(std::memory_order_relaxed);
            trkCalls       = slot.tracking_calls.load(std::memory_order_relaxed);
            devCalls       = slot.device_pose_calls.load(std::memory_order_relaxed);
            xrCalls        = slot.xr_locate_calls.load(std::memory_order_relaxed);
            xrTotal        = slot.xr_locate_total.load(std::memory_order_relaxed);
            activeOffsetUs = slot.active_offset_us.load(std::memory_order_relaxed);
            hooksActive    = slot.hooks_active.load(std::memory_order_relaxed);
            ovrHooked      = slot.ovr_hooked.load(std::memory_order_relaxed);
            xrHooked       = slot.xr_hooked.load(std::memory_order_relaxed);
            xrSpaces       = slot.xr_action_spaces.load(std::memory_order_relaxed);
            const uint32_t s2 = slot.seq.load(std::memory_order_acquire);
            if (s1 == s2) {
                break;
            }
        }

        char nameBuf[65]{};
        std::memcpy(nameBuf, slot.process_name, 64);
        if (nameBuf[0] == '\0') {
            std::memcpy(nameBuf, "unknown", 7);
        }

        std::printf(
            "[%s] Telemetry | %-18s pid=%-6lu active=%d ovr=%u xr=%u offset=%+6.2fms lead=%6.2fms roll=%6.2fms n=%-3llu trk=%llu dev=%llu xr_sp=%u xr_all=%llu xr_loc=%llu\n",
            FormatTimestamp().c_str(),
            nameBuf,
            static_cast<unsigned long>(pid),
            hooksActive ? 1 : 0,
            ovrHooked,
            xrHooked,
            static_cast<double>(activeOffsetUs) / 1000.0,
            static_cast<double>(avgLeadUs) / 1000.0,
            static_cast<double>(rollingUs) / 1000.0,
            static_cast<unsigned long long>(samples),
            static_cast<unsigned long long>(trkCalls),
            static_cast<unsigned long long>(devCalls),
            xrSpaces,
            static_cast<unsigned long long>(xrTotal),
            static_cast<unsigned long long>(xrCalls));
        anyPrinted = true;
    }

    if (anyPrinted) {
        std::fflush(stdout);
    }
}

bool TryRelaunchElevated() {
    wchar_t exePath[MAX_PATH * 4]{};
    const DWORD len = GetModuleFileNameW(nullptr, exePath, static_cast<DWORD>(std::size(exePath)));
    if (len == 0 || len >= std::size(exePath)) {
        return false;
    }
    SHELLEXECUTEINFOW sei{};
    sei.cbSize = sizeof(sei);
    sei.lpVerb = L"runas";
    sei.lpFile = exePath;
    sei.lpParameters = L"";
    sei.nShow = SW_SHOWNORMAL;
    return ShellExecuteExW(&sei) != FALSE;
}

} // namespace

int wmain(int argc, wchar_t* argv[]) {
    bool requestElevate = false;
    for (int i = 1; i < argc; ++i) {
        if (_wcsicmp(argv[i], L"--elevate") == 0) {
            requestElevate = true;
        }
    }

    if (requestElevate && !linkpred::host::IsProcessElevated()) {
        if (TryRelaunchElevated()) {
            return 0;
        }
        std::fprintf(stderr, "Failed to relaunch elevated (error=%lu). Continuing unelevated.\n",
                     static_cast<unsigned long>(GetLastError()));
    }

    const bool elevated = linkpred::host::IsProcessElevated();
    const bool debugPriv = linkpred::host::EnableDebugPrivilege();

    const std::wstring exeDir = linkpred::GetModuleDirectory(nullptr);
    const std::wstring hookDllPath = exeDir + L"\\LinkPredHook.dll";
    const std::wstring configPath = exeDir + L"\\config.ini";

    if (!linkpred::FileExists(hookDllPath)) {
        std::fprintf(stderr, "ERROR: LinkPredHook.dll not found at: %s\n",
                     linkpred::WideToUtf8(hookDllPath).c_str());
        return 1;
    }

    linkpred::WriteDefaultConfigIfMissing(configPath);

    linkpred::LinkPredConfig cfg;
    linkpred::LoadConfigFromFile(configPath, cfg);
    FILETIME lastConfigWriteTime{};
    bool hasConfigWriteTime = GetFileLastWriteTime(configPath, lastConfigWriteTime);

    linkpred::PermissiveSecurity sec;

    g_shutdownEvent = CreateEventW(sec.get(), TRUE, FALSE, linkpred::kShutdownEventName);
    if (!g_shutdownEvent) {
        std::fprintf(stderr, "ERROR: Failed to create shutdown event (error=%lu)\n",
                     static_cast<unsigned long>(GetLastError()));
        return 1;
    }
    ResetEvent(g_shutdownEvent);

    HANDLE hMapping = CreateFileMappingW(
        INVALID_HANDLE_VALUE,
        sec.get(),
        PAGE_READWRITE,
        0,
        static_cast<DWORD>(sizeof(linkpred::SharedTelemetryState)),
        linkpred::kSharedTelemetryName);
    const bool mappingAlreadyExisted = (GetLastError() == ERROR_ALREADY_EXISTS);

    linkpred::SharedTelemetryState* shared = nullptr;
    if (hMapping) {
        shared = static_cast<linkpred::SharedTelemetryState*>(
            MapViewOfFile(hMapping, FILE_MAP_READ | FILE_MAP_WRITE, 0, 0, sizeof(linkpred::SharedTelemetryState)));
        if (shared && (!mappingAlreadyExisted || shared->magic != linkpred::kSharedMagic)) {
            shared->magic = linkpred::kSharedMagic;
            shared->version = linkpred::kSharedVersion;
        }
    } else {
        std::fprintf(stderr, "WARNING: Could not create shared telemetry mapping (error=%lu)\n",
                     static_cast<unsigned long>(GetLastError()));
    }

    SetConsoleCtrlHandler(ConsoleCtrlHandler, TRUE);

    std::printf("====================================================================\n");
    std::printf("  LinkPredHost - Meta Horizon Link Controller Prediction Companion\n");
    std::printf("====================================================================\n");
    std::printf("  Elevated     : %s  (SeDebugPrivilege: %s)\n", elevated ? "yes" : "no", debugPriv ? "enabled" : "unavailable");
    std::printf("  Hook DLL     : %s\n", linkpred::WideToUtf8(hookDllPath).c_str());
    std::printf("  Config File  : %s\n", linkpred::WideToUtf8(configPath).c_str());
    std::printf("  Press Ctrl+C to cleanly disable hooks and exit.\n");
    std::printf("====================================================================\n");
    PrintConfigBanner(cfg, true);

    std::unordered_map<DWORD, TrackedProcess> tracked;
    uint32_t loopTick = 0;

    while (g_running.load(std::memory_order_acquire)) {
        const bool doSlowScan = ((loopTick % 10u) == 0u);  // every 500 ms
        const bool doTelemetry = ((loopTick % 40u) == 0u); // every 2000 ms

        // Hot-reload config.ini every 500 ms if last-write time changed.
        if (doSlowScan) {
            FILETIME ft{};
            if (GetFileLastWriteTime(configPath, ft) &&
                (!hasConfigWriteTime || !SameFileTime(ft, lastConfigWriteTime))) {
                linkpred::LinkPredConfig newCfg;
                if (linkpred::LoadConfigFromFile(configPath, newCfg)) {
                    cfg = std::move(newCfg);
                    lastConfigWriteTime = ft;
                    hasConfigWriteTime = true;
                    PrintConfigBanner(cfg, false);
                }
            }
        }

        const uint64_t nowMs = GetTickCount64();
        std::unordered_set<DWORD> alivePids;

        HANDLE snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if (snap != INVALID_HANDLE_VALUE) {
            PROCESSENTRY32W pe{};
            pe.dwSize = sizeof(pe);
            if (Process32FirstW(snap, &pe)) {
                do {
                    const DWORD pid = pe.th32ProcessID;
                    if (pid == 0 || pid == GetCurrentProcessId()) {
                        continue;
                    }
                    if (doSlowScan) {
                        alivePids.insert(pid);
                    }

                    const std::wstring exeName(pe.szExeFile);
                    if (linkpred::host::IsExcludedProcessName(exeName)) {
                        continue;
                    }

                    const bool isTargetName = IsConfiguredTarget(exeName, cfg);
                    if (!isTargetName && !(doSlowScan && cfg.auto_detect_libovr)) {
                        continue;
                    }

                    // Check existing tracked entry (and detect PID reuse / restart).
                    auto it = tracked.find(pid);
                    FILETIME creationTime{};
                    bool gotCreationTime = false;

                    HANDLE hQuery = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, pid);
                    if (hQuery) {
                        gotCreationTime = linkpred::host::GetProcessCreationFileTime(hQuery, creationTime);
                        CloseHandle(hQuery);
                    }

                    if (it != tracked.end()) {
                        const bool sameInstance =
                            (!gotCreationTime || SameFileTime(it->second.creationTime, creationTime)) &&
                            linkpred::ToLowerWide(it->second.exeName) == linkpred::ToLowerWide(exeName);
                        if (!sameInstance) {
                            tracked.erase(it);
                            it = tracked.end();
                        }
                    }

                    if (it != tracked.end()) {
                        const auto st = it->second.status;
                        if (st == linkpred::host::InjectStatus::Injected ||
                            st == linkpred::host::InjectStatus::AlreadyLoaded ||
                            st == linkpred::host::InjectStatus::SkippedNot64Bit) {
                            continue;
                        }
                        // Back off retries for AccessDenied / Failed (every 5 seconds).
                        if (nowMs - it->second.lastAttemptMs < 5000ULL) {
                            continue;
                        }
                    }

                    // If auto-detecting (not an explicit target name), confirm LibOVRRT64_1 / LibOVRRTImpl64_1 is loaded.
                    if (!isTargetName && cfg.auto_detect_libovr) {
                        HANDLE hInspect = OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, FALSE, pid);
                        if (!hInspect) {
                            continue;
                        }
                        const bool is64 = linkpred::host::IsProcess64Bit(hInspect);
                        const bool hasOvr = is64 && linkpred::host::ProcessHasAnyModule(
                            hInspect, { L"LibOVRRT64_1.dll", L"LibOVRRTImpl64_1.dll" });
                        CloseHandle(hInspect);
                        if (!hasOvr) {
                            continue;
                        }
                    }

                    DWORD winErr = 0;
                    std::string errMsg;
                    const auto res = linkpred::host::InjectDll(pid, hookDllPath, winErr, errMsg);

                    TrackedProcess entry{};
                    if (it != tracked.end()) {
                        entry = it->second;
                    }
                    entry.creationTime = creationTime;
                    entry.exeName = exeName;
                    entry.status = res;
                    entry.lastAttemptMs = nowMs;

                    if (res == linkpred::host::InjectStatus::Injected) {
                        std::printf("[%s] Attached to %s (pid=%lu)%s\n",
                                    FormatTimestamp().c_str(),
                                    linkpred::WideToUtf8(exeName).c_str(),
                                    static_cast<unsigned long>(pid),
                                    isTargetName ? "" : " [auto-detected LibOVR]");
                        std::fflush(stdout);
                    } else if (res == linkpred::host::InjectStatus::AlreadyLoaded) {
                        std::printf("[%s] Already attached: %s (pid=%lu)\n",
                                    FormatTimestamp().c_str(),
                                    linkpred::WideToUtf8(exeName).c_str(),
                                    static_cast<unsigned long>(pid));
                        std::fflush(stdout);
                    } else if (res == linkpred::host::InjectStatus::AccessDenied && !entry.deniedLogged) {
                        std::printf("[%s] Access denied for %s (pid=%lu, error=%lu) - run elevated or pass --elevate\n",
                                    FormatTimestamp().c_str(),
                                    linkpred::WideToUtf8(exeName).c_str(),
                                    static_cast<unsigned long>(pid),
                                    static_cast<unsigned long>(winErr));
                        std::fflush(stdout);
                        entry.deniedLogged = true;
                    } else if (res == linkpred::host::InjectStatus::Failed && !entry.failedLogged) {
                        std::printf("[%s] Inject failed for %s (pid=%lu, error=%lu): %s\n",
                                    FormatTimestamp().c_str(),
                                    linkpred::WideToUtf8(exeName).c_str(),
                                    static_cast<unsigned long>(pid),
                                    static_cast<unsigned long>(winErr),
                                    errMsg.c_str());
                        std::fflush(stdout);
                        entry.failedLogged = true;
                    }

                    tracked[pid] = std::move(entry);
                } while (Process32NextW(snap, &pe));
            }
            CloseHandle(snap);
        }

        // Prune exited PIDs every 500 ms so restarts are clearly logged and re-injected.
        if (doSlowScan) {
            for (auto it = tracked.begin(); it != tracked.end(); ) {
                if (alivePids.find(it->first) == alivePids.end()) {
                    if (it->second.status == linkpred::host::InjectStatus::Injected ||
                        it->second.status == linkpred::host::InjectStatus::AlreadyLoaded) {
                        std::printf("[%s] Detached (exited): %s (pid=%lu)\n",
                                    FormatTimestamp().c_str(),
                                    linkpred::WideToUtf8(it->second.exeName).c_str(),
                                    static_cast<unsigned long>(it->first));
                        std::fflush(stdout);
                    }
                    it = tracked.erase(it);
                } else {
                    ++it;
                }
            }
        }

        // Print telemetry every ~2 seconds.
        if (cfg.log_telemetry && doTelemetry && loopTick > 0) {
            PrintTelemetry(shared);
        }

        ++loopTick;
        if (g_running.load(std::memory_order_acquire)) {
            Sleep(50);
        }
    }

    std::printf("\n[%s] Shutting down: signaling all injected hooks to disable...\n",
                FormatTimestamp().c_str());
    std::fflush(stdout);

    if (g_shutdownEvent) {
        SetEvent(g_shutdownEvent);
    }
    // Give hook worker threads (>500 ms poll interval) time to observe the shutdown event cleanly.
    Sleep(700);

    if (shared) {
        UnmapViewOfFile(shared);
    }
    if (hMapping) {
        CloseHandle(hMapping);
    }
    if (g_shutdownEvent) {
        CloseHandle(g_shutdownEvent);
        g_shutdownEvent = nullptr;
    }

    std::printf("[%s] Clean exit.\n", FormatTimestamp().c_str());
    return 0;
}
