# Internal qualification library only. Production dispatch remains gated.
add_library(fullmag_fem_cpu_distributed STATIC
    mesh.cpp
    exchange.cpp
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
add_executable(fem_mpi_exchange_contract "${FULLMAG_FEM_ROOT}/tests/mpi_exchange.cpp")
target_link_libraries(fem_mpi_exchange_contract PRIVATE fullmag_fem_cpu_distributed fullmag_cpu_mpi_worker)
foreach(case IN ITEMS shared_vertex_exchange air_only_rank permuted_element_ids)
    if(case STREQUAL "air_only_rank")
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
