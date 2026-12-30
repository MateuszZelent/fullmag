# Internal qualification library only. Production dispatch remains gated.
add_library(fullmag_fem_cpu_distributed STATIC
    mesh.cpp
    exchange.cpp
    poisson.cpp
    field_recovery.cpp
    llg.cpp
)
target_include_directories(fullmag_fem_cpu_distributed PUBLIC
    ${FULLMAG_FEM_ROOT}
    ${CMAKE_SOURCE_DIR}/../include
)
if(TARGET MFEM::mfem)
    target_link_libraries(fullmag_fem_cpu_distributed PUBLIC MFEM::mfem MPI::MPI_CXX)
else()
    target_link_libraries(fullmag_fem_cpu_distributed PUBLIC mfem MPI::MPI_CXX)
endif()
add_executable(fem_mpi_exchange_contract
    "${FULLMAG_FEM_ROOT}/tests/mpi_exchange.cpp"
    "${FULLMAG_FEM_ROOT}/tests/mpi_poisson.cpp"
    "${FULLMAG_FEM_ROOT}/tests/mpi_llg.cpp"
    "${FULLMAG_FEM_ROOT}/tests/mpi_adaptive.cpp")
target_link_libraries(fem_mpi_exchange_contract PRIVATE fullmag_fem_cpu_distributed fullmag_cpu_mpi_worker)
foreach(case IN ITEMS shared_vertex_exchange air_only_rank permuted_element_ids
        poisson_dirichlet poisson_air_only_rank poisson_collective_reject
        rk4 rk4_air_only_rank rk4_collective_reject
        rk4_demag rk4_demag_air_only_rank rk4_demag_collective_reject
        rk4_100_steps rk4_uniform_precession
        rk45_accept rk45_air_only_rank rk45_retry rk45_endpoint_failure rk45_collective_reject)
    if(case STREQUAL "air_only_rank" OR case STREQUAL "poisson_air_only_rank" OR case STREQUAL "rk4_air_only_rank" OR case STREQUAL "rk4_demag_air_only_rank" OR case STREQUAL "rk45_air_only_rank" OR case STREQUAL "rk45_endpoint_failure")
        set(ranks 3)
    else()
        set(ranks 2)
    endif()
    string(REPLACE "_" "-" argument "${case}")
    add_test(NAME fem_mpi_${case}
        COMMAND ${CMAKE_COMMAND} -E env
            OMPI_ALLOW_RUN_AS_ROOT=1 OMPI_ALLOW_RUN_AS_ROOT_CONFIRM=1
            ${MPIEXEC_EXECUTABLE} ${MPIEXEC_NUMPROC_FLAG} ${ranks}
            ${MPIEXEC_PREFLAGS} $<TARGET_FILE:fem_mpi_exchange_contract> ${MPIEXEC_POSTFLAGS} --${argument})
    set_tests_properties(fem_mpi_${case} PROPERTIES TIMEOUT 60 PROCESSORS ${ranks})
endforeach()
