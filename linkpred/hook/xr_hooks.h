#pragma once

#include <windows.h>

namespace linkpred::hook {

// Resolves and hooks OpenXR runtime negotiation / proc-addr exports from the given module.
bool InstallXrHooksFromModule(HMODULE mod);

// Resolves and hooks OpenXR loader exports directly (e.g. openxr_loader.dll).
bool InstallXrLoaderHooksFromModule(HMODULE loaderMod);

// Checks loaded Meta runtime modules (LibOVRRTImpl64_1.dll, LibOVRRT64_1.dll) and openxr_loader.dll.
bool TryInstallXrHooks();

// Resets hook installation state and clears tracked action spaces.
void ResetXrHookState();

} // namespace linkpred::hook
