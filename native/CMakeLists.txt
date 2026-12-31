# FullMag (GPL-3.0-or-later). See NOTICE for the section 7(b) and (c) attribution terms.

cmake_minimum_required(VERSION 3.18)
project(fullmag_native LANGUAGES C CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

# ── Optional CUDA ──
option(FULLMAG_ENABLE_CUDA "Build CUDA FDM backend" ON)
option(FULLMAG_ENABLE_FEM_GPU "Build FEM GPU backend sources" ON)
option(FULLMAG_USE_MFEM_STACK "Build FEM backend against MFEM/libCEED/hypre" OFF)
option(FULLMAG_FEM_REQUIRE_GPU "Fail configuration unless FEM GPU can be built" OFF)
include("${CMAKE_CURRENT_SOURCE_DIR}/cmake/RequireFemGpu.cmake")
fullmag_require_fem_gpu_configuration()
set(FULLMAG_EXTERNAL_FDM_LIB_DIR "" CACHE PATH "Use an externally built fullmag_fdm instead of building backends/fdm")
set(FULLMAG_BACKENDS_ROOT "${CMAKE_CURRENT_SOURCE_DIR}/../backends" CACHE PATH "Root containing Fullmag compiled backend sources")

if(FULLMAG_ENABLE_CUDA)
    # Keep managed/container builds reproducible even when NVCC cannot infer a
    # host GPU architecture during configure. Individual targets may narrow
    # this list, but every CUDA target must start with a non-empty property.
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
        message(STATUS "CUDA enabled: ${CMAKE_CUDA_COMPILER_VERSION}")
    else()
        if(FULLMAG_FEM_REQUIRE_GPU)
            message(FATAL_ERROR "Required FEM GPU has no CUDA compiler; refusing a CPU-only build")
        endif()
        message(WARNING "CUDA requested but no compiler found — disabling")
        set(FULLMAG_ENABLE_CUDA OFF)
    endif()
endif()

# ── Subdirectories ──
if(NOT EXISTS "${FULLMAG_BACKENDS_ROOT}/fdm/CMakeLists.txt")
    message(FATAL_ERROR "FULLMAG_BACKENDS_ROOT does not contain fdm/CMakeLists.txt: ${FULLMAG_BACKENDS_ROOT}")
endif()
if(NOT EXISTS "${FULLMAG_BACKENDS_ROOT}/fem/CMakeLists.txt")
    message(FATAL_ERROR "FULLMAG_BACKENDS_ROOT does not contain fem/CMakeLists.txt: ${FULLMAG_BACKENDS_ROOT}")
endif()

if(FULLMAG_EXTERNAL_FDM_LIB_DIR)
    include("${CMAKE_CURRENT_SOURCE_DIR}/cmake/ImportFullmagFdm.cmake")
    fullmag_import_external_fdm("${FULLMAG_EXTERNAL_FDM_LIB_DIR}" "${CMAKE_SOURCE_DIR}/include")
else()
    add_subdirectory("${FULLMAG_BACKENDS_ROOT}/fdm" "${CMAKE_BINARY_DIR}/backends/fdm")
endif()
add_subdirectory("${FULLMAG_BACKENDS_ROOT}/fem" "${CMAKE_BINARY_DIR}/backends/fem")
if(EXISTS "${FULLMAG_BACKENDS_ROOT}/postprocess/CMakeLists.txt")
    add_subdirectory("${FULLMAG_BACKENDS_ROOT}/postprocess" "${CMAKE_BINARY_DIR}/backends/postprocess")
endif()

if(TARGET fdm_mpi_exchange_contract)
    find_package(MPI REQUIRED COMPONENTS CXX)
    find_package(Threads REQUIRED)
    include("${CMAKE_CURRENT_SOURCE_DIR}/mpi/worker.cmake")
    target_link_libraries(fdm_mpi_exchange_contract PRIVATE fullmag_cpu_mpi_worker)
endif()

# The normal DEV package includes GPU MFEM. Keep its imports, flags and
# libraries out of the CPU test executables even when GPU access is disabled.
if(FULLMAG_USE_MFEM_STACK AND FULLMAG_FEM_SOURCE_SNAPSHOT_SHA256 AND
   EXISTS "${CMAKE_CURRENT_SOURCE_DIR}/../scripts/run_cpu_mpi_dev_contract.py")
    configure_file("${CMAKE_CURRENT_SOURCE_DIR}/../scripts/run_cpu_mpi_dev_contract.py"
        "${CMAKE_BINARY_DIR}/backends/fem/cpu_mpi_dev_contract" COPYONLY
        FILE_PERMISSIONS OWNER_READ OWNER_WRITE OWNER_EXECUTE GROUP_READ GROUP_EXECUTE WORLD_READ WORLD_EXECUTE)
    set(cpu_mpi_root "${CMAKE_BINARY_DIR}/cpu-mpi")
    add_custom_target(cpu_mpi_dev_contract
        COMMAND "${CMAKE_COMMAND}" -S "${CMAKE_CURRENT_SOURCE_DIR}/mpi" -B "${cpu_mpi_root}"
            -DCMAKE_BUILD_TYPE=Release -UMFEM_DIR
            "-DFULLMAG_FEM_ROOT:PATH=${FULLMAG_BACKENDS_ROOT}/fem"
            "-DFULLMAG_FDM_ROOT:PATH=${FULLMAG_BACKENDS_ROOT}/fdm"
            "-DFULLMAG_FEM_SOURCE_SNAPSHOT_SHA256:STRING=${FULLMAG_FEM_SOURCE_SNAPSHOT_SHA256}"
        COMMAND "${CMAKE_COMMAND}" --build "${cpu_mpi_root}"
            --target cpu_mpi_runtime_contract fem_mpi_exchange_contract fdm_mpi_exchange_contract fullmag_cpu_mpi_solve
        USES_TERMINAL VERBATIM)
endif()
