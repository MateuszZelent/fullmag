# ── FDM Backend ──
# Builds libfullmag_fdm as a shared library.
# When CUDA is enabled: real GPU implementation.
# When CUDA is disabled: stub that returns "unavailable".

set(FDM_PUBLIC_HEADERS
    ${CMAKE_SOURCE_DIR}/include/fullmag_fdm.h
    ${CMAKE_CURRENT_SOURCE_DIR}/include/mtj_abi_v1.h
    ${CMAKE_CURRENT_SOURCE_DIR}/include/mtj_tier2_abi_v1.h
    ${CMAKE_SOURCE_DIR}/include/fullmag_cuda_wait_mode.h
)

set(FDM_SOURCES
    api/c_api.cpp
    api/error.cpp
    api/plan_ingestion_v2.cpp
    cpu/elastodynamics/staggered_operators_avx512.cpp
    cpu/elastodynamics/imex_z_thomas_avx512.cpp
    cpu/elastodynamics/cpu_hpc_workspace.cpp
    cpu/elastodynamics/v22_mechanics_cpu.cpp
    cpu/elastodynamics/piezo_cpu.cpp
    cpu/elastodynamics/mkl_pardiso_elastic_solver.cpp
    cpu/elastodynamics/mpi_halo_exchange.cpp
    cpu/elastodynamics/floquet_dispersion_1d.cpp
    core/circuit_network.cpp
    gpu/cuda/transport/layout_abi_v1.cpp
    gpu/cuda/transport/checkpoint_abi_v1.cpp
    gpu/cuda/transport/charge/checkpoint_codec.cpp
    gpu/cuda/transport/spin/checkpoint_codec.cpp
    gpu/cuda/transport/spin/memory_policy.cpp
)

if(FULLMAG_ENABLE_CUDA)
    list(APPEND FDM_SOURCES
        gpu/cuda/transport/context.cu
        gpu/cuda/transport/charge/device_solver.cu
        gpu/cuda/transport/charge/multilayer_tunnel_solver.cu
        gpu/cuda/transport/charge/cudss_solver.cpp
        gpu/cuda/transport/tier2_multilayer_solver.cu
        gpu/cuda/transport/spin/device_solver.cu
        gpu/cuda/transport/spin/sparse_solver.cu
        gpu/cuda/runtime/context.cu
        gpu/cuda/runtime/llg_checkpoint.cpp
        gpu/cuda/runtime/workspace_dependency_identity.cpp
        gpu/cuda/runtime/telemetry.cu
        gpu/cuda/runtime/device_info.cpp
        gpu/cuda/runtime/streams.cu
        gpu/cuda/runtime/adaptive_graph.cu
        gpu/cuda/runtime/multilayer_bb.cu
        gpu/cuda/runtime/single_layer_bb.cu
        gpu/cuda/runtime/reductions_fp64.cu
        kernels/supervisor_perturb.cu
        gpu/cuda/interactions/exchange_fp64.cu
        gpu/cuda/interactions/exchange_fp32.cu
        gpu/cuda/interactions/multilayer_exchange.cu
        gpu/cuda/interactions/multilayer_dmi.cu
        gpu/cuda/interactions/multilayer_anisotropy.cu
        gpu/cuda/interactions/multilayer_interlayer_exchange.cu
        gpu/cuda/interactions/multilayer_exchange_bias.cu
        gpu/cuda/interactions/multilayer_interfacial_anisotropy.cu
        gpu/cuda/interactions/multilayer_interface_stt.cu
        gpu/cuda/interactions/multilayer_oersted.cu
        gpu/cuda/interactions/multilayer_effective_field.cu
        gpu/cuda/interactions/exchange_t0_fp64.cu
        gpu/cuda/interactions/exchange_t1_fp64.cu
        gpu/cuda/interactions/demag_fp64.cu
        gpu/cuda/interactions/demag_fp32.cu
        gpu/cuda/interactions/energy_density_fp64.cu
        gpu/cuda/interactions/demag_boundary_fp64.cu
        gpu/cuda/integrators/llg_fp64.cu
        gpu/cuda/integrators/llb_heun_fp64.cu
        gpu/cuda/integrators/transport_rhs_fp64.cu
        gpu/cuda/integrators/llg_fp32.cu
        gpu/cuda/integrators/llg_dp45_fp64.cu
        gpu/cuda/integrators/llg_dp45_fp32.cu
        gpu/cuda/integrators/llg_rk4_fp64.cu
        gpu/cuda/integrators/llg_rk4_fp32.cu
        gpu/cuda/integrators/llg_rk23_fp64.cu
        gpu/cuda/integrators/llg_rk23_fp32.cu
        gpu/cuda/integrators/llg_abm3_fp64.cu
        gpu/cuda/integrators/llg_abm3_fp32.cu
        gpu/cuda/integrators/multilayer_heun.cu
        gpu/cuda/integrators/multilayer_explicit_rk.cu
        gpu/cuda/observables/mtj_observables.cu
        gpu/cuda/demag/distributed_fft.cu
        gpu/cuda/demag/multilayer_convolution.cu
        gpu/cuda/demag/newell_gpu_fp64.cu
        gpu/cuda/demag/newell_gpu_fp32.cu
        gpu/cuda/elastodynamics/workspace.cu
        gpu/cuda/elastodynamics/verlet_3p5d_fp64.cu
        gpu/cuda/elastodynamics/verlet_3p5d_fp32.cu
        gpu/cuda/elastodynamics/imex_z_thomas.cu
        gpu/cuda/elastodynamics/implicit_hht_gpu.cu
        gpu/cuda/elastodynamics/absorbers_drives_fdt.cu
        gpu/cuda/elastodynamics/elastic_cudss_solver.cu
        gpu/cuda/elastodynamics/piezo_gpu.cu
        gpu/cuda/elastodynamics/geometric_mg_and_spectral_pcg.cu
        gpu/cuda/elastodynamics/v22_mechanics_gpu.cu
        gpu/cuda/elastodynamics/floquet_dispersion_1d.cu
    )
else()
    list(APPEND FDM_SOURCES
        gpu/cpu_only/transport_abi_v1_stubs.cpp
    )
endif()

add_library(fullmag_fdm SHARED ${FDM_SOURCES})
if(WIN32)
    set_target_properties(fullmag_fdm PROPERTIES WINDOWS_EXPORT_ALL_SYMBOLS ON)
endif()

file(SHA256 "${CMAKE_CURRENT_SOURCE_DIR}/gpu/cuda/transport/context.cu" FDM_GPU_CONTEXT_SHA256)
file(SHA256 "${CMAKE_CURRENT_SOURCE_DIR}/gpu/cuda/transport/charge/device_solver.cu" FDM_GPU_CHARGE_SOLVER_SHA256)
file(SHA256 "${CMAKE_CURRENT_SOURCE_DIR}/gpu/cuda/transport/charge/device_solver.hpp" FDM_GPU_CHARGE_SOLVER_HEADER_SHA256)
file(SHA256 "${CMAKE_CURRENT_SOURCE_DIR}/gpu/cuda/transport/charge/cudss_solver.cpp" FDM_GPU_CHARGE_CUDSS_SOLVER_SHA256)
file(SHA256 "${CMAKE_CURRENT_SOURCE_DIR}/gpu/cuda/transport/charge/cudss_solver.hpp" FDM_GPU_CHARGE_CUDSS_SOLVER_HEADER_SHA256)

set(FULLMAG_CUDSS_ROOT "$ENV{FULLMAG_CUDSS_ROOT}" CACHE PATH
    "Optional private CUDA 12 cuDSS SDK root")
set(FULLMAG_FDM_CUDSS_SUPPORTED FALSE)
if(UNIX AND NOT APPLE AND FULLMAG_ENABLE_CUDA AND FULLMAG_CUDSS_ROOT)
    unset(FULLMAG_FDM_CUDSS_INCLUDE_DIR)
    unset(FULLMAG_FDM_CUDSS_INCLUDE_DIR CACHE)
    unset(FULLMAG_FDM_CUDSS_LIBRARY)
    unset(FULLMAG_FDM_CUDSS_LIBRARY CACHE)
    find_path(FULLMAG_FDM_CUDSS_INCLUDE_DIR cudss.h
        PATHS "${FULLMAG_CUDSS_ROOT}/include" NO_DEFAULT_PATH)
    find_library(FULLMAG_FDM_CUDSS_LIBRARY cudss
        PATHS "${FULLMAG_CUDSS_ROOT}/lib" NO_DEFAULT_PATH)
    if(FULLMAG_FDM_CUDSS_INCLUDE_DIR AND FULLMAG_FDM_CUDSS_LIBRARY)
        set(FULLMAG_FDM_CUDSS_SUPPORTED TRUE)
    endif()
endif()
file(SHA256 "${CMAKE_CURRENT_SOURCE_DIR}/gpu/cuda/transport/spin/device_solver.cu" FDM_GPU_SPIN_SOLVER_SHA256)
file(SHA256 "${CMAKE_CURRENT_SOURCE_DIR}/gpu/cuda/transport/spin/device_solver.hpp" FDM_GPU_SPIN_SOLVER_HEADER_SHA256)
file(SHA256 "${CMAKE_CURRENT_SOURCE_DIR}/gpu/cuda/transport/spin/sparse_solver.cu" FDM_GPU_SPIN_SPARSE_SOLVER_SHA256)
file(SHA256 "${CMAKE_CURRENT_SOURCE_DIR}/gpu/cuda/transport/spin/sparse_solver.hpp" FDM_GPU_SPIN_SPARSE_SOLVER_HEADER_SHA256)
file(SHA256 "${CMAKE_CURRENT_SOURCE_DIR}/gpu/cuda/transport/spin/memory_policy.cpp" FDM_GPU_SPIN_MEMORY_POLICY_SHA256)
file(SHA256 "${CMAKE_CURRENT_SOURCE_DIR}/gpu/cuda/transport/spin/memory_policy.hpp" FDM_GPU_SPIN_MEMORY_POLICY_HEADER_SHA256)
file(SHA256 "${CMAKE_CURRENT_SOURCE_DIR}/gpu/cuda/transport/charge/checkpoint_codec.cpp" FDM_GPU_CHARGE_CHECKPOINT_SHA256)
file(SHA256 "${CMAKE_CURRENT_SOURCE_DIR}/gpu/cuda/transport/charge/checkpoint_codec.hpp" FDM_GPU_CHARGE_CHECKPOINT_HEADER_SHA256)
file(SHA256 "${CMAKE_CURRENT_SOURCE_DIR}/gpu/cuda/transport/spin/checkpoint_codec.cpp" FDM_GPU_SPIN_CHECKPOINT_SHA256)
file(SHA256 "${CMAKE_CURRENT_SOURCE_DIR}/gpu/cuda/transport/spin/checkpoint_codec.hpp" FDM_GPU_SPIN_CHECKPOINT_HEADER_SHA256)
file(SHA256 "${CMAKE_CURRENT_SOURCE_DIR}/gpu/cuda/transport/layout_abi_v1.cpp" FDM_GPU_LAYOUT_SHA256)
file(SHA256 "${CMAKE_CURRENT_SOURCE_DIR}/gpu/cuda/transport/checkpoint_abi_v1.cpp" FDM_GPU_CHECKPOINT_SHA256)
file(SHA256 "${CMAKE_CURRENT_SOURCE_DIR}/include/fullmag/fdm/transport/gpu_abi_v1.h" FDM_GPU_HEADER_SHA256)
# DEV builds may narrow the CUDA targets to the local GPU.  An empty value keeps
# the portable target list and the historical build identity unchanged.
set(FULLMAG_FDM_CUDA_ARCHITECTURES "" CACHE STRING
    "Optional CUDA targets for fullmag_fdm; empty keeps the portable list")
if(FULLMAG_FDM_CUDA_ARCHITECTURES STREQUAL "")
    set(fullmag_fdm_cuda_architectures "80;86;89;90")
    set(fullmag_fdm_identity_architectures "${CMAKE_CUDA_ARCHITECTURES}")
else()
    set(fullmag_fdm_cuda_architectures "${FULLMAG_FDM_CUDA_ARCHITECTURES}")
    set(fullmag_fdm_identity_architectures "${FULLMAG_FDM_CUDA_ARCHITECTURES}")
endif()
set(FDM_GPU_BUILD_FLAGS_IDENTITY
    "cxx=${CMAKE_CXX_COMPILER_ID}-${CMAKE_CXX_COMPILER_VERSION};cuda=${CMAKE_CUDA_COMPILER_ID}-${CMAKE_CUDA_COMPILER_VERSION};cxx_flags=${CMAKE_CXX_FLAGS};cuda_flags=${CMAKE_CUDA_FLAGS};arch=${fullmag_fdm_identity_architectures}"
)
string(REPLACE ";" "," FDM_GPU_BUILD_FLAGS_IDENTITY "${FDM_GPU_BUILD_FLAGS_IDENTITY}")
string(SHA256 FDM_GPU_TRANSPORT_BUILD_DIGEST
    "${FDM_GPU_CONTEXT_SHA256};${FDM_GPU_CHARGE_SOLVER_SHA256};${FDM_GPU_CHARGE_SOLVER_HEADER_SHA256};${FDM_GPU_SPIN_SOLVER_SHA256};${FDM_GPU_SPIN_SOLVER_HEADER_SHA256};${FDM_GPU_SPIN_SPARSE_SOLVER_SHA256};${FDM_GPU_SPIN_SPARSE_SOLVER_HEADER_SHA256};${FDM_GPU_SPIN_MEMORY_POLICY_SHA256};${FDM_GPU_SPIN_MEMORY_POLICY_HEADER_SHA256};${FDM_GPU_CHARGE_CHECKPOINT_SHA256};${FDM_GPU_CHARGE_CHECKPOINT_HEADER_SHA256};${FDM_GPU_SPIN_CHECKPOINT_SHA256};${FDM_GPU_SPIN_CHECKPOINT_HEADER_SHA256};${FDM_GPU_LAYOUT_SHA256};${FDM_GPU_CHECKPOINT_SHA256};${FDM_GPU_HEADER_SHA256};${FDM_GPU_BUILD_FLAGS_IDENTITY};${FDM_GPU_CHARGE_CUDSS_SOLVER_SHA256};${FDM_GPU_CHARGE_CUDSS_SOLVER_HEADER_SHA256};cudss=${FULLMAG_FDM_CUDSS_SUPPORTED}"
)
# Only context.cu consumes the transport build identity. Applying this value
# to the entire target recompiles every CUDA unit whenever its digest changes.
set_property(SOURCE gpu/cuda/transport/context.cu APPEND PROPERTY COMPILE_DEFINITIONS
    FULLMAG_FDM_GPU_TRANSPORT_BUILD_DIGEST_HEX="${FDM_GPU_TRANSPORT_BUILD_DIGEST}"
)

add_library(fullmag_fdm_cpu_transport_abi OBJECT
    api/cpu_transport_v1.cpp
    api/cpu_oersted_fft_v1.cpp
)
set_target_properties(fullmag_fdm_cpu_transport_abi PROPERTIES
    POSITION_INDEPENDENT_CODE ON
)
target_include_directories(fullmag_fdm_cpu_transport_abi PRIVATE
    ${CMAKE_SOURCE_DIR}/include
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
if(CMAKE_CXX_COMPILER_ID MATCHES "GNU|Clang")
    target_compile_options(fullmag_fdm_cpu_transport_abi PRIVATE
        -Wall -Wextra -Wpedantic -Werror
    )
endif()
target_sources(fullmag_fdm PRIVATE
    $<TARGET_OBJECTS:fullmag_fdm_cpu_transport_abi>
)

add_library(fullmag_fdm_cpu_transport STATIC
    cpu/transport/charge_transport_v1.cpp
    cpu/transport/spin_transport_gmres_v1.cpp
    cpu/transport/spin_transport_validation_v1.cpp
    cpu/transport/spin_transport_v1.cpp
)
set_target_properties(fullmag_fdm_cpu_transport PROPERTIES
    POSITION_INDEPENDENT_CODE ON
)
target_include_directories(fullmag_fdm_cpu_transport
    PUBLIC
        ${CMAKE_CURRENT_SOURCE_DIR}/include
)
if(CMAKE_CXX_COMPILER_ID MATCHES "GNU|Clang")
    target_compile_options(fullmag_fdm_cpu_transport PRIVATE -Wall -Wextra -Wpedantic -Werror)
endif()

add_library(fullmag_fdm_cpu_oersted STATIC
    cpu/interactions/oersted/digest_v1.cpp
    cpu/interactions/oersted/cell_integrated_kernel_v1.cpp
    cpu/interactions/oersted/fft_plan_v1.cpp
    cpu/interactions/oersted/differential_diagnostics_v1.cpp
    cpu/interactions/oersted/fft_open_v1.cpp
)
set_target_properties(fullmag_fdm_cpu_oersted PROPERTIES
    POSITION_INDEPENDENT_CODE ON
)
target_include_directories(fullmag_fdm_cpu_oersted
    PUBLIC
        ${CMAKE_CURRENT_SOURCE_DIR}/include
    PRIVATE
        ${CMAKE_CURRENT_SOURCE_DIR}/cpu/interactions/oersted
)
if(CMAKE_CXX_COMPILER_ID MATCHES "GNU|Clang")
    target_compile_options(fullmag_fdm_cpu_oersted PRIVATE
        -Wall -Wextra -Wpedantic -Werror
    )
endif()

target_include_directories(fullmag_fdm
    PUBLIC
        ${CMAKE_SOURCE_DIR}/include
        ${CMAKE_CURRENT_SOURCE_DIR}/include
    PRIVATE
        ${CMAKE_CURRENT_SOURCE_DIR}/core
        ${CMAKE_CURRENT_SOURCE_DIR}/gpu/cuda/transport/charge
        ${CMAKE_CURRENT_SOURCE_DIR}/gpu/cuda/observables
)

option(FULLMAG_FDM_ENABLE_MKL
    "Enable Intel oneMKL PARDISO, Sparse BLAS and DFTI (GNU OpenMP threading) in FDM" ON)
option(FULLMAG_FDM_ENABLE_MPI
    "Enable OpenMPI distributed halo exchange in FDM" ON)

# Per-TU SIMD dispatch flags: *_avx512.cpp units compile with AVX-512F/VL/BW + FMA
# while runtime CPUID dispatch falls back cleanly to AVX2 (*_avx2.cpp) or scalar.
function(fullmag_fdm_configure_simd_sources)
    if(NOT CMAKE_SYSTEM_PROCESSOR MATCHES "^(x86_64|AMD64|amd64)$")
        return()
    endif()
    foreach(_src IN LISTS ARGN)
        if(_src MATCHES "_avx512\\.cpp$")
            if(CMAKE_CXX_COMPILER_ID MATCHES "GNU|Clang")
                set_source_files_properties("${_src}" PROPERTIES
                    COMPILE_OPTIONS "-mavx512f;-mavx512dq;-mavx512vl;-mavx512bw;-mfma"
                    COMPILE_DEFINITIONS "FULLMAG_FDM_SIMD_AVX512=1;FULLMAG_FDM_SIMD_CPUID_AVX2_FALLBACK=1"
                )
            elseif(MSVC)
                set_source_files_properties("${_src}" PROPERTIES
                    COMPILE_OPTIONS "/arch:AVX512"
                    COMPILE_DEFINITIONS "FULLMAG_FDM_SIMD_AVX512=1;FULLMAG_FDM_SIMD_CPUID_AVX2_FALLBACK=1"
                )
            endif()
        elseif(_src MATCHES "_avx2\\.cpp$")
            if(CMAKE_CXX_COMPILER_ID MATCHES "GNU|Clang")
                set_source_files_properties("${_src}" PROPERTIES
                    COMPILE_OPTIONS "-mavx2;-mfma"
                    COMPILE_DEFINITIONS "FULLMAG_FDM_SIMD_AVX2=1"
                )
            elseif(MSVC)
                set_source_files_properties("${_src}" PROPERTIES
                    COMPILE_OPTIONS "/arch:AVX2"
                    COMPILE_DEFINITIONS "FULLMAG_FDM_SIMD_AVX2=1"
                )
            endif()
        endif()
    endforeach()
endfunction()
fullmag_fdm_configure_simd_sources(${FDM_SOURCES})
if(CMAKE_CXX_COMPILER_ID MATCHES "GNU|Clang")
    set_property(SOURCE
        cpu/elastodynamics/staggered_operators_avx512.cpp
        cpu/elastodynamics/imex_z_thomas_avx512.cpp
        cpu/elastodynamics/cpu_hpc_workspace.cpp
        cpu/elastodynamics/v22_mechanics_cpu.cpp
        cpu/elastodynamics/piezo_cpu.cpp
        cpu/elastodynamics/mkl_pardiso_elastic_solver.cpp
        cpu/elastodynamics/mpi_halo_exchange.cpp
        cpu/elastodynamics/floquet_dispersion_1d.cpp
        APPEND PROPERTY COMPILE_OPTIONS -Wall -Wextra -Wpedantic -Werror
    )
endif()

if(FULLMAG_ENABLE_CUDA)
    target_compile_definitions(fullmag_fdm PRIVATE FULLMAG_HAS_CUDA=1)

    # Stream large FFT spectra through the platform SHA-256 provider when available.
    find_package(OpenSSL QUIET COMPONENTS Crypto)
    if(TARGET OpenSSL::Crypto)
        target_link_libraries(fullmag_fdm PRIVATE OpenSSL::Crypto)
        target_compile_definitions(fullmag_fdm PRIVATE FULLMAG_FDM_OPENSSL_SHA256=1)
    endif()

    # CUDA 13's CCCL requires the conforming MSVC preprocessor.  NVCC passes
    # host compiler options separately, so spell out both language paths.
    if(MSVC)
        target_compile_options(fullmag_fdm PRIVATE
            $<$<COMPILE_LANGUAGE:CXX>:/Zc:preprocessor>
            $<$<COMPILE_LANGUAGE:CUDA>:-Xcompiler=/Zc:preprocessor>
        )
    endif()

    # Architecture targets: Ampere, Ada Lovelace, Hopper (resolved above).
    set_target_properties(fullmag_fdm PROPERTIES
        CUDA_ARCHITECTURES "${fullmag_fdm_cuda_architectures}"
    )

    target_link_libraries(fullmag_fdm PRIVATE
        CUDA::cudart
        CUDA::cufft
        CUDA::cublas
        CUDA::cusparse
        CUDA::cusolver
    )
    if(FULLMAG_FDM_CUDSS_SUPPORTED)
        target_include_directories(fullmag_fdm PRIVATE "${FULLMAG_FDM_CUDSS_INCLUDE_DIR}")
        target_link_libraries(fullmag_fdm PRIVATE "${FULLMAG_FDM_CUDSS_LIBRARY}")
        target_compile_definitions(fullmag_fdm PRIVATE FULLMAG_FDM_CUDSS_ENABLED=1)
    else()
        target_compile_definitions(fullmag_fdm PRIVATE FULLMAG_FDM_CUDSS_ENABLED=0)
    endif()
else()
    target_compile_definitions(fullmag_fdm PRIVATE FULLMAG_HAS_CUDA=0)
endif()

if(UNIX AND NOT APPLE)
    find_package(OpenMP REQUIRED COMPONENTS CXX)
else()
    find_package(OpenMP COMPONENTS CXX QUIET)
endif()
if(OpenMP_CXX_FOUND)
    target_link_libraries(fullmag_fdm PRIVATE OpenMP::OpenMP_CXX)
    target_compile_definitions(fullmag_fdm PRIVATE FULLMAG_FDM_HAS_OPENMP=1)
else()
    target_compile_definitions(fullmag_fdm PRIVATE FULLMAG_FDM_HAS_OPENMP=0)
endif()

if(FULLMAG_FDM_ENABLE_MKL)
    include("${CMAKE_SOURCE_DIR}/cmake/FindFullmagMkl.cmake")
    fullmag_find_mkl()
    if(TARGET Fullmag::MklGnuThread)
        target_link_libraries(fullmag_fdm PRIVATE Fullmag::MklGnuThread)
        target_compile_definitions(fullmag_fdm PRIVATE
            FULLMAG_WITH_MKL=1
            FULLMAG_FDM_ENABLE_MKL=1
        )
    else()
        target_compile_definitions(fullmag_fdm PRIVATE
            FULLMAG_WITH_MKL=0
            FULLMAG_FDM_ENABLE_MKL=0
        )
    endif()
else()
    target_compile_definitions(fullmag_fdm PRIVATE
        FULLMAG_WITH_MKL=0
        FULLMAG_FDM_ENABLE_MKL=0
    )
endif()

if(FULLMAG_FDM_ENABLE_MPI)
    find_package(MPI COMPONENTS CXX QUIET)
    if(MPI_CXX_FOUND)
        target_link_libraries(fullmag_fdm PRIVATE MPI::MPI_CXX)
        target_sources(fullmag_fdm PRIVATE
            cpu/distributed/grid.cpp
            cpu/distributed/halo.cpp
            cpu/distributed/exchange.cpp
        )
        target_compile_definitions(fullmag_fdm PRIVATE FULLMAG_FDM_HAS_MPI=1)
    else()
        target_compile_definitions(fullmag_fdm PRIVATE FULLMAG_FDM_HAS_MPI=0)
    endif()
else()
    target_compile_definitions(fullmag_fdm PRIVATE FULLMAG_FDM_HAS_MPI=0)
endif()

target_link_libraries(fullmag_fdm PRIVATE
    fullmag_fdm_cpu_transport
    fullmag_fdm_cpu_oersted
)

set_target_properties(fullmag_fdm PROPERTIES
    VERSION 0.1.0
    SOVERSION 0
    PUBLIC_HEADER "${FDM_PUBLIC_HEADERS}"
)

# ── Tests ──
enable_testing()

if(FULLMAG_FDM_ENABLE_MPI AND MPI_CXX_FOUND)
    add_executable(fdm_mpi_exchange_contract
        tests/mpi_exchange.cpp
        cpu/distributed/grid.cpp
        cpu/distributed/halo.cpp
        cpu/distributed/exchange.cpp
    )
    target_compile_features(fdm_mpi_exchange_contract PRIVATE cxx_std_17)
    target_include_directories(fdm_mpi_exchange_contract PRIVATE
        ${CMAKE_SOURCE_DIR}/include
    )
    target_link_libraries(fdm_mpi_exchange_contract PRIVATE MPI::MPI_CXX)
    if(CMAKE_CXX_COMPILER_ID MATCHES "GNU|Clang")
        target_compile_options(fdm_mpi_exchange_contract PRIVATE -Wall -Wextra -Wpedantic -Werror)
    endif()
    find_package(Threads REQUIRED)
    add_executable(fdm_mpi_elastic_halo_reject tests/mpi_elastic_halo_reject.cpp)
    target_compile_features(fdm_mpi_elastic_halo_reject PRIVATE cxx_std_17)
    target_link_libraries(fdm_mpi_elastic_halo_reject PRIVATE fullmag_fdm MPI::MPI_CXX Threads::Threads)
    if(MPIEXEC_EXECUTABLE)
        foreach(mode IN ITEMS uneven_halo_collective_reject wrong_thread_reject)
            add_test(NAME fdm_mpi_${mode}
                COMMAND ${MPIEXEC_EXECUTABLE} ${MPIEXEC_NUMPROC_FLAG} 2
                    ${MPIEXEC_PREFLAGS} $<TARGET_FILE:fdm_mpi_elastic_halo_reject> ${MPIEXEC_POSTFLAGS} ${mode})
            set_tests_properties(fdm_mpi_${mode} PROPERTIES PROCESSORS 2 TIMEOUT 60)
        endforeach()
        foreach(ranks RANGE 1 4)
            if(ranks EQUAL 2)
                set(test_name fdm_mpi_exchange_contract)
            else()
                set(test_name fdm_mpi_exchange_${ranks})
            endif()
            add_test(NAME ${test_name}
                COMMAND ${MPIEXEC_EXECUTABLE} ${MPIEXEC_NUMPROC_FLAG} ${ranks}
                    ${MPIEXEC_PREFLAGS} $<TARGET_FILE:fdm_mpi_exchange_contract> ${MPIEXEC_POSTFLAGS} ${ranks})
            set_tests_properties(${test_name} PROPERTIES PROCESSORS ${ranks} TIMEOUT 60)
        endforeach()
    endif()
endif()

add_executable(fdm_gpu_m1_spin_memory_policy_contract
    tests/gpu_m1_spin_memory_policy_contract.cpp
    gpu/cuda/transport/spin/memory_policy.cpp
)
target_include_directories(fdm_gpu_m1_spin_memory_policy_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
)
if(CMAKE_CXX_COMPILER_ID MATCHES "GNU|Clang")
    target_compile_options(fdm_gpu_m1_spin_memory_policy_contract PRIVATE
        -Wall -Wextra -Wpedantic -Werror
    )
endif()
add_test(NAME fdm_gpu_m1_spin_memory_policy_contract
         COMMAND fdm_gpu_m1_spin_memory_policy_contract)

add_executable(source_layout_contract tests/source_layout_contract.cpp)
add_test(NAME fdm_source_layout_contract COMMAND source_layout_contract)

add_executable(fdm_aligned_buffer_contract tests/aligned_padded_buffer_contract.cpp)
target_include_directories(fdm_aligned_buffer_contract PRIVATE
    ${CMAKE_SOURCE_DIR}/include
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fdm_aligned_buffer_contract COMMAND fdm_aligned_buffer_contract)

add_executable(magnetic_overlap_quadrature tests/magnetic_overlap_quadrature.cpp)
target_include_directories(magnetic_overlap_quadrature PRIVATE
    ${CMAKE_SOURCE_DIR}/include
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fdm_magnetic_overlap_quadrature COMMAND magnetic_overlap_quadrature)
if(FULLMAG_ENABLE_CUDA)
    add_executable(magnetic_overlap_quadrature_cuda tests/magnetic_overlap_quadrature.cu)
    target_include_directories(magnetic_overlap_quadrature_cuda PRIVATE
        ${CMAKE_SOURCE_DIR}/include
        ${CMAKE_CURRENT_SOURCE_DIR}/include
    )
    target_compile_definitions(magnetic_overlap_quadrature_cuda PRIVATE FULLMAG_HAS_CUDA=1)
    target_link_libraries(magnetic_overlap_quadrature_cuda PRIVATE CUDA::cudart)
    add_test(NAME fdm_magnetic_overlap_quadrature_cuda COMMAND magnetic_overlap_quadrature_cuda)
    set_tests_properties(fdm_magnetic_overlap_quadrature_cuda PROPERTIES SKIP_RETURN_CODE 77)
endif()

add_executable(multilayer_abi_v2_contract tests/multilayer_abi_v2_contract.cpp)
target_include_directories(multilayer_abi_v2_contract PRIVATE
    ${CMAKE_SOURCE_DIR}/include
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fdm_multilayer_abi_v2_contract COMMAND multilayer_abi_v2_contract)

find_package(Threads REQUIRED)
add_executable(cuda_wait_mode_policy_contract tests/cuda_wait_mode_policy_contract.cpp)
target_include_directories(cuda_wait_mode_policy_contract PRIVATE
    ${CMAKE_SOURCE_DIR}/include
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
target_compile_features(cuda_wait_mode_policy_contract PRIVATE cxx_std_17)
target_link_libraries(cuda_wait_mode_policy_contract PRIVATE Threads::Threads)
target_compile_options(cuda_wait_mode_policy_contract PRIVATE
    $<$<CXX_COMPILER_ID:GNU,Clang>:-Wall -Wextra -Wpedantic -Werror>
)
add_test(NAME fdm_cuda_wait_mode_policy_contract COMMAND cuda_wait_mode_policy_contract)

add_executable(mtj_multilayer_abi_v1_contract tests/mtj_multilayer_abi_v1_contract.cpp)
target_include_directories(mtj_multilayer_abi_v1_contract PRIVATE
    ${CMAKE_SOURCE_DIR}/include
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
target_link_libraries(mtj_multilayer_abi_v1_contract PRIVATE fullmag_fdm)
target_compile_definitions(mtj_multilayer_abi_v1_contract PRIVATE
    FULLMAG_FDM_TEST_CUDA_BUILD=$<BOOL:${FULLMAG_ENABLE_CUDA}>
)
add_test(NAME mtj_multilayer_abi_v1_contract COMMAND mtj_multilayer_abi_v1_contract)

add_executable(mtj_m12_abi_v1_contract
    tests/mtj_m12_abi_v1_contract.cpp
    core/circuit_network.cpp
)
target_include_directories(mtj_m12_abi_v1_contract PRIVATE
    ${CMAKE_SOURCE_DIR}/include
    ${CMAKE_CURRENT_SOURCE_DIR}/include
    ${CMAKE_CURRENT_SOURCE_DIR}/core
)
target_link_libraries(mtj_m12_abi_v1_contract PRIVATE fullmag_fdm)
set_target_properties(mtj_m12_abi_v1_contract PROPERTIES
    BUILD_RPATH "$<TARGET_FILE_DIR:fullmag_fdm>"
)
target_compile_definitions(mtj_m12_abi_v1_contract PRIVATE
    FULLMAG_FDM_TEST_CUDA_BUILD=$<BOOL:${FULLMAG_ENABLE_CUDA}>
)
if(CMAKE_CXX_COMPILER_ID MATCHES "GNU|Clang")
    target_compile_options(mtj_m12_abi_v1_contract PRIVATE
        -Wall -Wextra -Wpedantic -Werror
    )
endif()
add_test(NAME mtj_m12_abi_v1_contract COMMAND mtj_m12_abi_v1_contract)
set_tests_properties(mtj_m12_abi_v1_contract PROPERTIES
    ENVIRONMENT "LD_LIBRARY_PATH=$<TARGET_FILE_DIR:fullmag_fdm>"
)

if(FULLMAG_ENABLE_CUDA)
    add_executable(mtj_m12_cuda_runtime_contract
        tests/mtj_m12_cuda_runtime_contract.cpp
    )
    target_include_directories(mtj_m12_cuda_runtime_contract PRIVATE
        ${CMAKE_SOURCE_DIR}/include
        ${CMAKE_CURRENT_SOURCE_DIR}/include
        ${CMAKE_CURRENT_SOURCE_DIR}/core
    )
    target_link_libraries(mtj_m12_cuda_runtime_contract PRIVATE
        fullmag_fdm
        CUDA::cudart
    )
    set_target_properties(mtj_m12_cuda_runtime_contract PROPERTIES
        BUILD_RPATH "$<TARGET_FILE_DIR:fullmag_fdm>"
    )
    if(CMAKE_CXX_COMPILER_ID MATCHES "GNU|Clang")
        target_compile_options(mtj_m12_cuda_runtime_contract PRIVATE
            -Wall -Wextra -Wpedantic -Werror
        )
    endif()
    add_test(NAME mtj_m12_cuda_runtime_contract COMMAND mtj_m12_cuda_runtime_contract)
    set_tests_properties(mtj_m12_cuda_runtime_contract PROPERTIES
        ENVIRONMENT "LD_LIBRARY_PATH=$<TARGET_FILE_DIR:fullmag_fdm>"
    )

    add_executable(mtj_m3_1d_tier2_cuda_contract
        tests/mtj_m3_1d_tier2_cuda_contract.cpp
    )
    target_include_directories(mtj_m3_1d_tier2_cuda_contract PRIVATE
        ${CMAKE_SOURCE_DIR}/include
        ${CMAKE_CURRENT_SOURCE_DIR}/include
    )
    target_link_libraries(mtj_m3_1d_tier2_cuda_contract PRIVATE
        fullmag_fdm
        CUDA::cudart
    )
    set_target_properties(mtj_m3_1d_tier2_cuda_contract PROPERTIES
        BUILD_RPATH "$<TARGET_FILE_DIR:fullmag_fdm>"
    )
    if(CMAKE_CXX_COMPILER_ID MATCHES "GNU|Clang")
        target_compile_options(mtj_m3_1d_tier2_cuda_contract PRIVATE
            -Wall -Wextra -Wpedantic -Werror
        )
    endif()
    add_test(NAME mtj_m3_1d_tier2_cuda_contract COMMAND mtj_m3_1d_tier2_cuda_contract)
    set_tests_properties(mtj_m3_1d_tier2_cuda_contract PROPERTIES
        ENVIRONMENT "LD_LIBRARY_PATH=$<TARGET_FILE_DIR:fullmag_fdm>"
    )

    add_executable(mtj_m3_2b_spatial_material_cuda_runtime
        tests/mtj_m3_2b_spatial_material_cuda_runtime.cpp
    )
    target_include_directories(mtj_m3_2b_spatial_material_cuda_runtime PRIVATE
        ${CMAKE_SOURCE_DIR}/include
        ${CMAKE_CURRENT_SOURCE_DIR}/include
    )
    target_link_libraries(mtj_m3_2b_spatial_material_cuda_runtime PRIVATE
        fullmag_fdm
        CUDA::cudart
    )
    set_target_properties(mtj_m3_2b_spatial_material_cuda_runtime PROPERTIES
        BUILD_RPATH "$<TARGET_FILE_DIR:fullmag_fdm>"
    )
    if(CMAKE_CXX_COMPILER_ID MATCHES "GNU|Clang")
        target_compile_options(mtj_m3_2b_spatial_material_cuda_runtime PRIVATE
            -Wall -Wextra -Wpedantic -Werror
        )
    endif()
    add_test(NAME fdm_mtj_m3_2b_spatial_material_cuda_runtime
             COMMAND mtj_m3_2b_spatial_material_cuda_runtime)
    set_tests_properties(fdm_mtj_m3_2b_spatial_material_cuda_runtime PROPERTIES
        ENVIRONMENT "LD_LIBRARY_PATH=$<TARGET_FILE_DIR:fullmag_fdm>"
    )

    add_executable(curvilinear_dmi_cuda_runtime
        tests/curvilinear_dmi_cuda_runtime.cpp
    )
    target_include_directories(curvilinear_dmi_cuda_runtime PRIVATE
        ${CMAKE_SOURCE_DIR}/include
        ${CMAKE_CURRENT_SOURCE_DIR}/include
    )
    target_link_libraries(curvilinear_dmi_cuda_runtime PRIVATE
        fullmag_fdm
        CUDA::cudart
    )
    set_target_properties(curvilinear_dmi_cuda_runtime PROPERTIES
        BUILD_RPATH "$<TARGET_FILE_DIR:fullmag_fdm>"
    )
    if(CMAKE_CXX_COMPILER_ID MATCHES "GNU|Clang")
        target_compile_options(curvilinear_dmi_cuda_runtime PRIVATE
            -Wall -Wextra -Wpedantic -Werror
        )
    endif()
    add_test(NAME fdm_curvilinear_dmi_cuda_runtime
             COMMAND curvilinear_dmi_cuda_runtime)
    set_tests_properties(fdm_curvilinear_dmi_cuda_runtime PROPERTIES
        ENVIRONMENT "LD_LIBRARY_PATH=$<TARGET_FILE_DIR:fullmag_fdm>"
    )

    add_executable(vdw_llb_cuda_runtime
        tests/vdw_llb_cuda_runtime.cpp
    )
    target_include_directories(vdw_llb_cuda_runtime PRIVATE
        ${CMAKE_SOURCE_DIR}/include
        ${CMAKE_CURRENT_SOURCE_DIR}/include
    )
    target_link_libraries(vdw_llb_cuda_runtime PRIVATE
        fullmag_fdm
        CUDA::cudart
    )
    set_target_properties(vdw_llb_cuda_runtime PROPERTIES
        BUILD_RPATH "$<TARGET_FILE_DIR:fullmag_fdm>"
    )
    if(CMAKE_CXX_COMPILER_ID MATCHES "GNU|Clang")
        target_compile_options(vdw_llb_cuda_runtime PRIVATE
            -Wall -Wextra -Wpedantic -Werror
        )
    endif()
    add_test(NAME fdm_vdw_llb_cuda_runtime
             COMMAND vdw_llb_cuda_runtime)
    set_tests_properties(fdm_vdw_llb_cuda_runtime PROPERTIES
        ENVIRONMENT "LD_LIBRARY_PATH=$<TARGET_FILE_DIR:fullmag_fdm>"
    )

    add_executable(mtj_m3_3b_multilayer_thermal_cuda_contract
        tests/mtj_m3_3b_multilayer_thermal_cuda_contract.cpp
    )
    target_include_directories(mtj_m3_3b_multilayer_thermal_cuda_contract PRIVATE
        ${CMAKE_SOURCE_DIR}/include
        ${CMAKE_CURRENT_SOURCE_DIR}/include
    )
    target_link_libraries(mtj_m3_3b_multilayer_thermal_cuda_contract PRIVATE
        fullmag_fdm
        CUDA::cudart
    )
    set_target_properties(mtj_m3_3b_multilayer_thermal_cuda_contract PROPERTIES
        BUILD_RPATH "$<TARGET_FILE_DIR:fullmag_fdm>"
    )
    if(CMAKE_CXX_COMPILER_ID MATCHES "GNU|Clang")
        target_compile_options(mtj_m3_3b_multilayer_thermal_cuda_contract PRIVATE
            -Wall -Wextra -Wpedantic -Werror
        )
    endif()
    add_test(NAME fdm_mtj_m3_3b_multilayer_thermal_cuda_contract
             COMMAND mtj_m3_3b_multilayer_thermal_cuda_contract)
    set_tests_properties(fdm_mtj_m3_3b_multilayer_thermal_cuda_contract PROPERTIES
        ENVIRONMENT "LD_LIBRARY_PATH=$<TARGET_FILE_DIR:fullmag_fdm>"
    )

    add_executable(supervisor_cuda_runtime
        tests/supervisor_cuda_runtime.cpp
    )
    target_include_directories(supervisor_cuda_runtime PRIVATE
        ${CMAKE_SOURCE_DIR}/include
        ${CMAKE_CURRENT_SOURCE_DIR}/include
    )
    target_link_libraries(supervisor_cuda_runtime PRIVATE
        fullmag_fdm
        CUDA::cudart
    )
    set_target_properties(supervisor_cuda_runtime PROPERTIES
        BUILD_RPATH "$<TARGET_FILE_DIR:fullmag_fdm>"
    )
    if(CMAKE_CXX_COMPILER_ID MATCHES "GNU|Clang")
        target_compile_options(supervisor_cuda_runtime PRIVATE
            -Wall -Wextra -Wpedantic -Werror
        )
    endif()
    add_test(NAME fdm_supervisor_cuda_runtime
             COMMAND supervisor_cuda_runtime)
    set_tests_properties(fdm_supervisor_cuda_runtime PROPERTIES
        ENVIRONMENT "LD_LIBRARY_PATH=$<TARGET_FILE_DIR:fullmag_fdm>"
    )
endif()

add_executable(mtj_m3_2b_spatial_material_abi_contract
    tests/mtj_m3_2b_spatial_material_abi_contract.cpp
)
target_include_directories(mtj_m3_2b_spatial_material_abi_contract PRIVATE
    ${CMAKE_SOURCE_DIR}/include
)
target_link_libraries(mtj_m3_2b_spatial_material_abi_contract PRIVATE fullmag_fdm)
set_target_properties(mtj_m3_2b_spatial_material_abi_contract PROPERTIES
    BUILD_RPATH "$<TARGET_FILE_DIR:fullmag_fdm>"
)
target_compile_definitions(mtj_m3_2b_spatial_material_abi_contract PRIVATE
    FULLMAG_FDM_TEST_CUDA_BUILD=$<BOOL:${FULLMAG_ENABLE_CUDA}>
)
if(CMAKE_CXX_COMPILER_ID MATCHES "GNU|Clang")
    target_compile_options(mtj_m3_2b_spatial_material_abi_contract PRIVATE
        -Wall -Wextra -Wpedantic -Werror
    )
endif()
add_test(NAME fdm_mtj_m3_2b_spatial_material_abi_contract
         COMMAND mtj_m3_2b_spatial_material_abi_contract)
set_tests_properties(fdm_mtj_m3_2b_spatial_material_abi_contract PROPERTIES
    ENVIRONMENT "LD_LIBRARY_PATH=$<TARGET_FILE_DIR:fullmag_fdm>"
)

add_executable(frozen_spins_abi_contract tests/frozen_spins_abi_contract.cpp)
target_include_directories(frozen_spins_abi_contract PRIVATE
    ${CMAKE_SOURCE_DIR}/include
)
target_link_libraries(frozen_spins_abi_contract PRIVATE fullmag_fdm)
target_compile_definitions(frozen_spins_abi_contract PRIVATE
    FULLMAG_FDM_TEST_CUDA_BUILD=$<BOOL:${FULLMAG_ENABLE_CUDA}>
)
add_test(NAME fdm_frozen_spins_abi_contract COMMAND frozen_spins_abi_contract)

if(FULLMAG_ENABLE_CUDA)
    add_executable(fdm_frozen_spins_cuda_runtime_contract tests/frozen_spins_cuda_runtime.cpp)
    target_include_directories(fdm_frozen_spins_cuda_runtime_contract PRIVATE
        ${CMAKE_SOURCE_DIR}/include
    )
    target_compile_definitions(fdm_frozen_spins_cuda_runtime_contract PRIVATE
        FULLMAG_HAS_CUDA=1
    )
    target_link_libraries(fdm_frozen_spins_cuda_runtime_contract PRIVATE
        fullmag_fdm
        CUDA::cudart
    )
    add_test(NAME fdm_frozen_spins_cuda_runtime_contract COMMAND fdm_frozen_spins_cuda_runtime_contract)
endif()

add_executable(region_owned_abi_contract tests/region_owned_abi_contract.cpp)
add_test(NAME fdm_region_owned_abi_contract COMMAND region_owned_abi_contract)

add_executable(fdm_plan_desc_sentinel_contract tests/plan_desc_sentinel_contract.cpp)
target_include_directories(fdm_plan_desc_sentinel_contract PRIVATE
    ${CMAKE_SOURCE_DIR}/include
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
if(FULLMAG_ENABLE_CUDA)
    target_link_libraries(fdm_plan_desc_sentinel_contract PRIVATE fullmag_fdm)
    target_compile_definitions(fdm_plan_desc_sentinel_contract PRIVATE FULLMAG_FDM_CONTRACT_HAS_CUDA=1)
else()
    target_sources(fdm_plan_desc_sentinel_contract PRIVATE api/plan_ingestion_v2.cpp)
    target_compile_definitions(fdm_plan_desc_sentinel_contract PRIVATE FULLMAG_FDM_CONTRACT_HAS_CUDA=0)
endif()
add_test(NAME fdm_plan_desc_sentinel_contract COMMAND fdm_plan_desc_sentinel_contract)

add_executable(fdm_device_residency_receipt_contract
    tests/device_residency_receipt_contract.cpp
    tests/execution_receipt_v1_legacy_client.c)
target_include_directories(fdm_device_residency_receipt_contract PRIVATE
    ${CMAKE_SOURCE_DIR}/include
    ${CMAKE_CURRENT_SOURCE_DIR}/include)
if(FULLMAG_ENABLE_CUDA)
    target_link_libraries(fdm_device_residency_receipt_contract PRIVATE fullmag_fdm)
endif()
target_compile_definitions(fdm_device_residency_receipt_contract PRIVATE
    FULLMAG_FDM_CONTRACT_HAS_CUDA=$<BOOL:${FULLMAG_ENABLE_CUDA}>)
add_test(NAME fdm_device_residency_receipt_contract
    COMMAND fdm_device_residency_receipt_contract)

find_package(Python3 COMPONENTS Interpreter QUIET)
if(Python3_Interpreter_FOUND)
    add_test(NAME fdm_gpu_transfer_manifest_contract
        COMMAND ${Python3_EXECUTABLE}
            ${CMAKE_CURRENT_SOURCE_DIR}/tests/generate_fdm_gpu_transfer_manifest.py
            --check
            --self-test
            --root ${CMAKE_SOURCE_DIR}/..)
endif()

add_executable(periodic_exchange_fp32_contract tests/periodic_exchange_fp32_contract.cpp)
add_test(NAME fdm_periodic_exchange_fp32_contract COMMAND periodic_exchange_fp32_contract)

add_executable(fp32_subcell_contract tests/fp32_subcell_contract.cpp)
add_test(NAME fdm_fp32_subcell_contract COMMAND fp32_subcell_contract)

add_executable(demag_missing_spectra_contract tests/demag_missing_spectra_contract.cpp)
add_test(NAME fdm_demag_missing_spectra_contract COMMAND demag_missing_spectra_contract)

add_executable(bulk_dmi_sign_contract tests/bulk_dmi_sign_contract.cpp)
add_test(NAME fdm_bulk_dmi_sign_contract COMMAND bulk_dmi_sign_contract)

add_executable(inactive_torque_mask_contract tests/inactive_torque_mask_contract.cpp)
add_test(NAME fdm_inactive_torque_mask_contract COMMAND inactive_torque_mask_contract)

add_executable(thermal_brown_contract tests/thermal_brown_contract.cpp)
add_test(NAME fdm_thermal_brown_contract COMMAND thermal_brown_contract)

if(FULLMAG_ENABLE_CUDA)
    add_executable(fdm_thermal_brown_statistics tests/thermal_brown_contract_statistics.cpp)
    target_include_directories(fdm_thermal_brown_statistics PRIVATE
        ${CMAKE_SOURCE_DIR}/include ${CMAKE_CURRENT_SOURCE_DIR}/include)
    target_compile_definitions(fdm_thermal_brown_statistics PRIVATE FULLMAG_HAS_CUDA=1)
    target_link_libraries(fdm_thermal_brown_statistics PRIVATE fullmag_fdm CUDA::cudart)
    add_test(NAME fdm_thermal_brown_statistics COMMAND fdm_thermal_brown_statistics)
endif()

add_executable(sot_rhs_contract tests/sot_rhs_contract.cpp)
add_test(NAME fdm_sot_rhs_contract COMMAND sot_rhs_contract)

add_executable(stt_pbc_contract tests/stt_pbc_contract.cpp)
add_test(NAME fdm_stt_pbc_contract COMMAND stt_pbc_contract)

add_executable(oersted_energy_contract tests/oersted_energy_contract.cpp)
add_test(NAME fdm_oersted_energy_contract COMMAND oersted_energy_contract)

add_executable(partial_cell_energy_contract tests/partial_cell_energy_contract.cpp)
add_test(NAME fdm_partial_cell_energy_contract COMMAND partial_cell_energy_contract)

add_executable(fdm_llg_time_policy_contract tests/llg_time_policy_contract.cpp)
target_include_directories(fdm_llg_time_policy_contract PRIVATE ${CMAKE_SOURCE_DIR}/include)
target_link_libraries(fdm_llg_time_policy_contract PRIVATE fullmag_fdm)
if(FULLMAG_ENABLE_CUDA)
    target_compile_definitions(fdm_llg_time_policy_contract PRIVATE FULLMAG_FDM_CONTRACT_HAS_CUDA=1)
else()
    target_compile_definitions(fdm_llg_time_policy_contract PRIVATE FULLMAG_FDM_CONTRACT_HAS_CUDA=0)
endif()
add_test(NAME fdm_llg_time_policy_contract COMMAND fdm_llg_time_policy_contract)

if(FULLMAG_ENABLE_CUDA)
    add_executable(fdm_adaptive_endpoint_contract tests/adaptive_endpoint_contract.cpp)
    target_include_directories(fdm_adaptive_endpoint_contract PRIVATE ${CMAKE_SOURCE_DIR}/include)
    target_link_libraries(fdm_adaptive_endpoint_contract PRIVATE fullmag_fdm)
    add_test(NAME fdm_adaptive_endpoint_contract COMMAND fdm_adaptive_endpoint_contract)
endif()

add_executable(fdm_fsal_retry_transaction_contract
    tests/fsal_retry_transaction_contract.cpp)
target_include_directories(fdm_fsal_retry_transaction_contract PRIVATE
    ${CMAKE_SOURCE_DIR}/include
    ${CMAKE_CURRENT_SOURCE_DIR}/include)
target_link_libraries(fdm_fsal_retry_transaction_contract PRIVATE fullmag_fdm)
if(FULLMAG_ENABLE_CUDA)
    target_compile_definitions(fdm_fsal_retry_transaction_contract PRIVATE FULLMAG_FDM_CONTRACT_HAS_CUDA=1)
else()
    target_compile_definitions(fdm_fsal_retry_transaction_contract PRIVATE FULLMAG_FDM_CONTRACT_HAS_CUDA=0)
endif()
add_test(NAME fdm_fsal_retry_transaction_contract
    COMMAND fdm_fsal_retry_transaction_contract)

if(FULLMAG_ENABLE_CUDA)
    add_executable(fdm_dmi_boundary_cuda_runtime
        tests/dmi_boundary_cuda_runtime.cpp)
    target_include_directories(fdm_dmi_boundary_cuda_runtime PRIVATE
        ${CMAKE_SOURCE_DIR}/include)
    target_link_libraries(fdm_dmi_boundary_cuda_runtime PRIVATE fullmag_fdm)
    add_test(NAME fdm_dmi_boundary_cuda_runtime
        COMMAND fdm_dmi_boundary_cuda_runtime)

    add_executable(fdm_fsal_thermal_cuda_runtime_contract
        tests/fsal_thermal_cuda_runtime.cpp)
    target_include_directories(fdm_fsal_thermal_cuda_runtime_contract PRIVATE
        ${CMAKE_SOURCE_DIR}/include)
    target_link_libraries(fdm_fsal_thermal_cuda_runtime_contract PRIVATE fullmag_fdm)
    add_test(NAME fdm_fsal_thermal_cuda_runtime_contract
        COMMAND fdm_fsal_thermal_cuda_runtime_contract)
endif()

add_executable(prescribed_sot_contract tests/prescribed_sot_contract.cpp)
target_include_directories(prescribed_sot_contract PRIVATE ${CMAKE_CURRENT_SOURCE_DIR}/include)
add_test(NAME fdm_prescribed_sot_contract COMMAND prescribed_sot_contract)

add_executable(fdm_cpu_charge_transport_contract tests/cpu_charge_transport_contract.cpp)
target_include_directories(fdm_cpu_charge_transport_contract PRIVATE ${CMAKE_CURRENT_SOURCE_DIR}/include)
target_link_libraries(fdm_cpu_charge_transport_contract PRIVATE fullmag_fdm_cpu_transport)
if(CMAKE_CXX_COMPILER_ID MATCHES "GNU|Clang")
    target_compile_options(fdm_cpu_charge_transport_contract PRIVATE -Wall -Wextra -Wpedantic -Werror)
endif()
add_test(NAME fdm_cpu_charge_transport_contract COMMAND fdm_cpu_charge_transport_contract)
add_test(NAME fdm_cpu_charge_parity_rejects_nonfinite
         COMMAND fdm_cpu_charge_transport_contract --compare-rust
                 ${CMAKE_CURRENT_SOURCE_DIR}/tests/fixtures/charge_parity_v1.txt
                 ${CMAKE_CURRENT_SOURCE_DIR}/tests/fixtures/charge_parity_nan_output_v1.txt)
set_tests_properties(fdm_cpu_charge_parity_rejects_nonfinite PROPERTIES WILL_FAIL TRUE)
add_test(NAME fdm_cpu_charge_parity_rejects_small_current_mismatch
         COMMAND fdm_cpu_charge_transport_contract --reject-small-current-mismatch)
set_tests_properties(fdm_cpu_charge_parity_rejects_small_current_mismatch PROPERTIES WILL_FAIL TRUE)

add_executable(fdm_cpu_spin_transport_contract tests/cpu_spin_transport_contract.cpp)
target_include_directories(fdm_cpu_spin_transport_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}/include
    ${CMAKE_CURRENT_SOURCE_DIR}/cpu/transport
)
target_link_libraries(fdm_cpu_spin_transport_contract PRIVATE fullmag_fdm_cpu_transport)
if(CMAKE_CXX_COMPILER_ID MATCHES "GNU|Clang")
    target_compile_options(fdm_cpu_spin_transport_contract PRIVATE -Wall -Wextra -Wpedantic -Werror)
endif()
add_test(NAME fdm_cpu_spin_transport_contract COMMAND fdm_cpu_spin_transport_contract)

add_executable(fdm_cpu_spin_transport_parity tests/cpu_spin_transport_parity.cpp)
target_include_directories(fdm_cpu_spin_transport_parity PRIVATE ${CMAKE_CURRENT_SOURCE_DIR}/include)
target_link_libraries(fdm_cpu_spin_transport_parity PRIVATE fullmag_fdm_cpu_transport)
if(CMAKE_CXX_COMPILER_ID MATCHES "GNU|Clang")
    target_compile_options(fdm_cpu_spin_transport_parity PRIVATE -Wall -Wextra -Wpedantic -Werror)
endif()

add_executable(fdm_cpu_transport_abi_v1_contract tests/cpu_transport_abi_v1_contract.cpp)
target_include_directories(fdm_cpu_transport_abi_v1_contract PRIVATE
    ${CMAKE_SOURCE_DIR}/include
)
target_link_libraries(fdm_cpu_transport_abi_v1_contract PRIVATE fullmag_fdm)
if(CMAKE_CXX_COMPILER_ID MATCHES "GNU|Clang")
    target_compile_options(fdm_cpu_transport_abi_v1_contract PRIVATE
        -Wall -Wextra -Wpedantic -Werror
    )
endif()
add_test(NAME fdm_cpu_transport_abi_v1_contract COMMAND fdm_cpu_transport_abi_v1_contract)

if(FULLMAG_ENABLE_CUDA)
    add_executable(fdm_gpu_transport_layout_abi_v1_contract
        tests/gpu_transport_layout_abi_v1_contract.cpp
    )
    target_include_directories(fdm_gpu_transport_layout_abi_v1_contract PRIVATE
        ${CMAKE_SOURCE_DIR}/include
        ${CMAKE_CURRENT_SOURCE_DIR}/include
    )
    target_link_libraries(fdm_gpu_transport_layout_abi_v1_contract PRIVATE fullmag_fdm CUDA::cudart)
    target_compile_definitions(fdm_gpu_transport_layout_abi_v1_contract PRIVATE
        FULLMAG_SOURCE_ROOT="${CMAKE_SOURCE_DIR}/.."
        FULLMAG_FDM_GPU_TRANSPORT_COMPILER_FLAGS="${FDM_GPU_BUILD_FLAGS_IDENTITY}"
    )
    if(CMAKE_CXX_COMPILER_ID MATCHES "GNU|Clang")
        target_compile_options(fdm_gpu_transport_layout_abi_v1_contract PRIVATE
            -Wall -Wextra -Wpedantic -Werror
        )
    endif()
    add_test(NAME fdm_gpu_transport_layout_abi_v1_contract
             COMMAND fdm_gpu_transport_layout_abi_v1_contract)

    add_executable(fdm_gpu_transport_registry_fail_closed_v1_contract
        tests/gpu_transport_registry_fail_closed_v1_contract.cpp
    )
    target_include_directories(fdm_gpu_transport_registry_fail_closed_v1_contract PRIVATE
        ${CMAKE_SOURCE_DIR}/include
        ${CMAKE_CURRENT_SOURCE_DIR}/include
    )
    target_link_libraries(fdm_gpu_transport_registry_fail_closed_v1_contract PRIVATE fullmag_fdm)
    if(CMAKE_CXX_COMPILER_ID MATCHES "GNU|Clang")
        target_compile_options(fdm_gpu_transport_registry_fail_closed_v1_contract PRIVATE
            -Wall -Wextra -Wpedantic -Werror
        )
    endif()
    add_test(NAME fdm_gpu_transport_registry_fail_closed_v1_contract
             COMMAND fdm_gpu_transport_registry_fail_closed_v1_contract)

    add_executable(fdm_gpu_transport_checkpoint_semantic_v1_contract
        tests/checkpoint_abi_v1_semantic_contract.cpp
    )
    target_include_directories(fdm_gpu_transport_checkpoint_semantic_v1_contract PRIVATE
        ${CMAKE_CURRENT_SOURCE_DIR}/include
    )
    target_compile_definitions(fdm_gpu_transport_checkpoint_semantic_v1_contract PRIVATE
        FULLMAG_SOURCE_ROOT="${CMAKE_SOURCE_DIR}/.."
    )
    target_link_libraries(fdm_gpu_transport_checkpoint_semantic_v1_contract PRIVATE
        fullmag_fdm crypto
    )
    if(CMAKE_CXX_COMPILER_ID MATCHES "GNU|Clang")
        target_compile_options(fdm_gpu_transport_checkpoint_semantic_v1_contract PRIVATE
            -Wall -Wextra -Wpedantic -Werror
        )
    endif()
    add_test(NAME fdm_gpu_transport_checkpoint_semantic_v1_contract
             COMMAND fdm_gpu_transport_checkpoint_semantic_v1_contract)

    add_executable(fdm_gpu_m1_charge_uniform_v1_contract
        tests/gpu_m1_charge_uniform_v1_contract.cpp
    )
    target_include_directories(fdm_gpu_m1_charge_uniform_v1_contract PRIVATE
        ${CMAKE_SOURCE_DIR}/include
        ${CMAKE_CURRENT_SOURCE_DIR}/include
    )
    target_link_libraries(fdm_gpu_m1_charge_uniform_v1_contract PRIVATE
        fullmag_fdm CUDA::cudart
    )
    if(CMAKE_CXX_COMPILER_ID MATCHES "GNU|Clang")
        target_compile_options(fdm_gpu_m1_charge_uniform_v1_contract PRIVATE
            -Wall -Wextra -Wpedantic -Werror
        )
    endif()
    add_test(NAME fdm_gpu_m1_charge_uniform_v1_contract
             COMMAND fdm_gpu_m1_charge_uniform_v1_contract)
    set_tests_properties(fdm_gpu_m1_charge_uniform_v1_contract PROPERTIES
        ENVIRONMENT "FULLMAG_FDM_GPU_M1_CHARGE_EVIDENCE_PATH=${CMAKE_CURRENT_BINARY_DIR}/fdm-gpu-m1-charge-uniform-ctest-v1.json"
    )

    add_executable(fdm_gpu_m1_charge_scalability_v1_contract
        tests/gpu_m1_charge_scalability_v1_contract.cpp
    )
    target_include_directories(fdm_gpu_m1_charge_scalability_v1_contract PRIVATE
        ${CMAKE_SOURCE_DIR}/include
        ${CMAKE_CURRENT_SOURCE_DIR}/include
    )
    target_link_libraries(fdm_gpu_m1_charge_scalability_v1_contract PRIVATE
        fullmag_fdm CUDA::cudart
    )
    target_compile_definitions(fdm_gpu_m1_charge_scalability_v1_contract PRIVATE
        FULLMAG_SOURCE_ROOT="${CMAKE_SOURCE_DIR}/.."
        FULLMAG_CXX_COMPILER="${CMAKE_CXX_COMPILER_ID}-${CMAKE_CXX_COMPILER_VERSION}"
        FULLMAG_CUDA_COMPILER="${CMAKE_CUDA_COMPILER_ID}-${CMAKE_CUDA_COMPILER_VERSION}"
        FULLMAG_FMA_POLICY="cuda-fp64-default"
    )
    if(CMAKE_CXX_COMPILER_ID MATCHES "GNU|Clang")
        target_compile_options(fdm_gpu_m1_charge_scalability_v1_contract PRIVATE
            -Wall -Wextra -Wpedantic -Werror
        )
    endif()
    add_test(NAME fdm_gpu_m1_charge_scalability_v1_contract
             COMMAND fdm_gpu_m1_charge_scalability_v1_contract)
    set_tests_properties(fdm_gpu_m1_charge_scalability_v1_contract PROPERTIES
        ENVIRONMENT "FULLMAG_FDM_GPU_M1_CHARGE_SCALABILITY_EVIDENCE_PATH=${CMAKE_CURRENT_BINARY_DIR}/fdm-gpu-m1-charge-scalability-ctest-v1.json"
    )

    add_executable(fdm_gpu_m1_charge_layered_v1_contract
        tests/gpu_m1_charge_layered_v1_contract.cpp
    )
    target_include_directories(fdm_gpu_m1_charge_layered_v1_contract PRIVATE
        ${CMAKE_SOURCE_DIR}/include
        ${CMAKE_CURRENT_SOURCE_DIR}/include
    )
    target_link_libraries(fdm_gpu_m1_charge_layered_v1_contract PRIVATE
        fullmag_fdm fullmag_fdm_cpu_transport CUDA::cudart
    )
    if(CMAKE_CXX_COMPILER_ID MATCHES "GNU|Clang")
        target_compile_options(fdm_gpu_m1_charge_layered_v1_contract PRIVATE
            -Wall -Wextra -Wpedantic -Werror
        )
    endif()
    add_test(NAME fdm_gpu_m1_charge_layered_v1_contract
             COMMAND fdm_gpu_m1_charge_layered_v1_contract)
    set_tests_properties(fdm_gpu_m1_charge_layered_v1_contract PROPERTIES
        ENVIRONMENT "FULLMAG_FDM_GPU_M1_CHARGE_LAYERED_EVIDENCE_PATH=${CMAKE_CURRENT_BINARY_DIR}/fdm-gpu-m1-charge-layered-ctest-v1.json"
    )

    add_executable(fdm_gpu_m1_charge_snapshot_v1_contract
        tests/gpu_m1_charge_snapshot_v1_contract.cpp
    )
    target_include_directories(fdm_gpu_m1_charge_snapshot_v1_contract PRIVATE
        ${CMAKE_SOURCE_DIR}/include
        ${CMAKE_CURRENT_SOURCE_DIR}/include
        ${CMAKE_CURRENT_SOURCE_DIR}/gpu/cuda/transport
    )
    target_link_libraries(fdm_gpu_m1_charge_snapshot_v1_contract PRIVATE
        fullmag_fdm CUDA::cudart crypto
    )
    target_compile_definitions(fdm_gpu_m1_charge_snapshot_v1_contract PRIVATE
        FULLMAG_SOURCE_ROOT="${CMAKE_SOURCE_DIR}/.."
    )
    if(CMAKE_CXX_COMPILER_ID MATCHES "GNU|Clang")
        target_compile_options(fdm_gpu_m1_charge_snapshot_v1_contract PRIVATE
            -Wall -Wextra -Wpedantic -Werror
        )
    endif()
    add_test(NAME fdm_gpu_m1_charge_snapshot_v1_contract
             COMMAND fdm_gpu_m1_charge_snapshot_v1_contract)
    set_tests_properties(fdm_gpu_m1_charge_snapshot_v1_contract PROPERTIES
        ENVIRONMENT "FULLMAG_FDM_GPU_M1_CHARGE_SNAPSHOT_EVIDENCE_PATH=${CMAKE_CURRENT_BINARY_DIR}/fdm-gpu-m1-charge-snapshot-ctest-v1.json"
    )

    add_executable(fdm_gpu_m1_charge_boundary_mutation_v1_contract
        tests/gpu_m1_charge_boundary_mutation_v1_contract.cpp
    )
    target_include_directories(fdm_gpu_m1_charge_boundary_mutation_v1_contract PRIVATE
        ${CMAKE_SOURCE_DIR}/include
        ${CMAKE_CURRENT_SOURCE_DIR}/include
    )
    target_link_libraries(fdm_gpu_m1_charge_boundary_mutation_v1_contract PRIVATE
        fullmag_fdm fullmag_fdm_cpu_transport CUDA::cudart
    )
    if(CMAKE_CXX_COMPILER_ID MATCHES "GNU|Clang")
        target_compile_options(fdm_gpu_m1_charge_boundary_mutation_v1_contract PRIVATE
            -Wall -Wextra -Wpedantic -Werror
        )
    endif()
    add_test(NAME fdm_gpu_m1_charge_boundary_mutation_v1_contract
             COMMAND fdm_gpu_m1_charge_boundary_mutation_v1_contract)
    set_tests_properties(fdm_gpu_m1_charge_boundary_mutation_v1_contract PROPERTIES
        ENVIRONMENT "FULLMAG_FDM_GPU_M1_CHARGE_MUTATION_EVIDENCE_PATH=${CMAKE_CURRENT_BINARY_DIR}/fdm-gpu-m1-charge-mutation-ctest-v1.json"
    )

    add_executable(fdm_gpu_m1_charge_transfer_audit_v1_contract
        tests/gpu_m1_charge_transfer_audit_v1_contract.cpp
    )
    target_include_directories(fdm_gpu_m1_charge_transfer_audit_v1_contract PRIVATE
        ${CMAKE_SOURCE_DIR}/include
        ${CMAKE_CURRENT_SOURCE_DIR}/include
    )
    target_link_libraries(fdm_gpu_m1_charge_transfer_audit_v1_contract PRIVATE
        fullmag_fdm CUDA::cudart
    )
    if(CMAKE_CXX_COMPILER_ID MATCHES "GNU|Clang")
        target_compile_options(fdm_gpu_m1_charge_transfer_audit_v1_contract PRIVATE
            -Wall -Wextra -Wpedantic -Werror
        )
    endif()
    add_test(NAME fdm_gpu_m1_charge_transfer_audit_v1_contract
             COMMAND fdm_gpu_m1_charge_transfer_audit_v1_contract)

    add_executable(fdm_gpu_m1_spin_diffusion_she_v1_contract
        tests/gpu_m1_spin_diffusion_she_v1_contract.cpp
    )
    target_include_directories(fdm_gpu_m1_spin_diffusion_she_v1_contract PRIVATE
        ${CMAKE_SOURCE_DIR}/include
        ${CMAKE_CURRENT_SOURCE_DIR}/include
        ${CMAKE_CURRENT_SOURCE_DIR}/gpu/cuda/transport/spin
    )
    target_link_libraries(fdm_gpu_m1_spin_diffusion_she_v1_contract PRIVATE
        fullmag_fdm CUDA::cudart
    )
    if(CMAKE_CXX_COMPILER_ID MATCHES "GNU|Clang")
        target_compile_options(fdm_gpu_m1_spin_diffusion_she_v1_contract PRIVATE
            -Wall -Wextra -Wpedantic -Werror
        )
    endif()
    add_test(NAME fdm_gpu_m1_spin_diffusion_she_v1_contract
             COMMAND fdm_gpu_m1_spin_diffusion_she_v1_contract)

    add_executable(fdm_gpu_m1_spin_operator_parity_v1_contract
        tests/gpu_m1_spin_operator_parity_v1_contract.cpp
    )
    target_include_directories(fdm_gpu_m1_spin_operator_parity_v1_contract PRIVATE
        ${CMAKE_SOURCE_DIR}/include
        ${CMAKE_CURRENT_SOURCE_DIR}/include
        ${CMAKE_CURRENT_SOURCE_DIR}/cpu/transport
    )
    target_link_libraries(fdm_gpu_m1_spin_operator_parity_v1_contract PRIVATE
        fullmag_fdm fullmag_fdm_cpu_transport CUDA::cudart
    )
    if(CMAKE_CXX_COMPILER_ID MATCHES "GNU|Clang")
        target_compile_options(fdm_gpu_m1_spin_operator_parity_v1_contract PRIVATE
            -Wall -Wextra -Wpedantic -Werror
        )
    endif()
    add_test(NAME fdm_gpu_m1_spin_operator_parity_v1_contract
             COMMAND fdm_gpu_m1_spin_operator_parity_v1_contract)

    add_executable(fdm_gpu_m1_spin_sparse_dispatch_v1_contract
        tests/gpu_m1_spin_sparse_dispatch_v1_contract.cpp
    )
    target_include_directories(fdm_gpu_m1_spin_sparse_dispatch_v1_contract PRIVATE
        ${CMAKE_SOURCE_DIR}/include
        ${CMAKE_CURRENT_SOURCE_DIR}/include
    )
    target_link_libraries(fdm_gpu_m1_spin_sparse_dispatch_v1_contract PRIVATE
        fullmag_fdm CUDA::cudart
    )
    if(CMAKE_CXX_COMPILER_ID MATCHES "GNU|Clang")
        target_compile_options(fdm_gpu_m1_spin_sparse_dispatch_v1_contract PRIVATE
            -Wall -Wextra -Wpedantic -Werror
        )
    endif()
    add_test(NAME fdm_gpu_m1_spin_sparse_dispatch_v1_contract
             COMMAND fdm_gpu_m1_spin_sparse_dispatch_v1_contract)

    add_executable(fdm_gpu_m1_spin_sparse_performance_v1_contract
        tests/gpu_m1_spin_sparse_performance_v1_contract.cu
    )
    target_include_directories(fdm_gpu_m1_spin_sparse_performance_v1_contract PRIVATE
        ${CMAKE_SOURCE_DIR}/include
        ${CMAKE_CURRENT_SOURCE_DIR}/include
        ${CMAKE_CURRENT_SOURCE_DIR}/gpu/cuda/transport/spin
    )
    target_link_libraries(fdm_gpu_m1_spin_sparse_performance_v1_contract PRIVATE
        fullmag_fdm CUDA::cudart
    )
    if(CMAKE_CUDA_COMPILER_ID MATCHES "NVIDIA|Clang")
        target_compile_options(fdm_gpu_m1_spin_sparse_performance_v1_contract PRIVATE
            $<$<COMPILE_LANGUAGE:CUDA>:-Xcompiler=-Wall,-Wextra,-Werror>
        )
    endif()
    add_test(NAME fdm_gpu_m1_spin_sparse_performance_v1_contract
             COMMAND fdm_gpu_m1_spin_sparse_performance_v1_contract)

    add_executable(fdm_gpu_m1_transport_llg_stage_v1_contract
        tests/gpu_m1_transport_llg_stage_v1_contract.cpp
    )
    target_include_directories(fdm_gpu_m1_transport_llg_stage_v1_contract PRIVATE
        ${CMAKE_SOURCE_DIR}/include
        ${CMAKE_CURRENT_SOURCE_DIR}/include
    )
    target_link_libraries(fdm_gpu_m1_transport_llg_stage_v1_contract PRIVATE
        fullmag_fdm CUDA::cudart CUDA::cufft
    )
    target_compile_definitions(fdm_gpu_m1_transport_llg_stage_v1_contract PRIVATE
        FULLMAG_HAS_CUDA=1
    )
    if(CMAKE_CXX_COMPILER_ID MATCHES "GNU|Clang")
        target_compile_options(fdm_gpu_m1_transport_llg_stage_v1_contract PRIVATE
            -Wall -Wextra -Wpedantic -Werror
        )
    endif()
    add_test(NAME fdm_gpu_m1_transport_llg_stage_v1_contract
             COMMAND fdm_gpu_m1_transport_llg_stage_v1_contract)
endif()

if(NOT FULLMAG_ENABLE_CUDA)
    add_executable(fdm_gpu_transport_cpu_only_symbol_graph
        tests/gpu_transport_cpu_only_symbol_graph.cpp
    )
    target_include_directories(fdm_gpu_transport_cpu_only_symbol_graph PRIVATE
        ${CMAKE_CURRENT_SOURCE_DIR}/include
    )
    target_link_libraries(fdm_gpu_transport_cpu_only_symbol_graph PRIVATE fullmag_fdm)
    if(CMAKE_CXX_COMPILER_ID MATCHES "GNU|Clang")
        target_compile_options(fdm_gpu_transport_cpu_only_symbol_graph PRIVATE
            -Wall -Wextra -Wpedantic -Werror
        )
    endif()
    add_test(NAME fdm_gpu_transport_cpu_only_symbol_graph
             COMMAND ${CMAKE_COMMAND} -E env
                     LD_LIBRARY_PATH=$<TARGET_FILE_DIR:fullmag_fdm>
                     $<TARGET_FILE:fdm_gpu_transport_cpu_only_symbol_graph>)
endif()

add_executable(fdm_gpu_transport_layout_abi_v1_c11_contract
    tests/gpu_transport_layout_abi_v1_c11_contract.c
)
target_include_directories(fdm_gpu_transport_layout_abi_v1_c11_contract PRIVATE
    ${CMAKE_SOURCE_DIR}/include
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
set_target_properties(fdm_gpu_transport_layout_abi_v1_c11_contract PROPERTIES
    C_STANDARD 11
    C_STANDARD_REQUIRED ON
    C_EXTENSIONS OFF
)
if(CMAKE_C_COMPILER_ID MATCHES "GNU|Clang")
    target_compile_options(fdm_gpu_transport_layout_abi_v1_c11_contract PRIVATE
        -Wall -Wextra -Wpedantic -Werror
    )
endif()
add_test(NAME fdm_gpu_transport_layout_abi_v1_c11_contract
         COMMAND fdm_gpu_transport_layout_abi_v1_c11_contract)

add_executable(fdm_cpu_oersted_fft_open_contract
    tests/cpu_oersted_fft_open_contract.cpp
    tests/oersted_direct_oracle_v1.cpp
)
target_include_directories(fdm_cpu_oersted_fft_open_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
target_link_libraries(fdm_cpu_oersted_fft_open_contract PRIVATE
    fullmag_fdm_cpu_oersted
)
if(CMAKE_CXX_COMPILER_ID MATCHES "GNU|Clang")
    target_compile_options(fdm_cpu_oersted_fft_open_contract PRIVATE
        -Wall -Wextra -Wpedantic -Werror
    )
endif()
add_test(NAME fdm_cpu_oersted_fft_open_contract COMMAND fdm_cpu_oersted_fft_open_contract)

add_executable(fdm_cpu_oersted_fft_public_abi_contract
    tests/cpu_oersted_fft_public_abi_contract.cpp
)
target_include_directories(fdm_cpu_oersted_fft_public_abi_contract PRIVATE
    ${CMAKE_SOURCE_DIR}/include
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
target_link_libraries(fdm_cpu_oersted_fft_public_abi_contract PRIVATE
    fullmag_fdm
)
if(CMAKE_CXX_COMPILER_ID MATCHES "GNU|Clang")
    target_compile_options(fdm_cpu_oersted_fft_public_abi_contract PRIVATE
        -Wall -Wextra -Wpedantic -Werror
    )
endif()
add_test(NAME fdm_cpu_oersted_fft_public_abi_contract
         COMMAND fdm_cpu_oersted_fft_public_abi_contract)

add_executable(demag_observable_contract tests/demag_observable_contract.cpp)
add_test(NAME fdm_demag_observable_contract COMMAND demag_observable_contract)

add_executable(energy_density_observable_contract
    tests/energy_density_observable_contract.cpp)
add_test(NAME fdm_energy_density_observable_contract
         COMMAND energy_density_observable_contract)

if(FULLMAG_ENABLE_CUDA)
    add_executable(smoke_context tests/smoke_context.cpp)
    target_link_libraries(smoke_context PRIVATE fullmag_fdm)
    add_test(NAME fdm_smoke_context COMMAND smoke_context)

    add_executable(endpoint_cache_cuda_runtime
        tests/endpoint_cache_cuda_runtime.cpp)
    target_link_libraries(endpoint_cache_cuda_runtime PRIVATE fullmag_fdm)
    add_test(NAME fdm_endpoint_cache_cuda_runtime
        COMMAND endpoint_cache_cuda_runtime)

    add_executable(fdm_distributed_demag_fft_runtime
        tests/distributed_demag_fft_runtime.cpp
        tests/distributed_heun_runtime.cpp)
    target_compile_definitions(fdm_distributed_demag_fft_runtime PRIVATE FULLMAG_HAS_CUDA=1)
    target_link_libraries(fdm_distributed_demag_fft_runtime PRIVATE fullmag_fdm CUDA::cudart CUDA::cufft)
    add_test(NAME fdm_distributed_demag_fft_runtime
        COMMAND fdm_distributed_demag_fft_runtime)

    add_executable(fdm_stats_dt_cuda_runtime_contract
        tests/stats_dt_cuda_runtime.cpp)
    target_include_directories(fdm_stats_dt_cuda_runtime_contract PRIVATE
        ${CMAKE_SOURCE_DIR}/include)
    target_link_libraries(fdm_stats_dt_cuda_runtime_contract PRIVATE fullmag_fdm)
    add_test(NAME fdm_stats_dt_cuda_runtime_contract
        COMMAND fdm_stats_dt_cuda_runtime_contract)

    add_executable(fdm_p0_audit_regression_cuda_runtime
        tests/p0_audit_regression_cuda_runtime.cpp)
    target_include_directories(fdm_p0_audit_regression_cuda_runtime PRIVATE
        ${CMAKE_SOURCE_DIR}/include
        ${CMAKE_CURRENT_SOURCE_DIR}/include)
    target_link_libraries(fdm_p0_audit_regression_cuda_runtime PRIVATE
        fullmag_fdm CUDA::cudart CUDA::cufft)
    target_compile_definitions(fdm_p0_audit_regression_cuda_runtime PRIVATE
        FULLMAG_HAS_CUDA=1)
    add_test(NAME fdm_p0_audit_regression_cuda_runtime
        COMMAND fdm_p0_audit_regression_cuda_runtime)
    set_tests_properties(fdm_p0_audit_regression_cuda_runtime PROPERTIES SKIP_RETURN_CODE 77)

    add_executable(local_pipeline_fusion_cuda_contract
        tests/local_pipeline_fusion_cuda_contract.cu)
    target_include_directories(local_pipeline_fusion_cuda_contract PRIVATE
        ${CMAKE_CURRENT_SOURCE_DIR}/include)
    target_link_libraries(local_pipeline_fusion_cuda_contract PRIVATE fullmag_fdm)
    target_compile_definitions(local_pipeline_fusion_cuda_contract PRIVATE
        FULLMAG_HAS_CUDA=1)
    add_test(NAME fdm_local_pipeline_fusion_cuda_contract
        COMMAND local_pipeline_fusion_cuda_contract)

    add_executable(fdm_abm3_history_copy_benchmark
        tests/abm3_history_copy_benchmark.cu)
    target_link_libraries(fdm_abm3_history_copy_benchmark PRIVATE CUDA::cudart)

    add_executable(local_pipeline_fusion_cuda_benchmark
        tests/local_pipeline_fusion_cuda_benchmark.cu)
    target_include_directories(local_pipeline_fusion_cuda_benchmark PRIVATE
        ${CMAKE_CURRENT_SOURCE_DIR}/include)
    target_link_libraries(local_pipeline_fusion_cuda_benchmark PRIVATE fullmag_fdm)
    target_compile_definitions(local_pipeline_fusion_cuda_benchmark PRIVATE
        FULLMAG_HAS_CUDA=1)

    add_executable(exchange_fp64_parity tests/exchange_fp64_parity.cu)
    target_link_libraries(exchange_fp64_parity PRIVATE fullmag_fdm)
    add_test(NAME fdm_exchange_fp64_parity COMMAND exchange_fp64_parity)

    add_executable(heun_fp64_parity tests/heun_fp64_parity.cu)
    target_link_libraries(heun_fp64_parity PRIVATE fullmag_fdm)
    add_test(NAME fdm_heun_fp64_parity COMMAND heun_fp64_parity)

    add_executable(prescribed_sot_cuda_runtime tests/prescribed_sot_cuda_runtime.cu)
    target_include_directories(prescribed_sot_cuda_runtime PRIVATE ${CMAKE_CURRENT_SOURCE_DIR}/include)
    target_link_libraries(prescribed_sot_cuda_runtime PRIVATE fullmag_fdm)
    add_test(NAME fdm_prescribed_sot_cuda_runtime COMMAND prescribed_sot_cuda_runtime)

    add_executable(oersted_cuda_runtime tests/oersted_cuda_runtime.cu)
    target_include_directories(oersted_cuda_runtime PRIVATE ${CMAKE_CURRENT_SOURCE_DIR}/include)
    target_link_libraries(oersted_cuda_runtime PRIVATE fullmag_fdm)
    add_test(NAME fdm_oersted_cuda_runtime COMMAND oersted_cuda_runtime)

    add_executable(tier_a_compare tests/tier_a_compare.cu)
    target_link_libraries(tier_a_compare PRIVATE fullmag_fdm)
    add_test(NAME fdm_tier_a_compare COMMAND tier_a_compare)

    add_executable(tier_b_compare tests/tier_b_compare.cu)
    target_link_libraries(tier_b_compare PRIVATE fullmag_fdm)
    add_test(NAME fdm_tier_b_compare COMMAND tier_b_compare)

    add_executable(adaptive_error_reduction_contract tests/adaptive_error_reduction_contract.cpp)
    add_test(NAME fdm_adaptive_error_reduction_contract COMMAND adaptive_error_reduction_contract)

    add_executable(adaptive_conditional_graph_contract
        tests/adaptive_conditional_graph_contract.cu)
    target_include_directories(adaptive_conditional_graph_contract PRIVATE
        ${CMAKE_SOURCE_DIR}/include
        ${CMAKE_CURRENT_SOURCE_DIR}/include
        ${CMAKE_CURRENT_SOURCE_DIR}/gpu/cuda/runtime)
    target_link_libraries(adaptive_conditional_graph_contract PRIVATE
        fullmag_fdm)
    target_compile_definitions(adaptive_conditional_graph_contract PRIVATE
        FULLMAG_HAS_CUDA=1)
    add_test(NAME fdm_adaptive_conditional_graph_contract
        COMMAND adaptive_conditional_graph_contract)

    add_executable(stats_mode_contract tests/stats_mode_contract.cpp)
    add_test(NAME fdm_stats_mode_contract COMMAND stats_mode_contract)

    add_executable(batched_demag_fft_contract tests/batched_demag_fft_contract.cpp)
    add_test(NAME fdm_batched_demag_fft_contract COMMAND batched_demag_fft_contract)

    add_executable(async_snapshot_contract tests/async_snapshot_contract.cpp)
    add_test(NAME fdm_async_snapshot_contract COMMAND async_snapshot_contract)

    add_executable(multilayer_create_v2_contract tests/multilayer_create_v2_contract.cpp)
    target_link_libraries(multilayer_create_v2_contract PRIVATE
        fullmag_fdm CUDA::cudart)
    set_target_properties(multilayer_create_v2_contract PROPERTIES
        BUILD_RPATH "$<TARGET_FILE_DIR:fullmag_fdm>"
    )
    add_test(NAME fdm_multilayer_create_v2_contract COMMAND multilayer_create_v2_contract)
    set_tests_properties(fdm_multilayer_create_v2_contract PROPERTIES
        ENVIRONMENT "LD_LIBRARY_PATH=$<TARGET_FILE_DIR:fullmag_fdm>"
    )
endif()
