"""Register the engines shipped in a portable desktop archive."""
import argparse
import json
import os
from pathlib import Path
import shutil


def engine(backend, device, stability, *, public=False, precision="double"):
    return {
        "backend": backend, "device": device, "mode": "strict",
        "precision": precision, "public": public, "stability": stability,
    }


def stage_packs(root: Path, version: str, *, native=False, mpi=False, windows=os.name == "nt") -> None:
    cli = root / "bin" / ("fullmag.exe" if windows else "fullmag")
    if not cli.is_file() or not cli.stat().st_size:
        raise ValueError(f"Missing packaged Fullmag CLI: {cli}")
    if mpi:
        prerequisite = root / ("prerequisites/MSMpiSetup.exe" if windows else "lib/libmpi.so.12")
        if not native or not prerequisite.is_file() or not prerequisite.stat().st_size:
            raise ValueError(f"MPI requires a native archive with {prerequisite}")
    packs = {"cpu-reference": [engine("fdm", "cpu", "production", public=True)]}
    if native:
        for component in ("fdm", "fem", "postprocess"):
            if windows:
                library = root / "bin" / f"fullmag_{component}.dll"
            else:
                soname = ".so" if component == "postprocess" else ".so.0"
                library = root / "lib" / f"libfullmag_{component}{soname}"
            if not library.is_file() or not library.stat().st_size:
                raise ValueError(f"Missing native library: {library}")
        packs.update({
            "fdm-cuda": [
                engine("fdm", "gpu", "production", public=True),
                engine("fdm", "gpu", "experimental", precision="single"),
            ],
            "fem-cpu-native": [engine("fem", "cpu", "experimental")],
            "fem-gpu": [engine("fem", "gpu", "experimental")],
        })
    for family, engines in packs.items():
        pack = root / "runtimes" / family
        pack.mkdir(parents=True)
        manifest = {"family": family, "version": version, "worker": f"../../bin/{cli.name}", "engines": engines}
        (pack / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")


def stage(root: Path, version: str, *, native=False, mpi=False, windows=os.name == "nt") -> None:
    stage_packs(root, version, native=native, mpi=mpi, windows=windows)
    repo = Path(__file__).resolve().parents[2]
    guide = (repo / "docs/guides/desktop-release.md").read_text(encoding="utf-8")
    edition = "FDM and FEM with CPU and CUDA 12.8" if native else "FDM CPU reference only"
    if mpi:
        edition += ", MPI and GPU-enabled hypre"
    (root / "readme.md").write_text(guide.replace("<!-- edition -->", f"**{edition}**"), encoding="utf-8")
    examples = ["fdm_cpu_relax_smoke.py"]
    if native:
        examples.extend([
            "fdm_gpu_field_visualization_10_steps.py",
            "fem_zhang_li_skew_tetra_runtime.py",
            "assets/zhang_li_skew_tetra_r0.mesh.json",
        ])
    if mpi:
        examples.append("fem_relax_gpu_smoke.py")
    for filename in examples:
        target = root / "examples" / filename
        target.parent.mkdir(exist_ok=True, parents=True)
        shutil.copyfile(repo / "examples" / filename, target)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    parser.add_argument("version")
    parser.add_argument("--native", action="store_true")
    parser.add_argument("--packs-only", action="store_true", help="Omit the official release guide and examples")
    args = parser.parse_args()
    action = stage_packs if args.packs_only else stage
    action(args.root, args.version, native=args.native, mpi=os.environ.get("DESKTOP_MPI") == "1")
