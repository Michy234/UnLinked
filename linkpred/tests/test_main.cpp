#include "config.h"
#include "ovr_abi.h"
#include "xr_abi.h"

#include <windows.h>

#include <cmath>
#include <cstdio>
#include <fstream>
#include <string>

struct MockStats {
    int    tracking_calls;
    int    latency_marker_calls;
    double last_tracking_times[8];
    int    device_pose_calls;
    double last_device_pose_times[8];
    int    xr_locate_space_calls;
    XrTime last_xr_locate_time;
    int    xr_locate_spaces_calls;
    XrTime last_xr_locate_spaces_times[8];
};

using PFN_Mock_ResetCounters         = void(__cdecl*)();
using PFN_Mock_GetStats              = void(__cdecl*)(MockStats*);
using PFN_Mock_SetXrCallsOvrInternal = void(__cdecl*)(int);
using PFN_Mock_SetNowTime            = void(__cdecl*)(double);

using PFN_LinkPred_PrepareUnload     = void(__cdecl*)();
using PFN_LinkPred_HookModuleForTest = int(__cdecl*)(HMODULE, const wchar_t*);

namespace {

int g_failures = 0;

bool Near(double a, double b, double eps = 1e-6) {
    return std::fabs(a - b) <= eps;
}

void Check(bool cond, const char* msg) {
    if (!cond) {
        std::fprintf(stderr, "  FAIL: %s\n", msg);
        ++g_failures;
    }
}

void WriteTestConfig(const std::wstring& path, bool enabled, double offsetMs, bool logTelemetry = true) {
    std::ofstream out(path.c_str(), std::ios::out | std::ios::trunc);
    out << "[LinkPred]\n"
        << "enabled = " << (enabled ? "true" : "false") << "\n"
        << "offset_ms = " << offsetMs << "\n"
        << "auto_detect_libovr = true\n"
        << "target_processes = OculusDash.exe,vrserver.exe\n"
        << "log_telemetry = " << (logTelemetry ? "true" : "false") << "\n";
    out.flush();
}

void TestConfigParsing() {
    std::printf("[Test] Config parsing and clamping...\n");
    const std::wstring tmpPath = linkpred::GetModuleDirectory(nullptr) + L"\\test_config_parse.ini";
    {
        std::ofstream out(tmpPath.c_str(), std::ios::out | std::ios::trunc);
        out << "; comment line\n"
            << "[LinkPred]\n"
            << "Enabled = false # inline comment\n"
            << "offset_ms = -100.0\n"
            << "auto_detect_libovr = 0\n"
            << "target_processes = Alpha.exe, Beta.exe , Gamma.exe\n"
            << "log_telemetry = no\n";
    }
    linkpred::LinkPredConfig cfg;
    Check(linkpred::LoadConfigFromFile(tmpPath, cfg), "LoadConfigFromFile succeeds");
    Check(cfg.enabled == false, "enabled parsed false");
    Check(Near(cfg.offset_ms, -25.0), "offset_ms clamped to -25.0");
    Check(cfg.auto_detect_libovr == false, "auto_detect_libovr parsed false");
    Check(cfg.target_processes.size() == 3, "target_processes count == 3");
    Check(cfg.target_processes[1] == L"Beta.exe", "target_processes trimmed");
    Check(cfg.log_telemetry == false, "log_telemetry parsed false");

    Check(Near(linkpred::ClampOffsetMs(999.0), 50.0), "upper clamp == 50.0");
    Check(Near(linkpred::ClampOffsetMs(NAN), 0.0), "NaN clamp == 0.0");
    DeleteFileW(tmpPath.c_str());
}

} // namespace

static LONG WINAPI TestCrashFilter(EXCEPTION_POINTERS* ep) {
    if (ep && ep->ExceptionRecord) {
        std::fprintf(stderr, "CRASH: code=0x%08lX addr=%p\n",
            static_cast<unsigned long>(ep->ExceptionRecord->ExceptionCode),
            ep->ExceptionRecord->ExceptionAddress);
    }
    return EXCEPTION_EXECUTE_HANDLER;
}

int main() {
    SetUnhandledExceptionFilter(&TestCrashFilter);
    std::setvbuf(stdout, nullptr, _IONBF, 0);
    std::setvbuf(stderr, nullptr, _IONBF, 0);
    std::printf("===================================================\n");
    std::printf("  LinkPred Automated Verification Suite\n");
    std::printf("===================================================\n");

    TestConfigParsing();

    const std::wstring exeDir = linkpred::GetModuleDirectory(nullptr);
    const std::wstring mockPath = exeDir + L"\\MockLibOVRRT.dll";
    const std::wstring hookPath = exeDir + L"\\LinkPredHook.dll";
    const std::wstring testCfgPath = exeDir + L"\\test_live_config.ini";

    WriteTestConfig(testCfgPath, true, 5.5, true);

    // Create named shutdown event so we can test signaling and reset.
    HANDLE hShutdown = CreateEventW(nullptr, TRUE, FALSE, linkpred::kShutdownEventName);
    Check(hShutdown != nullptr, "Created shutdown event");
    if (hShutdown) {
        ResetEvent(hShutdown);
    }

    HMODULE hMock = LoadLibraryW(mockPath.c_str());
    Check(hMock != nullptr, "Loaded MockLibOVRRT.dll");
    if (!hMock) {
        return 1;
    }

    auto mockReset = reinterpret_cast<PFN_Mock_ResetCounters>(GetProcAddress(hMock, "Mock_ResetCounters"));
    auto mockStats = reinterpret_cast<PFN_Mock_GetStats>(GetProcAddress(hMock, "Mock_GetStats"));
    auto mockSetXrOvr = reinterpret_cast<PFN_Mock_SetXrCallsOvrInternal>(GetProcAddress(hMock, "Mock_SetXrCallsOvrInternally"));
    auto mockSetNow = reinterpret_cast<PFN_Mock_SetNowTime>(GetProcAddress(hMock, "Mock_SetNowTime"));

    auto fnGetTracking = reinterpret_cast<PFN_ovr_GetTrackingState>(GetProcAddress(hMock, "ovr_GetTrackingState"));
    auto fnGetDevicePoses = reinterpret_cast<PFN_ovr_GetDevicePoses>(GetProcAddress(hMock, "ovr_GetDevicePoses"));
    auto fnGetPredTime = reinterpret_cast<PFN_ovr_GetPredictedDisplayTime>(GetProcAddress(hMock, "ovr_GetPredictedDisplayTime"));
    auto fnXrNegotiate = reinterpret_cast<PFN_xrNegotiateLoaderRuntimeInterface>(GetProcAddress(hMock, "xrNegotiateLoaderRuntimeInterface"));

    Check(mockReset && mockStats && mockSetXrOvr && mockSetNow, "Mock control exports resolved");
    Check(fnGetTracking && fnGetDevicePoses && fnGetPredTime && fnXrNegotiate, "Mock runtime exports resolved");

    HMODULE hHook = LoadLibraryW(hookPath.c_str());
    Check(hHook != nullptr, "Loaded LinkPredHook.dll");
    if (!hHook) {
        return 1;
    }

    auto fnPrepareUnload = reinterpret_cast<PFN_LinkPred_PrepareUnload>(GetProcAddress(hHook, "LinkPred_PrepareUnload"));
    auto fnHookForTest = reinterpret_cast<PFN_LinkPred_HookModuleForTest>(GetProcAddress(hHook, "LinkPred_HookModuleForTest"));
    Check(fnPrepareUnload && fnHookForTest, "Hook DLL exports resolved");

    Check(fnHookForTest(hMock, testCfgPath.c_str()) == 1, "LinkPred_HookModuleForTest succeeded");

    // --- Test 1: ovr_GetTrackingState two-call split ---
    std::printf("[Test] ovr_GetTrackingState two-call split...\n");
    mockReset();
    const double baseTime = 100.0;
    const double expectedFuture = 100.0055;
    const ovrTrackingState st = fnGetTracking(nullptr, baseTime, ovrTrue);
    MockStats stats{};
    mockStats(&stats);
    Check(stats.tracking_calls == 2, "ovr_GetTrackingState made exactly 2 underlying calls");
    Check(stats.latency_marker_calls == 1, "latencyMarker passed only on Call 1");
    Check(Near(st.HeadPose.TimeInSeconds, baseTime), "HeadPose kept at native absTime");
    Check(Near(st.HandPoses[0].TimeInSeconds, expectedFuture), "HandPoses[0] shifted forward by 5.5ms");
    Check(Near(st.HandPoses[1].TimeInSeconds, expectedFuture), "HandPoses[1] shifted forward by 5.5ms");
    Check(st.StatusFlags == (0x10000000u ^ static_cast<unsigned int>(static_cast<int64_t>(baseTime * 10000.0) & 0xFFFF)),
          "StatusFlags kept native");
    Check(st.HandStatusFlags[0] == (0x20000000u ^ static_cast<unsigned int>(static_cast<int64_t>(expectedFuture * 10000.0) & 0xFFFF)),
          "HandStatusFlags[0] shifted");
    Check(st.HandStatusFlags[1] == (0x30000000u ^ static_cast<unsigned int>(static_cast<int64_t>(expectedFuture * 10000.0) & 0xFFFF)),
          "HandStatusFlags[1] shifted");
    Check(Near(st.CalibratedOrigin.Position.x, 0.1), "CalibratedOrigin preserved");

    // --- Test 2: absTime == 0.0 must NOT be shifted ---
    std::printf("[Test] ovr_GetTrackingState absTime == 0.0 pass-through...\n");
    mockReset();
    const ovrTrackingState stZero = fnGetTracking(nullptr, 0.0, ovrTrue);
    mockStats(&stats);
    Check(stats.tracking_calls == 1, "absTime==0 made exactly 1 call");
    Check(Near(stZero.HandPoses[0].TimeInSeconds, 0.0), "absTime==0 HandPoses[0] unshifted");

    // --- Test 3: ovr_GetDevicePoses shifts only controllers ---
    std::printf("[Test] ovr_GetDevicePoses controller-only shift...\n");
    mockReset();
    ovrTrackedDeviceType types[3] = { ovrTrackedDevice_HMD, ovrTrackedDevice_LTouch, ovrTrackedDevice_RTouch };
    ovrPoseStatef poses[3]{};
    const ovrResult devRes = fnGetDevicePoses(nullptr, types, 3, baseTime, poses);
    mockStats(&stats);
    Check(devRes == 0, "ovr_GetDevicePoses returned success");
    Check(stats.device_pose_calls == 2, "ovr_GetDevicePoses made 2 underlying calls");
    Check(Near(poses[0].TimeInSeconds, baseTime), "HMD pose unshifted");
    Check(Near(poses[1].TimeInSeconds, expectedFuture), "LTouch pose shifted");
    Check(Near(poses[2].TimeInSeconds, expectedFuture), "RTouch pose shifted");

    // --- Test 4: ovr_GetPredictedDisplayTime read-only ---
    std::printf("[Test] ovr_GetPredictedDisplayTime unmodified...\n");
    mockSetNow(50.0);
    const double pred = fnGetPredTime(nullptr, 4);
    Check(Near(pred, 50.0304), "PredictedDisplayTime unmodified");

    // --- Test 5 & 6: OpenXR negotiation, action space tracking, double-offset guard, mixed batch ---
    std::printf("[Test] OpenXR xrLocateSpace, double-offset guard, and xrLocateSpaces...\n");
    XrNegotiateLoaderInfo loaderInfo{};
    XrNegotiateRuntimeRequest rtReq{};
    Check(fnXrNegotiate(&loaderInfo, &rtReq) == XR_SUCCESS, "xrNegotiateLoaderRuntimeInterface succeeded");
    Check(rtReq.getInstanceProcAddr != nullptr, "getInstanceProcAddr returned");

    PFN_xrCreateActionSpace xrCreateActionSpace = nullptr;
    PFN_xrDestroySpace xrDestroySpace = nullptr;
    PFN_xrLocateSpace xrLocateSpace = nullptr;
    PFN_xrLocateSpaces xrLocateSpaces = nullptr;
    Check(rtReq.getInstanceProcAddr(1, "xrCreateActionSpace", reinterpret_cast<PFN_xrVoidFunction*>(&xrCreateActionSpace)) == XR_SUCCESS, "Got xrCreateActionSpace");
    Check(rtReq.getInstanceProcAddr(1, "xrDestroySpace", reinterpret_cast<PFN_xrVoidFunction*>(&xrDestroySpace)) == XR_SUCCESS, "Got xrDestroySpace");
    Check(rtReq.getInstanceProcAddr(1, "xrLocateSpace", reinterpret_cast<PFN_xrVoidFunction*>(&xrLocateSpace)) == XR_SUCCESS, "Got xrLocateSpace");
    Check(rtReq.getInstanceProcAddr(1, "xrLocateSpaces", reinterpret_cast<PFN_xrVoidFunction*>(&xrLocateSpaces)) == XR_SUCCESS, "Got xrLocateSpaces");

    XrActionSpaceCreateInfo createInfo{};
    XrSpace actionSpace = 0;
    Check(xrCreateActionSpace(1, &createInfo, &actionSpace) == XR_SUCCESS, "Created action space");
    const XrSpace refSpace = 9999; // non-action VIEW/LOCAL/STAGE space
    const XrTime baseXrTime = 1'000'000'000LL;
    const XrTime expectedXrTime = baseXrTime + 5'500'000LL;

    // Action space with internal ovr_GetTrackingState call -> must NOT double-offset!
    mockReset();
    mockSetXrOvr(1);
    XrSpaceLocation loc{};
    Check(xrLocateSpace(actionSpace, refSpace, baseXrTime, &loc) == XR_SUCCESS, "xrLocateSpace action succeeded");
    mockStats(&stats);
    Check(stats.xr_locate_space_calls == 1, "xrLocateSpace called once");
    Check(stats.last_xr_locate_time == expectedXrTime, "Action space time shifted by +5.5ms");
    Check(stats.tracking_calls == 1, "Internal ovr_GetTrackingState skipped second offset (only 1 call)");
    Check(Near(stats.last_tracking_times[0], static_cast<double>(expectedXrTime) * 1e-9), "Internal ovr call received already-shifted time once");
    mockSetXrOvr(0);

    // Reference space must NOT be shifted.
    mockReset();
    Check(xrLocateSpace(refSpace, refSpace, baseXrTime, &loc) == XR_SUCCESS, "xrLocateSpace ref succeeded");
    mockStats(&stats);
    Check(stats.last_xr_locate_time == baseXrTime, "Reference space time unshifted");

    // Mixed batch xrLocateSpaces with chained XrSpaceVelocities.
    mockReset();
    XrSpace batchSpaces[2] = { refSpace, actionSpace };
    XrSpaceLocationData batchLocs[2]{};
    XrSpaceVelocityData batchVels[2]{};
    XrSpaceVelocities velChain{};
    velChain.type = XR_TYPE_SPACE_VELOCITIES;
    velChain.velocityCount = 2;
    velChain.velocities = batchVels;
    XrSpacesLocateInfo locateInfo{};
    locateInfo.type = XR_TYPE_SPACES_LOCATE_INFO;
    locateInfo.baseSpace = refSpace;
    locateInfo.time = baseXrTime;
    locateInfo.spaceCount = 2;
    locateInfo.spaces = batchSpaces;
    XrSpaceLocations outLocs{};
    outLocs.type = XR_TYPE_SPACE_LOCATIONS;
    outLocs.next = &velChain;
    outLocs.locationCount = 2;
    outLocs.locations = batchLocs;
    Check(xrLocateSpaces(1, &locateInfo, &outLocs) == XR_SUCCESS, "xrLocateSpaces mixed batch succeeded");
    Check(static_cast<XrTime>(batchLocs[0].locationFlags) == baseXrTime, "Batch ref space unshifted");
    Check(static_cast<XrTime>(batchLocs[1].locationFlags) == expectedXrTime, "Batch action space shifted");
    Check(static_cast<XrTime>(batchVels[0].velocityFlags) == baseXrTime, "Batch ref velocity unshifted");
    Check(static_cast<XrTime>(batchVels[1].velocityFlags) == expectedXrTime, "Batch action velocity shifted");

    // Destroy action space -> must stop shifting.
    Check(xrDestroySpace(actionSpace) == XR_SUCCESS, "xrDestroySpace succeeded");
    mockReset();
    Check(xrLocateSpace(actionSpace, refSpace, baseXrTime, &loc) == XR_SUCCESS, "xrLocateSpace after destroy");
    mockStats(&stats);
    Check(stats.last_xr_locate_time == baseXrTime, "Destroyed action space no longer shifted");

    // --- Test 7: Live config hot-reload ---
    std::printf("[Test] Live config.ini hot-reload...\n");
    Sleep(50);
    WriteTestConfig(testCfgPath, true, 12.0, true);
    bool updatedOffset = false;
    for (int i = 0; i < 20; ++i) {
        Sleep(100);
        const ovrTrackingState s = fnGetTracking(nullptr, baseTime, ovrFalse);
        if (Near(s.HandPoses[0].TimeInSeconds, baseTime + 0.012)) {
            updatedOffset = true;
            break;
        }
    }
    Check(updatedOffset, "Live config offset_ms updated to 12.0ms");

    Sleep(50);
    WriteTestConfig(testCfgPath, false, 12.0, true);
    bool disabledLive = false;
    for (int i = 0; i < 20; ++i) {
        Sleep(100);
        const ovrTrackingState s = fnGetTracking(nullptr, baseTime, ovrFalse);
        if (Near(s.HandPoses[0].TimeInSeconds, baseTime)) {
            disabledLive = true;
            break;
        }
    }
    Check(disabledLive, "Live config enabled=false transitioned hooks to pass-through");

    // Re-enable for shutdown event test.
    Sleep(50);
    WriteTestConfig(testCfgPath, true, 7.0, true);
    bool reenabledLive = false;
    for (int i = 0; i < 20; ++i) {
        Sleep(100);
        const ovrTrackingState s = fnGetTracking(nullptr, baseTime, ovrFalse);
        if (Near(s.HandPoses[0].TimeInSeconds, baseTime + 0.007)) {
            reenabledLive = true;
            break;
        }
    }
    Check(reenabledLive, "Live config re-enabled with 7.0ms");

    // --- Test 8: Shutdown event pass-through & reset ---
    std::printf("[Test] Named shutdown event pass-through and reset...\n");
    SetEvent(hShutdown);
    bool shutdownPassThrough = false;
    for (int i = 0; i < 20; ++i) {
        Sleep(100);
        const ovrTrackingState s = fnGetTracking(nullptr, baseTime, ovrFalse);
        if (Near(s.HandPoses[0].TimeInSeconds, baseTime)) {
            shutdownPassThrough = true;
            break;
        }
    }
    Check(shutdownPassThrough, "Shutdown event put hooks into pass-through");

    ResetEvent(hShutdown);
    bool resumedAfterReset = false;
    for (int i = 0; i < 20; ++i) {
        Sleep(100);
        const ovrTrackingState s = fnGetTracking(nullptr, baseTime, ovrFalse);
        if (Near(s.HandPoses[0].TimeInSeconds, baseTime + 0.007)) {
            resumedAfterReset = true;
            break;
        }
    }
    Check(resumedAfterReset, "Resetting shutdown event re-enabled hooks");

    // --- Test 9: DLL unload and reload re-hooking ---
    std::printf("[Test] Runtime DLL unload and reload re-hooking...\n");
    FreeLibrary(hMock);
    hMock = LoadLibraryW(mockPath.c_str());
    Check(hMock != nullptr, "Reloaded MockLibOVRRT.dll");
    if (hMock) {
        mockReset = reinterpret_cast<PFN_Mock_ResetCounters>(GetProcAddress(hMock, "Mock_ResetCounters"));
        mockStats = reinterpret_cast<PFN_Mock_GetStats>(GetProcAddress(hMock, "Mock_GetStats"));
        fnGetTracking = reinterpret_cast<PFN_ovr_GetTrackingState>(GetProcAddress(hMock, "ovr_GetTrackingState"));
        fnXrNegotiate = reinterpret_cast<PFN_xrNegotiateLoaderRuntimeInterface>(GetProcAddress(hMock, "xrNegotiateLoaderRuntimeInterface"));

        Check(fnHookForTest(hMock, testCfgPath.c_str()) == 1, "Re-hooked reloaded MockLibOVRRT.dll");

        mockReset();
        const ovrTrackingState stReload = fnGetTracking(nullptr, baseTime, ovrTrue);
        mockStats(&stats);
        Check(stats.tracking_calls == 2, "After reload: ovr_GetTrackingState made 2 calls");
        Check(Near(stReload.HandPoses[0].TimeInSeconds, baseTime + 0.007), "After reload: HandPoses[0] shifted by 7.0ms");

        XrNegotiateRuntimeRequest rtReqReload{};
        Check(fnXrNegotiate(&loaderInfo, &rtReqReload) == XR_SUCCESS, "After reload: xrNegotiate succeeded");
        PFN_xrCreateActionSpace xrCreateReload = nullptr;
        PFN_xrLocateSpace xrLocateReload = nullptr;
        Check(rtReqReload.getInstanceProcAddr(1, "xrCreateActionSpace", reinterpret_cast<PFN_xrVoidFunction*>(&xrCreateReload)) == XR_SUCCESS, "After reload: got xrCreateActionSpace");
        Check(rtReqReload.getInstanceProcAddr(1, "xrLocateSpace", reinterpret_cast<PFN_xrVoidFunction*>(&xrLocateReload)) == XR_SUCCESS, "After reload: got xrLocateSpace");
        XrSpace spReload = 0;
        Check(xrCreateReload(1, &createInfo, &spReload) == XR_SUCCESS, "After reload: created action space");
        mockReset();
        Check(xrLocateReload(spReload, refSpace, baseXrTime, &loc) == XR_SUCCESS, "After reload: xrLocateSpace succeeded");
        mockStats(&stats);
        Check(stats.last_xr_locate_time == baseXrTime + 7'000'000LL, "After reload: action space shifted by 7.0ms");

        // Regression test: repeated xrNegotiateLoaderRuntimeInterface WITHOUT unloading must NOT double-hook relay.
        std::printf("[Test] Repeated xrNegotiateLoaderRuntimeInterface without unload...\n");
        XrNegotiateRuntimeRequest rtReqRepeat{};
        Check(fnXrNegotiate(&loaderInfo, &rtReqRepeat) == XR_SUCCESS, "Repeat xrNegotiate succeeded");
        PFN_xrCreateActionSpace xrCreateRepeat = nullptr;
        PFN_xrLocateSpace xrLocateRepeat = nullptr;
        Check(rtReqRepeat.getInstanceProcAddr(1, "xrCreateActionSpace", reinterpret_cast<PFN_xrVoidFunction*>(&xrCreateRepeat)) == XR_SUCCESS, "Repeat: got xrCreateActionSpace");
        Check(rtReqRepeat.getInstanceProcAddr(1, "xrLocateSpace", reinterpret_cast<PFN_xrVoidFunction*>(&xrLocateRepeat)) == XR_SUCCESS, "Repeat: got xrLocateSpace");
        XrSpace spRepeat = 0;
        Check(xrCreateRepeat(1, &createInfo, &spRepeat) == XR_SUCCESS, "Repeat: created action space");
        mockReset();
        Check(xrLocateRepeat(spRepeat, refSpace, baseXrTime, &loc) == XR_SUCCESS, "Repeat: xrLocateSpace succeeded");
        mockStats(&stats);
        Check(stats.last_xr_locate_time == baseXrTime + 7'000'000LL, "Repeat: action space shifted exactly once by 7.0ms");
    }

    // --- Test 10: Clean unload ---
    std::printf("[Test] LinkPred_PrepareUnload and FreeLibrary...\n");
    fnPrepareUnload();
    std::printf("  [10a] PrepareUnload ok\n");
    Check(FreeLibrary(hHook) != FALSE, "FreeLibrary(LinkPredHook.dll) succeeded");
    std::printf("  [10b] FreeLibrary(hHook) ok\n");

    mockReset();
    std::printf("  [10c] mockReset ok\n");
    const ovrTrackingState afterUnload = fnGetTracking(nullptr, baseTime, ovrTrue);
    std::printf("  [10d] fnGetTracking ok\n");
    mockStats(&stats);
    Check(stats.tracking_calls == 1, "After unload: exactly 1 unhooked call");
    Check(Near(afterUnload.HandPoses[0].TimeInSeconds, baseTime), "After unload: HandPoses[0] unshifted");

    FreeLibrary(hMock);
    std::printf("  [10e] FreeLibrary(hMock) ok\n");
    if (hShutdown) {
        CloseHandle(hShutdown);
    }
    DeleteFileW(testCfgPath.c_str());

    if (g_failures == 0) {
        std::printf("===================================================\n");
        std::printf("  ALL TESTS PASSED\n");
        std::printf("===================================================\n");
        return 0;
    }

    std::printf("===================================================\n");
    std::printf("  %d TEST(S) FAILED\n", g_failures);
    std::printf("===================================================\n");
    return 1;
}
