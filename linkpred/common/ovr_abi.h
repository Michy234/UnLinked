#pragma once

#include <cstddef>
#include <cstdint>

// Exact Oculus PC SDK 1.x (OVR_CAPI.h / OVR_CAPI_Defs.h) ABI definitions for Windows x64.
// Verified against local LibOVRRTImpl64_1.dll disassembly:
//   ovr_GetTrackingState returns 312 bytes (0x138) via hidden RCX pointer.
//   RDX = ovrSession, XMM2 = double absTime, R9B = ovrBool latencyMarker.

using ovrBool = char;
constexpr ovrBool ovrFalse = 0;
constexpr ovrBool ovrTrue  = 1;

using ovrResult = int32_t;

struct ovrHmdStruct;
using ovrSession = ovrHmdStruct*;

enum ovrHandType : int32_t {
    ovrHand_Left  = 0,
    ovrHand_Right = 1,
    ovrHand_Count = 2
};

enum ovrStatusBits : unsigned int {
    ovrStatus_OrientationTracked = 0x0001,
    ovrStatus_PositionTracked    = 0x0002,
};

enum ovrTrackedDeviceType : int32_t {
    ovrTrackedDevice_None    = 0x0000,
    ovrTrackedDevice_HMD     = 0x0001,
    ovrTrackedDevice_LTouch  = 0x0002,
    ovrTrackedDevice_RTouch  = 0x0004,
    ovrTrackedDevice_Touch   = 0x0006,
    ovrTrackedDevice_Object0 = 0x0010,
    ovrTrackedDevice_Object1 = 0x0020,
    ovrTrackedDevice_Object2 = 0x0040,
    ovrTrackedDevice_Object3 = 0x0080,
    ovrTrackedDevice_All     = 0xFFFF
};

struct alignas(4) ovrVector3f {
    float x;
    float y;
    float z;
};

struct alignas(4) ovrQuatf {
    float x;
    float y;
    float z;
    float w;
};

struct alignas(4) ovrPosef {
    ovrQuatf    Orientation;
    ovrVector3f Position;
};

struct alignas(8) ovrPoseStatef {
    ovrPosef      ThePose;
    ovrVector3f   AngularVelocity;
    ovrVector3f   LinearVelocity;
    ovrVector3f   AngularAcceleration;
    ovrVector3f   LinearAcceleration;
    unsigned char pad0[4];
    double        TimeInSeconds;
};

struct alignas(8) ovrTrackingState {
    ovrPoseStatef HeadPose;
    unsigned int  StatusFlags;
    ovrPoseStatef HandPoses[2];
    unsigned int  HandStatusFlags[2];
    ovrPosef      CalibratedOrigin;
};

// Mandatory ABI layout assertions
static_assert(sizeof(ovrBool) == 1, "ovrBool must be 1 byte");
static_assert(sizeof(ovrResult) == 4, "ovrResult must be 4 bytes");
static_assert(sizeof(ovrTrackedDeviceType) == 4, "ovrTrackedDeviceType must be 4 bytes");

static_assert(sizeof(ovrVector3f) == 12, "ovrVector3f must be 12 bytes");
static_assert(sizeof(ovrQuatf) == 16, "ovrQuatf must be 16 bytes");
static_assert(sizeof(ovrPosef) == 28, "ovrPosef must be 28 bytes");

static_assert(sizeof(ovrPoseStatef) == 88, "ovrPoseStatef must be 88 bytes");
static_assert(alignof(ovrPoseStatef) == 8, "ovrPoseStatef must be 8-byte aligned");
static_assert(offsetof(ovrPoseStatef, TimeInSeconds) == 80, "ovrPoseStatef::TimeInSeconds offset mismatch");

static_assert(sizeof(ovrTrackingState) == 312, "ovrTrackingState must be 312 bytes");
static_assert(alignof(ovrTrackingState) == 8, "ovrTrackingState must be 8-byte aligned");
static_assert(offsetof(ovrTrackingState, HeadPose) == 0, "ovrTrackingState::HeadPose offset mismatch");
static_assert(offsetof(ovrTrackingState, StatusFlags) == 88, "ovrTrackingState::StatusFlags offset mismatch");
static_assert(offsetof(ovrTrackingState, HandPoses) == 96, "ovrTrackingState::HandPoses offset mismatch");
static_assert(offsetof(ovrTrackingState, HandStatusFlags) == 272, "ovrTrackingState::HandStatusFlags offset mismatch");
static_assert(offsetof(ovrTrackingState, CalibratedOrigin) == 280, "ovrTrackingState::CalibratedOrigin offset mismatch");

// LibOVR C API function pointer signatures
using PFN_ovr_GetTrackingState = ovrTrackingState(__cdecl*)(
    ovrSession session,
    double     absTime,
    ovrBool    latencyMarker);

using PFN_ovr_GetDevicePoses = ovrResult(__cdecl*)(
    ovrSession            session,
    ovrTrackedDeviceType* deviceTypes,
    int                   deviceCount,
    double                absTime,
    ovrPoseStatef*        outDevicePoses);

using PFN_ovr_GetPredictedDisplayTime = double(__cdecl*)(
    ovrSession session,
    long long  frameIndex);

using PFN_ovr_GetTimeInSeconds = double(__cdecl*)();
