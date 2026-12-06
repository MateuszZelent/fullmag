cmake_minimum_required(VERSION 3.18)

if(CMAKE_SOURCE_DIR STREQUAL CMAKE_CURRENT_SOURCE_DIR)
    project(fullmag_postprocess LANGUAGES C CXX)
    set(CMAKE_CXX_STANDARD 17)
    set(CMAKE_CXX_STANDARD_REQUIRED ON)
    option(FULLMAG_ENABLE_CUDA "Build CUDA postprocessing backend (cuFFT/cuBLAS/cuDSS)" ON)
    set(FULLMAG_NATIVE_INCLUDE_DIR "${CMAKE_CURRENT_SOURCE_DIR}/../../native/include")
    set(FULLMAG_CMAKE_MODULE_DIR "${CMAKE_CURRENT_SOURCE_DIR}/../../native/cmake")
    if(FULLMAG_ENABLE_CUDA)
        if(NOT CMAKE_CUDA_ARCHITECTURES)
            set(CMAKE_CUDA_ARCHITECTURES "80;86;89;90")
        endif()
        include(CheckLanguage)
        check_language(CUDA)
        if(CMAKE_CUDA_COMPILER)
            enable_language(CUDA)
            find_package(CUDAToolkit REQUIRED)
            set(CMAKE_CUDA_STANDARD 17)
            set(CMAKE_CUDA_STANDARD_REQUIRED ON)
        else()
            message(WARNING "CUDA requested for fullmag_postprocess but no compiler found -- disabling")
            set(FULLMAG_ENABLE_CUDA OFF)
        endif()
    endif()
else()
    set(FULLMAG_NATIVE_INCLUDE_DIR "${CMAKE_SOURCE_DIR}/include")
    set(FULLMAG_CMAKE_MODULE_DIR "${CMAKE_SOURCE_DIR}/cmake")
endif()

option(FULLMAG_POSTPROCESS_ENABLE_MKL "Enable Intel oneMKL DFTI for CPU postprocessing FFT" ON)
option(FULLMAG_POSTPROCESS_BUILD_TESTS "Build fullmag_postprocess contract tests" ON)

set(FULLMAG_POSTPROCESS_CUDSS_ROOT "" CACHE PATH "Optional CUDA cuDSS SDK root for 2D ALS sparse SPD solver")
set(FULLMAG_POSTPROCESS_CUDSS_SUPPORTED OFF)

set(POSTPROCESS_SOURCES
    cpu/postprocess_cpu.cpp
)

if(FULLMAG_ENABLE_CUDA)
    list(APPEND POSTPROCESS_SOURCES
        gpu/cuda/postprocess_cuda.cu
    )
    if(NOT FULLMAG_POSTPROCESS_CUDSS_ROOT AND DEFINED ENV{FULLMAG_CUDSS_ROOT})
        set(FULLMAG_POSTPROCESS_CUDSS_ROOT "$ENV{FULLMAG_CUDSS_ROOT}")
    endif()
    find_path(FULLMAG_POSTPROCESS_CUDSS_INCLUDE_DIR cudss.h
        HINTS "${FULLMAG_POSTPROCESS_CUDSS_ROOT}/include" /usr/include /usr/local/include)
    find_library(FULLMAG_POSTPROCESS_CUDSS_LIBRARY cudss
        HINTS "${FULLMAG_POSTPROCESS_CUDSS_ROOT}/lib" "${FULLMAG_POSTPROCESS_CUDSS_ROOT}/lib64" /usr/lib /usr/local/lib)
    if(FULLMAG_POSTPROCESS_CUDSS_INCLUDE_DIR AND FULLMAG_POSTPROCESS_CUDSS_LIBRARY)
        set(FULLMAG_POSTPROCESS_CUDSS_SUPPORTED ON)
    endif()
endif()

add_library(fullmag_postprocess SHARED ${POSTPROCESS_SOURCES})
target_compile_definitions(fullmag_postprocess PRIVATE FULLMAG_POSTPROCESS_BUILD_SHARED=1)
target_include_directories(fullmag_postprocess
    PUBLIC
        "${FULLMAG_NATIVE_INCLUDE_DIR}"
    PRIVATE
        "${CMAKE_CURRENT_SOURCE_DIR}/cpu"
        "${CMAKE_CURRENT_SOURCE_DIR}/gpu/cuda"
)

if(CMAKE_CXX_COMPILER_ID MATCHES "GNU|Clang")
    target_compile_options(fullmag_postprocess PRIVATE
        $<$<COMPILE_LANGUAGE:CXX>:-O3 -Wall -Wextra -Wpedantic>
    )
endif()

if(FULLMAG_ENABLE_CUDA)
    target_compile_definitions(fullmag_postprocess PRIVATE FULLMAG_POSTPROCESS_HAS_CUDA=1)
    if(DEFINED FULLMAG_FDM_CUDA_ARCHITECTURES AND NOT "${FULLMAG_FDM_CUDA_ARCHITECTURES}" STREQUAL "")
        set_target_properties(fullmag_postprocess PROPERTIES CUDA_ARCHITECTURES "${FULLMAG_FDM_CUDA_ARCHITECTURES}")
    endif()
    target_link_libraries(fullmag_postprocess PRIVATE
        CUDA::cudart
        CUDA::cufft
        CUDA::cublas
    )
    if(FULLMAG_POSTPROCESS_CUDSS_SUPPORTED)
        target_include_directories(fullmag_postprocess PRIVATE "${FULLMAG_POSTPROCESS_CUDSS_INCLUDE_DIR}")
        target_link_libraries(fullmag_postprocess PRIVATE "${FULLMAG_POSTPROCESS_CUDSS_LIBRARY}")
        target_compile_definitions(fullmag_postprocess PRIVATE FULLMAG_POSTPROCESS_CUDSS_ENABLED=1)
    else()
        target_compile_definitions(fullmag_postprocess PRIVATE FULLMAG_POSTPROCESS_CUDSS_ENABLED=0)
    endif()
else()
    target_compile_definitions(fullmag_postprocess PRIVATE
        FULLMAG_POSTPROCESS_HAS_CUDA=0
        FULLMAG_POSTPROCESS_CUDSS_ENABLED=0
    )
endif()

find_package(OpenMP COMPONENTS CXX QUIET)
if(OpenMP_CXX_FOUND)
    target_link_libraries(fullmag_postprocess PRIVATE OpenMP::OpenMP_CXX)
    target_compile_definitions(fullmag_postprocess PRIVATE FULLMAG_POSTPROCESS_HAS_OPENMP=1)
else()
    target_compile_definitions(fullmag_postprocess PRIVATE FULLMAG_POSTPROCESS_HAS_OPENMP=0)
endif()

set(FULLMAG_POSTPROCESS_HAS_MKL_DFTI 0)
if(FULLMAG_POSTPROCESS_ENABLE_MKL AND EXISTS "${FULLMAG_CMAKE_MODULE_DIR}/FindFullmagMkl.cmake")
    include("${FULLMAG_CMAKE_MODULE_DIR}/FindFullmagMkl.cmake")
    fullmag_find_mkl()
    if(TARGET Fullmag::MklGnuThread AND EXISTS "${FULLMAG_MKL_INCLUDE_DIR}/mkl_dfti.h")
        target_link_libraries(fullmag_postprocess PRIVATE Fullmag::MklGnuThread)
        set(FULLMAG_POSTPROCESS_HAS_MKL_DFTI 1)
    endif()
endif()
target_compile_definitions(fullmag_postprocess PRIVATE FULLMAG_POSTPROCESS_HAS_MKL_DFTI=${FULLMAG_POSTPROCESS_HAS_MKL_DFTI})

if(FULLMAG_POSTPROCESS_BUILD_TESTS)
    enable_testing()
    add_executable(fullmag_postprocess_contract_test tests/postprocess_contract_test.cpp)
    target_link_libraries(fullmag_postprocess_contract_test PRIVATE fullmag_postprocess)
    target_include_directories(fullmag_postprocess_contract_test PRIVATE "${FULLMAG_NATIVE_INCLUDE_DIR}")
    if(CMAKE_CXX_COMPILER_ID MATCHES "GNU|Clang")
        target_compile_options(fullmag_postprocess_contract_test PRIVATE -O2 -Wall -Wextra)
    endif()
    add_test(NAME fullmag_postprocess_contract_test COMMAND fullmag_postprocess_contract_test)
endif()
