#pragma once

#include <cstddef>
#include <cstdint>

// Minimal OpenXR 1.0/1.1 & openxr_loader_negotiation.h ABI definitions for Windows x64.

#ifndef XRAPI_ATTR
#define XRAPI_ATTR
#endif
#ifndef XRAPI_CALL
#define XRAPI_CALL __stdcall
#endif
#ifndef XRAPI_PTR
#define XRAPI_PTR XRAPI_CALL
#endif

using XrResult        = int32_t;
using XrTime          = int64_t;
using XrVersion       = uint64_t;
using XrFlags64       = uint64_t;
using XrStructureType = int32_t;
using XrLoaderInterfaceStructs = int32_t;

using XrSpaceLocationFlags = XrFlags64;
using XrSpaceVelocityFlags = XrFlags64;

using XrInstance = uint64_t;
using XrSession  = uint64_t;
using XrSpace    = uint64_t;
using XrAction   = uint64_t;
using XrPath     = uint64_t;

constexpr XrResult XR_SUCCESS = 0;

inline constexpr bool XR_SUCCEEDED(XrResult r) noexcept { return r >= 0; }

constexpr XrStructureType XR_TYPE_SPACES_LOCATE_INFO = 1000471000;
constexpr XrStructureType XR_TYPE_SPACE_LOCATIONS    = 1000471001;
constexpr XrStructureType XR_TYPE_SPACE_VELOCITIES   = 1000471002;

struct XrBaseOutStructure {
    XrStructureType     type;
    XrBaseOutStructure* next;
};

struct XrVector3f {
    float x;
    float y;
    float z;
};

struct XrQuaternionf {
    float x;
    float y;
    float z;
    float w;
};

struct XrPosef {
    XrQuaternionf orientation;
    XrVector3f    position;
};

struct XrActionSpaceCreateInfo {
    XrStructureType type;
    const void*     next;
    XrAction        action;
    XrPath          subactionPath;
    XrPosef         poseInActionSpace;
};

struct XrSpaceLocation {
    XrStructureType      type;
    void*                next;
    XrSpaceLocationFlags locationFlags;
    XrPosef              pose;
};

struct XrSpaceLocationData {
    XrSpaceLocationFlags locationFlags;
    XrPosef              pose;
};

struct XrSpacesLocateInfo {
    XrStructureType type;
    const void*     next;
    XrSpace         baseSpace;
    XrTime          time;
    uint32_t        spaceCount;
    const XrSpace*  spaces;
};

struct XrSpaceLocations {
    XrStructureType      type;
    void*                next;
    uint32_t             locationCount;
    XrSpaceLocationData* locations;
};

struct XrSpaceVelocityData {
    XrSpaceVelocityFlags velocityFlags;
    XrVector3f           linearVelocity;
    XrVector3f           angularVelocity;
};

struct XrSpaceVelocities {
    XrStructureType      type;
    void*                next;
    uint32_t             velocityCount;
    XrSpaceVelocityData* velocities;
};

using PFN_xrVoidFunction = void(XRAPI_PTR*)(void);

using PFN_xrGetInstanceProcAddr = XrResult(XRAPI_PTR*)(
    XrInstance          instance,
    const char*         name,
    PFN_xrVoidFunction* function);

struct XrNegotiateLoaderInfo {
    XrLoaderInterfaceStructs structType;
    uint32_t                 structVersion;
    size_t                   structSize;
    uint32_t                 minInterfaceVersion;
    uint32_t                 maxInterfaceVersion;
    XrVersion                minApiVersion;
    XrVersion                maxApiVersion;
};

struct XrNegotiateRuntimeRequest {
    XrLoaderInterfaceStructs  structType;
    uint32_t                  structVersion;
    size_t                    structSize;
    uint32_t                  runtimeInterfaceVersion;
    XrVersion                 runtimeApiVersion;
    PFN_xrGetInstanceProcAddr getInstanceProcAddr;
};

using PFN_xrNegotiateLoaderRuntimeInterface = XrResult(XRAPI_PTR*)(
    const XrNegotiateLoaderInfo* loaderInfo,
    XrNegotiateRuntimeRequest*   runtimeRequest);

using PFN_xrCreateActionSpace = XrResult(XRAPI_PTR*)(
    XrSession                      session,
    const XrActionSpaceCreateInfo* createInfo,
    XrSpace*                       space);

using PFN_xrDestroySpace = XrResult(XRAPI_PTR*)(XrSpace space);

using PFN_xrLocateSpace = XrResult(XRAPI_PTR*)(
    XrSpace          space,
    XrSpace          baseSpace,
    XrTime           time,
    XrSpaceLocation* location);

using PFN_xrLocateSpaces = XrResult(XRAPI_PTR*)(
    XrSession                 session,
    const XrSpacesLocateInfo* locateInfo,
    XrSpaceLocations*         spaceLocations);

// ABI layout checks
static_assert(sizeof(XrTime) == 8, "XrTime must be 8 bytes");
static_assert(sizeof(XrSpace) == 8, "XrSpace must be 8 bytes");
static_assert(sizeof(XrPosef) == 28, "XrPosef must be 28 bytes");
static_assert(sizeof(XrSpaceLocationData) == 40, "XrSpaceLocationData must be 40 bytes");
static_assert(offsetof(XrSpaceLocationData, pose) == 8, "XrSpaceLocationData::pose offset mismatch");
static_assert(sizeof(XrSpaceVelocityData) == 32, "XrSpaceVelocityData must be 32 bytes");
static_assert(offsetof(XrNegotiateRuntimeRequest, structType) == 0, "structType offset mismatch");
static_assert(offsetof(XrNegotiateRuntimeRequest, structVersion) == 4, "structVersion offset mismatch");
static_assert(offsetof(XrNegotiateRuntimeRequest, structSize) == 8, "structSize offset mismatch");
static_assert(offsetof(XrNegotiateRuntimeRequest, runtimeInterfaceVersion) == 16, "runtimeInterfaceVersion offset mismatch");
static_assert(offsetof(XrNegotiateRuntimeRequest, runtimeApiVersion) == 24, "runtimeApiVersion offset mismatch");
static_assert(offsetof(XrNegotiateRuntimeRequest, getInstanceProcAddr) == 32, "getInstanceProcAddr offset mismatch");
static_assert(sizeof(XrNegotiateRuntimeRequest) == 40, "XrNegotiateRuntimeRequest must be 40 bytes");
