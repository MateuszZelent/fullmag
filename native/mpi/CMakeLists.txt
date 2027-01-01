# CPU-only MFEM and hypre must not share CMake's imported targets with GPU MFEM.
cmake_minimum_required(VERSION 3.18)
project(fullmag_cpu_mpi_contract LANGUAGES C CXX)

if(NOT FULLMAG_FEM_SOURCE_SNAPSHOT_SHA256 OR NOT IS_ABSOLUTE "${FULLMAG_FEM_ROOT}")
    message(FATAL_ERROR "The managed CPU MPI build requires pinned sources")
endif()
set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(cpu_prefix "/opt/fullmag-mfem-cpu" CACHE PATH "CPU MFEM installation")
find_package(MPI REQUIRED COMPONENTS CXX)
find_package(Threads REQUIRED)
find_package(OpenMP REQUIRED COMPONENTS CXX)
if(NOT MPIEXEC_EXECUTABLE)
    message(FATAL_ERROR "CPU MPI qualification requires an MPI launcher")
endif()
find_package(MFEM REQUIRED CONFIG PATHS "${cpu_prefix}" NO_DEFAULT_PATH)
if(NOT MFEM_USE_MPI OR MFEM_USE_CUDA)
    message(FATAL_ERROR "The CPU MPI contract requires parallel CUDA-free MFEM")
endif()
include("${CMAKE_CURRENT_SOURCE_DIR}/worker.cmake")

enable_testing()
add_executable(cpu_mpi_runtime_contract tests/runtime.cpp)
target_link_libraries(cpu_mpi_runtime_contract PRIVATE fullmag_cpu_mpi_worker)
function(fullmag_mpi_session_test name ranks expected mode)
    add_test(NAME ${name} COMMAND
        ${MPIEXEC_EXECUTABLE} ${MPIEXEC_NUMPROC_FLAG} ${ranks} ${MPIEXEC_PREFLAGS}
        $<TARGET_FILE:cpu_mpi_runtime_contract> ${MPIEXEC_POSTFLAGS} ${expected} ${mode})
    set_tests_properties(${name} PROPERTIES TIMEOUT 60 PROCESSORS ${ranks})
endfunction()
fullmag_mpi_session_test(cpu_mpi_runtime_1 1 1 owned)
fullmag_mpi_session_test(cpu_mpi_runtime_2 2 2 owned)
fullmag_mpi_session_test(cpu_mpi_runtime_consensus 3 3 owned)
fullmag_mpi_session_test(cpu_mpi_runtime_4 4 4 owned)
fullmag_mpi_session_test(cpu_mpi_external_owner 2 2 external)
fullmag_mpi_session_test(cpu_mpi_rejects_singleton_world 1 2 reject-singleton)
add_subdirectory("${FULLMAG_FEM_ROOT}/cpu/mfem/distributed" "${CMAKE_BINARY_DIR}/backends/fem")

if(NOT IS_ABSOLUTE "${FULLMAG_FDM_ROOT}")
    message(FATAL_ERROR "The managed CPU MPI build requires an absolute FDM root")
endif()
include("${CMAKE_CURRENT_SOURCE_DIR}/fdm_exchange.cmake")
fullmag_find_fdm_fftw_mpi(REQUIRED)
fullmag_add_fdm_mpi_exchange("${FULLMAG_FDM_ROOT}")
target_link_libraries(fdm_mpi_exchange_contract PRIVATE fullmag_cpu_mpi_worker)

# One restricted, independently pinned executable for a reserved Slurm step.
add_executable(fullmag_cpu_mpi_solve solve.cpp solve_fem.cpp solve_fdm.cpp)
target_link_libraries(fullmag_cpu_mpi_solve PRIVATE fullmag_cpu_mpi_worker fullmag_fem_cpu_distributed)
target_include_directories(fullmag_cpu_mpi_solve PRIVATE "${FULLMAG_FDM_ROOT}/cpu/distributed")
fullmag_add_fdm_mpi_sources(fullmag_cpu_mpi_solve "${FULLMAG_FDM_ROOT}")
foreach(engine IN ITEMS fem fdm)
    foreach(ranks IN ITEMS 1 2 3 4 5 6 10 15)
        set(name "cpu_mpi_solve_${engine}_${ranks}")
        set(work "${CMAKE_CURRENT_BINARY_DIR}/box/${name}")
        file(MAKE_DIRECTORY "${work}")
        file(WRITE "${work}/input.txt"
            "fullmag.cpu_mpi.box.v1 ${engine} 16 16 3 3e-9 3e-9 3e-9 2 2e-14 8e5 1.3e-11 0.02 221100 1 0 0 0 40000 12000 1\n")
        add_test(NAME ${name} COMMAND
            ${MPIEXEC_EXECUTABLE} ${MPIEXEC_NUMPROC_FLAG} ${ranks} ${MPIEXEC_PREFLAGS}
            $<TARGET_FILE:fullmag_cpu_mpi_solve> ${MPIEXEC_POSTFLAGS} ${ranks})
        set_tests_properties(${name} PROPERTIES WORKING_DIRECTORY "${work}" PROCESSORS ${ranks} TIMEOUT 60)
    endforeach()
endforeach()

# Spatial models exercise true partitioning, heterogeneous coefficients,
# air regions, analytic precession, adaptive substeps and collective rejection.
# The PCSS worker build needs only the native executable. Python is used
# exclusively by the managed integration tests.
find_package(Python3 QUIET COMPONENTS Interpreter)
if(Python3_Interpreter_FOUND)
foreach(engine IN ITEMS fem fdm)
    foreach(method IN ITEMS rk4 rk45)
        foreach(case IN ITEMS analytic spatial demag)
            set(name "cpu_mpi_model_${engine}_${method}_${case}")
            add_test(NAME ${name} COMMAND ${Python3_EXECUTABLE}
                "${CMAKE_CURRENT_SOURCE_DIR}/tests/spatial.py"
                $<TARGET_FILE:fullmag_cpu_mpi_solve> ${MPIEXEC_EXECUTABLE}
                ${MPIEXEC_NUMPROC_FLAG} ${engine} ${method} ${case})
            set_tests_properties(${name} PROPERTIES TIMEOUT 300 PROCESSORS 3)
            if(name STREQUAL "cpu_mpi_model_fem_rk45_demag")
                set_tests_properties(${name} PROPERTIES PROCESSORS 5)
            endif()
        endforeach()
    endforeach()
endforeach()
else()
    message(STATUS "Python3 unavailable: spatial MPI integration tests are unavailable")
endif()
