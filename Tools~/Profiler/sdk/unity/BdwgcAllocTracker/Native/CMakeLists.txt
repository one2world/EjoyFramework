cmake_minimum_required(VERSION 3.16)
project(UProfBdwgcTracker LANGUAGES C CXX)

set(CMAKE_CXX_STANDARD 14)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

# ==============================================================================
# Cross-Platform Build Configuration (Windows x64 / Android NDK / iOS / macOS / Linux)
# Zero Unity / IL2CPP / BDWGC headers required!
#
# 1. Windows x64 (`UProfBdwgcTracker.dll`):
#      cmake -B build-win -A x64 && cmake --build build-win --config Release
#
# 2. Android NDK (`libUProfBdwgcTracker.so` for arm64-v8a / armeabi-v7a / x86_64):
#      cmake -B build-android \
#        -DCMAKE_TOOLCHAIN_FILE=$ANDROID_NDK/build/cmake/android.toolchain.cmake \
#        -DANDROID_ABI=arm64-v8a -DANDROID_PLATFORM=android-24
#      cmake --build build-android --config Release
#
# 3. iOS Static Archive (`libUProfBdwgcTracker.a` — or simply copy `.h`/`.cpp` into
#    Unity `Assets/Plugins/BdwgcAllocTracker/` as a C++ source plugin!):
#      cmake -B build-ios -G Xcode -DCMAKE_SYSTEM_NAME=iOS -DUPROF_BUILD_STATIC=ON
# ==============================================================================

option(UPROF_BUILD_STATIC "Build static library (for iOS) instead of shared library" OFF)
option(UPROF_BUILD_SELFTEST "Build standalone mock BDWGC/IL2CPP verification harness" OFF)

if(IOS)
    set(UPROF_BUILD_STATIC ON)
endif()

set(UPROF_TRACKER_SOURCES
    PlanA_Plugin/UProfBdwgcPlanA.cpp
    PlanB_BdwgcPatch/UProfBdwgcPlanBHooks.cpp
)

if(UPROF_BUILD_STATIC)
    add_library(UProfBdwgcTracker STATIC ${UPROF_TRACKER_SOURCES})
else()
    add_library(UProfBdwgcTracker SHARED ${UPROF_TRACKER_SOURCES})
    target_compile_definitions(UProfBdwgcTracker PRIVATE UPROF_GC_BUILD_SHARED=1)
endif()

target_include_directories(UProfBdwgcTracker PUBLIC
    ${CMAKE_CURRENT_SOURCE_DIR}/Common
    ${CMAKE_CURRENT_SOURCE_DIR}/PlanB_BdwgcPatch
)

if(MSVC)
    target_compile_options(UProfBdwgcTracker PRIVATE /W4 /EHsc /O2)
    target_link_libraries(UProfBdwgcTracker PRIVATE psapi)
else()
    target_compile_options(UProfBdwgcTracker PRIVATE -Wall -Wextra -fno-exceptions -fno-rtti -fno-omit-frame-pointer -O2)
    if(ANDROID OR UNIX AND NOT APPLE)
        target_link_libraries(UProfBdwgcTracker PRIVATE dl pthread m)
    endif()
endif()

if(UPROF_BUILD_SELFTEST)
    add_executable(uprof_gc_selftest
        Tests/MockBdwgcSelfTest.cpp
        ${UPROF_TRACKER_SOURCES}
    )
    target_include_directories(uprof_gc_selftest PRIVATE
        ${CMAKE_CURRENT_SOURCE_DIR}/Common
        ${CMAKE_CURRENT_SOURCE_DIR}/PlanB_BdwgcPatch
    )
    if(NOT MSVC)
        target_compile_options(uprof_gc_selftest PRIVATE -fno-omit-frame-pointer -O2)
        if(UNIX AND NOT APPLE)
            target_link_libraries(uprof_gc_selftest PRIVATE dl pthread m)
        endif()
    endif()
endif()
