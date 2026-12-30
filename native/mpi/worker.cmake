# Each internal worker executable links one process owner. No production
# shared library takes ownership of this session.
add_library(fullmag_cpu_mpi_worker STATIC "${CMAKE_CURRENT_LIST_DIR}/runtime.cpp")
target_include_directories(fullmag_cpu_mpi_worker PUBLIC "${CMAKE_CURRENT_LIST_DIR}/../include")
target_link_libraries(fullmag_cpu_mpi_worker PUBLIC MPI::MPI_CXX Threads::Threads)
