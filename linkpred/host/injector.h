#pragma once

#include <windows.h>

#include <initializer_list>
#include <string>

namespace linkpred::host {

enum class InjectStatus {
    Injected,
    AlreadyLoaded,
    SkippedNot64Bit,
    AccessDenied,
    Failed
};

bool EnableDebugPrivilege();
bool IsProcessElevated();
bool IsExcludedProcessName(const std::wstring& exeName);
bool IsProcess64Bit(HANDLE hProcess);
bool ProcessHasAnyModule(HANDLE hProcess, std::initializer_list<const wchar_t*> moduleNames);
bool GetProcessCreationFileTime(HANDLE hProcess, FILETIME& outCreationTime);

InjectStatus InjectDll(
    DWORD               pid,
    const std::wstring& dllFullPath,
    DWORD&              outWin32Error,
    std::string&        outMessage);

} // namespace linkpred::host
