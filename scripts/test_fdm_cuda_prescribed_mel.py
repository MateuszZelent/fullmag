"""Checks for the managed FDM CUDA prescribed-strain observable scope."""
import json
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import check_fdm_cuda_prescribed_mel as mel


class PrescribedMelEvidenceTests(unittest.TestCase):
    def cases(self):
        return [dict(engine=engine, precision=precision, fields=fields,
                     observation_d2h_bytes=1024 if engine == 'cuda_fdm' and fields else None)
                for precision in ('single', 'double')
                for engine, fields in (('cuda_fdm', True),
                                       ('cuda_native_multilayer_convolution', True),
                                       ('cuda_native_multilayer_convolution', False))]

    def test_report_requires_all_cuda_lanes_and_field_accounting(self):
        cases = self.cases()
        report = lambda rows: ('FDM_PRESCRIBED_MEL_REPORT ' + json.dumps(rows) + '\n').encode()
        self.assertEqual(mel.validate_report(report(cases)), {'verified_runs': 6})
        for field, value in (('engine', 'cpu_reference'), ('precision', 'unknown'),
                             ('observation_d2h_bytes', 0)):
            broken = [dict(case) for case in cases]
            broken[0][field] = value
            with self.subTest(field=field), self.assertRaises(ValueError):
                mel.validate_report(report(broken))
        for rows in (cases[:-1], cases + cases[:1]):
            with self.assertRaises(ValueError):
                mel.validate_report(report(rows))

    def test_runtime_provenance_rejects_fallback_and_missing_counts(self):
        prov = {'execution_engine': 'cuda_fdm', 'precision': 'double', 'lossy_fallback_used': False,
                'fdm_gpu_execution_receipt': {'validation_state': 'validated', 'executed': 'cuda_fdm',
                    'fallback_count': 0, 'executed_device_operator_mask': 1,
                    'executed_host_operator_mask': 0,
                    'transfer_counts': {'observation_full_vector_d2h_bytes': 1024}}}
        self.assertEqual(mel.runtime_case(prov, True)['observation_d2h_bytes'], 1024)
        for key, value in (('fallback_count', 1), ('executed_device_operator_mask', 0),
                           ('executed_host_operator_mask', 1), ('validation_state', 'unverified')):
            broken = {**prov, 'fdm_gpu_execution_receipt': {**prov['fdm_gpu_execution_receipt'], key: value}}
            with self.subTest(key=key), self.assertRaises(ValueError):
                mel.runtime_case(broken, True)
        with self.assertRaises(ValueError):
            mel.runtime_case({**prov, 'lossy_fallback_used': True}, True)


if __name__ == '__main__':
    unittest.main()
