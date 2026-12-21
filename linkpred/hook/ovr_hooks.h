#pragma once

#include <windows.h>

namespace linkpred::hook {

// Resolves and hooks LibOVR exports from the specified module (follows export forwarders).
// Safe to call repeatedly; deduplicates by resolved target function address.
bool InstallOvrHooksFromModule(HMODULE mod);

// Checks loaded Meta runtime modules (LibOVRRTImpl64_1.dll, then LibOVRRT64_1.dll).
bool TryInstallOvrHooks();

// Resets hook installation state (called during uninitialization).
void ResetOvrHookState();

} // namespace linkpred::hook
