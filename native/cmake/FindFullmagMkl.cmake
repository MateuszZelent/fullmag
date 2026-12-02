# Discover Intel oneMKL with strictly GNU OpenMP threading (C++17).
#
# Creates the global imported target `Fullmag::MklGnuThread` linking:
#   -Wl,--no-as-needed ${MKL_LP64} ${MKL_GNU_THREAD} ${MKL_CORE} -Wl,--as-needed
#   OpenMP::OpenMP_CXX
#
# On non-x86_64 architectures (such as aarch64/arm64), this module is a clean
# no-op that sets FULLMAG_WITH_MKL=0 and FULLMAG_MKL_FOUND=FALSE.
# Any configuration that references mkl_intel_thread or Intel's OpenMP runtime
# is rejected at configure time.

option(FULLMAG_REQUIRE_MKL
    "Fail CMake configuration on x86_64 if Intel oneMKL (GNU OpenMP) is unavailable" OFF)

function(_fullmag_mkl_reject_intel_omp_runtime value label)
    string(CONCAT _intel_omp_soname "lib" "i" "omp" "5")
    string(CONCAT _intel_omp_short "i" "omp" "5")
    string(TOLOWER "${value}" _lower)
    if(_lower MATCHES "${_intel_omp_soname}" OR
       _lower MATCHES "${_intel_omp_short}" OR
       _lower MATCHES "mkl_intel_thread")
        message(FATAL_ERROR
            "Fullmag oneMKL configuration rejected Intel OpenMP runtime in ${label}: ${value}. "
            "Only the GNU OpenMP threading layer (mkl_gnu_thread + libgomp) is permitted.")
    endif()
endfunction()

function(fullmag_find_mkl)
    set(FULLMAG_MKL_FOUND FALSE PARENT_SCOPE)
    set(FULLMAG_WITH_MKL 0 PARENT_SCOPE)

    # Non-x86_64 hosts (e.g. aarch64/arm64): clean no-op with FULLMAG_WITH_MKL=0.
    if(NOT CMAKE_SYSTEM_PROCESSOR MATCHES "^(x86_64|AMD64|amd64)$")
        message(STATUS
            "Fullmag oneMKL disabled on non-x86_64 architecture (${CMAKE_SYSTEM_PROCESSOR}); FULLMAG_WITH_MKL=0")
        return()
    endif()

    set(_mkl_root_explicit FALSE)
    set(_mkl_root "")
    if(DEFINED MKLROOT AND NOT "${MKLROOT}" STREQUAL "")
        set(_mkl_root "${MKLROOT}")
        set(_mkl_root_explicit TRUE)
    elseif(DEFINED ENV{MKLROOT} AND NOT "$ENV{MKLROOT}" STREQUAL "")
        set(_mkl_root "$ENV{MKLROOT}")
        set(_mkl_root_explicit TRUE)
    elseif(IS_DIRECTORY "/opt/intel/oneapi/mkl/latest")
        set(_mkl_root "/opt/intel/oneapi/mkl/latest")
    endif()

    if("${_mkl_root}" STREQUAL "")
        if(FULLMAG_REQUIRE_MKL)
            message(FATAL_ERROR
                "FULLMAG_REQUIRE_MKL=ON but MKLROOT is unset and /opt/intel/oneapi/mkl/latest does not exist")
        endif()
        message(STATUS "Fullmag oneMKL not configured (MKLROOT unset); FULLMAG_WITH_MKL=0")
        return()
    endif()

    if(NOT IS_DIRECTORY "${_mkl_root}")
        if(_mkl_root_explicit OR FULLMAG_REQUIRE_MKL)
            message(FATAL_ERROR "Configured MKLROOT directory does not exist: ${_mkl_root}")
        endif()
        message(STATUS "Fullmag oneMKL directory unavailable (${_mkl_root}); FULLMAG_WITH_MKL=0")
        return()
    endif()

    # Clear cached paths so changing -DMKLROOT=... always refreshes CMakeCache.txt.
    unset(FULLMAG_MKL_INCLUDE_DIR CACHE)
    unset(FULLMAG_MKL_INCLUDE_DIR)
    unset(FULLMAG_MKL_LP64_LIBRARY CACHE)
    unset(FULLMAG_MKL_LP64_LIBRARY)
    unset(FULLMAG_MKL_GNU_THREAD_LIBRARY CACHE)
    unset(FULLMAG_MKL_GNU_THREAD_LIBRARY)
    unset(FULLMAG_MKL_CORE_LIBRARY CACHE)
    unset(FULLMAG_MKL_CORE_LIBRARY)

    find_path(FULLMAG_MKL_INCLUDE_DIR
        NAMES mkl_pardiso.h
        PATHS "${_mkl_root}/include"
        NO_DEFAULT_PATH
    )
    set(_mkl_lib_search_dirs
        "${_mkl_root}/lib"
        "${_mkl_root}/lib/intel64"
    )
    find_library(FULLMAG_MKL_LP64_LIBRARY
        NAMES mkl_intel_lp64
        PATHS ${_mkl_lib_search_dirs}
        NO_DEFAULT_PATH
    )
    find_library(FULLMAG_MKL_GNU_THREAD_LIBRARY
        NAMES mkl_gnu_thread
        PATHS ${_mkl_lib_search_dirs}
        NO_DEFAULT_PATH
    )
    find_library(FULLMAG_MKL_CORE_LIBRARY
        NAMES mkl_core
        PATHS ${_mkl_lib_search_dirs}
        NO_DEFAULT_PATH
    )

    if(NOT FULLMAG_MKL_INCLUDE_DIR OR
       NOT EXISTS "${FULLMAG_MKL_INCLUDE_DIR}/mkl_spblas.h" OR
       NOT FULLMAG_MKL_LP64_LIBRARY OR
       NOT FULLMAG_MKL_GNU_THREAD_LIBRARY OR
       NOT FULLMAG_MKL_CORE_LIBRARY)
        if(_mkl_root_explicit OR FULLMAG_REQUIRE_MKL)
            message(FATAL_ERROR
                "Incomplete Intel oneMKL installation under MKLROOT=${_mkl_root}: "
                "include=${FULLMAG_MKL_INCLUDE_DIR}, "
                "lp64=${FULLMAG_MKL_LP64_LIBRARY}, "
                "gnu_thread=${FULLMAG_MKL_GNU_THREAD_LIBRARY}, "
                "core=${FULLMAG_MKL_CORE_LIBRARY}")
        endif()
        message(STATUS "Fullmag oneMKL incomplete under ${_mkl_root}; FULLMAG_WITH_MKL=0")
        return()
    endif()

    find_package(OpenMP REQUIRED COMPONENTS CXX)

    set(MKL_LP64 "${FULLMAG_MKL_LP64_LIBRARY}")
    set(MKL_GNU_THREAD "${FULLMAG_MKL_GNU_THREAD_LIBRARY}")
    set(MKL_CORE "${FULLMAG_MKL_CORE_LIBRARY}")

    # Configuration-time guard rejecting Intel OpenMP runtime linkage.
    _fullmag_mkl_reject_intel_omp_runtime("${MKL_LP64}" "MKL_LP64")
    _fullmag_mkl_reject_intel_omp_runtime("${MKL_GNU_THREAD}" "MKL_GNU_THREAD")
    _fullmag_mkl_reject_intel_omp_runtime("${MKL_CORE}" "MKL_CORE")
    _fullmag_mkl_reject_intel_omp_runtime("${OpenMP_CXX_LIBRARIES}" "OpenMP_CXX_LIBRARIES")
    _fullmag_mkl_reject_intel_omp_runtime("${OpenMP_CXX_FLAGS}" "OpenMP_CXX_FLAGS")

    if(UNIX AND NOT APPLE)
        find_program(_fullmag_readelf readelf)
        if(_fullmag_readelf)
            foreach(_mkl_lib IN ITEMS "${MKL_LP64}" "${MKL_GNU_THREAD}" "${MKL_CORE}")
                get_filename_component(_mkl_lib_real "${_mkl_lib}" REALPATH)
                execute_process(
                    COMMAND "${_fullmag_readelf}" -d "${_mkl_lib_real}"
                    RESULT_VARIABLE _readelf_rc
                    OUTPUT_VARIABLE _readelf_out
                    ERROR_VARIABLE _readelf_err
                )
                if(NOT _readelf_rc EQUAL 0)
                    message(FATAL_ERROR
                        "Failed to inspect ELF dynamic section of ${_mkl_lib_real}: ${_readelf_err}")
                endif()
                _fullmag_mkl_reject_intel_omp_runtime("${_readelf_out}" "ELF NEEDED of ${_mkl_lib_real}")
            endforeach()
        endif()
    endif()

    if(NOT TARGET Fullmag::MklGnuThread)
        add_library(Fullmag::MklGnuThread INTERFACE IMPORTED GLOBAL)
    endif()

    set_target_properties(Fullmag::MklGnuThread PROPERTIES
        INTERFACE_INCLUDE_DIRECTORIES "${FULLMAG_MKL_INCLUDE_DIR}"
        INTERFACE_COMPILE_FEATURES "cxx_std_17"
    )

    if(UNIX AND NOT APPLE)
        # Keep GNU OpenMP (libgomp) pinned inside --no-as-needed alongside MKL:
        # libmkl_gnu_thread.so leaves GOMP_* symbols unbound for the host runtime,
        # and CMake deduplicates repeated OpenMP::OpenMP_CXX file paths across
        # target_link_libraries, which would otherwise leave libgomp.so before
        # --no-as-needed and let GNU ld drop it under --as-needed.
        set(_fullmag_mkl_gomp_flag "")
        if("${OpenMP_CXX_LIBRARIES}" MATCHES "gomp" OR CMAKE_CXX_COMPILER_ID STREQUAL "GNU")
            set(_fullmag_mkl_gomp_flag "-Wl,--no-as-needed,-lgomp;")
        endif()
        set_target_properties(Fullmag::MklGnuThread PROPERTIES
            INTERFACE_LINK_LIBRARIES
                "-Wl,--no-as-needed;${MKL_LP64};${MKL_GNU_THREAD};${MKL_CORE};${_fullmag_mkl_gomp_flag}-Wl,--as-needed;OpenMP::OpenMP_CXX;${CMAKE_DL_LIBS};m"
        )
    else()
        set_target_properties(Fullmag::MklGnuThread PROPERTIES
            INTERFACE_LINK_LIBRARIES
                "${MKL_LP64};${MKL_GNU_THREAD};${MKL_CORE};OpenMP::OpenMP_CXX"
        )
    endif()

    set(FULLMAG_MKL_FOUND TRUE PARENT_SCOPE)
    set(FULLMAG_WITH_MKL 1 PARENT_SCOPE)
    message(STATUS
        "Fullmag oneMKL enabled (GNU OpenMP threading): root=${_mkl_root}, "
        "lp64=${MKL_LP64}, gnu_thread=${MKL_GNU_THREAD}, core=${MKL_CORE}")
endfunction()
