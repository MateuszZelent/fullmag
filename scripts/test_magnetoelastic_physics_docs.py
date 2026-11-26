#!/usr/bin/env python3
"""Contract and numerical-oracle verification for magnetoelastic physics notes (0700, 0710, 0720, 0725)."""
from __future__ import annotations

import json
import math
import re
import sys
import unittest
from pathlib import Path

import numpy as np

REPO_ROOT = Path(__file__).resolve().parent.parent
VALIDATOR_DIR = REPO_ROOT / ".agents" / "skills" / "scientific-documentation-contract" / "scripts"
if str(VALIDATOR_DIR) not in sys.path:
    sys.path.insert(0, str(VALIDATOR_DIR))

from validate_scientific_docs import validate_page  # noqa: E402


NOTE_STEMS = (
    "0700-shared-magnetoelastic-semantics",
    "0710-fdm-magnetoelastic-small-strain",
    "0720-fem-magnetoelastic-small-strain-mfem-gpu",
    "0725-coupled-magnon-polaron-frequency-domain",
)

EXPECTED_EQUATION_LABELS = {
    "0700-shared-magnetoelastic-semantics": (
        "eq-mel-voigt-isometry",
        "eq-mel-rotational-melcher",
        "eq-mel-free-surface-traction",
        "eq-mel-fm-nm-jump",
    ),
    "0710-fdm-magnetoelastic-small-strain": (
        "eq-fdm-virieux-adjoint",
        "eq-fdm-imex-z-hevi",
    ),
    "0720-fem-magnetoelastic-small-strain-mfem-gpu": (
        "eq-fem-submesh-weak-form",
    ),
    "0725-coupled-magnon-polaron-frequency-domain": (
        "eq-mp-coupled-pencil",
        "eq-mp-congruent-scaling",
        "eq-mp-anticrossing-gap",
    ),
}

ALLOWED_SPEC_DOC_ANCHOR_PATHS = {
    "docs/specs/problem-ir-magnetoelastic-v1.md",
    "docs/specs/mechanical-bc-policy-v0.md",
    "docs/specs/output-naming-policy-magnetoelastic-v1.md",
}


class MagnetoelasticPhysicsDocsContractTests(unittest.TestCase):
    def test_corrupted_references_and_wrong_neumann_ghost_are_removed(self) -> None:
        sem = (REPO_ROOT / "docs/physics/0700-shared-magnetoelastic-semantics.md").read_text("utf-8")
        fem = (REPO_ROOT / "docs/physics/0720-fem-magnetoelastic-small-strain-mfem-gpu.md").read_text("utf-8")
        bc = (REPO_ROOT / "docs/specs/mechanical-bc-policy-v0.md").read_text("utf-8")
        self.assertNotIn("10.1038/s41524-023-01073-w", sem)
        self.assertIn("Normington", sem)
        self.assertIn("CoFeB", sem)
        self.assertIn("eq-mel-rotational-melcher", sem)
        self.assertIn("Normington", fem)
        self.assertNotIn("Pfeiler, C.M., Ruggeri, M., Stiftner, B., et al. \"A decoupled", fem)
        self.assertNotIn("u_ghost = u_boundary", bc)

    def test_all_four_notes_have_valid_source_maps_matching_contract_schema(self) -> None:
        for stem in NOTE_STEMS:
            md = REPO_ROOT / f"docs/physics/{stem}.md"
            smap_path = REPO_ROOT / f"docs/physics/{stem}.source-map.json"
            self.assertTrue(md.is_file(), stem)
            self.assertTrue(smap_path.is_file(), stem)
            smap = json.loads(smap_path.read_text("utf-8"))
            self.assertEqual(smap["document"]["path"], f"docs/physics/{stem}.md")
            self.assertEqual(len(smap["backend_matrix"]), 4)
            self.assertTrue(smap["equations"] and smap["symbols"] and smap["sources"])

            errors = validate_page(REPO_ROOT, smap)
            self.assertEqual(errors, [], f"{stem} validation errors: {errors}")

            eq_ids = {eq["id"] for eq in smap["equations"]}
            md_text = md.read_text("utf-8")
            for required_label in EXPECTED_EQUATION_LABELS[stem]:
                self.assertIn(required_label, eq_ids, f"{stem} missing equation id in manifest: {required_label}")
                self.assertIn(f":label: {required_label}", md_text, f"{stem} missing math label: {required_label}")

            for src in smap["sources"]:
                sym = src["symbol"]
                if sym.startswith("DOC-ANCHOR:"):
                    self.assertEqual(src.get("evidence_status"), "planned_contract", f"{stem}: {src}")
                    self.assertIn(src["path"], ALLOWED_SPEC_DOC_ANCHOR_PATHS, f"{stem}: {src}")
                    anchor_id = sym.removeprefix("DOC-ANCHOR:")
                    target_text = (REPO_ROOT / src["path"]).read_text("utf-8")
                    matches = re.findall(rf"^\({re.escape(anchor_id)}\)=\s*$", target_text, re.MULTILINE)
                    self.assertEqual(len(matches), 1, f"{stem}: anchor ({anchor_id})= not unique in {src['path']}")

    def test_specs_cover_bc_variants_and_canonical_observables(self) -> None:
        bc = (REPO_ROOT / "docs/specs/mechanical-bc-policy-v0.md").read_text("utf-8")
        out = (REPO_ROOT / "docs/specs/output-naming-policy-magnetoelastic-v1.md").read_text("utf-8")
        for token in ("Periodic", "LysmerKuhlemeyer", "AdeCfsPml"):
            self.assertIn(token, bc)
        for token in (
            "u_dot",
            "E_mel",
            "eden_el",
            "eden_mel",
            "eden_kin_el",
            "omega_rot",
            "sigma_rot",
            "mode_hybridization_index",
        ):
            self.assertIn(token, out)

    def test_reference_numerical_oracles_g2_g4_g5_and_ade_cfs_pml_match_notes(self) -> None:
        # G2 Flauger 1D Ni/Al: eps_yy = eps_zz = 0, sigma_xx^tot = 0
        c11, c12, lam100 = 254e9, 155e9, -46e-6
        eig = lam100 * np.array([0.25, 0.25, -0.5])
        eps_xx = eig[0] + (c12 / c11) * (eig[1] + eig[2])
        C_ni = np.array([[c11, c12, c12], [c12, c11, c12], [c12, c12, c11]])
        sig_mpa = C_ni @ (np.array([eps_xx, 0.0, 0.0]) - eig) / 1e6
        np.testing.assert_allclose(eps_xx, -4.48228346e-6, rtol=1e-7)
        np.testing.assert_allclose(sig_mpa, [0.0, 0.443746063, -2.971753937], atol=1e-8)

        # G4/G5 YIG stress_free vs clamped shifts & isolated vs doublet TA gap
        b1, b2, c11_y, c12_y, c44_y = 0.348e6, 0.696e6, 269e9, 107.7e9, 76.4e9
        mu0_ms = 4 * math.pi * 1e-7 * 140e3
        h_sf_001 = b2**2 / (mu0_ms * c44_y)
        h_sf_111 = (4 * b1**2 / (c11_y - c12_y) + b2**2 / c44_y) / (3 * mu0_ms)
        h_cl_001 = 2 * b1**2 / (mu0_ms * (c11_y - c12_y))
        df_1pol = abs(b2) * math.sqrt(2.211e5 * 2 * math.pi * 5e9 / (mu0_ms * c44_y)) / (2 * math.pi * 1e6)
        np.testing.assert_allclose([h_sf_001, h_sf_111], [36.0402024, 17.703567], rtol=2e-6)
        np.testing.assert_allclose(h_cl_001, 8.5352494, rtol=2e-6)
        np.testing.assert_allclose([df_1pol, math.sqrt(2) * df_1pol], [79.6311614, 112.6154684], rtol=1e-6)

        # ADE-CFS-PML transfer function at kappa=2, alpha=d=1, omega=3
        kappa, alpha, d, omega = 2.0, 1.0, 1.0, 3.0
        s_inv_exact = 1.0 / (kappa + d / (alpha + 1j * omega))
        s_inv_ade = 1.0 / kappa - (d / kappa**2) / (alpha + d / kappa + 1j * omega)
        self.assertLess(abs(s_inv_exact - s_inv_ade), 1e-15)

        # Verify oracle values appear explicitly in the updated notes
        sem = (REPO_ROOT / "docs/physics/0700-shared-magnetoelastic-semantics.md").read_text("utf-8")
        mp = (REPO_ROOT / "docs/physics/0725-coupled-magnon-polaron-frequency-domain.md").read_text("utf-8")
        for token in ("-4.48228", "0.443746", "-2.971754", "36.040", "17.704"):
            self.assertIn(token, sem)
        for token in ("36.040", "17.704", "8.535", "79.6312", "112.6155"):
            self.assertIn(token, mp)


if __name__ == "__main__":
    unittest.main()
