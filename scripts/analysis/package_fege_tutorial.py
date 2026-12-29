"""Build the two reproducible Python downloads for the public FeGe tutorial."""

from pathlib import Path
from zipfile import ZIP_DEFLATED, ZipFile, ZipInfo

ROOT = Path(__file__).resolve().parents[2]
REPORTS = ROOT / "public_docs/site/_static/tutorials/skyrmion-fege"
PILOT = ("skyrmion_fege.py", "analyze_skyrmion_fege.py", "plot_skyrmion_fege.py")
VALIDATION = ("prepare_fege_validation.py", "prepare_fege_2nm.py", "verify_fege_fields.py",
              "digitize_fege.py", "compare_skyrmion_fege.py", "plot_fege_validation.py",
              "fege_pulse_train.py", "fege_defects.py", "fege_pair/build_mesh.py", "fege_pair/measure.py",
              "fege_pair/open_fdm_200x100x150_h2/open_fdm_200x100x150_h2.py",
              "fege_pair/open_fdm_200x100x150_h2_halfdt/open_fdm_200x100x150_h2_halfdt.py",
              "fege_pair/open_fem_200x100x150_h2/open_fem_200x100x150_h2.py")


def build(folder):
    for name, scripts in (("fege-python", PILOT), ("fege-validation", PILOT + VALIDATION)):
        with ZipFile(folder / f"{name}.zip", "w") as archive:
            for filename in scripts:
                archive.writestr(ZipInfo(filename), (ROOT / "examples" / filename).read_bytes(),
                                 compress_type=ZIP_DEFLATED)
            if name == "fege-validation":
                files = sorted(REPORTS.glob("*.json"))
                files += sorted((REPORTS / "two-nm").glob("*.json"))
                files += sorted((REPORTS / "two-nm").glob("*.csv"))
                files += [REPORTS / "two-nm" / "fields" / f"{solver}.npz" for solver in ("fdm", "fem", "halfdt")]
                files += [REPORTS / "pulse-train" / filename
                          for filename in ("model.json", "series.npz", "landscapes.npz", "duration.csv")]
                for report in files:
                    name_in_zip = "reports/" + report.relative_to(REPORTS).as_posix()
                    archive.writestr(ZipInfo(name_in_zip), report.read_bytes(), compress_type=ZIP_DEFLATED)


if __name__ == "__main__":
    build(REPORTS)
