"""Verify the CUDA mask in the native oracle's process before exec."""

import ctypes
import json
import os
import sys
import uuid


def visible_devices():
    """Query the CUDA driver, not the list of GPUs requested by the scheduler."""
    cuda = ctypes.CDLL("libcuda.so.1")

    def call(fn, *args):
        status = fn(*args)
        if status != 0:
            raise RuntimeError(f"{fn.__name__} returned CUDA error {status}")

    count = ctypes.c_int()
    call(cuda.cuInit, 0)
    call(cuda.cuDeviceGetCount, ctypes.byref(count))
    devices = []
    for ordinal in range(count.value):
        dev = ctypes.c_int()
        parent = (ctypes.c_ubyte * 16)()
        identifier = (ctypes.c_ubyte * 16)()
        name = ctypes.create_string_buffer(256)
        call(cuda.cuDeviceGet, ctypes.byref(dev), ordinal)
        call(cuda.cuDeviceGetUuid, parent, dev)
        call(cuda.cuDeviceGetUuid_v2, identifier, dev)
        call(cuda.cuDeviceGetName, name, len(name), dev)
        # v2 returns the compute instance UUID for MIG, distinct from the physical GPU.
        prefix = "GPU-" if bytes(parent) == bytes(identifier) else "MIG-"
        devices.append({"uuid": prefix + str(uuid.UUID(bytes=bytes(identifier))), "name": name.value.decode()})
    return devices


def main(argv):
    # FD 3 belongs to the runner. Close it before MuMax3 reads the study.
    with os.fdopen(3, "w", encoding="utf-8") as report:
        try:
            devices = visible_devices()
        except (OSError, RuntimeError, AttributeError) as error:
            print(f"CUDA device verification failed: {error}", file=sys.stderr)
            devices = []
        json.dump(devices, report)
    expected = os.environ.get("TESTLAB_ALLOCATED_GPU_UUID", "")
    if len(devices) != 1 or devices[0]["uuid"].lower() != expected.lower():
        print("CUDA mask did not resolve to the allocated GPU", file=sys.stderr)
        return 78
    os.execvp(argv[0], argv)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
