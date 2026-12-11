"""Verify that the native launcher checks the driver result before handing off to the solver."""

import json
import os
import unittest
from unittest.mock import patch

import mumax3_device


class CudaIdentityTests(unittest.TestCase):
    def launch(self, devices, allocation):
        argv = ["/opt/mumax3", "-o", "/result", "study.mx3"]
        reader, writer = os.pipe()
        with os.fdopen(reader) as stream, os.fdopen(writer, "w") as report, \
                patch.dict(os.environ, {"TESTLAB_ALLOCATED_GPU_UUID": allocation}), \
                patch.object(mumax3_device, "visible_devices", return_value=devices), \
                patch("os.fdopen", return_value=report) as fdopen, patch("os.execvp") as execute:
            result = mumax3_device.main(argv)
            fdopen.assert_called_once_with(3, "w", encoding="utf-8")
            self.assertTrue(report.closed)
            self.assertEqual(json.load(stream), devices)
            if result == 78:
                execute.assert_not_called()
            else:
                execute.assert_called_once_with(argv[0], argv)
            return result

    def test_exactly_one_device_and_matching_uuid_are_required_even_for_identical_names(self):
        one = {"name": "same GPU", "uuid": "GPU-123a"}
        two = {"name": "same GPU", "uuid": "GPU-456b"}
        for devices in ([], [two], [one, two]):
            with self.subTest(devices=devices):
                self.assertEqual(self.launch(devices, "GPU-123a"), 78)
        self.assertIsNone(self.launch([one], "GPU-123A"))
