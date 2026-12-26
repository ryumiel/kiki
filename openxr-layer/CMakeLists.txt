cmake_minimum_required(VERSION 3.21)

project(KikiVROverlay VERSION 0.1.0 LANGUAGES CXX)

include(FetchContent)

FetchContent_Declare(
  openxr_sdk
  GIT_REPOSITORY https://github.com/KhronosGroup/OpenXR-SDK.git
  GIT_TAG main
  GIT_SHALLOW TRUE
)

FetchContent_MakeAvailable(openxr_sdk)

add_library(KikiVROverlay SHARED
  src/dllmain.cpp
  src/app_filter.cpp
  src/atlas_upload.cpp
  src/layer.cpp
  src/spatial.cpp
  src/overlay_renderer.cpp
  src/quad_math.cpp
  src/shmem_reader.cpp
  src/version.rc
)

target_precompile_headers(KikiVROverlay PRIVATE src/pch.h)

target_include_directories(KikiVROverlay PRIVATE
  ${CMAKE_CURRENT_SOURCE_DIR}/include
  ${CMAKE_CURRENT_SOURCE_DIR}/src
  ${openxr_sdk_SOURCE_DIR}/include
)

target_compile_features(KikiVROverlay PRIVATE cxx_std_20)

target_compile_definitions(KikiVROverlay PRIVATE
  KIKI_VR_OVERLAY_EXPORTS
  WIN32_LEAN_AND_MEAN
  NOMINMAX
)

set_target_properties(KikiVROverlay PROPERTIES
  CXX_STANDARD 20
  CXX_STANDARD_REQUIRED ON
  CXX_EXTENSIONS OFF
  PREFIX ""
  OUTPUT_NAME "KikiVROverlay"
)

# Copy manifest JSON next to the DLL so the relative library_path resolves
add_custom_command(TARGET KikiVROverlay POST_BUILD
  COMMAND ${CMAKE_COMMAND} -E copy_if_different
    "${CMAKE_CURRENT_SOURCE_DIR}/manifest/KikiVROverlay.json"
    "$<TARGET_FILE_DIR:KikiVROverlay>/KikiVROverlay.json"
  COMMENT "Copying OpenXR layer manifest to output directory"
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

add_executable(quad_math_test tests/quad_math_test.cpp src/quad_math.cpp)
target_include_directories(quad_math_test PRIVATE
  ${CMAKE_CURRENT_SOURCE_DIR}/include
  ${CMAKE_CURRENT_SOURCE_DIR}/../vr-compositor/include
  ${CMAKE_CURRENT_SOURCE_DIR}/src
)
target_compile_features(quad_math_test PRIVATE cxx_std_20)
target_compile_definitions(quad_math_test PRIVATE WIN32_LEAN_AND_MEAN NOMINMAX)
add_test(NAME quad_math_test COMMAND quad_math_test)

add_executable(app_activation_test
  tests/app_activation_test.cpp
  src/app_filter.cpp
  src/atlas_upload.cpp
  src/layer.cpp
  src/spatial.cpp
  src/overlay_renderer.cpp
  src/quad_math.cpp
  src/shmem_reader.cpp
)
target_include_directories(app_activation_test PRIVATE
  include src ${openxr_sdk_SOURCE_DIR}/include
)
target_compile_features(app_activation_test PRIVATE cxx_std_20)
target_compile_definitions(app_activation_test PRIVATE WIN32_LEAN_AND_MEAN NOMINMAX)
# Exercise the existing executable-name fallback with a nonmatching app name.
set_target_properties(app_activation_test PROPERTIES OUTPUT_NAME "DCS-app_activation_test")
add_test(NAME app_activation_test COMMAND app_activation_test)
set_tests_properties(app_activation_test PROPERTIES
  ENVIRONMENT "KIKI_DATA_DIR=${CMAKE_CURRENT_BINARY_DIR}/app_activation_test-data"
)

add_executable(atlas_upload_test tests/atlas_upload_test.cpp src/atlas_upload.cpp)
target_include_directories(atlas_upload_test PRIVATE include src)
target_compile_features(atlas_upload_test PRIVATE cxx_std_20)
target_compile_definitions(atlas_upload_test PRIVATE WIN32_LEAN_AND_MEAN NOMINMAX)
add_test(NAME atlas_upload_test COMMAND atlas_upload_test)

add_executable(overlay_renderer_test
  tests/overlay_renderer_test.cpp
  src/overlay_renderer.cpp
  src/shmem_reader.cpp
  src/atlas_upload.cpp
  src/quad_math.cpp
)
target_include_directories(overlay_renderer_test PRIVATE include src ${openxr_sdk_SOURCE_DIR}/include)
target_compile_features(overlay_renderer_test PRIVATE cxx_std_20)
target_compile_definitions(overlay_renderer_test PRIVATE WIN32_LEAN_AND_MEAN NOMINMAX)
target_link_libraries(overlay_renderer_test PRIVATE d3d11)
add_test(NAME overlay_renderer_test COMMAND overlay_renderer_test)
