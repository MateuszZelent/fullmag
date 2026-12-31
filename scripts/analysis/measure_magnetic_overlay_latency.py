"""Correlate accepted solver frames with visible 3D overlays in one browser QA receipt."""
import argparse
import hashlib
import json
import math
from pathlib import Path
from urllib.parse import unquote


def finite(value):
    return type(value) in (int, float) and math.isfinite(value)


def distribution(values):
    if not values:
        return None
    samples = sorted(values)
    return {
        "count": len(samples),
        "min": samples[0],
        "p50": samples[math.ceil(0.50 * len(samples)) - 1],
        "p95": samples[math.ceil(0.95 * len(samples)) - 1],
        "max": samples[-1],
    }


def verify_journal(observation, journal):
    header = journal[0]
    run = observation["run_id"]
    sub = header["subscription"]
    if (not run or run != header["run_id"] or not observation["session_unchanged"]
            or observation["object_id"] != sub["object_id"]):
        raise ValueError("The journal and the browser belong to different sources")
    frames = {}
    for entry in journal[1:]:
        f = entry["frame"]
        if (entry["status"]["run_id"] != run
                or any(sub[k] != f[k] for k in ("session_id", "session_epoch", "monitor_id"))
                or f["support"]["object_id"] != sub["object_id"] or f["time_kind"] != "physical_time"
                or f["sequence"] != len(frames) or f["segment_break"]
                or not finite(f["source_time_s"]) or type(f["source_step"]) is not int):
            raise ValueError("Discontinuous or unrelated sample in the live journal")
        key = (f["source_step"], f["source_time_s"])
        if key in frames:
            raise ValueError("Ambiguous step and physical time")
        frames[key] = f
    if not frames:
        raise ValueError("No independent live samples")
    return sub["monitor_id"], frames


def correlate(receipt, journal):
    if receipt["state"] != "passed":
        raise ValueError("A successful browser QA receipt is required")
    obs = receipt["observation"]
    monitor, frames = verify_journal(obs, journal)
    timing = obs["live_timing"]
    records = timing.get("presentations", [])
    if not records:
        raise ValueError("Browser did not record marker presentations")
    samples, excluded, seen, physical = [], [], set(), set()
    for item in records:
        identity = item["overlay_id"]
        parts = identity.split(":")
        if len(parts) != 3 or parts[0] != "live" or unquote(parts[1]) != monitor or not parts[2]:
            raise ValueError("Unexpected presentation identity")
        if identity in seen:
            excluded.append([identity, "repeated_overlay"])
            continue
        seen.add(identity)
        if item.get("visible") is not True:
            excluded.append([identity, "hidden_overlay"])
            continue
        step, time_s = item.get("step"), item.get("time_s")
        if step is None or time_s is None:
            excluded.append([identity, "frame_metadata_missing"])
            continue
        key = (step, time_s)
        if type(step) is not int or not finite(time_s) or key not in frames:
            raise ValueError("Browser step or physical time was not observed independently")
        frame = frames[key]
        if (key in physical or item["marker_count"] != len(frame["track_samples"])
                or item["marker_count"] < 1):
            raise ValueError("Repeated sample or inconsistent marker count")
        physical.add(key)
        stamps = [item.get(field) for field in ("handoff_unix_ms", "published_at_unix_ms",
                                                "dom_received_unix_ms", "presented_unix_ms")]
        if not all(finite(t) and t > 0 for t in stamps):
            excluded.append([identity, "timestamp_unavailable"])
            continue
        start, published, dom, presented = stamps
        # The independent client may be a separate subscription. Its own
        # publication time need not be the same as the one seen by the UI.
        if frame.get("handoff_unix_ms") != start:
            raise ValueError("Field handoff differs between the two observations")
        if not start <= published <= dom <= presented:
            excluded.append([identity, "invalid_clock_order"])
            continue
        samples.append({
            "overlay_id": identity, "step": step, "time_s": time_s,
            "marker_count": item["marker_count"], "handoff_to_publication_ms": published - start,
            "publication_to_dom_ms": dom - published, "dom_to_presentation_ms": presented - dom,
            "handoff_to_presentation_ms": presented - start,
        })
    return {
        "schema": "fullmag.magnetic_overlay_latency.v1",
        "run_id": obs["run_id"], "attempt": receipt["attempt"], "monitor_id": monitor,
        "journal_samples": len(frames), "observed_presentations": len(records),
        "samples": samples, "excluded": excluded,
        "distributions_ms": {k: distribution([s[k] for s in samples]) for k in (
            "handoff_to_publication_ms", "publication_to_dom_ms", "dom_to_presentation_ms",
            "handoff_to_presentation_ms")},
        "percentile_method": "nearest_rank",
        "limitations": [
            "The clocks must share the same host time base. Negative intervals are excluded.",
            "Two browser animation callbacks approximate presentation, not physical display latency.",
            "Counts refer only to visible overlays during the observation, not every simulated step.",
        ],
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--receipt", type=Path, required=True)
    parser.add_argument("--journal", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    receipt, journal = args.receipt.read_bytes(), args.journal.read_bytes()
    result = correlate(json.loads(receipt), [json.loads(row) for row in journal.splitlines()])
    result.update(receipt_sha256=hashlib.sha256(receipt).hexdigest(),
                  journal_sha256=hashlib.sha256(journal).hexdigest())
    with args.output.open("x", encoding="utf-8") as out:
        json.dump(result, out, indent=2, allow_nan=False)
        out.write("\n")
    print(json.dumps(result["distributions_ms"], indent=2))
    return 0 if result["samples"] else 3


if __name__ == "__main__":
    raise SystemExit(main())
