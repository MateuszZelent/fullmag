#!/usr/bin/env python3
"""Generate independent pulse and no-drive models. Does not execute a solver."""
import argparse
import ast
from pathlib import Path
import re


def template_dind(templates: Path) -> float:
    """Read the explicit SI value from each control without executing the model."""
    import math
    values = []
    for label in ("w0", "w1"):
        tree = ast.parse((templates / (label + ".py")).read_text(encoding="utf-8"))
        assignments = [node for node in ast.walk(tree) if isinstance(node, ast.Assign)
                       and any(isinstance(t, ast.Attribute) and t.attr == "Dind" and
                               isinstance(t.value, ast.Name) and t.value.id == "guide" for t in node.targets)]
        if len(assignments) != 1 or assignments[0] not in tree.body:
            raise ValueError("Expected one unconditional guide.Dind assignment")
        value = ast.literal_eval(assignments[0].value)
        if isinstance(value, bool) or not isinstance(value, (float, int)) or not math.isfinite(value) or value <= 0:
            raise ValueError("Invalid interfacial DMI in dispersion template")
        values.append(float(value))
    if values[0] != values[1]:
        raise ValueError("Interfacial DMI differs between pulse and reference")
    return values[0]


def render(templates_dir: Path, label: str, results: Path, device: str) -> str:
    if label not in ("dispersion_pulse", "dispersion_baseline") or device not in ("cpu", "gpu"):
        raise ValueError("Invalid dispersion model or device")
    pulse = label == "dispersion_pulse"
    template = templates_dir / ("w1.py" if pulse else "w0.py")
    s = template.read_text(encoding="utf-8")
    def once(old, new):
        nonlocal s
        if s.count(old) != 1:
            raise ValueError(f"Template changed at {old!r}")
        s = s.replace(old, new, 1)
    once("LABEL = " + repr("w1" if pulse else "w0"), "LABEL = " + repr(label))
    once('study = fm.study(f"magnetic_textures_waveguide_smoke_{LABEL}")',
         'study = fm.study(f"magnetic_textures_waveguide_smoke_{LABEL}")')
    s, count = re.subn(r'^study\.storage\(.*$', lambda _: f'study.storage(output_dir={str(results / (label + ".zarr"))!r}, data_format="zarr", existing_output="error")', s, flags=re.M)
    if count != 1:
        raise ValueError("Expected one storage declaration")
    once('study.device("gpu", precision="double")', f'study.device("{device}", precision="double")')
    once('PROBE_SAMPLE_DT_S = 2.0e-12', 'PROBE_SAMPLE_DT_S = 1.0e-12')
    if pulse:
        once('waveform=fm.Sinusoidal(frequency_hz=DRIVE_FREQ_HZ, phase_rad=0.0)',
             'waveform=fm.SincPulse(cutoff_hz=120.0e9, t0=50.0e-12)')
    once('"drive_frequency_hz": DRIVE_FREQ_HZ if HAS_WAVE else 0.0,',
         '"drive_frequency_hz": 0.0,\n        "pulse_cutoff_hz": 120.0e9 if HAS_WAVE else 0.0,')
    s = re.sub(r'^"""[^\n]*"""', '"""Empty-guide broadband dispersion probe. No scientific qualification implied."""', s, count=1)
    ast.parse(s, filename=label + ".py")
    return s


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    templates = parser.add_mutually_exclusive_group(required=True)
    templates.add_argument("--repo-root", type=Path, help="Checkout containing the generated W0/W1 templates")
    templates.add_argument("--templates-dir", type=Path, help="Directory containing w0.py and w1.py")
    parser.add_argument("--output-dir", type=Path, required=True)
    parser.add_argument("--results-dir", type=Path, required=True, help="Absolute solver-visible output root")
    parser.add_argument("--device", choices=("cpu", "gpu"), required=True)
    args = parser.parse_args()
    if not args.results_dir.is_absolute() or ".." in args.results_dir.parts:
        parser.error("--results-dir must be absolute without '..'")
    templates_dir = args.templates_dir or args.repo_root / "examples/magnetic_textures/qualification/waves"
    outputs = {args.output_dir / (name + ".py"): render(templates_dir, name, args.results_dir, args.device)
               for name in ("dispersion_pulse", "dispersion_baseline")}
    if any(p.exists() for p in outputs):
        parser.error("Output files already exist")
    args.output_dir.mkdir(parents=True, exist_ok=True)
    for p, content in outputs.items():
        with p.open("x", encoding="utf-8") as f:
            f.write(content)
        print(p)


if __name__ == "__main__":
    main()
