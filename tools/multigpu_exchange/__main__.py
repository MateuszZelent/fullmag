"""Check one exchange field across distinct GPUs or explicitly local partitions."""
from __future__ import annotations

import argparse
from contextlib import ExitStack
import json
import sys

from .cuda import Cuda, Exchange
from .operator_plan import check_result, film, p1_pair, partition, states


def probe(count: int, local_parts: int | None = None) -> dict:
    if local_parts is not None and count != 1:
        raise ValueError("--local-parts requires --gpus 1")
    parts = count if local_parts is None else local_parts
    cuda = Cuda(count)
    cases = []
    for problem in (film(), p1_pair()):
        blocks = partition(problem, parts)
        with ExitStack() as stack:
            exchange = Exchange(cuda, stack, blocks)
            checks = {}
            for name, m in states(problem):
                checks[name] = check_result(problem, m, exchange.evaluate(m))
            cases.append({"problem": problem.name, "rows": [b.rows for b in blocks],
                          "halo_rows": [len(b.ghosts) for b in blocks],
                          "peer_links": exchange.links,
                          "peer_bytes_per_field": exchange.peer_bytes, "checks": checks})
    return {"schema": "fullmag.exchange_probe.v1", "status": "passed",
            "mode": "physical" if count == parts else "local_partitions",
            "precision": "fp64", "requested_gpus": count, "partitions": parts,
            "devices": cuda.devices, "versions": cuda.versions, "cases": cases}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--gpus", type=int, choices=(1, 2, 4), required=True)
    parser.add_argument("--local-parts", type=int, choices=(2, 4),
                        help="simulate the row split on a single physical GPU")
    args = parser.parse_args()
    try:
        report = probe(args.gpus, args.local_parts)
        print(json.dumps(report, allow_nan=False, sort_keys=True))
    except (AttributeError, OSError, RuntimeError, ValueError) as error:
        print(json.dumps({"status": "failed", "requested_gpus": args.gpus,
                          "error": str(error)}), file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
