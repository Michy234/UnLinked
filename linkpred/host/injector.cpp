#include "injector.h"

#include "config.h"

#include <psapi.h>

#include <vector>

namespace linkpred::host {
namespace {

std::wstring BaseFileNameFromPath(const std::wstring& path) {
    const size_t slash = path.find_last_of(L"\\/");
    return (slash == std::wstring::npos) ? path : path.substr(slash + 1);
}

bool EnumModules64(HANDLE hProcess, std::vector<HMODULE>& outModules) {
    outModules.clear();
    DWORD cbNeeded = 0;
    size_t capacity = 256;
    for (int attempt = 0; attempt < 4; ++attempt) {
        outModules.resize(capacity);
        if (!EnumProcessModulesEx(
                hProcess,
                outModules.data(),
                static_cast<DWORD>(outModules.size() * sizeof(HMODULE)),
                &cbNeeded,
                LIST_MODULES_64BIT)) {
            outModules.clear();
            return false;
        }
        const size_t count = cbNeeded / sizeof(HMODULE);
        if (count <= outModules.size()) {
            outModules.resize(count);
            return true;
        }
        capacity = count + 64;
    }
    return false;
}

} // namespace

bool EnableDebugPrivilege() {
    HANDLE hToken = nullptr;
    if (!OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &hToken)) {
        return false;
    }

    LUID luid{};
    bool ok = false;
    if (LookupPrivilegeValueW(nullptr, SE_DEBUG_NAME, &luid)) {
        TOKEN_PRIVILEGES tp{};
        tp.PrivilegeCount = 1;
        tp.Privileges[0].Luid = luid;
        tp.Privileges[0].Attributes = SE_PRIVILEGE_ENABLED;
        ok = AdjustTokenPrivileges(hToken, FALSE, &tp, sizeof(tp), nullptr, nullptr) != FALSE &&
             GetLastError() == ERROR_SUCCESS;
    }

    CloseHandle(hToken);
    return ok;
}

bool IsProcessElevated() {
    HANDLE hToken = nullptr;
    if (!OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &hToken)) {
        return false;
    }
    TOKEN_ELEVATION elev{};
    DWORD retLen = 0;
    const bool ok = GetTokenInformation(hToken, TokenElevation, &elev, sizeof(elev), &retLen) != FALSE;
    CloseHandle(hToken);
    return ok && elev.TokenIsElevated != 0;
}

bool IsExcludedProcessName(const std::wstring& exeName) {
    const std::wstring lower = ToLowerWide(exeName);
    static constexpr const wchar_t* kExcluded[] = {
        L"ovrserver_x64.exe",
        L"oculusclient.exe",
        L"ovrservicelauncher.exe",
        L"ovrredir.exe",
        L"linkpredhost.exe",
        L"system",
        L"idle",
    };
    for (const wchar_t* name : kExcluded) {
        if (lower == name) {
            return true;
        }
    }
    return false;
}

bool IsProcess64Bit(HANDLE hProcess) {
    BOOL isWow64 = FALSE;
    if (!IsWow64Process(hProcess, &isWow64)) {
        return false;
    }
    return isWow64 == FALSE;
}

bool ProcessHasAnyModule(HANDLE hProcess, std::initializer_list<const wchar_t*> moduleNames) {
    std::vector<HMODULE> modules;
    if (!EnumModules64(hProcess, modules)) {
        return false;
    }

    wchar_t baseName[MAX_PATH]{};
    for (HMODULE mod : modules) {
        const DWORD len = GetModuleBaseNameW(hProcess, mod, baseName, static_cast<DWORD>(std::size(baseName)));
        if (len == 0) {
            continue;
        }
        const std::wstring lower = ToLowerWide(std::wstring(baseName, len));
        for (const wchar_t* target : moduleNames) {
            if (lower == ToLowerWide(target)) {
                return true;
            }
        }
    }
    return false;
}

bool GetProcessCreationFileTime(HANDLE hProcess, FILETIME& outCreationTime) {
    FILETIME exitTime{}, kernelTime{}, userTime{};
    return GetProcessTimes(hProcess, &outCreationTime, &exitTime, &kernelTime, &userTime) != FALSE;
}

InjectStatus InjectDll(
    DWORD               pid,
    const std::wstring& dllFullPath,
    DWORD&              outWin32Error,
    std::string&        outMessage)
{
    outWin32Error = 0;
    outMessage.clear();

    const DWORD access =
        PROCESS_CREATE_THREAD |
        PROCESS_QUERY_INFORMATION |
        PROCESS_VM_OPERATION |
        PROCESS_VM_WRITE |
        PROCESS_VM_READ;

    HANDLE hProcess = OpenProcess(access, FALSE, pid);
    if (!hProcess) {
        outWin32Error = GetLastError();
        if (outWin32Error == ERROR_ACCESS_DENIED) {
            outMessage = "Access denied (try running LinkPredHost.exe elevated or with --elevate)";
            return InjectStatus::AccessDenied;
        }
        outMessage = "OpenProcess failed";
        return InjectStatus::Failed;
    }

    auto cleanupProcess = [&]() {
        CloseHandle(hProcess);
    };

    if (!IsProcess64Bit(hProcess)) {
        outMessage = "Target is not 64-bit";
        cleanupProcess();
        return InjectStatus::SkippedNot64Bit;
    }

    const std::wstring dllBaseName = BaseFileNameFromPath(dllFullPath);
    if (ProcessHasAnyModule(hProcess, { dllBaseName.c_str() })) {
        outMessage = "Already loaded";
        cleanupProcess();
        return InjectStatus::AlreadyLoaded;
    }

    const size_t pathBytes = (dllFullPath.size() + 1) * sizeof(wchar_t);
    void* remoteBuf = VirtualAllocEx(hProcess, nullptr, pathBytes, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE);
    if (!remoteBuf) {
        outWin32Error = GetLastError();
        outMessage = "VirtualAllocEx failed";
        cleanupProcess();
        return InjectStatus::Failed;
    }

    SIZE_T bytesWritten = 0;
    if (!WriteProcessMemory(hProcess, remoteBuf, dllFullPath.c_str(), pathBytes, &bytesWritten) ||
        bytesWritten != pathBytes) {
        outWin32Error = GetLastError();
        outMessage = "WriteProcessMemory failed";
        VirtualFreeEx(hProcess, remoteBuf, 0, MEM_RELEASE);
        cleanupProcess();
        return InjectStatus::Failed;
    }

    HMODULE hKernel32 = GetModuleHandleW(L"kernel32.dll");
    auto pLoadLibraryW = reinterpret_cast<LPTHREAD_START_ROUTINE>(
        hKernel32 ? GetProcAddress(hKernel32, "LoadLibraryW") : nullptr);
    if (!pLoadLibraryW) {
        outWin32Error = GetLastError();
        outMessage = "Failed to resolve LoadLibraryW";
        VirtualFreeEx(hProcess, remoteBuf, 0, MEM_RELEASE);
        cleanupProcess();
        return InjectStatus::Failed;
    }

    HANDLE hThread = CreateRemoteThread(hProcess, nullptr, 0, pLoadLibraryW, remoteBuf, 0, nullptr);
    if (!hThread) {
        outWin32Error = GetLastError();
        outMessage = "CreateRemoteThread failed";
        VirtualFreeEx(hProcess, remoteBuf, 0, MEM_RELEASE);
        cleanupProcess();
        return InjectStatus::Failed;
    }

    const DWORD waitRes = WaitForSingleObject(hThread, 5000);
    CloseHandle(hThread);

    if (waitRes != WAIT_OBJECT_0) {
        // Do NOT free remoteBuf while the remote thread may still be reading it.
        outWin32Error = (waitRes == WAIT_FAILED) ? GetLastError() : WAIT_TIMEOUT;
        outMessage = "Remote LoadLibraryW thread timed out";
        cleanupProcess();
        return InjectStatus::Failed;
    }

    VirtualFreeEx(hProcess, remoteBuf, 0, MEM_RELEASE);

    // Do not rely on 32-bit GetExitCodeThread truncation for x64 HMODULE.
    // Confirm the hook DLL actually appears in the target process module list.
    if (ProcessHasAnyModule(hProcess, { dllBaseName.c_str() })) {
        outMessage = "Injected";
        cleanupProcess();
        return InjectStatus::Injected;
    }

    outMessage = "LoadLibraryW returned, but DLL was not found in target modules";
    cleanupProcess();
    return InjectStatus::Failed;
}

} // namespace linkpred::host
