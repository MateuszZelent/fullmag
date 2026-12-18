"""Protect the single-grid CUDA constructor from duplicate workspace hashing."""
from pathlib import Path
import unittest


ROOT = Path(__file__).resolve().parents[1] / "backends/fdm"


class WorkspaceSetupTest(unittest.TestCase):
    def test_only_final_descriptors_build_the_workspace_identity(self):
        source = (ROOT / "api/c_api.cpp").read_text()
        common = source.index("static fullmag_fdm_backend *fullmag_fdm_backend_create_impl(")
        legacy = source.index("fullmag_fdm_backend *fullmag_fdm_backend_create(", common)
        extended = source.index("static int fullmag_fdm_backend_create_time_policy_v2_checked_impl(", legacy)
        identity = "context_build_workspace_dependency_identity_v1("
        self.assertEqual(source[common:legacy].count(identity), 0)
        self.assertEqual(source[legacy:extended].count(identity), 1)
        self.assertEqual(source[extended:].count(identity), 1)
        final_hash = source.index(identity, extended)
        for setting in ("context_upload_single_grid_vdw_thermo_llb_v1(", "ctx->D_rotated_interfacial ="):
            self.assertLess(source.index(setting, extended), final_hash)

    def test_spectra_are_not_copied_into_a_serialized_vector(self):
        source = (ROOT / "gpu/cuda/runtime/workspace_dependency_identity.cpp").read_text()
        self.assertNotIn("std::vector<uint8_t> spectra;", source)


if __name__ == "__main__":
    unittest.main()
