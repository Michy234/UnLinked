#pragma once

#include <windows.h>
#include <sddl.h>

#include <algorithm>
#include <atomic>
#include <cctype>
#include <cmath>
#include <cstdint>
#include <cstdlib>
#include <cwctype>
#include <fstream>
#include <sstream>
#include <string>
#include <vector>

namespace linkpred {

constexpr double kMinOffsetMs = -25.0;
constexpr double kMaxOffsetMs =  50.0;
constexpr double kDefaultOffsetMs = 5.5;

constexpr const wchar_t* kShutdownEventName   = L"Local\\LinkPredShutdownEvent_v1";
constexpr const wchar_t* kSharedTelemetryName = L"Local\\LinkPredSharedState_v1";

constexpr uint32_t kSharedMagic   = 0x4C505244u; // 'LPRD'
constexpr uint32_t kSharedVersion = 2u;
constexpr size_t   kMaxTelemetrySlots = 32;

struct TelemetrySlot {
    std::atomic<uint32_t> pid{0};
    std::atomic<uint32_t> seq{0};
    std::atomic<uint64_t> last_update_ms{0};
    std::atomic<int64_t>  avg_lead_us{0};
    std::atomic<int64_t>  rolling_lead_us{0};
    std::atomic<uint64_t> window_samples{0};
    std::atomic<uint64_t> tracking_calls{0};
    std::atomic<uint64_t> device_pose_calls{0};
    std::atomic<uint64_t> xr_locate_calls{0};
    std::atomic<uint64_t> xr_locate_total{0};
    std::atomic<int64_t>  active_offset_us{0};
    std::atomic<uint32_t> hooks_active{0};
    std::atomic<uint32_t> ovr_hooked{0};
    std::atomic<uint32_t> xr_hooked{0};
    std::atomic<uint32_t> xr_action_spaces{0};
    char                  process_name[64]{};
};

struct SharedTelemetryState {
    uint32_t      magic = 0;
    uint32_t      version = 0;
    TelemetrySlot slots[kMaxTelemetrySlots];
};

struct LinkPredConfig {
    bool                      enabled            = true;
    double                    offset_ms          = kDefaultOffsetMs;
    bool                      auto_detect_libovr = true;
    std::vector<std::wstring> target_processes   = { L"OculusDash.exe", L"vrserver.exe" };
    bool                      log_telemetry      = true;
};

inline double ClampOffsetMs(double value) noexcept {
    if (!std::isfinite(value)) {
        return 0.0;
    }
    return std::clamp(value, kMinOffsetMs, kMaxOffsetMs);
}

inline std::string TrimAscii(const std::string& s) {
    size_t start = 0;
    while (start < s.size() && std::isspace(static_cast<unsigned char>(s[start]))) {
        ++start;
    }
    size_t end = s.size();
    while (end > start && std::isspace(static_cast<unsigned char>(s[end - 1]))) {
        --end;
    }
    return s.substr(start, end - start);
}

inline std::string ToLowerAscii(std::string s) {
    for (char& ch : s) {
        ch = static_cast<char>(std::tolower(static_cast<unsigned char>(ch)));
    }
    return s;
}

inline std::wstring ToLowerWide(std::wstring s) {
    for (wchar_t& ch : s) {
        ch = static_cast<wchar_t>(std::towlower(ch));
    }
    return s;
}

inline std::wstring Utf8ToWide(const std::string& s) {
    if (s.empty()) {
        return {};
    }
    int len = MultiByteToWideChar(CP_UTF8, 0, s.data(), static_cast<int>(s.size()), nullptr, 0);
    if (len <= 0) {
        len = MultiByteToWideChar(CP_ACP, 0, s.data(), static_cast<int>(s.size()), nullptr, 0);
        if (len <= 0) {
            return {};
        }
        std::wstring out(static_cast<size_t>(len), L'\0');
        MultiByteToWideChar(CP_ACP, 0, s.data(), static_cast<int>(s.size()), out.data(), len);
        return out;
    }
    std::wstring out(static_cast<size_t>(len), L'\0');
    MultiByteToWideChar(CP_UTF8, 0, s.data(), static_cast<int>(s.size()), out.data(), len);
    return out;
}

inline std::string WideToUtf8(const std::wstring& s) {
    if (s.empty()) {
        return {};
    }
    int len = WideCharToMultiByte(CP_UTF8, 0, s.data(), static_cast<int>(s.size()), nullptr, 0, nullptr, nullptr);
    if (len <= 0) {
        return {};
    }
    std::string out(static_cast<size_t>(len), '\0');
    WideCharToMultiByte(CP_UTF8, 0, s.data(), static_cast<int>(s.size()), out.data(), len, nullptr, nullptr);
    return out;
}

inline bool ParseBoolValue(const std::string& val, bool fallback) {
    const std::string lower = ToLowerAscii(TrimAscii(val));
    if (lower == "true" || lower == "1" || lower == "yes" || lower == "on") {
        return true;
    }
    if (lower == "false" || lower == "0" || lower == "no" || lower == "off") {
        return false;
    }
    return fallback;
}

inline std::vector<std::wstring> ParseProcessList(const std::string& val) {
    std::vector<std::wstring> out;
    std::stringstream ss(val);
    std::string item;
    while (std::getline(ss, item, ',')) {
        item = TrimAscii(item);
        if (!item.empty()) {
            out.push_back(Utf8ToWide(item));
        }
    }
    return out;
}

inline bool LoadConfigFromFile(const std::wstring& path, LinkPredConfig& outConfig) {
    std::ifstream file(path.c_str());
    if (!file.is_open()) {
        return false;
    }

    LinkPredConfig cfg; // start from defaults
    std::string line;
    bool firstLine = true;
    while (std::getline(file, line)) {
        if (firstLine) {
            firstLine = false;
            if (line.size() >= 3 &&
                static_cast<unsigned char>(line[0]) == 0xEF &&
                static_cast<unsigned char>(line[1]) == 0xBB &&
                static_cast<unsigned char>(line[2]) == 0xBF) {
                line.erase(0, 3);
            }
        }

        // Strip trailing CR
        if (!line.empty() && line.back() == '\r') {
            line.pop_back();
        }

        // Strip inline comments (; or #)
        const size_t semiPos = line.find(';');
        const size_t hashPos = line.find('#');
        size_t commentPos = std::string::npos;
        if (semiPos != std::string::npos && hashPos != std::string::npos) {
            commentPos = std::min(semiPos, hashPos);
        } else if (semiPos != std::string::npos) {
            commentPos = semiPos;
        } else if (hashPos != std::string::npos) {
            commentPos = hashPos;
        }
        if (commentPos != std::string::npos) {
            line.erase(commentPos);
        }

        line = TrimAscii(line);
        if (line.empty()) {
            continue;
        }
        if (line.front() == '[' && line.back() == ']') {
            continue;
        }

        const size_t eq = line.find('=');
        if (eq == std::string::npos) {
            continue;
        }

        const std::string key = ToLowerAscii(TrimAscii(line.substr(0, eq)));
        const std::string val = TrimAscii(line.substr(eq + 1));

        if (key == "enabled") {
            cfg.enabled = ParseBoolValue(val, cfg.enabled);
        } else if (key == "offset_ms") {
            char* endPtr = nullptr;
            const double parsed = std::strtod(val.c_str(), &endPtr);
            if (endPtr != val.c_str()) {
                cfg.offset_ms = ClampOffsetMs(parsed);
            }
        } else if (key == "auto_detect_libovr") {
            cfg.auto_detect_libovr = ParseBoolValue(val, cfg.auto_detect_libovr);
        } else if (key == "target_processes") {
            cfg.target_processes = ParseProcessList(val);
        } else if (key == "log_telemetry") {
            cfg.log_telemetry = ParseBoolValue(val, cfg.log_telemetry);
        }
    }

    cfg.offset_ms = ClampOffsetMs(cfg.offset_ms);
    outConfig = std::move(cfg);
    return true;
}

inline bool FileExists(const std::wstring& path) {
    const DWORD attrs = GetFileAttributesW(path.c_str());
    return attrs != INVALID_FILE_ATTRIBUTES && (attrs & FILE_ATTRIBUTE_DIRECTORY) == 0;
}

inline std::wstring GetModuleDirectory(HMODULE mod) {
    wchar_t buf[MAX_PATH * 4]{};
    const DWORD len = GetModuleFileNameW(mod, buf, static_cast<DWORD>(std::size(buf)));
    if (len == 0 || len >= std::size(buf)) {
        return {};
    }
    std::wstring path(buf, len);
    const size_t slash = path.find_last_of(L"\\/");
    if (slash == std::wstring::npos) {
        return {};
    }
    return path.substr(0, slash);
}

inline std::wstring GetLocalAppDataConfigPath() {
    wchar_t buf[MAX_PATH * 4]{};
    const DWORD len = GetEnvironmentVariableW(L"LOCALAPPDATA", buf, static_cast<DWORD>(std::size(buf)));
    if (len == 0 || len >= std::size(buf)) {
        return {};
    }
    return std::wstring(buf, len) + L"\\LinkPred\\config.ini";
}

inline std::wstring ResolveConfigPath(HMODULE mod) {
    const std::wstring dir = GetModuleDirectory(mod);
    if (!dir.empty()) {
        const std::wstring localIni = dir + L"\\config.ini";
        if (FileExists(localIni)) {
            return localIni;
        }
    }
    const std::wstring appDataIni = GetLocalAppDataConfigPath();
    if (!appDataIni.empty() && FileExists(appDataIni)) {
        return appDataIni;
    }
    if (!dir.empty()) {
        return dir + L"\\config.ini";
    }
    return appDataIni;
}

inline bool WriteDefaultConfigIfMissing(const std::wstring& path) {
    if (path.empty() || FileExists(path)) {
        return true;
    }
    const size_t slash = path.find_last_of(L"\\/");
    if (slash != std::wstring::npos) {
        const std::wstring parent = path.substr(0, slash);
        CreateDirectoryW(parent.c_str(), nullptr);
    }
    std::ofstream file(path.c_str(), std::ios::out | std::ios::trunc);
    if (!file.is_open()) {
        return false;
    }
    file << "[LinkPred]\n"
         << "enabled = true\n"
         << "offset_ms = 5.5\n"
         << "auto_detect_libovr = true\n"
         << "target_processes = OculusDash.exe,vrserver.exe\n"
         << "log_telemetry = true\n";
    return file.good();
}

struct PermissiveSecurity {
    SECURITY_ATTRIBUTES sa{};
    SECURITY_DESCRIPTOR sd{};
    bool                initialized = false;

    PermissiveSecurity() {
        if (InitializeSecurityDescriptor(&sd, SECURITY_DESCRIPTOR_REVISION) &&
            SetSecurityDescriptorDacl(&sd, TRUE, nullptr, FALSE)) {
            sa.nLength = sizeof(SECURITY_ATTRIBUTES);
            sa.lpSecurityDescriptor = &sd;
            sa.bInheritHandle = FALSE;
            initialized = true;
        }
    }

    SECURITY_ATTRIBUTES* get() noexcept {
        return initialized ? &sa : nullptr;
    }
};

} // namespace linkpred
