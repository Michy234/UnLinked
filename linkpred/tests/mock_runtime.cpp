#include "ovr_abi.h"
#include "xr_abi.h"

#include <windows.h>

#include <atomic>
#include <cstring>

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

namespace {

MockStats         g_stats{};
std::atomic<bool> g_xrCallsOvrInternally{false};
std::atomic<XrSpace> g_nextSpace{100};
double            g_nowTime = 10.0;

inline unsigned int EncodeTimeTag(double t, unsigned int base) {
    return base ^ static_cast<unsigned int>(static_cast<int64_t>(t * 10000.0) & 0xFFFF);
}

void RecordTrackingCall(double absTime, ovrBool latencyMarker) {
    const int idx = g_stats.tracking_calls;
    if (idx < 8) {
        g_stats.last_tracking_times[idx] = absTime;
    }
    ++g_stats.tracking_calls;
    if (latencyMarker) {
        ++g_stats.latency_marker_calls;
    }
}

void RecordDevicePoseCall(double absTime) {
    const int idx = g_stats.device_pose_calls;
    if (idx < 8) {
        g_stats.last_device_pose_times[idx] = absTime;
    }
    ++g_stats.device_pose_calls;
}

void RecordLocateSpacesCall(XrTime time) {
    const int idx = g_stats.xr_locate_spaces_calls;
    if (idx < 8) {
        g_stats.last_xr_locate_spaces_times[idx] = time;
    }
    ++g_stats.xr_locate_spaces_calls;
}

} // namespace

extern "C" {

__declspec(dllexport) void __cdecl Mock_ResetCounters() {
    std::memset(&g_stats, 0, sizeof(g_stats));
}

__declspec(dllexport) void __cdecl Mock_GetStats(MockStats* outStats) {
    if (outStats) {
        *outStats = g_stats;
    }
}

__declspec(dllexport) void __cdecl Mock_SetXrCallsOvrInternally(int enabled) {
    g_xrCallsOvrInternally.store(enabled != 0, std::memory_order_relaxed);
}

__declspec(dllexport) void __cdecl Mock_SetNowTime(double nowSec) {
    g_nowTime = nowSec;
}

__declspec(dllexport) double __cdecl ovr_GetTimeInSeconds() {
    return g_nowTime;
}

__declspec(dllexport) double __cdecl ovr_GetPredictedDisplayTime(ovrSession, long long frameIndex) {
    return g_nowTime + 0.030 + static_cast<double>(frameIndex) * 0.0001;
}

__declspec(dllexport) ovrTrackingState __cdecl ovr_GetTrackingState(
    ovrSession,
    double  absTime,
    ovrBool latencyMarker)
{
    RecordTrackingCall(absTime, latencyMarker);

    ovrTrackingState st{};
    st.HeadPose.TimeInSeconds = absTime;
    st.HeadPose.ThePose.Position = { static_cast<float>(absTime), 1.7f, 0.0f };
    st.HeadPose.ThePose.Orientation = { 0.0f, 0.0f, 0.0f, 1.0f };
    st.StatusFlags = EncodeTimeTag(absTime, 0x10000000u);

    st.HandPoses[0].TimeInSeconds = absTime;
    st.HandPoses[0].ThePose.Position = { -0.3f, static_cast<float>(absTime), 0.2f };
    st.HandPoses[0].ThePose.Orientation = { 0.0f, 0.0f, 0.0f, 1.0f };
    st.HandStatusFlags[0] = EncodeTimeTag(absTime, 0x20000000u);

    st.HandPoses[1].TimeInSeconds = absTime;
    st.HandPoses[1].ThePose.Position = { 0.3f, static_cast<float>(absTime), 0.2f };
    st.HandPoses[1].ThePose.Orientation = { 0.0f, 0.0f, 0.0f, 1.0f };
    st.HandStatusFlags[1] = EncodeTimeTag(absTime, 0x30000000u);

    st.CalibratedOrigin.Position = { 0.1f, 0.2f, 0.3f };
    st.CalibratedOrigin.Orientation = { 0.0f, 0.0f, 0.0f, 1.0f };
    return st;
}

__declspec(dllexport) ovrResult __cdecl ovr_GetDevicePoses(
    ovrSession,
    ovrTrackedDeviceType* deviceTypes,
    int                   deviceCount,
    double                absTime,
    ovrPoseStatef*        outDevicePoses)
{
    RecordDevicePoseCall(absTime);
    if (!deviceTypes || !outDevicePoses || deviceCount <= 0) {
        return -1;
    }
    for (int i = 0; i < deviceCount; ++i) {
        ovrPoseStatef p{};
        p.ThePose.Position = { static_cast<float>(deviceTypes[i]), static_cast<float>(absTime), 0.0f };
        p.ThePose.Orientation = { 0.0f, 0.0f, 0.0f, 1.0f };
        p.TimeInSeconds = absTime;
        outDevicePoses[i] = p;
    }
    return 0;
}

static XrResult XRAPI_CALL Mock_xrCreateActionSpace(
    XrSession,
    const XrActionSpaceCreateInfo*,
    XrSpace* space)
{
    if (!space) {
        return -1;
    }
    *space = g_nextSpace.fetch_add(1, std::memory_order_relaxed);
    return XR_SUCCESS;
}

static XrResult XRAPI_CALL Mock_xrDestroySpace(XrSpace) {
    return XR_SUCCESS;
}

static XrResult XRAPI_CALL Mock_xrLocateSpace(
    XrSpace,
    XrSpace,
    XrTime           time,
    XrSpaceLocation* location)
{
    ++g_stats.xr_locate_space_calls;
    g_stats.last_xr_locate_time = time;

    if (g_xrCallsOvrInternally.load(std::memory_order_relaxed)) {
        // Simulates Meta's OpenXR runtime calling ovr_GetTrackingState internally.
        (void)ovr_GetTrackingState(nullptr, static_cast<double>(time) * 1e-9, ovrFalse);
    }

    if (location) {
        location->locationFlags = static_cast<XrSpaceLocationFlags>(time);
        location->pose.position = { static_cast<float>(static_cast<double>(time) * 1e-6), 0.0f, 0.0f };
        location->pose.orientation = { 0.0f, 0.0f, 0.0f, 1.0f };
    }
    return XR_SUCCESS;
}

static XrResult XRAPI_CALL Mock_xrLocateSpaces(
    XrSession,
    const XrSpacesLocateInfo* locateInfo,
    XrSpaceLocations*         spaceLocations)
{
    if (!locateInfo || !spaceLocations || !locateInfo->spaces || !spaceLocations->locations) {
        return -1;
    }
    RecordLocateSpacesCall(locateInfo->time);

    XrSpaceVelocities* vel = nullptr;
    auto* cur = reinterpret_cast<XrBaseOutStructure*>(spaceLocations->next);
    while (cur) {
        if (cur->type == XR_TYPE_SPACE_VELOCITIES) {
            vel = reinterpret_cast<XrSpaceVelocities*>(cur);
            break;
        }
        cur = cur->next;
    }

    for (uint32_t i = 0; i < locateInfo->spaceCount && i < spaceLocations->locationCount; ++i) {
        spaceLocations->locations[i].locationFlags = static_cast<XrSpaceLocationFlags>(locateInfo->time);
        spaceLocations->locations[i].pose.position = {
            static_cast<float>(locateInfo->spaces[i]),
            static_cast<float>(static_cast<double>(locateInfo->time) * 1e-6),
            0.0f
        };
        spaceLocations->locations[i].pose.orientation = { 0.0f, 0.0f, 0.0f, 1.0f };

        if (vel && vel->velocities && i < vel->velocityCount) {
            vel->velocities[i].velocityFlags = static_cast<XrSpaceVelocityFlags>(locateInfo->time);
            vel->velocities[i].linearVelocity = {
                static_cast<float>(locateInfo->spaces[i]),
                static_cast<float>(static_cast<double>(locateInfo->time) * 1e-6),
                0.0f
            };
            vel->velocities[i].angularVelocity = { 0.0f, 0.0f, 0.0f };
        }
    }
    return XR_SUCCESS;
}

static XrResult XRAPI_CALL Mock_xrGetInstanceProcAddr(
    XrInstance,
    const char*         name,
    PFN_xrVoidFunction* function)
{
    if (!name || !function) {
        return -1;
    }
    if (std::strcmp(name, "xrCreateActionSpace") == 0) {
        *function = reinterpret_cast<PFN_xrVoidFunction>(&Mock_xrCreateActionSpace);
        return XR_SUCCESS;
    }
    if (std::strcmp(name, "xrDestroySpace") == 0) {
        *function = reinterpret_cast<PFN_xrVoidFunction>(&Mock_xrDestroySpace);
        return XR_SUCCESS;
    }
    if (std::strcmp(name, "xrLocateSpace") == 0) {
        *function = reinterpret_cast<PFN_xrVoidFunction>(&Mock_xrLocateSpace);
        return XR_SUCCESS;
    }
    if (std::strcmp(name, "xrLocateSpaces") == 0) {
        *function = reinterpret_cast<PFN_xrVoidFunction>(&Mock_xrLocateSpaces);
        return XR_SUCCESS;
    }
    *function = nullptr;
    return -2;
}

__declspec(dllexport) XrResult XRAPI_CALL xrNegotiateLoaderRuntimeInterface(
    const XrNegotiateLoaderInfo*,
    XrNegotiateRuntimeRequest* runtimeRequest)
{
    if (!runtimeRequest) {
        return -1;
    }
    runtimeRequest->runtimeInterfaceVersion = 1;
    runtimeRequest->runtimeApiVersion = (1ULL << 48);
    runtimeRequest->getInstanceProcAddr = &Mock_xrGetInstanceProcAddr;
    return XR_SUCCESS;
}

} // extern "C"
