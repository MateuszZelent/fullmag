"""Public Python interface to Fullmag's versioned Analytical Model Library (`fm.analysis.models`).

Backends:
1. Direct native PyO3 extension `_fullmag_analytical` (installed via `pip install "fullmag[analytical]"`),
   zero dependency on FDM/FEM solvers or CUDA.
2. Optional HTTP client delegation (`api_base_url="http://127.0.0.1:<port>"`) against a running
   Fullmag API v2 server when `_fullmag_analytical` is not installed locally.
"""

from __future__ import annotations

import json
import urllib.error
import urllib.parse
import urllib.request
from typing import Any, Mapping, Sequence

try:
    import _fullmag_analytical as _native  # type: ignore[import-not-found]
except ImportError:
    _native = None


CONTRACT_VERSION = "fullmag.analytical_model_contract.v2"


class AnalyticalModelsUnavailableError(RuntimeError):
    """Raised when neither `_fullmag_analytical` nor an explicit `api_base_url` is available."""


class AnalyticalModelCompatibilityError(ValueError):
    """Raised when a saved model record cannot be safely restored or migrated without guessing."""

    def __init__(self, report: Mapping[str, Any]) -> None:
        self.report = dict(report)
        reason = report.get("reason") or f"Incompatible saved model record ({report.get('code')})"
        super().__init__(str(reason))


def has_native_backend() -> bool:
    """Return True when the lightweight `_fullmag_analytical` PyO3 extension is importable."""
    return _native is not None


def contract_version() -> str:
    """Return the canonical analytical model contract version string."""
    if _native is not None and hasattr(_native, "contract_version"):
        return str(_native.contract_version())
    return CONTRACT_VERSION


def implementation_version() -> str:
    """Return the native implementation version string."""
    if _native is None:
        raise AnalyticalModelsUnavailableError(
            "Native analytical model backend '_fullmag_analytical' is not installed. "
            "Install with: pip install \"fullmag[analytical]\""
        )
    return str(_native.implementation_version())


def _http_json(
    api_base_url: str,
    method: str,
    path: str,
    body: Mapping[str, Any] | None = None,
) -> Any:
    url = api_base_url.rstrip("/") + path
    data = json.dumps(body).encode("utf-8") if body is not None else None
    headers = {"Accept": "application/json"}
    if data is not None:
        headers["Content-Type"] = "application/json"
    req = urllib.request.Request(url, data=data, headers=headers, method=method)
    try:
        with urllib.request.urlopen(req, timeout=30) as resp:
            return json.loads(resp.read().decode("utf-8"))
    except urllib.error.HTTPError as exc:
        detail = exc.read().decode("utf-8", errors="replace")
        if exc.code == 404:
            raise KeyError(detail) from exc
        if exc.code in (400, 422):
            raise ValueError(detail) from exc
        raise RuntimeError(f"HTTP {exc.code}: {detail}") from exc


def list_models(*, api_base_url: str | None = None) -> list[dict[str, Any]]:
    """Return declarative manifests for every registered analytical model."""
    if api_base_url:
        catalog = _http_json(api_base_url, "GET", "/v2/workspace/analytical-models")
        return list(catalog.get("models", []))
    if _native is None:
        raise AnalyticalModelsUnavailableError(
            "Install 'fullmag[analytical]' or pass api_base_url to query a running Fullmag API."
        )
    return list(json.loads(_native.list_manifests_json()))


def get_manifest(model_id: str, *, api_base_url: str | None = None) -> dict[str, Any]:
    """Return the declarative manifest for a single analytical model by stable `model_id`."""
    if api_base_url:
        for item in list_models(api_base_url=api_base_url):
            if item.get("model_id") == model_id:
                return item
        raise KeyError(f"analytical model '{model_id}' not found")
    if _native is None:
        raise AnalyticalModelsUnavailableError(
            "Install 'fullmag[analytical]' or pass api_base_url to query a running Fullmag API."
        )
    return dict(json.loads(_native.get_manifest_json(model_id)))


def load_preset(
    model_id: str,
    preset_id: str,
    *,
    api_base_url: str | None = None,
) -> dict[str, Any]:
    """Return a publication preset configuration ready to pass to `evaluate`."""
    manifest = get_manifest(model_id, api_base_url=api_base_url)
    for preset in manifest.get("presets", []):
        if preset.get("preset_id") == preset_id:
            return dict(preset)
    raise KeyError(f"preset '{preset_id}' not found on model '{model_id}'")


def evaluate(
    model_id: str,
    *,
    formulation: str | None = None,
    effects: Sequence[str] | None = None,
    parameters: Mapping[str, float] | None = None,
    quantity: str,
    sampling: Mapping[str, Any] | None = None,
    simulation_context: Mapping[str, Any] | None = None,
    api_base_url: str | None = None,
) -> dict[str, Any]:
    """Evaluate an analytical model for a physical SI quantity (e.g. `f_of_H`, `f0_scalar`, `f_of_k`, `f_of_kx_ky`)."""
    resolved_formulation = formulation
    resolved_effects: list[str]
    if resolved_formulation is None or effects is None:
        manifest = get_manifest(model_id, api_base_url=api_base_url)
        if resolved_formulation is None:
            default_form = next(
                (f["id"] for f in manifest.get("formulations", []) if f.get("is_default")),
                manifest["formulations"][0]["id"],
            )
            resolved_formulation = str(default_form)
        resolved_effects = (
            list(effects)
            if effects is not None
            else [e["id"] for e in manifest.get("extensions", []) if e.get("default_enabled")]
        )
    else:
        resolved_effects = list(effects)

    payload: dict[str, Any] = {
        "formulation_id": resolved_formulation,
        "enabled_effects": resolved_effects,
        "parameters_si": {k: float(v) for k, v in (parameters or {}).items()},
        "quantity": quantity,
        "sampling": dict(sampling or {}),
    }
    if simulation_context is not None:
        payload["simulation_context"] = dict(simulation_context)

    if api_base_url:
        encoded = urllib.parse.quote(model_id, safe="")
        return dict(
            _http_json(
                api_base_url,
                "POST",
                f"/v2/analysis/analytical-models/{encoded}/evaluate",
                payload,
            )
        )
    if _native is None:
        raise AnalyticalModelsUnavailableError(
            "Install 'fullmag[analytical]' or pass api_base_url to evaluate via Fullmag API."
        )
    return dict(json.loads(_native.evaluate_json(model_id, json.dumps(payload))))


def fit(
    model_id: str,
    *,
    formulation: str,
    effects: Sequence[str],
    quantity: str,
    parameters: Mapping[str, Mapping[str, Any]],
    x_si: Sequence[float],
    y_si: Sequence[float],
    branch_id: str | None = None,
    mode_id: str | None = None,
    sample_ids: Sequence[str] | None = None,
    sampling_hints: Mapping[str, Any] | None = None,
    max_iterations: int = 80,
    simulation_context: Mapping[str, Any] | None = None,
    api_base_url: str | None = None,
) -> dict[str, Any]:
    """Run bounded nonlinear least-squares fitting with per-parameter `fixed` / `fit` modes."""
    payload: dict[str, Any] = {
        "formulation_id": formulation,
        "enabled_effects": list(effects),
        "quantity": quantity,
        "parameters": {k: dict(v) for k, v in parameters.items()},
        "x_si": [float(v) for v in x_si],
        "y_si": [float(v) for v in y_si],
        "sampling_hints": dict(sampling_hints or {}),
        "max_iterations": int(max_iterations),
    }
    if branch_id is not None:
        payload["branch_id"] = str(branch_id)
    if mode_id is not None:
        payload["mode_id"] = str(mode_id)
    if sample_ids is not None:
        payload["sample_ids"] = [str(s) for s in sample_ids]
    if simulation_context is not None:
        payload["simulation_context"] = dict(simulation_context)

    if api_base_url:
        encoded = urllib.parse.quote(model_id, safe="")
        return dict(
            _http_json(
                api_base_url,
                "POST",
                f"/v2/analysis/analytical-models/{encoded}/fit",
                payload,
            )
        )
    if _native is None:
        raise AnalyticalModelsUnavailableError(
            "Install 'fullmag[analytical]' or pass api_base_url to fit via Fullmag API."
        )
    return dict(json.loads(_native.fit_json(model_id, json.dumps(payload))))


def validate(
    model_id: str,
    *,
    formulation: str,
    effects: Sequence[str],
    parameters: Mapping[str, float],
    quantity: str,
    x_si: Sequence[float],
    y_si: Sequence[float],
    branch_id: str | None = None,
    mode_id: str | None = None,
    sample_ids: Sequence[str] | None = None,
    sampling_hints: Mapping[str, Any] | None = None,
    domain_min_si: float | None = None,
    domain_max_si: float | None = None,
    tolerance_rel: float = 0.05,
    simulation_context: Mapping[str, Any] | None = None,
    api_base_url: str | None = None,
) -> dict[str, Any]:
    """Quantitatively validate an analytical model against simulation data in SI units."""
    payload: dict[str, Any] = {
        "formulation_id": formulation,
        "enabled_effects": list(effects),
        "parameters_si": {k: float(v) for k, v in parameters.items()},
        "quantity": quantity,
        "x_si": [float(v) for v in x_si],
        "y_si": [float(v) for v in y_si],
        "sampling_hints": dict(sampling_hints or {}),
        "tolerance_rel": float(tolerance_rel),
    }
    if branch_id is not None:
        payload["branch_id"] = str(branch_id)
    if mode_id is not None:
        payload["mode_id"] = str(mode_id)
    if sample_ids is not None:
        payload["sample_ids"] = [str(s) for s in sample_ids]
    if domain_min_si is not None:
        payload["domain_min_si"] = float(domain_min_si)
    if domain_max_si is not None:
        payload["domain_max_si"] = float(domain_max_si)
    if simulation_context is not None:
        payload["simulation_context"] = dict(simulation_context)

    if api_base_url:
        encoded = urllib.parse.quote(model_id, safe="")
        return dict(
            _http_json(
                api_base_url,
                "POST",
                f"/v2/analysis/analytical-models/{encoded}/validate",
                payload,
            )
        )
    if _native is None:
        raise AnalyticalModelsUnavailableError(
            "Install 'fullmag[analytical]' or pass api_base_url to validate via Fullmag API."
        )
    return dict(json.loads(_native.validate_json(model_id, json.dumps(payload))))


def inspect_saved_record(
    record: Mapping[str, Any],
    *,
    api_base_url: str | None = None,
) -> dict[str, Any]:
    """Fail-closed compatibility & proven-migration inspection for a saved analytical model record."""
    payload: dict[str, Any] = {
        "model_id": str(record.get("model_id", "")),
        "model_version": str(record.get("model_version", "")),
        "formulation_id": str(record.get("formulation_id", "")),
        "enabled_effects": [str(e) for e in record.get("enabled_effects", [])],
        "parameters_si": {
            str(k): float(v) for k, v in dict(record.get("parameters_si", {})).items()
        },
    }
    if record.get("contract_version") is not None:
        payload["contract_version"] = str(record["contract_version"])
    if record.get("implementation_version") is not None:
        payload["implementation_version"] = str(record["implementation_version"])
    if record.get("quantity") is not None:
        payload["quantity"] = str(record["quantity"])

    if api_base_url:
        return dict(
            _http_json(
                api_base_url,
                "POST",
                "/v2/analysis/analytical-models/inspect-record",
                payload,
            )
        )
    if _native is None:
        raise AnalyticalModelsUnavailableError(
            "Install 'fullmag[analytical]' or pass api_base_url to inspect saved model records."
        )
    return dict(json.loads(_native.inspect_saved_record_json(json.dumps(payload))))


def restore_saved_record(
    record: Mapping[str, Any],
    *,
    api_base_url: str | None = None,
) -> dict[str, Any]:
    """Restore a saved model record only if exact-compatible or proven-migrated; raises otherwise."""
    report = inspect_saved_record(record, api_base_url=api_base_url)
    status = report.get("status")
    if status == "blocked_read_only":
        raise AnalyticalModelCompatibilityError(report)
    if status == "proven_migration":
        return {
            "model_id": report["migrated_model_id"],
            "model_version": report["migrated_model_version"],
            "contract_version": report["migrated_contract_version"],
            "formulation_id": report["migrated_formulation_id"],
            "enabled_effects": list(report.get("migrated_enabled_effects", [])),
            "parameters_si": dict(report.get("migrated_parameters_si", {})),
            "compatibility": report,
            "original_record": dict(record),
        }
    return {
        "model_id": str(record["model_id"]),
        "model_version": str(record["model_version"]),
        "contract_version": report.get("original_contract_version") or CONTRACT_VERSION,
        "formulation_id": str(record["formulation_id"]),
        "enabled_effects": list(record.get("enabled_effects", [])),
        "parameters_si": dict(record.get("parameters_si", {})),
        "compatibility": report,
        "original_record": dict(record),
    }


__all__ = [
    "CONTRACT_VERSION",
    "AnalyticalModelCompatibilityError",
    "AnalyticalModelsUnavailableError",
    "contract_version",
    "evaluate",
    "fit",
    "get_manifest",
    "has_native_backend",
    "implementation_version",
    "inspect_saved_record",
    "list_models",
    "load_preset",
    "restore_saved_record",
    "validate",
]
