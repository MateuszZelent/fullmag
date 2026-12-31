#!/bin/bash
#SBATCH --job-name=fm_box_cpu_build
#SBATCH --partition=standard
#SBATCH --qos=normal
#SBATCH --nodes=1
#SBATCH --ntasks=1
#SBATCH --cpus-per-task=4
#SBATCH --mem=12G
#SBATCH --time=00:10:00
#SBATCH --output=build-%j.log
#SBATCH --error=build-%j.log
#SBATCH --no-requeue
# Qualification only. Submit in a private directory with pinned sources.tar
# and fftw.tar (double precision headers and the two runtime sonames).
set -euo pipefail
umask 077
[[ $# == 4 && $1 == /* && $2 =~ ^[0-9a-f]{64}$ && $3 =~ ^[0-9a-f]{64}$ && $4 =~ ^[0-9a-f]{64}$ ]]
[[ ${SLURM_JOB_NUM_NODES:?} == 1 && ${SLURM_CPUS_PER_TASK:?} == 4 ]]
image=$1
printf '%s  %s\n' "$2" "$image" "$3" sources.tar "$4" fftw.tar | sha256sum --check
root=$(mktemp -d /tmp/fullmag-box.XXXXXXXX)
trap 'rm -rf -- "$root"' EXIT
mkdir "$root"/{src,build,solver}
tar xf sources.tar --no-same-owner -C "$root/src"
tar xf fftw.tar --no-same-owner -C "$root/solver"
singularity exec --cleanenv --containall --no-home --no-mount hostfs,bind-paths,cwd \
    --bind "$root/src:/src:ro" --bind "$root/solver:/solver:ro" --bind "$root/build:/build" \
    --pwd /build "$image" /bin/bash -euc '
    export LD_LIBRARY_PATH=/solver:/opt/fullmag-deps/lib:/opt/fullmag-metis/lib:${LD_LIBRARY_PATH:-}
    cmake -S /src/native/mpi -B /build -DCMAKE_BUILD_TYPE=Release \
        -DFULLMAG_FEM_ROOT=/src/backends/fem -DFULLMAG_FDM_ROOT=/src/backends/fdm \
        -DFULLMAG_FEM_SOURCE_SNAPSHOT_SHA256="$1" -Dcpu_prefix=/opt/fullmag-deps \
        -DFULLMAG_FFTW_MPI_INCLUDE_DIR=/solver -DFULLMAG_FFTW_INCLUDE_DIR=/solver \
        -DFULLMAG_FFTW_MPI_LIBRARY=/solver/libfftw3_mpi.so.3 -DFULLMAG_FFTW_LIBRARY=/solver/libfftw3.so.3
    cmake --build /build --parallel 4 --target fullmag_cpu_mpi_solve
    ldd /build/fullmag_cpu_mpi_solve
    ' bash "$3"
dest="payload-$SLURM_JOB_ID"
mkdir "$dest"
install -m 500 "$root/build/fullmag_cpu_mpi_solve" "$dest/"
install -m 400 "$root"/solver/*.so.3 "$dest/"
sha256sum "$image" sources.tar fftw.tar "$dest"/* | tee "receipt-$SLURM_JOB_ID.sha256"
