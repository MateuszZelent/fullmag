"""Read-only, bounded host observations of DEV images and service writable layers.

Image Size can include all parent layers. The engine's SizeRw is a sample,
not a space reservation or a proof that deleting a container frees these bytes.
"""
from collections import Counter
import json
import re
import subprocess

from bootstrap_docker_toolchain import control_volume_name
from docker_compose_identity import validate_source_labels
from docker_worktree_images import tag_family

_ERRORS = (KeyError, TypeError, AttributeError, ValueError, RuntimeError, OSError, subprocess.SubprocessError)


def _require(condition, detail):
    if not condition:
        raise ValueError(detail)


def _digest(value):
    _require(isinstance(value, str) and re.fullmatch("sha256:[0-9a-f]{64}", value), "invalid image digest")
    return value


def _display_name(tag):
    # The compatibility CLI shortens docker.io/fullmag in image ls, while
    # Podman inspect keeps it. This is a read-only comparison, never a pin.
    return tag.removeprefix("docker.io/") if tag.startswith("docker.io/fullmag/") else tag


def _tags(binding, command):
    raw = command(binding, "image", "ls", "--no-trunc", "--format", "{{.ID}}\t{{.Repository}}:{{.Tag}}")
    result = {}
    for line in raw.splitlines():
        image, tag = line.split("\t")
        tag = _display_name(tag)
        if tag_family(tag) is None:
            continue
        _require(tag not in result and len(result) < 8192, "oversized or ambiguous DEV tag inventory")
        result[tag] = _digest(image)
    return result


def _inspect(binding, command, names, *args):
    ids = sorted(names)
    _require(len(ids) <= 8192, "oversized layer inventory")
    for offset in range(0, len(ids), 16):
        batch = ids[offset:offset + 16]
        rows = json.loads(command(binding, *args, *batch, timeout=60))
        _require(isinstance(rows, list) and sorted(row["Id"] for row in rows) == batch,
                 "missing or duplicate layer observation")
        yield from rows


def _images(binding, command):
    tags = _tags(binding, command)
    expected = {}
    for tag, image in tags.items():
        expected.setdefault(image, set()).add(tag)
    layers = Counter()
    records = []
    for row in _inspect(binding, command, expected, "image", "inspect"):
        image, size, stack, refs = row["Id"], row["Size"], row["RootFS"]["Layers"], row["RepoTags"]
        _require(type(size) is int and size >= 0 and isinstance(stack, list) and isinstance(refs, list)
                 and all(isinstance(ref, str) for ref in refs), "inconsistent image metadata")
        managed = [_display_name(ref) for ref in refs if tag_family(_display_name(ref))]
        _require(len(managed) == len(set(managed)) and set(managed) == expected[image], "inconsistent aliases")
        layers.update({_digest(item) for item in stack})
        records.append(dict(image_id=image, tags=sorted(expected[image]), layer_count=len(stack),
                            reported_size_bytes=size, other_tags=len(refs) - len(expected[image])))
    _require(tags == _tags(binding, command), "DEV tags changed during inspection")
    return dict(quality="observed", scope="managed-tags-only", tag_count=len(tags),
                records=sorted(records, key=lambda row: row["image_id"]), distinct_layer_digests=len(layers),
                shared_layer_digests=sum(n > 1 for n in layers.values()), additive=False, deletion_approved=False)


def _services(documents, identities):
    selected, unverified = {}, []
    for doc in documents:
        labels = doc["Config"]["Labels"]
        project, service = (labels.get("com.docker.compose." + key) for key in ("project", "service"))
        if not (isinstance(project, str) and re.fullmatch("fullmag-(?:master|worktree-[a-z0-9_-]+)", project)
                and service in ("backend", "frontend")):
            continue
        identifier = doc["Id"]
        _require(re.fullmatch("[a-f0-9]{64}", identifier), "invalid container ID")
        try:
            identity = identities[project]
            validate_source_labels(doc, identity)
            mounts = {m["Destination"]: m for m in doc["Mounts"]}
            checkout, control = mounts["/opt/fullmag/source"], mounts["/opt/fullmag/control"]
            _require(checkout["Type"] == "bind" and checkout["Source"] == identity["source_root"]
                     and checkout["RW"] is False and control["Type"] == "volume"
                     and control["Name"] == control_volume_name(project) and doc["State"]["StartedAt"],
                     "unverified service mounts or start")
            selected[identifier] = dict(project=project, service=service, image_id=_digest(doc["Image"]),
                                        running=doc["State"]["Running"], started_at=doc["State"]["StartedAt"])
        except (KeyError, TypeError, ValueError):
            unverified.append(identifier)
    return selected, sorted(unverified)


def _writable(binding, command, services):
    selected, unverified = services
    records = []
    for row in _inspect(binding, command, selected, "container", "inspect", "--size"):
        identifier, size = row["Id"], row["SizeRw"]
        target = selected[identifier]
        _require(type(size) is int and size >= 0 and target["image_id"] == row["Image"]
                 and row["State"]["StartedAt"] == target["started_at"]
                 and row["State"]["Running"] is target["running"], "changed service or missing writable size")
        records.append(dict(id=identifier, **target, size_rw_bytes=size))
    return dict(quality="unknown" if unverified else "observed", scope="registered-dev-services-only",
                unverified=unverified, records=sorted(records, key=lambda row: row["id"]), deletion_approved=False)


def observe(binding, command, documents, identities, mode):
    """Fetch metadata without mounting volumes, pulling images or starting a builder."""
    try:
        images = _images(binding, command)
    except _ERRORS:
        images = dict(quality="unknown", reason="incomplete-or-changing-image-metadata", deletion_approved=False)
    if mode != "deep":
        return images, "unmeasured"
    try:
        writable = _writable(binding, command, _services(documents, identities))
    except _ERRORS:
        writable = dict(quality="unknown", reason="incomplete-or-changing-service-metadata", deletion_approved=False)
    return images, writable


def recheck(writable, before, after, identities):
    if writable != "unmeasured" and _services(before, identities) != _services(after, identities):
        return dict(quality="unknown", reason="services-changed-during-scan", deletion_approved=False)
    return writable


def builder(binding, mode):
    """Report only aggregate counters. Buildah external rows lack SizeRw and owner pins."""
    from docker_engine_inventory import _json

    def snapshot():
        rows = _json(binding.native_argv("ps", "--all", "--external", "--no-trunc", "--format", "json"))
        _require(isinstance(rows, list) and len(rows) <= 8192, "invalid container inventory")
        seen, external = set(), {}
        for row in rows:
            key = row["Id"]
            _require(re.fullmatch("[0-9a-f]{64}", key) and key not in seen and row["State"],
                     "missing or duplicate container")
            seen.add(key)
            if row["State"] == "storage":
                external[key] = (row["ImageID"], row["Command"] == ["buildah"])
        return external

    if binding.engine != "podman":
        return dict(quality="unknown", reason="requires-podman", deletion_approved=False)
    try:
        binding.recheck()
        before = snapshot()
        images = "unmeasured"
        if mode == "deep":
            # Never propagate RawReclaimable. It can cover images referenced by
            # active external build containers, and includes unrelated projects.
            rows = _json(binding.native_argv("system", "df", "--format", "json"))
            image, = [row for row in rows if row["Type"] == "Images"]
            _require(all(type(image[k]) is int and image[k] >= 0 for k in ("Total", "Active", "RawSize"))
                     and image["Active"] <= image["Total"], "invalid image counters")
            images = dict(total=image["Total"], active=image["Active"], reported_size_bytes=image["RawSize"])
            _require(snapshot() == before, "external storage changed")
        binding.recheck()
        return dict(quality="observed", scope="podman-store", external_containers=len(before),
                    buildah_containers=sum(known for _, known in before.values()), store_images=images,
                    builder_cache_bytes=None, additive=False, deletion_approved=False)
    except _ERRORS:
        return dict(quality="unknown", reason="incomplete-or-changing-builder-metadata", deletion_approved=False)
