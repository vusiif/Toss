# unrarun and Toss's interface to it, as one static library.
cmake_minimum_required(VERSION 3.25)
project(toss_rar LANGUAGES CXX)

set(UNRARUN_BUILD_TESTS OFF CACHE BOOL "" FORCE)
set(UNRARUN_BUILD_CLI OFF CACHE BOOL "" FORCE)
if(NOT MSVC)
    # Let the linker drop what Toss does not call.
    add_compile_options(-ffunction-sections -fdata-sections)
endif()
add_subdirectory("${TOSS_ROOT}/third_party/unrarun" unrarun)
target_sources(unrarun PRIVATE
    "${TOSS_ROOT}/src/backend/archive/libarchive/encrypted_rar/shim.cpp")
set_target_properties(unrarun PROPERTIES
    OUTPUT_NAME toss_rar
    ARCHIVE_OUTPUT_DIRECTORY "${CMAKE_BINARY_DIR}/lib"
    ARCHIVE_OUTPUT_DIRECTORY_RELEASE "${CMAKE_BINARY_DIR}/lib")
