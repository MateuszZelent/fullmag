"""Private QA workspace shared by managed checks under the backend build lock."""
from __future__ import annotations

import docker_dev_codegen as codegen
import docker_shared_build_storage as shared
from docker_build_control import BuildControlError


QA_TARGET = "/build/verification/authoring-contracts/target"

# Distinguish a known guest failure from a disconnected Docker client. Pass
# argv verbatim (no eval), and keep the nonce out of the child environment.
EXIT_WITNESS = r'''
nonce=$1
shift
"$@"
code=$?
printf '\nFULLMAG_QA_EXIT=%s:%s\n' "$nonce" "$code" >&2
exit "$code"
'''


def admit_backend_mounts(document, control):
    """A matching volume name alone would also admit the ledger or another generation."""
    from docker_group_storage import role_subpath
    for path, subpath in (("/build", role_subpath(control, "backend")),
                          ("/opt/fullmag/control", control.namespace)):
        mounts = [row for row in document["Mounts"] if row.get("Destination") == path
                  or row.get("Destination", "").startswith(path + "/")]
        if (len(mounts) != 1 or mounts[0]["Destination"] != path
                or mounts[0].get("Type") != "volume" or mounts[0].get("RW") is not True
                or mounts[0].get("Name") != control.volume
                or (codegen._mount_subpath(document, mounts[0], path) or "") != subpath):
            raise BuildControlError(f"QA requires the selected private mount and namespace at {path}")


def admit_cargo_home(document, layout):
    """Use only the selected project's writable dependency subpath."""
    target = codegen._environment(document).get("FULLMAG_SHARED_CARGO_HOME")
    if not target:
        return "/build/cargo"
    if target != shared.SHARED_CARGO_TARGET:
        raise BuildControlError("QA shared Cargo path differs from the managed dependency cache")
    mounts = [row for row in document["Mounts"] if row.get("Destination") == target
              or row.get("Destination", "").startswith(target + "/")]
    from docker_backend_volume_cache import _safe_project_id
    project = _safe_project_id(layout)
    expected = shared.shared_volume_names(project)[shared.CARGO_ROLE]
    if (len(mounts) != 1 or mounts[0]["Destination"] != target
            or mounts[0].get("Type") != "volume" or mounts[0].get("RW") is not True
            or mounts[0].get("Name") != expected
            or codegen._mount_subpath(document, mounts[0], target) != shared.CARGO_HOME_DIRECTORY):
        raise BuildControlError("QA shared Cargo home requires the selected project's exact writable mount")
    return target


def apply_qa_environment(root, environment):
    """Embedded in the guest. The caller must hold the runtime build lock."""
    import hashlib
    import os
    import re
    import stat

    home = environment.get("FULLMAG_SHARED_CARGO_HOME") or "/build/cargo"
    if home not in ("/build/cargo", "/opt/fullmag/shared-cargo") or environment.get("CARGO_HOME") != home:
        raise RuntimeError("QA Cargo home differs from the admitted mount")
    toolchain = environment.get("FULLMAG_TOOLCHAIN_IMAGE_ID", "")
    if not re.fullmatch(r"sha256:[0-9a-f]{64}", toolchain):
        raise RuntimeError("QA requires a pinned toolchain image")
    cuda = environment.get("FULLMAG_DEV_CUDA_ARCHITECTURES", "")
    abi = hashlib.sha256(f"fullmag.qa-target.v1\n{toolchain}\n{cuda}".encode()).hexdigest().encode()
    qa = root / "verification" / "authoring-contracts"
    target = qa / "target"
    temp = qa / "tmp"
    device = root.lstat().st_dev
    for path in (root, qa.parent, qa, target, temp):
        if path != root:
            path.mkdir(exist_ok=True)
        info = path.lstat()
        if not stat.S_ISDIR(info.st_mode) or info.st_dev != device or path.is_mount() and path != root:
            raise RuntimeError("QA path must stay in the private build volume")

    # No replacement, implicit adoption or deletion of an incompatible cache.
    pin = target / ".fullmag-qa-abi"
    try:
        fd = os.open(pin, os.O_RDONLY | os.O_NONBLOCK | os.O_NOFOLLOW)
    except FileNotFoundError:
        if any(target.iterdir()):
            raise RuntimeError("Existing QA target lacks an ABI pin, preserve it for owner review")
        with pin.open("xb") as stream:
            stream.write(abi)
    else:
        try:
            info = os.fstat(fd)
            if (not stat.S_ISREG(info.st_mode) or info.st_nlink != 1
                    or os.read(fd, len(abi) + 1) != abi):
                raise RuntimeError("QA ABI changed, preserve the old target for owner review")
        finally:
            os.close(fd)

    # Cargo's OUT_DIR fallback keeps native builds inside the same QA target.
    for component in ("FDM", "FEM", "POSTPROCESS"):
        environment.pop(f"FULLMAG_{component}_NATIVE_BUILD_ROOT", None)
    environment.update(
        CARGO_TARGET_DIR=str(target), FULLMAG_CARGO_TARGET_DIR=str(target),
        CARGO_BUILD_TARGET_DIR=str(target), CARGO_BUILD_BUILD_DIR=str(target),
        CARGO_TARGET_ROOT=str(qa), FULLMAG_CARGO_TARGET_ROOT=str(qa),
        TMPDIR=str(temp), FULLMAG_TEMP_ROOT=str(temp),
    )
