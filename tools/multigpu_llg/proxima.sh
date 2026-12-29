#!/usr/bin/env bash
# Run once inside a single-node Slurm allocation. This script submits no jobs.
set -euo pipefail

if [[ ! -v SLURM_JOB_ID || ! -v SLURM_JOB_NUM_NODES || ! -v SLURM_NTASKS ]]; then
    echo "Expected a Slurm allocation with one node and one task" >&2
    exit 2
fi
if [[ -z "$SLURM_JOB_ID" || "$SLURM_JOB_NUM_NODES" != 1 || "$SLURM_NTASKS" != 1 ]]; then
    echo "Expected a Slurm allocation with one node and one task" >&2
    exit 2
fi
cd -- "$(dirname -- "$0")/../.."
echo "Slurm job $SLURM_JOB_ID" >&2
exec python3 -B -m tools.multigpu_llg "$@"
