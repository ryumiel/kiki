cmake_minimum_required(VERSION 3.21)

project(JarvisVROverlay VERSION 0.1.0 LANGUAGES CXX)

include(FetchContent)

FetchContent_Declare(
  openxr_sdk
  GIT_REPOSITORY https://github.com/KhronosGroup/OpenXR-SDK.git
  GIT_TAG main
  GIT_SHALLOW TRUE
)

FetchContent_MakeAvailable(openxr_sdk)

add_library(JarvisVROverlay SHARED
  src/dllmain.cpp
  src/app_filter.cpp
  src/layer.cpp
  src/overlay_renderer.cpp
  src/shmem_reader.cpp
  src/version.rc
)

target_precompile_headers(JarvisVROverlay PRIVATE src/pch.h)

target_include_directories(JarvisVROverlay PRIVATE
  ${CMAKE_CURRENT_SOURCE_DIR}/include
  ${CMAKE_CURRENT_SOURCE_DIR}/src
  ${openxr_sdk_SOURCE_DIR}/include
)

target_compile_features(JarvisVROverlay PRIVATE cxx_std_20)

target_compile_definitions(JarvisVROverlay PRIVATE
  JARVIS_VR_OVERLAY_EXPORTS
  WIN32_LEAN_AND_MEAN
  NOMINMAX
)

set_target_properties(JarvisVROverlay PROPERTIES
  CXX_STANDARD 20
  CXX_STANDARD_REQUIRED ON
  CXX_EXTENSIONS OFF
  PREFIX ""
  OUTPUT_NAME "JarvisVROverlay"
)

# --- Tests ---
enable_testing()

add_executable(shmem_smoke
  tests/shmem_smoke.cpp
  src/shmem_reader.cpp
)

target_include_directories(shmem_smoke PRIVATE
  ${CMAKE_CURRENT_SOURCE_DIR}/include
  ${CMAKE_CURRENT_SOURCE_DIR}/src
)

target_compile_features(shmem_smoke PRIVATE cxx_std_20)

target_compile_definitions(shmem_smoke PRIVATE
  WIN32_LEAN_AND_MEAN
  NOMINMAX
)

set_target_properties(shmem_smoke PROPERTIES
  CXX_STANDARD 20
  CXX_STANDARD_REQUIRED ON
  CXX_EXTENSIONS OFF
)

add_test(NAME shmem_smoke COMMAND shmem_smoke)
