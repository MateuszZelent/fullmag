# Share the CPU exchange executable and CTest cases between the early probe
# and the full FDM build. Neither target needs the CUDA FDM library.
# The FEM-only CI images have MPI but no distributed FFTW. Keep the existing
# exchange and mechanical MPI operators usable in those images. The dedicated
# CPU MPI qualification requests REQUIRED, including in its early build.
function(fullmag_find_fdm_fftw_mpi)
    if(TARGET fullmag_fftw_mpi)
        return()
    endif()
    find_path(FULLMAG_FFTW_MPI_INCLUDE_DIR fftw3-mpi.h)
    find_path(FULLMAG_FFTW_INCLUDE_DIR fftw3.h)
    find_library(FULLMAG_FFTW_MPI_LIBRARY NAMES fftw3_mpi)
    find_library(FULLMAG_FFTW_LIBRARY NAMES fftw3)
    if(NOT FULLMAG_FFTW_MPI_INCLUDE_DIR OR NOT FULLMAG_FFTW_INCLUDE_DIR OR
       NOT FULLMAG_FFTW_MPI_LIBRARY OR NOT FULLMAG_FFTW_LIBRARY)
        if("REQUIRED" IN_LIST ARGN)
            message(FATAL_ERROR "CPU MPI LLG requires fftw3-mpi.h, fftw3.h, libfftw3_mpi and libfftw3")
        endif()
        message(STATUS "FFTW MPI unavailable: FDM magnetics MPI exchange only, no distributed LLG")
        return()
    endif()
    add_library(fullmag_fftw_mpi INTERFACE)
    target_include_directories(fullmag_fftw_mpi INTERFACE
        "${FULLMAG_FFTW_MPI_INCLUDE_DIR}" "${FULLMAG_FFTW_INCLUDE_DIR}")
    target_link_libraries(fullmag_fftw_mpi INTERFACE "${FULLMAG_FFTW_MPI_LIBRARY}" "${FULLMAG_FFTW_LIBRARY}" MPI::MPI_CXX)
endfunction()

function(fullmag_add_fdm_mpi_sources target fdm_root)
    target_include_directories(${target} PRIVATE "${CMAKE_CURRENT_FUNCTION_LIST_DIR}/../include")
    target_link_libraries(${target} PRIVATE MPI::MPI_CXX)
    target_sources(${target} PRIVATE
        "${fdm_root}/cpu/distributed/grid.cpp"
        "${fdm_root}/cpu/distributed/halo.cpp"
        "${fdm_root}/cpu/distributed/exchange.cpp")
    if(TARGET fullmag_fftw_mpi)
        target_link_libraries(${target} PRIVATE fullmag_fftw_mpi)
        target_compile_definitions(${target} PRIVATE FULLMAG_FDM_HAS_FFTW_MPI=1)
        target_sources(${target} PRIVATE
            "${fdm_root}/cpu/distributed/llg.cpp"
            "${fdm_root}/cpu/distributed/newell.cpp"
            "${fdm_root}/cpu/distributed/demag_fft.cpp")
    endif()
endfunction()

function(fullmag_add_fdm_mpi_exchange fdm_root)
    add_executable(fdm_mpi_exchange_contract "${fdm_root}/tests/mpi_exchange.cpp")
    fullmag_add_fdm_mpi_sources(fdm_mpi_exchange_contract "${fdm_root}")
    target_compile_features(fdm_mpi_exchange_contract PRIVATE cxx_std_17)
    target_include_directories(fdm_mpi_exchange_contract PRIVATE "${fdm_root}/include")
    if(CMAKE_CXX_COMPILER_ID MATCHES "GNU|Clang")
        target_compile_options(fdm_mpi_exchange_contract PRIVATE -Wall -Wextra -Wpedantic -Werror)
    endif()
    if(MPIEXEC_EXECUTABLE)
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
    if(MPIEXEC_EXECUTABLE AND TARGET fullmag_fftw_mpi)
        foreach(ranks IN ITEMS 2 3)
            foreach(case IN ITEMS rk4_cut:--rk4 rk4_stale_halo:--stale adaptive_reject:--adaptive endpoint_failure:--failure
                    fft_film:--demag-film fft_film_far:--demag-film-far fft_3d:--demag-3d
                    demag_remote_impulse:--demag-remote fft_llg:--demag-llg newell_far_field:--newell-far
                    llg_operator_binding:--binding adaptive_one_rank:--adaptive-rank)
                string(REPLACE ":" ";" parts "${case}")
                list(GET parts 0 name)
                list(GET parts 1 mode)
                if(ranks EQUAL 3)
                    set(name "${name}_3")
                endif()
                add_test(NAME fdm_${name}
                    COMMAND ${MPIEXEC_EXECUTABLE} ${MPIEXEC_NUMPROC_FLAG} ${ranks}
                        ${MPIEXEC_PREFLAGS} $<TARGET_FILE:fdm_mpi_exchange_contract> ${MPIEXEC_POSTFLAGS} ${ranks} ${mode})
                set_tests_properties(fdm_${name} PROPERTIES PROCESSORS ${ranks} TIMEOUT 60)
            endforeach()
        endforeach()
    endif()
endfunction()
