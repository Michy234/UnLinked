cmake_minimum_required(VERSION 3.20)
cmake_policy(SET CMP0091 NEW)

project(LinkPred LANGUAGES C CXX)

if(NOT MSVC)
    message(FATAL_ERROR "LinkPred currently requires MSVC on Windows x64.")
endif()

if(NOT CMAKE_SIZEOF_VOID_P EQUAL 8)
    message(FATAL_ERROR "LinkPred requires a 64-bit (x64) build.")
endif()

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)

# Static MSVC runtime so injected DLL and host EXE have zero external CRT DLL dependencies.
set(CMAKE_MSVC_RUNTIME_LIBRARY "MultiThreaded$<$<CONFIG:Debug>:Debug>")

# Required for MinHook's older CMakeLists.txt under CMake 4.x.
set(CMAKE_POLICY_VERSION_MINIMUM 3.5)

include(FetchContent)
FetchContent_Declare(
    minhook
    GIT_REPOSITORY https://github.com/TsudaKageyu/minhook.git
    GIT_TAG        v1.3.4
    GIT_SHALLOW    TRUE
)
FetchContent_MakeAvailable(minhook)

add_library(LinkPredCommon INTERFACE)
target_include_directories(LinkPredCommon INTERFACE
    ${CMAKE_CURRENT_SOURCE_DIR}/common
)
target_compile_definitions(LinkPredCommon INTERFACE
    WIN32_LEAN_AND_MEAN
    NOMINMAX
    UNICODE
    _UNICODE
)
target_compile_options(LinkPredCommon INTERFACE
    /W4
    /permissive-
    /EHsc
)

# --- LinkPredHook.dll (in-memory MinHook runtime detour) ---
add_library(LinkPredHook SHARED
    hook/dllmain.cpp
    hook/ovr_hooks.cpp
    hook/xr_hooks.cpp
)
target_link_libraries(LinkPredHook PRIVATE
    LinkPredCommon
    minhook
)

# --- LinkPredHost.exe (process watcher & injector) ---
add_executable(LinkPredHost
    host/main.cpp
    host/injector.cpp
)
target_link_libraries(LinkPredHost PRIVATE
    LinkPredCommon
    psapi
    advapi32
    shell32
)
add_custom_command(TARGET LinkPredHost POST_BUILD
    COMMAND ${CMAKE_COMMAND} -E copy_if_different
        "${CMAKE_CURRENT_SOURCE_DIR}/config.ini"
        "$<TARGET_FILE_DIR:LinkPredHost>/config.ini"
    COMMENT "Copying default config.ini to output directory"
)

# --- MockLibOVRRT.dll (test mock for automated verification) ---
add_library(MockLibOVRRT SHARED
    tests/mock_runtime.cpp
)
target_link_libraries(MockLibOVRRT PRIVATE
    LinkPredCommon
)

# --- LinkPredTests.exe (automated verification suite) ---
add_executable(LinkPredTests
    tests/test_main.cpp
)
target_link_libraries(LinkPredTests PRIVATE
    LinkPredCommon
)
add_dependencies(LinkPredTests LinkPredHook MockLibOVRRT)
