# Runtime side of docker/fem-cpu/Dockerfile (fem-cpu-dev): same base, MPI and
# Python packages. The solver and its libraries come from the CI bundle.
FROM ubuntu:22.04
ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update && apt-get install -y --no-install-recommends \
    bash ca-certificates git gfortran libgl1 libglu1-mesa libopenmpi-dev libsm6 libx11-6 \
    libxcursor1 libxext6 libxft2 libxi6 libxinerama1 libxrender1 openmpi-bin \
    libgmp-dev libmpfr-dev python3 python3-pip && rm -rf /var/lib/apt/lists/*
RUN pip3 install --no-cache-dir numpy 'gmsh==4.15.2' meshio trimesh 'manifold3d>=3,<4' \
    scipy h5py zarr threadpoolctl==3.6.0
RUN git config --global --add safe.directory /workspace
WORKDIR /workspace
