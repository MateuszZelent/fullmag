"""Recognize only managed exports, preserve image layers and every unproven pin."""
from __future__ import annotations

import hashlib
import re


def _local(reference):
    return reference.removeprefix("localhost/") if isinstance(reference, str) else ""


def tag_family(reference, project=None):
    """Match complete managed names, including Podman's local registry prefix."""
    reference = _local(reference)
    if not reference.startswith("fullmag/"):
        return None
    local = reference[len("fullmag/"):]
    if project is None:
        if re.fullmatch(r"toolchain-catalog-v1:sha256-[a-f0-9]{64}", local):
            return "toolchain-catalog"
        scope = r"fullmag-(?:master|worktree-[a-z0-9_-]+)"
        export = r"(?:fullmag-worktree-[a-z0-9_-]+-)?"
        legacy = lambda limit: scope + r"-[a-f0-9]{16}-"
    else:
        if not re.fullmatch(r"fullmag-(?:master|worktree-[a-z0-9_-]+)", project):
            return None
        scope = re.escape(project)
        export = "" if project == "fullmag-master" else scope + "-"
        suffix = hashlib.sha256(project.encode()).hexdigest()[:16]
        legacy = lambda limit: re.escape(project[:limit].rstrip("-_") + "-" + suffix + "-")
    family = re.fullmatch(export + r"(development-dev|development-backend|fem-gpu-toolchain):inputs-[a-f0-9]{24}", local)
    if family:
        return family[1]
    if re.fullmatch(scope + r"-base:sha-[a-f0-9]{64}", local):
        return "base"
    for prefix, patterns, name in (
            (legacy(96), r"fem-gpu-toolchain:cuda12\.6\.3", "legacy-toolchain"),
            (legacy(80), r"development-base:(?:live-shadow-v1|direct-base-[a-f0-9]{20})", "legacy-base"),
            (legacy(80), r"dev:(?:live-shadow-v1|direct-runtime-[a-f0-9]{20})", "legacy-dev")):
        if re.fullmatch(prefix + patterns, local):
            return name
    return None


def classify_reference(project, ref, image, consumers, pin):
    """Only proven secondary aliases may be untagged; never remove a final tag."""
    image_id = image.get("Id")
    family = tag_family(ref, project)
    result = {"reference": ref, "family": family, "image_id": image_id, "state": "retained",
              "estimated_reclaimable_bytes": 0}
    if not family or not isinstance(image_id, str) or not re.fullmatch("sha256:[a-f0-9]{64}", image_id):
        return dict(result, reason="unverified-reference")
    for row in consumers:
        used = row.get("Image")
        if not isinstance(used, str) or not re.fullmatch("(?:sha256:)?[a-f0-9]{64}", used):
            return dict(result, reason="unknown-container-image")
        if (used.removeprefix("sha256:") == image_id[7:]
                or _local(row.get("Config", {}).get("Image")) == _local(ref)):
            return dict(result, reason="container-pin")
    descriptor = image.get("Descriptor") or {}
    if (image.get("RepoDigests") or image.get("Manifests")
            or descriptor and descriptor.get("mediaType") not in {
                "application/vnd.oci.image.manifest.v1+json",
                "application/vnd.docker.distribution.manifest.v2+json"}):
        return dict(result, reason="manifest-pin")
    if family not in ("base", "fem-gpu-toolchain"):
        return dict(result, reason="no-independent-layer-pin")
    key = (image.get("Config", {}).get("Labels") or {}).get("org.fullmag.toolchain.catalog-key")
    if not isinstance(key, str) or not re.fullmatch("[a-f0-9]{64}", key):
        return dict(result, reason="no-verified-catalog")
    anchor = "fullmag/toolchain-catalog-v1:sha256-" + key
    if (not pin or pin.get("image_id") != image_id or pin.get("key") != key
            or pin.get("anchor") != anchor or pin.get("consumer_project") != project):
        return dict(result, reason="unverified-consumer-pin")
    expected = "fullmag/" + project + "-base:sha-" + image_id[7:]
    export = pin.get("producer_reference") if pin.get("producer_project") == project else None
    allowed = {expected, anchor}
    if tag_family(export, project) == "fem-gpu-toolchain":
        allowed.add(export)
    tags = image.get("RepoTags")
    if (not isinstance(tags, list) or not {anchor, _local(ref)}.issubset({_local(tag) for tag in tags})
            or not all(_local(tag) in allowed for tag in tags) or _local(ref) == anchor):
        return dict(result, reason="other-alias-or-no-anchor")
    return dict(result, state="eligible-alias", reason="independent-catalog-anchor")
