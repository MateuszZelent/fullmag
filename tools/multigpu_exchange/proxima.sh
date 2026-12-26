#!/usr/bin/env bash
# Run once inside a single-node allocation. This file submits no jobs.
set -euo pipefail

if [[ -z "${SLURM_JOB_ID:-}" || "${SLURM_JOB_NUM_NODES:-}" != 1 || "${SLURM_NTASKS:-1}" != 1 ]]; then
    echo "Expected one Slurm node, one process, four visible physical GPUs" >&2
    exit 2
fi
cd -- "$(dirname -- "$0")/../.."
echo "Slurm job $SLURM_JOB_ID, CUDA_VISIBLE_DEVICES=${CUDA_VISIBLE_DEVICES:-unset}" >&2
if git rev-parse --is-inside-work-tree >/dev/null 2>&1; then
    git rev-parse HEAD >&2
    git status --short -- tools/multigpu_exchange >&2
fi
nvidia-smi topo -m >&2
# Fail before timing if the actual four-card path is unavailable.
for count in 4 2 1; do
    python3 -B -m tools.multigpu_exchange --gpus "$count"
done
python3 -B -m tools.multigpu_exchange.fft --max-gpus 4
