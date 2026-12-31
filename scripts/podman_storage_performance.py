"""Recompute paired T15 intervals from the archived Podman measurements."""
import argparse
import csv
import json
import math
import statistics
from pathlib import Path


WORK = {
    "agents": 3,
    "hmr": 1,
    "fdm_cpu_relax_smoke": 4,
    "fdm_gpu_field_visualization_10_steps": 10,
    "fem_frequency_response_cpu_free_smoke": 1,
    "fem_relax_gpu_smoke": 4,
}


def require(ok, message):
    if not ok:
        raise ValueError(message)


def parse(rows):
    groups = {}
    for row in rows:
        case, mode, pair = row["case"], row["mode"], int(row["pair"])
        require(case in WORK and mode in ("base", "gc") and pair >= -4, "Unknown arm")
        work, scans, elapsed = map(int, (row["work"], row["scans"], row["elapsed_ns"]))
        require(work == WORK[case] and elapsed > 0, "Workload or duration differs")
        require(scans > 0 if mode == "gc" else scans == 0, "Worker state differs")
        if case == "hmr":
            api = [int(value) for value in row["api_ns"].split("|")]
            require(len(api) == 20 and min(api) > 0 and int(row["confirm_ns"]) >= elapsed,
                    "Missing health or HMR observation")
            row["api"] = api
        elif case == "agents":
            require(0 < int(row["overlap_ns"]) <= elapsed, "No simultaneous compiler work")
        else:
            require(0 <= float(row["max_abs_error"]) < 1e-12, "Invalid final field comparison")
        arms = groups.setdefault(case, {}).setdefault(pair, {})
        require(mode not in arms, "Duplicate arm")
        arms[mode] = row
    require(bool(groups), "No T15 samples")
    for pairs in groups.values():
        require(set(pairs) == set(range(-4, len(pairs) - 4)) and len(pairs) >= 34, "Missing pair")
        require(all(set(arms) == {"base", "gc"} for arms in pairs.values()), "Unpaired sample")
    return groups


def quantile(values, q):
    values = sorted(values)
    index = (len(values) - 1) * q
    a = math.floor(index)
    return values[a] + (values[math.ceil(index)] - values[a]) * (index - a)


def compare(samples, *, percentile=None, draws=4000):
    """Resample entire pairs, including each arm's complete sequence of requests."""
    ratio = [b / a for a, b in samples] if percentile is None else None
    seed = 1031

    def indices():
        nonlocal seed
        for _ in samples:
            # Same 32-bit sequence across Python and the original JS reducer.
            seed = (1664525 * seed + 1013904223) % 2**32
            yield seed * len(samples) // 2**32

    def levels(population):
        if percentile is None:
            return [statistics.median(s[j] for s in population) for j in (0, 1)]
        return [quantile((v for s in population for v in s[j]), percentile) for j in (0, 1)]

    baseline, gc = levels(samples)
    if ratio is not None:
        point = statistics.median(ratio)
        boot = [statistics.median(ratio[i] for i in indices()) for _ in range(draws)]
    else:
        point = gc / baseline
        boot = []
        for _ in range(draws):
            a, b = levels([samples[i] for i in indices()])
            boot.append(b / a)
    return [round(x, 6) for x in (baseline, gc, point, quantile(boot, .025), quantile(boot, .975))]


def summarize(groups):
    output = {}
    for name, rows in groups.items():
        pairs = [(rows[i]["base"], rows[i]["gc"]) for i in range(len(rows) - 4)]

        def measure(fn, **options):
            return compare([(fn(left), fn(right)) for left, right in pairs], **options)

        result = dict(pairs=len(pairs), scans=sum(int(gc["scans"]) for _, gc in pairs),
                      elapsed_ms=measure(lambda r: int(r["elapsed_ns"]) / 1e6))
        if name == "hmr":
            result["confirmed_ms"] = measure(lambda r: int(r["confirm_ns"]) / 1e6)
            for p in (50, 95):
                result[f"api_p{p}_ms"] = measure(lambda r: [v / 1e6 for v in r["api"]], percentile=p / 100)
        else:
            result["work_per_second"] = measure(lambda r: int(r["work"]) * 1e9 / int(r["elapsed_ns"]))
            if name != "agents":
                result["max_abs_error"] = max(float(r["max_abs_error"]) for pair in pairs for r in pair)
        output[name] = result
    return output


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("series", nargs="+", type=Path)
    for path in parser.parse_args().series:
        with path.open(newline="", encoding="utf-8") as handle:
            print(json.dumps({path.name: summarize(parse(csv.DictReader(handle)))}, sort_keys=True))


if __name__ == "__main__":
    main()
