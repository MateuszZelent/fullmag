"""Verify that the native launcher checks the driver result before handing off to the solver."""

import json
import os
import unittest
import uuid
from unittest.mock import patch

import mumax3_device


class CudaIdentityTests(unittest.TestCase):
    def test_driver_bytes_distinguish_instances_from_the_parent_gpu(self):
        parent = uuid.UUID("11111111-2222-3333-4444-555555555555")
        instance = uuid.UUID("11111111-2222-3333-4444-aaaaaaaaaaaa")

        class FakeDriver:
            def cuInit(self, flags):
                return 0

            def cuDeviceGetCount(self, count):
                count._obj.value = 2
                return 0

            def cuDeviceGet(self, dev, ordinal):
                dev._obj.value = ordinal
                return 0

            def cuDeviceGetUuid(self, output, dev):
                output[:] = parent.bytes
                return 0

            def cuDeviceGetUuid_v2(self, output, dev):
                output[:] = (instance if dev.value else parent).bytes
                return 0

            def cuDeviceGetName(self, output, size, dev):
                output.value = b"same GPU"
                return 0

        with patch("ctypes.CDLL", return_value=FakeDriver()):
            actual = mumax3_device.visible_devices()
        self.assertEqual([device["uuid"] for device in actual], ["GPU-" + str(parent), "MIG-" + str(instance)])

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
