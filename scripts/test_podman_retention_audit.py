from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, patch

import podman_retention_audit as audit
import podman_storage_watch as watch


class AllocationTests(unittest.TestCase):
    def test_require_all_roots_and_ignore_subtrees(self):
        roots = ['/a/_data', '/b/_data']
        raw = b'4\t/a/_data/private\x008\t/a/_data\x00'
        with self.assertRaises(ValueError):
            audit.allocations(roots, raw)
        self.assertEqual(audit.allocations(roots, raw + b'1\t/b/_data\x00'), {'a': 8, 'b': 1})

    def test_coalesce_and_refuse_to_mix_with_package_series(self):
        with tempfile.TemporaryDirectory() as tmp:
            args = Mock(run='audit', store='a' * 64, action='start', allocations=True)
            binding = Mock(engine='podman', store_sha256=args.store)
            with (patch.object(watch, 'metadata_volume', return_value=(Path(tmp), args.store)),
                  patch.object(watch.time, 'time', return_value=100000) as now,
                  patch.object(audit, 'measure') as scan):
                scan.return_value = dict(quality='stable', volume_list_changed=False, packages=[],
                                         volume_bytes={'a': 4, 'b': 2})
                watch.run(binding, args)
                args.action = 'sample'
                watch.run(binding, args)
                scan.assert_called_once()
                now.return_value += watch.DAY
                scan.return_value = dict(scan.return_value, volume_bytes={'a': 2, 'c': 1})
                self.assertEqual(watch.run(binding, args)['changes'][1], {'a': -2, 'b': -2, 'c': 1})
                args.allocations = False
                with self.assertRaisesRegex(ValueError, 'scope mismatch'):
                    watch.run(binding, args)
