ARG FULLMAG_CUDA_BASE_IMAGE="nvidia/cuda:12.4.1-devel-ubuntu20.04"
ARG FULLMAG_CUDA_BASE_IMAGE_DIGEST=""

FROM ${FULLMAG_CUDA_BASE_IMAGE} AS cuda-base-normalized

ARG FULLMAG_CUDA_BASE_IMAGE
ARG FULLMAG_CUDA_BASE_IMAGE_DIGEST
ENV FULLMAG_CUDA_BASE_IMAGE=${FULLMAG_CUDA_BASE_IMAGE}
ENV FULLMAG_CUDA_BASE_IMAGE_DIGEST=${FULLMAG_CUDA_BASE_IMAGE_DIGEST}

SHELL ["/bin/bash", "-o", "pipefail", "-c"]

RUN if [[ -n "${FULLMAG_CUDA_BASE_IMAGE_DIGEST}" ]]; then \
      expected_digest="${FULLMAG_CUDA_BASE_IMAGE_DIGEST#sha256:}"; \
      [[ "${expected_digest}" =~ ^[0-9a-fA-F]{64}$ ]] || { echo "FULLMAG_CUDA_BASE_IMAGE_DIGEST must be a 64-hex SHA-256" >&2; exit 2; }; \
      [[ "${FULLMAG_CUDA_BASE_IMAGE}" == *@sha256:* ]] || { echo "FULLMAG_CUDA_BASE_IMAGE_DIGEST requires a matching @sha256 FROM reference" >&2; exit 2; }; \
      actual_digest="${FULLMAG_CUDA_BASE_IMAGE##*@sha256:}"; \
      [[ "${actual_digest}" == "${expected_digest}" ]] || { echo "FULLMAG_CUDA_BASE_IMAGE_DIGEST does not match the FROM reference" >&2; exit 2; }; \
    fi
COPY --chmod=755 docker/fem-gpu/normalize_cuda_dpkg_lists.sh /usr/local/sbin/
RUN /usr/local/sbin/normalize_cuda_dpkg_lists.sh && \
    if [[ -f /var/lib/dpkg/info/.fullmag-cuda-dpkg-reinstall-required ]]; then \
      reinstall_packages=( \
        cuda-libraries-12-4 cuda-nvrtc-12-4 cuda-nvtx-12-4 cuda-opencl-12-4 \
        libcublas-12-4 libcufft-12-4 libcufile-12-4 libcurand-12-4 \
        libcusolver-12-4 libcusparse-12-4 libnccl2 libnpp-12-4 \
        libnvfatbin-12-4 libnvjitlink-12-4 libnvjpeg-12-4 \
      ) && \
      reinstall_specs=() && \
      for package in "${reinstall_packages[@]}"; do \
        reinstall_specs+=("${package}=$(dpkg-query -W -f='${Version}' "${package}")"); \
      done && \
      apt-get update && \
      apt-get install -y --no-install-recommends --reinstall "${reinstall_specs[@]}" && \
      rm /var/lib/dpkg/info/.fullmag-cuda-dpkg-reinstall-required && \
      rm -rf /var/lib/apt/lists/*; \
    fi && \
    rm /usr/local/sbin/normalize_cuda_dpkg_lists.sh

COPY --chmod=755 docker/fem-gpu/nvidia-entrypoint/nvidia_entrypoint.sh /opt/nvidia/nvidia_entrypoint.sh
COPY --chmod=644 docker/fem-gpu/nvidia-entrypoint/entrypoint.d/ /opt/nvidia/entrypoint.d/

FROM cuda-base-normalized AS deps

SHELL ["/bin/bash", "-o", "pipefail", "-c"]

ARG FULLMAG_CUDA_ARCHITECTURES="80-real;89-real;90-real;90-virtual"
ARG FULLMAG_HYPRE_GPU_ARCHITECTURES="60 70 80 89 90"
ENV DEBIAN_FRONTEND=noninteractive
ENV CMAKE_VERSION=3.30.5
ENV PNPM_VERSION=10.8.1
ENV RUST_TOOLCHAIN=nightly
ENV MFEM_REF=v4.10
ENV MFEM_SOURCE_COMMIT=d964264cdb9a13e94a201b6c236c7721e0c8765f
ENV LIBCEED_SOURCE_COMMIT=4018a20a98d451fac24765d3ddb936861647ce8d
ENV HYPRE_SOURCE_COMMIT=9dc9e18aed6a945a95f966e57daacfb1c269f6ec
ENV UMPIRE_SOURCE_COMMIT=abd729f40064175e999a83d11d6b073dac4c01d2
ENV PETSC_SOURCE_COMMIT=1467453aedb62826efc970ceafc4bd6dab8229ab
ENV SLEPC_SOURCE_COMMIT=4c754d7d3ae067837670828a304512798334fb3a
ENV LIBCEED_REF=v0.12.0
ENV HYPRE_REF=v3.1.0
ENV PETSC_REF=v3.24.6
ENV SLEPC_REF=v3.24.3
ENV METIS_REF=v5.1.0-p12
ENV METIS_SOURCE_COMMIT=69fb26dd042836aa16f26fb939b540c5ca71133d
ENV PARMETIS_REF=v4.0.3-p9
ENV PARMETIS_SOURCE_COMMIT=f5e3aab04fd5fe6e09fa02f885c1c29d349f9f8b
ENV METIS_PREFIX=/opt/fullmag-metis
ENV INSTALL_PREFIX=/opt/fullmag-deps
ENV CUDA_HOME=/usr/local/cuda
ENV CUDA_PATH=/usr/local/cuda
ENV CC=gcc
ENV CXX=g++
ENV FC=gfortran
ENV NVCC=/usr/local/cuda/bin/nvcc
ENV PATH=/usr/local/cuda/bin:${INSTALL_PREFIX}/bin:/root/.cargo/bin:$PATH
ENV LD_LIBRARY_PATH=/usr/local/cuda/lib64:${INSTALL_PREFIX}/lib:${LD_LIBRARY_PATH}
ENV FULLMAG_FEM_MFEM_DEVICE=ceed-cuda:/gpu/cuda/shared
ENV FULLMAG_CUDA_ARCHITECTURES=${FULLMAG_CUDA_ARCHITECTURES}
ENV FULLMAG_HYPRE_GPU_ARCHITECTURES=${FULLMAG_HYPRE_GPU_ARCHITECTURES}
ENV CMAKE_PREFIX_PATH=${INSTALL_PREFIX}:${CMAKE_PREFIX_PATH}
ENV PKG_CONFIG_PATH=${INSTALL_PREFIX}/lib/pkgconfig:${INSTALL_PREFIX}/lib64/pkgconfig:${PKG_CONFIG_PATH}

RUN apt-get update && apt-get install -y --no-install-recommends \
    bash \
    build-essential \
    ca-certificates \
    curl \
    gfortran \
    git \
    libblas-dev \
    liblapack-dev \
    openmpi-bin \
    libopenmpi-dev \
    ninja-build \
    pkg-config \
    python3 \
    python3-dev \
    python3-pip \
    python3-venv \
    wget \
    && rm -rf /var/lib/apt/lists/*

RUN pip3 install --no-cache-dir cmake==${CMAKE_VERSION}

RUN curl https://sh.rustup.rs -sSf | bash -s -- -y --default-toolchain nightly

COPY --chmod=755 docker/fem-gpu/write_dependency_versions.py /usr/local/sbin/fullmag-write-dependency-versions.py

WORKDIR /tmp/build

RUN git clone --depth 1 --branch ${MFEM_REF} https://github.com/mfem/mfem.git && \
    test "$(git -C mfem rev-parse HEAD)" = "${MFEM_SOURCE_COMMIT}"
RUN git clone --depth 1 --branch ${LIBCEED_REF} https://github.com/CEED/libCEED.git /tmp/build/libCEED && \
    test "$(git -C /tmp/build/libCEED rev-parse HEAD)" = "${LIBCEED_SOURCE_COMMIT}"

ARG FULLMAG_LIBCEED_CUDA_ARCHITECTURE=""
RUN ceed_cuda_args=(); \
    if [ -n "$FULLMAG_LIBCEED_CUDA_ARCHITECTURE" ]; then \
      [[ "$FULLMAG_LIBCEED_CUDA_ARCHITECTURE" =~ ^[1-9][0-9]{1,2}(;[1-9][0-9]{1,2})*$ ]] || exit 1; \
      IFS=';' read -r -a ceed_archs <<< "$FULLMAG_LIBCEED_CUDA_ARCHITECTURE"; \
      ceed_arch_spec=""; \
      declare -A ceed_seen=(); \
      for arch in "${ceed_archs[@]}"; do \
        [[ -z "${ceed_seen[$arch]+x}" ]] || exit 1; \
        ceed_seen["$arch"]=1; \
        if [ -z "$ceed_arch_spec" ]; then \
          ceed_arch_spec="compute_${arch} --gpu-code=sm_${arch}"; \
        else \
          ceed_arch_spec="${ceed_arch_spec} -gencode arch=compute_${arch},code=sm_${arch}"; \
        fi; \
      done; \
      ceed_cuda_args=("CUDA_ARCH=${ceed_arch_spec}"); \
    fi; \
    make -C /tmp/build/libCEED CUDA_DIR=${CUDA_HOME} "${ceed_cuda_args[@]}" -j"$(nproc)" && \
    make -C /tmp/build/libCEED CUDA_DIR=${CUDA_HOME} "${ceed_cuda_args[@]}" install prefix=${INSTALL_PREFIX}

# S10: Build hypre (serial + CUDA) -- required for CG+AMG Poisson solver
ENV UMPIRE_REF=v2024.07.0
ARG FULLMAG_HYPRE_MEMORY_VARIANT="baseline"
ENV FULLMAG_HYPRE_MEMORY_VARIANT=${FULLMAG_HYPRE_MEMORY_VARIANT}
RUN if [ "${FULLMAG_HYPRE_MEMORY_VARIANT}" = "umpire" ]; then \
      umpire_cuda_archs="${FULLMAG_HYPRE_GPU_ARCHITECTURES// /;}"; \
      git clone --depth 1 --branch "${UMPIRE_REF}" --recursive \
        https://github.com/LLNL/Umpire.git /tmp/build/umpire && \
      test "$(git -C /tmp/build/umpire rev-parse HEAD)" = "${UMPIRE_SOURCE_COMMIT}"; \
      cmake -S /tmp/build/umpire -B /tmp/build/umpire/build -G Ninja \
        -DCMAKE_BUILD_TYPE=Release \
        -DCMAKE_INSTALL_PREFIX=${INSTALL_PREFIX} \
        -DCMAKE_INSTALL_LIBDIR=lib \
        -DBUILD_SHARED_LIBS=ON \
        -DUMPIRE_ENABLE_C=ON \
        -DUMPIRE_ENABLE_TOOLS=OFF \
        -DENABLE_CUDA=ON \
        -DENABLE_HIP=OFF \
        -DENABLE_BENCHMARKS=OFF \
        -DENABLE_EXAMPLES=OFF \
        -DENABLE_DOCS=OFF \
        -DENABLE_TESTS=OFF \
        -DCMAKE_CUDA_ARCHITECTURES="${umpire_cuda_archs}"; \
      cmake --build /tmp/build/umpire/build -j"$(nproc)"; \
      cmake --install /tmp/build/umpire/build; \
    fi

RUN git clone --depth 1 --branch ${HYPRE_REF} https://github.com/hypre-space/hypre.git /tmp/build/hypre && \
    test "$(git -C /tmp/build/hypre rev-parse HEAD)" = "${HYPRE_SOURCE_COMMIT}" && \
    cd /tmp/build/hypre/src && \
    base_flags=( \
      --prefix=${INSTALL_PREFIX} \
      --enable-shared \
      --with-openmp \
      --with-cuda \
      --with-gpu-arch="${FULLMAG_HYPRE_GPU_ARCHITECTURES}" \
    ) && \
    case "${FULLMAG_HYPRE_MEMORY_VARIANT}" in \
      baseline) variant_flags=(--without-umpire) ;; \
      umpire) variant_flags=( \
        --with-umpire \
        --with-umpire-device \
        --with-umpire-include=${INSTALL_PREFIX}/include \
        --with-umpire-lib-dirs=${INSTALL_PREFIX}/lib \
        --with-umpire-libs="umpire camp" \
      ) ;; \
      cuda_async) variant_flags=(--without-umpire --enable-device-malloc-async) ;; \
      thrust_async) variant_flags=(--without-umpire --enable-thrust-async) ;; \
      *) echo "unsupported FULLMAG_HYPRE_MEMORY_VARIANT=${FULLMAG_HYPRE_MEMORY_VARIANT}" >&2; exit 2 ;; \
    esac && \
    configure_help="$(./configure --help)" && \
    for flag in "${variant_flags[@]}"; do \
      option="${flag%%=*}"; \
      if [[ "${option}" == --with-* || "${option}" == --enable-* ]] && \
         ! grep -Fq -- "${option}" <<<"${configure_help}"; then \
        echo "required HYPRE configure flag is unavailable: ${option}" >&2; \
        exit 2; \
      fi; \
    done && \
    configure_flags=("${base_flags[@]}" "${variant_flags[@]}") && \
    CC=mpicc CXX=mpicxx FC=mpifort ./configure "${configure_flags[@]}" && \
    make -j"$(nproc)" && \
    make install && \
    mkdir -p ${INSTALL_PREFIX}/share/fullmag && \
    HYPRE_MEMORY_VARIANT="${FULLMAG_HYPRE_MEMORY_VARIANT}" \
    HYPRE_GPU_ARCHITECTURES="${FULLMAG_HYPRE_GPU_ARCHITECTURES}" \
    HYPRE_CONFIGURE_FLAGS="$(python3 -c 'import json,sys; print(json.dumps(sys.argv[1:]))' "${configure_flags[@]}")" \
    python3 -c 'import hashlib,json,os,re,sys; from pathlib import Path; p=Path(os.environ["INSTALL_PREFIX"])/"include/HYPRE_config.h"; s=p.read_text(); names=("HYPRE_USING_UMPIRE","HYPRE_USING_UMPIRE_DEVICE","HYPRE_USING_DEVICE_MALLOC_ASYNC","HYPRE_USING_THRUST_ASYNC"); macros={n: bool(re.search(r"^#define\s+"+re.escape(n)+r"\s+1(?:\s|$)",s,re.M)) for n in names}; v=os.environ["HYPRE_MEMORY_VARIANT"]; expected={"baseline":{"HYPRE_USING_UMPIRE":False,"HYPRE_USING_UMPIRE_DEVICE":False,"HYPRE_USING_DEVICE_MALLOC_ASYNC":False,"HYPRE_USING_THRUST_ASYNC":False},"umpire":{"HYPRE_USING_UMPIRE":True,"HYPRE_USING_UMPIRE_DEVICE":True,"HYPRE_USING_DEVICE_MALLOC_ASYNC":False,"HYPRE_USING_THRUST_ASYNC":False},"cuda_async":{"HYPRE_USING_UMPIRE":False,"HYPRE_USING_UMPIRE_DEVICE":False,"HYPRE_USING_DEVICE_MALLOC_ASYNC":True,"HYPRE_USING_THRUST_ASYNC":False},"thrust_async":{"HYPRE_USING_UMPIRE":False,"HYPRE_USING_UMPIRE_DEVICE":False,"HYPRE_USING_DEVICE_MALLOC_ASYNC":False,"HYPRE_USING_THRUST_ASYNC":True}}[v]; (macros==expected) or sys.exit(f"hypre memory variant macro mismatch for {v}: expected={expected} observed={macros}"); out={"hypre_gpu_architectures":os.environ["HYPRE_GPU_ARCHITECTURES"],"hypre_memory_variant":v,"hypre_configure_flags":json.loads(os.environ["HYPRE_CONFIGURE_FLAGS"]),"hypre_config_macros":macros,"hypre_config_header_sha256":hashlib.sha256(p.read_bytes()).hexdigest()}; q=Path(os.environ["INSTALL_PREFIX"])/"share/fullmag/hypre-build-metadata.json"; q.write_text(json.dumps(out,indent=2,sort_keys=True)+chr(10))'

# Build METIS 5 and ParMETIS into a neutral, CUDA-free prefix (/opt/fullmag-metis)
# before both MFEM prefixes and both PETSc builds so /opt/fullmag-mfem-cpu stays
# completely isolated from /opt/fullmag-deps and shares one ABI-consistent METIS/ParMETIS.
RUN set -eu; \
    git clone --depth 1 --branch "${METIS_REF}" https://bitbucket.org/petsc/pkg-metis.git /tmp/build/metis && \
    test "$(git -C /tmp/build/metis rev-parse HEAD)" = "${METIS_SOURCE_COMMIT}" && \
    git clone --depth 1 --branch "${PARMETIS_REF}" https://bitbucket.org/petsc/pkg-parmetis.git /tmp/build/parmetis && \
    test "$(git -C /tmp/build/parmetis rev-parse HEAD)" = "${PARMETIS_SOURCE_COMMIT}" && \
    env -u LD_LIBRARY_PATH -u CMAKE_PREFIX_PATH -u PKG_CONFIG_PATH \
      cmake -S /tmp/build/metis -B /tmp/build/metis/build -G Ninja \
        -DCMAKE_BUILD_TYPE=Release \
        -DCMAKE_C_COMPILER=gcc \
        -DCMAKE_POSITION_INDEPENDENT_CODE=ON \
        -DCMAKE_INSTALL_PREFIX="${METIS_PREFIX}" \
        -DCMAKE_INSTALL_RPATH="${METIS_PREFIX}/lib" \
        -DGKLIB_PATH=/tmp/build/metis/GKlib \
        -DGKRAND=1 \
        -DSHARED=1 \
        -DMATH_LIB=-lm && \
    env -u LD_LIBRARY_PATH -u CMAKE_PREFIX_PATH -u PKG_CONFIG_PATH \
      cmake --build /tmp/build/metis/build -j"$(nproc)" && \
    env -u LD_LIBRARY_PATH -u CMAKE_PREFIX_PATH -u PKG_CONFIG_PATH \
      cmake --install /tmp/build/metis/build && \
    env -u LD_LIBRARY_PATH -u CMAKE_PREFIX_PATH -u PKG_CONFIG_PATH \
      cmake -S /tmp/build/parmetis -B /tmp/build/parmetis/build -G Ninja \
        -DCMAKE_BUILD_TYPE=Release \
        -DCMAKE_C_COMPILER=mpicc \
        -DCMAKE_C_FLAGS="-O3 -fPIC" \
        -DCMAKE_POSITION_INDEPENDENT_CODE=ON \
        -DCMAKE_INSTALL_PREFIX="${METIS_PREFIX}" \
        -DCMAKE_INSTALL_RPATH="${METIS_PREFIX}/lib" \
        -DGKLIB_PATH=/tmp/build/parmetis/headers \
        -DMETIS_PATH="${METIS_PREFIX}" \
        -DGKRAND=1 \
        -DSHARED=1 && \
    env -u LD_LIBRARY_PATH -u CMAKE_PREFIX_PATH -u PKG_CONFIG_PATH \
      cmake --build /tmp/build/parmetis/build -j"$(nproc)" && \
    env -u LD_LIBRARY_PATH -u CMAKE_PREFIX_PATH -u PKG_CONFIG_PATH \
      cmake --install /tmp/build/parmetis/build && \
    chmod -R a+rX "${METIS_PREFIX}" && \
    printf '%s\n' "${METIS_PREFIX}/lib" > /etc/ld.so.conf.d/fullmag-metis.conf && \
    ldconfig && \
    test -r "${METIS_PREFIX}/include/metis.h" && \
    test -r "${METIS_PREFIX}/include/parmetis.h" && \
    for lib in "${METIS_PREFIX}/lib/libmetis.so" "${METIS_PREFIX}/lib/libparmetis.so"; do \
      test -r "${lib}"; \
      ldd_out="$(ldd "${lib}")"; \
      test -n "${ldd_out}"; \
      [[ "${ldd_out}" != *"not found"* && "${ldd_out}" != *"cuda"* && "${ldd_out}" != *"/opt/fullmag-deps"* ]]; \
    done

# Layer order follows build cost and dependency edges, not topic.  Neither
# MFEM installation uses PETSc or SLEPc (MFEM_USE_PETSC/SLEPC stay off), so
# both MFEM prefixes are built before PETSc: a PETSc/SLEPc configuration
# change then reuses the cached MFEM CUDA layer, which is the slowest step.
# GCC 11 ICEs during GIMPLE SRA on multiple NVCC host stubs (vecdiv and
# vecconvection). Keep the workaround private to MFEM's CUDA host compiler.
RUN test -s /tmp/build/mfem/CMakeLists.txt && \
    printf '%s\n' '' \
      'if(MFEM_USE_CUDA AND CMAKE_CXX_COMPILER_ID STREQUAL "GNU" AND CMAKE_CXX_COMPILER_VERSION MATCHES "^11[.]")' \
      '  target_compile_options(mfem PRIVATE "$<$<COMPILE_LANGUAGE:CUDA>:-Xcompiler=-fno-tree-sra>")' \
      'endif()' >> /tmp/build/mfem/CMakeLists.txt

ARG FULLMAG_MFEM_BUILD_JOBS=1
# Opt-in DEV tradeoff: faster MFEM GPU compilation may reduce kernel performance.
# Keep 0 compatible with the default/release CUDA toolchain.
ARG FULLMAG_MFEM_CUDA_FAST_COMPILE=0
ENV FULLMAG_MFEM_CUDA_FAST_COMPILE=${FULLMAG_MFEM_CUDA_FAST_COMPILE}
RUN [[ "${FULLMAG_MFEM_BUILD_JOBS}" =~ ^[1-9][0-9]*$ ]] && \
    case "${FULLMAG_MFEM_CUDA_FAST_COMPILE}" in \
      0|min|mid|max) ;; \
      *) echo "FULLMAG_MFEM_CUDA_FAST_COMPILE must be 0, min, mid or max" >&2; exit 2 ;; \
    esac && \
    cuda_compile_flags=() && \
    if [[ "${FULLMAG_MFEM_CUDA_FAST_COMPILE}" != 0 ]]; then \
      if ! nvcc_help="$(nvcc --help)"; then \
        echo "Cannot inspect NVCC support for --Ofast-compile" >&2; exit 2; \
      fi && \
      if [[ "${nvcc_help}" != *"--Ofast-compile"* ]]; then \
        echo "Selected NVCC does not support --Ofast-compile; select a supporting toolkit or FULLMAG_MFEM_CUDA_FAST_COMPILE=0" >&2; exit 2; \
      fi && \
      cuda_compile_flags=("-DCMAKE_CUDA_FLAGS=--Ofast-compile=${FULLMAG_MFEM_CUDA_FAST_COMPILE}"); \
    fi && \
    cmake -S /tmp/build/mfem -B /tmp/build/mfem/build \
      -G Ninja \
      -DCMAKE_BUILD_TYPE=Release \
      -DCMAKE_CXX_STANDARD=17 \
      -DCMAKE_INSTALL_PREFIX=${INSTALL_PREFIX} \
      -DBUILD_SHARED_LIBS=ON \
      -DCMAKE_POSITION_INDEPENDENT_CODE=ON \
      -DMFEM_USE_MPI=YES \
      -DMFEM_USE_OPENMP=YES \
      -DMFEM_USE_METIS=YES \
      -DMFEM_USE_METIS_5=YES \
      -DMETIS_DIR=/opt/fullmag-metis \
      -DMFEM_USE_CUDA=YES \
      -DCMAKE_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES}" \
      -DMFEM_USE_CEED=YES \
      -DCEED_DIR=${INSTALL_PREFIX} \
      -DMFEM_USE_HYPRE=YES \
      -DHYPRE_DIR=${INSTALL_PREFIX} \
      -DMFEM_ENABLE_TESTING=OFF "${cuda_compile_flags[@]}" && \
    cmake --build /tmp/build/mfem/build --target mfem -j"${FULLMAG_MFEM_BUILD_JOBS}" && \
    cmake --install /tmp/build/mfem/build

# CPU-prefix compilation (HYPRE, libCEED, MFEM, PETSc, SLEPc) needs far less
# memory per job than MFEM CUDA templates, so it has its own bound.
ARG FULLMAG_CPU_DEPENDENCY_BUILD_JOBS=2
RUN [[ "${FULLMAG_CPU_DEPENDENCY_BUILD_JOBS}" =~ ^[1-9][0-9]*$ ]] || \
    { echo "FULLMAG_CPU_DEPENDENCY_BUILD_JOBS must be a positive integer" >&2; exit 2; }

# CUDA-free MFEM requires a matching CUDA-free HYPRE; retain the GPU prefix.
RUN cmake -S /tmp/build/hypre/src -B /tmp/build/hypre/build-cpu -G Ninja \
      -DCMAKE_BUILD_TYPE=Release -DCMAKE_INSTALL_PREFIX=/opt/fullmag-mfem-cpu \
      -DBUILD_SHARED_LIBS=ON -DHYPRE_ENABLE_MPI=ON -DHYPRE_ENABLE_OPENMP=ON \
      -DHYPRE_ENABLE_CUDA=OFF -DHYPRE_BUILD_TESTS=OFF -DHYPRE_BUILD_EXAMPLES=OFF && \
    cmake --build /tmp/build/hypre/build-cpu -j"${FULLMAG_CPU_DEPENDENCY_BUILD_JOBS}" && \
    cmake --install /tmp/build/hypre/build-cpu

# Keep the complete CPU dependency closure separate, including PETSc/SLEPc.
# A CUDA-free MFEM alone is insufficient when PETSc still links CUDA HYPRE.
# Separate source trees avoid reusing GPU objects or generated configuration.
RUN git clone --no-hardlinks /tmp/build/libCEED /tmp/build/libCEED-cpu && \
    test "$(git -C /tmp/build/libCEED-cpu rev-parse HEAD)" = "${LIBCEED_SOURCE_COMMIT}" && \
    make -C /tmp/build/libCEED-cpu CUDA_DIR= ROCM_DIR= SYCL_DIR= MAGMA_DIR= -j"${FULLMAG_CPU_DEPENDENCY_BUILD_JOBS}" && \
    make -C /tmp/build/libCEED-cpu CUDA_DIR= ROCM_DIR= SYCL_DIR= MAGMA_DIR= \
      install prefix=/opt/fullmag-mfem-cpu

# GCC 11 also crashes during SRA on the host-only dgtrace integrator.
# Configure the workaround here so CPU changes preserve the CUDA build.
RUN test -s /tmp/build/mfem/CMakeLists.txt && \
    printf '%s\n' '' \
      'if(NOT MFEM_USE_CUDA AND CMAKE_CXX_COMPILER_ID STREQUAL "GNU" AND CMAKE_CXX_COMPILER_VERSION MATCHES "^11[.]")' \
      '  target_compile_options(mfem PRIVATE "$<$<COMPILE_LANGUAGE:CXX>:-fno-tree-sra>")' \
      'endif()' >> /tmp/build/mfem/CMakeLists.txt

# The CPU FEM client is compiled with the host C++ compiler. Keep its MFEM
# headers and library in a separate, CUDA-free prefix so SparseMatrix has the
# same layout on both sides of the ABI. The GPU installation above is intact.
RUN cmake -S /tmp/build/mfem -B /tmp/build/mfem/build-cpu -G Ninja \
      -DCMAKE_BUILD_TYPE=Release \
      -DCMAKE_CXX_STANDARD=17 \
      -DCMAKE_INSTALL_PREFIX=/opt/fullmag-mfem-cpu \
      -DCMAKE_PREFIX_PATH=/opt/fullmag-mfem-cpu \
      -DBUILD_SHARED_LIBS=ON \
      -DCMAKE_POSITION_INDEPENDENT_CODE=ON \
      -DMFEM_USE_MPI=YES \
      -DMFEM_USE_OPENMP=YES \
      -DMFEM_USE_METIS=YES \
      -DMFEM_USE_METIS_5=YES \
      -DMETIS_DIR=/opt/fullmag-metis \
      -DMFEM_USE_CUDA=NO \
      -DMFEM_USE_CEED=YES \
      -DCEED_DIR=/opt/fullmag-mfem-cpu \
      -DHYPRE_DIR=/opt/fullmag-mfem-cpu \
      -DMFEM_ENABLE_TESTING=OFF && \
    cmake --build /tmp/build/mfem/build-cpu --target mfem -j"${FULLMAG_CPU_DEPENDENCY_BUILD_JOBS}" && \
    cmake --install /tmp/build/mfem/build-cpu

# Task 9 modal GPU contract: PETSc and SLEPc must use the same CUDA-enabled
# real/double dependency stack as MFEM and hypre.  Ubuntu's distro packages
# are CPU-only and bind a second, incompatible hypre, so build the qualified
# pair from source into the shared managed prefix.
COPY docker/fem-gpu/patches/petsc-3.24.6-multiarch-nvcc.diff /tmp/build/petsc-3.24.6-multiarch-nvcc.diff
ARG FULLMAG_PETSC_CUDA_ARCHITECTURES="80,89,90"
ENV FULLMAG_PETSC_CUDA_ARCHITECTURES=${FULLMAG_PETSC_CUDA_ARCHITECTURES}
# Sparse direct and dense kernels for both PETSc installations: MUMPS (with
# ScaLAPACK) and prebuilt METIS/ParMETIS from /opt/fullmag-metis for exact
# modal/mechanical direct solves and multi-constraint partitioning, plus
# OpenBLAS instead of reference netlib BLAS/LAPACK.
ARG FULLMAG_PETSC_EXTERNAL_PACKAGE_FLAGS="--download-openblas --with-metis-dir=/opt/fullmag-metis --with-parmetis-dir=/opt/fullmag-metis --download-scalapack --download-mumps"
ENV FULLMAG_PETSC_EXTERNAL_PACKAGE_FLAGS=${FULLMAG_PETSC_EXTERNAL_PACKAGE_FLAGS}
COPY --chmod=755 docker/fem-gpu/write_petsc_build_metadata.py /usr/local/sbin/fullmag-write-petsc-build-metadata.py
RUN git clone --depth 1 --branch ${PETSC_REF} https://gitlab.com/petsc/petsc.git /tmp/build/petsc && \
    test "$(git -C /tmp/build/petsc rev-parse HEAD)" = "${PETSC_SOURCE_COMMIT}" && \
    cd /tmp/build/petsc && \
    git apply /tmp/build/petsc-3.24.6-multiarch-nvcc.diff && \
    python3 ./configure \
      PETSC_ARCH=arch-linux-cuda \
      --prefix=${INSTALL_PREFIX} \
      --with-cc=mpicc \
      --with-cxx=mpicxx \
      --with-fc=mpifort \
      COPTFLAGS=-O3 \
      CXXOPTFLAGS=-O3 \
      FOPTFLAGS=-O3 \
      CUDAOPTFLAGS="-O3 -lineinfo" \
      --with-debugging=0 \
      --with-shared-libraries=1 \
      --with-scalar-type=real \
      --with-precision=double \
      --with-cuda=1 \
      --with-cuda-dir=${CUDA_HOME} \
      --with-cuda-arch="${FULLMAG_PETSC_CUDA_ARCHITECTURES}" \
      --with-hypre=1 \
      --with-hypre-dir=${INSTALL_PREFIX} \
      ${FULLMAG_PETSC_EXTERNAL_PACKAGE_FLAGS} && \
    make PETSC_DIR=/tmp/build/petsc PETSC_ARCH=arch-linux-cuda -j"$(nproc)" all && \
    make PETSC_DIR=/tmp/build/petsc PETSC_ARCH=arch-linux-cuda install && \
    python3 /usr/local/sbin/fullmag-write-petsc-build-metadata.py \
      --prefix "${INSTALL_PREFIX}" --require MUMPS METIS PARMETIS SCALAPACK OPENBLAS

COPY docker/fem-gpu/patches/slepc-3.24.3-krylov-residual-work.diff /tmp/build/slepc-3.24.3-krylov-residual-work.diff
RUN git clone --depth 1 --branch ${SLEPC_REF} https://gitlab.com/slepc/slepc.git /tmp/build/slepc && \
    test "$(git -C /tmp/build/slepc rev-parse HEAD)" = "${SLEPC_SOURCE_COMMIT}" && \
    cd /tmp/build/slepc && \
    git apply /tmp/build/slepc-3.24.3-krylov-residual-work.diff && \
    PETSC_DIR=${INSTALL_PREFIX} python3 ./configure --prefix=${INSTALL_PREFIX} && \
    make SLEPC_DIR=/tmp/build/slepc PETSC_DIR=${INSTALL_PREFIX} -j"$(nproc)" all && \
    make SLEPC_DIR=/tmp/build/slepc PETSC_DIR=${INSTALL_PREFIX} install

RUN git clone --no-hardlinks /tmp/build/petsc /tmp/build/petsc-cpu && \
    test "$(git -C /tmp/build/petsc-cpu rev-parse HEAD)" = "${PETSC_SOURCE_COMMIT}" && \
    cd /tmp/build/petsc-cpu && \
    PETSC_DIR=/tmp/build/petsc-cpu PETSC_ARCH=arch-linux-cpu \
    python3 ./configure \
      PETSC_ARCH=arch-linux-cpu \
      --prefix=/opt/fullmag-mfem-cpu \
      --with-cc=mpicc --with-cxx=mpicxx --with-fc=mpifort \
      COPTFLAGS=-O3 CXXOPTFLAGS=-O3 FOPTFLAGS=-O3 \
      --with-debugging=0 --with-shared-libraries=1 \
      --with-scalar-type=real --with-precision=double \
      --with-cuda=0 --with-hip=0 --with-sycl=0 --with-opencl=0 \
      --with-hypre=1 --with-hypre-dir=/opt/fullmag-mfem-cpu \
      ${FULLMAG_PETSC_EXTERNAL_PACKAGE_FLAGS} && \
    make PETSC_DIR=/tmp/build/petsc-cpu PETSC_ARCH=arch-linux-cpu -j"${FULLMAG_CPU_DEPENDENCY_BUILD_JOBS}" all && \
    make PETSC_DIR=/tmp/build/petsc-cpu PETSC_ARCH=arch-linux-cpu install && \
    python3 /usr/local/sbin/fullmag-write-petsc-build-metadata.py \
      --prefix /opt/fullmag-mfem-cpu --require MUMPS METIS PARMETIS SCALAPACK OPENBLAS

RUN git clone --no-hardlinks /tmp/build/slepc /tmp/build/slepc-cpu && \
    test "$(git -C /tmp/build/slepc-cpu rev-parse HEAD)" = "${SLEPC_SOURCE_COMMIT}" && \
    cd /tmp/build/slepc-cpu && \
    unset PETSC_ARCH && \
    env -u PETSC_ARCH SLEPC_DIR=/tmp/build/slepc-cpu PETSC_DIR=/opt/fullmag-mfem-cpu \
      python3 ./configure --prefix=/opt/fullmag-mfem-cpu && \
    env -u PETSC_ARCH SLEPC_DIR=/tmp/build/slepc-cpu PETSC_DIR=/opt/fullmag-mfem-cpu \
      make -j"${FULLMAG_CPU_DEPENDENCY_BUILD_JOBS}" all && \
    env -u PETSC_ARCH SLEPC_DIR=/tmp/build/slepc-cpu PETSC_DIR=/opt/fullmag-mfem-cpu \
      make install

RUN python3 /usr/local/sbin/fullmag-write-dependency-versions.py --phase deps --source-root /tmp/build --output "${INSTALL_PREFIX}/share/fullmag/dependency-versions.json" && \
    python3 -c 'import json,os,sys; from pathlib import Path; p=Path(sys.argv[1]); value=json.loads(p.read_text()); value["declared"].setdefault("mfem", {})["cuda_fast_compile"]=os.environ["FULLMAG_MFEM_CUDA_FAST_COMPILE"]; p.write_text(json.dumps(value,indent=2,sort_keys=True)+chr(10))' "${INSTALL_PREFIX}/share/fullmag/dependency-versions.json"

FROM cuda-base-normalized AS fem-gpu-dev

ARG FULLMAG_CUDA_ARCHITECTURES="80-real;89-real;90-real;90-virtual"
ARG NODE_VERSION=24.18.0
ARG NODE_SHA256_AMD64=55aa7153f9d88f28d765fcdad5ae6945b5c0f98a36881703817e4c450fa76742
ARG NODE_SHA256_ARM64=58c9520501f6ae2b52d5b210444e24b9d0c029a58c5011b797bc1fe7105886f6
ARG PYTHON_VERSION=3.10.21
ARG PYTHON_SHA256=a0da1e72132e950154eca0f6f47d5db828454700de20e5113667940d81e0db04
ENV CMAKE_VERSION=3.30.5
ENV NODE_VERSION=${NODE_VERSION}
ENV PYTHON_VERSION=${PYTHON_VERSION}
ENV PNPM_VERSION=10.8.1
ENV RUST_TOOLCHAIN=nightly

ENV DEBIAN_FRONTEND=noninteractive
ENV PNPM_HOME=/pnpm
ENV INSTALL_PREFIX=/opt/fullmag-deps
ENV CUDA_HOME=/usr/local/cuda
ENV CUDA_PATH=/usr/local/cuda
ENV PATH=/usr/local/cuda/bin:/root/.cargo/bin:${PNPM_HOME}:${INSTALL_PREFIX}/bin:${PATH}
ENV CMAKE_PREFIX_PATH=${INSTALL_PREFIX}:${CMAKE_PREFIX_PATH}
ENV LD_LIBRARY_PATH=/usr/local/cuda/lib64:${INSTALL_PREFIX}/lib:${LD_LIBRARY_PATH}
ENV PKG_CONFIG_PATH=${INSTALL_PREFIX}/lib/pkgconfig:${INSTALL_PREFIX}/lib64/pkgconfig:${PKG_CONFIG_PATH}
ENV PETSC_DIR=${INSTALL_PREFIX}
ENV SLEPC_DIR=${INSTALL_PREFIX}
ENV FULLMAG_FEM_MFEM_DEVICE=ceed-cuda:/gpu/cuda/shared
ENV FULLMAG_CUDA_ARCHITECTURES=${FULLMAG_CUDA_ARCHITECTURES}
# Build contract: require MFEM stack, CUDA backend, and libCEED so that
# `cargo build --features fem-gpu` inside this container never silently
# produces a stub backend.
ENV FULLMAG_USE_MFEM_STACK=ON
ENV FULLMAG_FEM_REQUIRE_GPU=1
ENV FULLMAG_FEM_REQUIRE_CEED=1

RUN apt-get update && \
    apt-get install -y --no-install-recommends \
    bash \
    build-essential \
    ca-certificates \
    clang \
    curl \
    git \
    libblas3 \
    libboost-dev \
    libbz2-dev \
    libffi-dev \
    libgl1 \
    libglu1-mesa \
    libhdf5-dev \
    liblapack3 \
    liblzma-dev \
    libopenmpi-dev \
    libreadline-dev \
    libsqlite3-dev \
    libsm6 \
    libssl-dev \
    libx11-6 \
    libxcursor1 \
    libxext6 \
    libxft2 \
    libxi6 \
    libxinerama1 \
    libxrender1 \
    pkg-config \
    python3 \
    python3-dev \
    python3-pip \
    python3-venv \
    xz-utils \
    zlib1g-dev \
    && architecture="$(dpkg --print-architecture)" \
    && case "${architecture}" in \
         amd64) node_arch="x64"; node_sha256="${NODE_SHA256_AMD64}" ;; \
         arm64) node_arch="arm64"; node_sha256="${NODE_SHA256_ARM64}" ;; \
         *) echo "Unsupported Node architecture: ${architecture}" >&2; exit 1 ;; \
       esac \
    && node_archive="node-v${NODE_VERSION}-linux-${node_arch}.tar.xz" \
    && curl -fsSLo "/tmp/${node_archive}" "https://nodejs.org/dist/v${NODE_VERSION}/${node_archive}" \
    && echo "${node_sha256}  /tmp/${node_archive}" | sha256sum -c - \
    && tar -xJf "/tmp/${node_archive}" -C /usr/local --strip-components=1 \
    && rm -f "/tmp/${node_archive}" \
    && rm -rf /var/lib/apt/lists/*

# CPython's ordinary build includes test extensions and the embedding test helper.
# The limited-API examples are outside TEST_MODULES and need Setup.local as well.
RUN python_archive="Python-${PYTHON_VERSION}.tar.xz" && \
    echo "Downloading pinned Python ${PYTHON_VERSION} (connect timeout 30s, attempt timeout 600s)" && \
    curl --connect-timeout 30 --max-time 600 --retry 2 --retry-delay 2 --retry-connrefused \
      -fsSLo "/tmp/${python_archive}" \
      "https://www.python.org/ftp/python/${PYTHON_VERSION}/${python_archive}" && \
    echo "${PYTHON_SHA256}  /tmp/${python_archive}" | sha256sum -c - && \
    mkdir -p /tmp/python-build && \
    tar -xJf "/tmp/${python_archive}" -C /tmp/python-build --strip-components=1 && \
    cd /tmp/python-build && \
    printf '%s\n' '*disabled*' xxlimited xxlimited_35 > Modules/Setup.local && \
    echo "Configuring pinned Python ${PYTHON_VERSION}" && \
    ./configure --prefix=/usr/local --enable-shared --with-ensurepip=install --disable-test-modules && \
    echo "Compiling pinned Python ${PYTHON_VERSION}" && \
    make -j"$(nproc)" -o Programs/_testembed && \
    make -o Programs/_testembed altinstall && \
    ldconfig && \
    ln -sfn /usr/local/bin/python3.10 /usr/local/bin/python3 && \
    ln -sfn /usr/local/bin/pip3.10 /usr/local/bin/pip3 && \
    python3 --version && \
    rm -rf /tmp/python-build "/tmp/${python_archive}"

RUN python3 -m pip install --no-cache-dir cmake==3.30.5
# Match the Gmsh version certified for coaxial v3 spacer meshes in CI.
RUN python3 -m pip install --no-cache-dir numpy 'gmsh==4.15.2' meshio trimesh 'manifold3d>=3,<4' scipy h5py zarr
RUN curl https://sh.rustup.rs -sSf | bash -s -- -y --default-toolchain nightly
RUN corepack enable && corepack prepare pnpm@${PNPM_VERSION} --activate

COPY --from=deps /opt/fullmag-deps /opt/fullmag-deps
COPY --from=deps /opt/fullmag-mfem-cpu /opt/fullmag-mfem-cpu
COPY --from=deps /opt/fullmag-metis /opt/fullmag-metis
RUN printf '%s\n' '/opt/fullmag-metis/lib' > /etc/ld.so.conf.d/fullmag-metis.conf && ldconfig
COPY docker/fem-gpu/write_dependency_versions.py /usr/local/sbin/fullmag-write-dependency-versions.py

# Nsight Systems/Compute are capture-time capabilities, not build prerequisites.
# The managed runtime must remain buildable when the optional profiler packages
# are absent; the capture harness performs its own bounded preflight instead.
RUN if command -v nsys >/dev/null 2>&1; then nsys --version; else echo "profiler tools are optional: nsys unavailable"; fi && \
    if command -v ncu >/dev/null 2>&1; then ncu --version; else echo "profiler tools are optional: ncu unavailable"; fi

# DOC-ANCHOR: antenna-surface-gmp-dev-package
# Keep exact-arithmetic packages after the cached native dependencies and tools.
ARG FULLMAG_MPFR_DEBIAN_VERSION="4.1.0-3build3"
RUN apt-get update && \
    apt-get install -y --no-install-recommends libgmp-dev "libmpfr-dev=${FULLMAG_MPFR_DEBIAN_VERSION}" "libmpfr6=${FULLMAG_MPFR_DEBIAN_VERSION}" && \
    rm -rf /var/lib/apt/lists/*

RUN python3 /usr/local/sbin/fullmag-write-dependency-versions.py --phase runtime --output "${INSTALL_PREFIX}/share/fullmag/dependency-versions.json"
RUN python3 -c 'import json,subprocess,sys; from pathlib import Path; p=Path(sys.argv[1]); value=json.loads(p.read_text()); value["actual"].setdefault("system_packages", {}).update({name:subprocess.check_output(["dpkg-query","-W","-f=${Version}",name],text=True).strip() for name in ("libgmp-dev","libgmp10","libmpfr-dev","libmpfr6","libboost-dev")}); p.write_text(json.dumps(value,indent=2,sort_keys=True)+chr(10))' "${INSTALL_PREFIX}/share/fullmag/dependency-versions.json"

# Keep this CUPTI redistributable isolated from the CUDA toolkit and native FEM dependencies.
ENV FULLMAG_CUPTI_ROOT=/opt/fullmag-cupti/12.9.79
RUN set -eu; \
    cupti_version=12.9.79; \
    case "$(dpkg --print-architecture)" in \
      amd64) cupti_relative_path=cuda_cupti/linux-x86_64/cuda_cupti-linux-x86_64-12.9.79-archive.tar.xz; cupti_sha256=f779a24e8f0177b4ce45cbf118cb470139fb5107858df96689d0a0aa01f0fba1 ;; \
      arm64) cupti_relative_path=cuda_cupti/linux-sbsa/cuda_cupti-linux-sbsa-12.9.79-archive.tar.xz; cupti_sha256=84f8657375c23a425b2d107c3cde1ce75777bff9798b744b78e146fdc02d2de0 ;; \
      *) echo "Unsupported CUPTI architecture: $(dpkg --print-architecture)" >&2; exit 2 ;; \
    esac; \
    cupti_url="https://developer.download.nvidia.com/compute/cuda/redist/${cupti_relative_path}"; \
    cupti_filename="${cupti_relative_path##*/}"; \
    cupti_archive="/tmp/${cupti_filename}"; \
    curl -fsSL --connect-timeout 30 --max-time 600 --retry 2 --retry-delay 2 --retry-connrefused \
      -o "${cupti_archive}" "${cupti_url}"; \
    echo "${cupti_sha256}  ${cupti_archive}" | sha256sum -c -; \
    mkdir -p "${FULLMAG_CUPTI_ROOT}"; \
    tar -xJf "${cupti_archive}" -C "${FULLMAG_CUPTI_ROOT}" --strip-components=1; \
    rm -f "${cupti_archive}"; \
    test -f "${FULLMAG_CUPTI_ROOT}/LICENSE" || { echo "CUPTI archive lacks LICENSE" >&2; exit 2; }; \
    test -f "${FULLMAG_CUPTI_ROOT}/include/cupti_version.h"; \
    grep -Eq '^[[:space:]]*#[[:space:]]*define[[:space:]]+CUPTI_API_VERSION[[:space:]]+28([[:space:]]|$)' \
      "${FULLMAG_CUPTI_ROOT}/include/cupti_version.h"; \
    cupti_library="${FULLMAG_CUPTI_ROOT}/lib/libcupti.so"; \
    test -f "${cupti_library}"; \
    cupti_library="$(readlink -f "${cupti_library}")"; \
    test -f "${cupti_library}"; \
    cupti_library_sha256="$(sha256sum "${cupti_library}")"; \
    cupti_library_sha256="${cupti_library_sha256%% *}"; \
    FULLMAG_CUPTI_VERSION="${cupti_version}" \
    FULLMAG_CUPTI_API_VERSION=28 \
    FULLMAG_CUPTI_REDIST_URL="${cupti_url}" \
    FULLMAG_CUPTI_REDIST_SHA256="${cupti_sha256}" \
    FULLMAG_CUPTI_LIBRARY_PATH="${cupti_library}" \
    FULLMAG_CUPTI_LIBRARY_SHA256="${cupti_library_sha256}" \
    python3 -c 'import json,os,sys; from pathlib import Path; p=Path(sys.argv[1]); value=json.loads(p.read_text()); declared=value.setdefault("declared", {}); actual=value.setdefault("actual", {}); declared["cupti"]={"version":os.environ["FULLMAG_CUPTI_VERSION"],"api_version":int(os.environ["FULLMAG_CUPTI_API_VERSION"]),"redistribution_url":os.environ["FULLMAG_CUPTI_REDIST_URL"],"redistribution_archive_sha256":os.environ["FULLMAG_CUPTI_REDIST_SHA256"]}; actual["cupti"]={"version":os.environ["FULLMAG_CUPTI_VERSION"],"api_version":int(os.environ["FULLMAG_CUPTI_API_VERSION"]),"library_path":os.environ["FULLMAG_CUPTI_LIBRARY_PATH"],"library_sha256":os.environ["FULLMAG_CUPTI_LIBRARY_SHA256"]}; p.write_text(json.dumps(value,indent=2,sort_keys=True)+chr(10))' \
      "${INSTALL_PREFIX}/share/fullmag/dependency-versions.json"

# Private CUDA 12 cuDSS SDK for the native sparse FEM shift factorization.
ENV FULLMAG_CUDSS_ROOT=/opt/fullmag-cudss/0.8.0.10
COPY docker/fem-gpu/record_cudss_dependency.py /usr/local/sbin/fullmag-record-cudss-dependency.py
RUN set -eu; \
    case "$(dpkg --print-architecture)" in \
      amd64) cudss_arch=linux-x86_64; cudss_size=174512356; cudss_sha256=29716a05c64b28531309afcb7a9dd5044081a43197e72bdd0fbf29e9b4ee4707 ;; \
      arm64) cudss_arch=linux-sbsa; cudss_size=174240460; cudss_sha256=949426015c986897df7677435b450d2740e8849d16b07cdc13db27ea32ebb18b ;; \
      *) echo "Unsupported cuDSS architecture: $(dpkg --print-architecture)" >&2; exit 2 ;; \
    esac; \
    cudss_version=0.8.0.10; \
    cudss_filename="libcudss-${cudss_arch}-${cudss_version}_cuda12-archive.tar.xz"; \
    cudss_url="https://developer.download.nvidia.com/compute/cudss/redist/libcudss/${cudss_arch}/${cudss_filename}"; \
    cudss_archive="/tmp/${cudss_filename}"; \
    curl -fsSL --connect-timeout 30 --max-time 600 --retry 2 --retry-connrefused \
      --output "${cudss_archive}" "${cudss_url}"; \
    test "$(stat -c %s "${cudss_archive}")" = "${cudss_size}"; \
    printf '%s  %s\n' "${cudss_sha256}" "${cudss_archive}" | sha256sum --check; \
    mkdir -p "${FULLMAG_CUDSS_ROOT}"; \
    tar -xJf "${cudss_archive}" -C "${FULLMAG_CUDSS_ROOT}" --strip-components=1 --no-same-owner --no-same-permissions; \
    rm -f "${cudss_archive}"; \
    test -r "${FULLMAG_CUDSS_ROOT}/LICENSE"; \
    test -r "${FULLMAG_CUDSS_ROOT}/include/cudss.h"; \
    cudss_library="$(readlink -f "${FULLMAG_CUDSS_ROOT}/lib/libcudss.so")"; \
    test -r "${cudss_library}"; \
    printf '%s\n' "${FULLMAG_CUDSS_ROOT}/lib" > /etc/ld.so.conf.d/fullmag-cudss.conf; \
    ldconfig; \
    python3 /usr/local/sbin/fullmag-record-cudss-dependency.py \
      "${INSTALL_PREFIX}/share/fullmag/dependency-versions.json" "${cudss_version}" "${cudss_url}" "${cudss_sha256}" "${cudss_library}"

# Pinned Intel oneMKL development package (amd64 only; arm64 stays a clean no-op).
# Fullmag links strictly against the GNU OpenMP threading layer (libmkl_gnu_thread.so
# + libgomp.so) and intentionally keeps Intel's OpenMP runtime directory out of ld.so.conf.d.
ARG FULLMAG_ONEMKL_DEBIAN_VERSION="2025.0.1-14"
ENV FULLMAG_ONEMKL_DEBIAN_VERSION=${FULLMAG_ONEMKL_DEBIAN_VERSION}
ENV MKLROOT=/opt/intel/oneapi/mkl/latest
RUN set -eu; \
    arch="$(dpkg --print-architecture)"; \
    if [ "${arch}" = "amd64" ]; then \
      mkdir -p /etc/apt/keyrings; \
      curl -fsSL --connect-timeout 30 --max-time 120 --retry 2 --retry-delay 2 --retry-connrefused \
        https://apt.repos.intel.com/intel-gpg-keys/GPG-PUB-KEY-INTEL-SW-PRODUCTS.PUB \
        -o /etc/apt/keyrings/oneapi-archive-keyring.asc; \
      chmod 0644 /etc/apt/keyrings/oneapi-archive-keyring.asc; \
      printf 'deb [arch=amd64 signed-by=/etc/apt/keyrings/oneapi-archive-keyring.asc] https://apt.repos.intel.com/oneapi all main\n' \
        > /tmp/fullmag-oneapi.list; \
      apt-get -o Dir::Etc::sourcelist=/tmp/fullmag-oneapi.list -o Dir::Etc::sourceparts=- \
        -o APT::Update::Error-Mode=any update; \
      apt-get -o Dir::Etc::sourcelist=/tmp/fullmag-oneapi.list -o Dir::Etc::sourceparts=- \
        install -y --no-install-recommends "intel-oneapi-mkl-devel=${FULLMAG_ONEMKL_DEBIAN_VERSION}"; \
      rm -rf /tmp/fullmag-oneapi.list /var/lib/apt/lists/*; \
      test -r "${MKLROOT}/include/mkl_pardiso.h"; \
      test -r "${MKLROOT}/include/mkl_spblas.h"; \
      mkl_lib_dir="${MKLROOT}/lib"; \
      if [ ! -r "${mkl_lib_dir}/libmkl_gnu_thread.so" ] && [ -r "${MKLROOT}/lib/intel64/libmkl_gnu_thread.so" ]; then \
        mkl_lib_dir="${MKLROOT}/lib/intel64"; \
      fi; \
      test -r "${mkl_lib_dir}/libmkl_intel_lp64.so"; \
      test -r "${mkl_lib_dir}/libmkl_gnu_thread.so"; \
      test -r "${mkl_lib_dir}/libmkl_core.so"; \
      printf '%s\n' "${mkl_lib_dir}" > /etc/ld.so.conf.d/fullmag-mkl.conf; \
      ldconfig; \
    else \
      echo "Intel oneMKL skipped on non-amd64 architecture: ${arch}"; \
    fi

ARG FULLMAG_HYPRE_MEMORY_VARIANT="baseline"
ENV FULLMAG_HYPRE_MEMORY_VARIANT=${FULLMAG_HYPRE_MEMORY_VARIANT}

WORKDIR /workspace
RUN git config --global --add safe.directory /workspace

# Scope BLAS reductions to a single thread during curved P2 mesh correction.
RUN python3 -m pip install --no-cache-dir threadpoolctl==3.6.0

# The CPU MPI contract links the double-precision distributed FFTW interface.
# Keep this layer after the cached CUDA/MFEM toolchain.
RUN apt-get update && \
    apt-get install -y --no-install-recommends libfftw3-dev libfftw3-mpi-dev && \
    rm -rf /var/lib/apt/lists/* && \
    test -r /usr/include/fftw3-mpi.h && \
    python3 -c 'import json,subprocess,sys; from pathlib import Path; p=Path(sys.argv[1]); value=json.loads(p.read_text()); value["actual"].setdefault("system_packages", {}).update({name:subprocess.check_output(["dpkg-query","-W","-f=${Version}",name],text=True).strip() for name in ("libfftw3-dev","libfftw3-mpi-dev","libfftw3-double3","libfftw3-mpi3")}); p.write_text(json.dumps(value,indent=2,sort_keys=True)+chr(10))' "${INSTALL_PREFIX}/share/fullmag/dependency-versions.json"

CMD ["sleep", "infinity"]
