//! Lightweight PyO3 bindings for Fullmag's Analytical Model Library (`_fullmag_analytical`).
//!
//! Deliberately depends ONLY on `fullmag-analytical-models` (no solvers, no CUDA, no HTTP)
//! so `pip install "fullmag[analytical]"` works cleanly in standalone Python/Jupyter environments.

use fullmag_analytical_models::{
    assess_saved_model_record, AnalyticalModelError, AnalyticalModelRegistry, EvaluateRequest,
    FitRequest, SavedModelRecordInput, ValidateRequest,
};
use pyo3::exceptions::{PyKeyError, PyRuntimeError, PyValueError};
use pyo3::prelude::*;

fn map_model_error(err: AnalyticalModelError) -> PyErr {
    match err {
        AnalyticalModelError::NotFound(msg) => PyKeyError::new_err(msg),
        AnalyticalModelError::InvalidComposition(msg)
        | AnalyticalModelError::InvalidParameter(msg)
        | AnalyticalModelError::UnsupportedQuantity(msg) => PyValueError::new_err(msg),
        AnalyticalModelError::NumericalFailure(msg) => PyRuntimeError::new_err(msg),
    }
}

#[pyfunction]
fn list_manifests_json() -> PyResult<String> {
    let registry = AnalyticalModelRegistry::new_builtin();
    serde_json::to_string(&registry.list_manifests())
        .map_err(|e| PyRuntimeError::new_err(format!("serialization error: {e}")))
}

#[pyfunction]
fn get_manifest_json(model_id: &str) -> PyResult<String> {
    let registry = AnalyticalModelRegistry::new_builtin();
    let model = registry.get(model_id).map_err(map_model_error)?;
    serde_json::to_string(&model.manifest())
        .map_err(|e| PyRuntimeError::new_err(format!("serialization error: {e}")))
}

#[pyfunction]
fn evaluate_json(model_id: &str, request_json: &str) -> PyResult<String> {
    let request: EvaluateRequest = serde_json::from_str(request_json)
        .map_err(|e| PyValueError::new_err(format!("invalid evaluate request JSON: {e}")))?;
    let registry = AnalyticalModelRegistry::new_builtin();
    let result = registry
        .evaluate(model_id, &request)
        .map_err(map_model_error)?;
    serde_json::to_string(&result)
        .map_err(|e| PyRuntimeError::new_err(format!("serialization error: {e}")))
}

#[pyfunction]
fn fit_json(model_id: &str, request_json: &str) -> PyResult<String> {
    let request: FitRequest = serde_json::from_str(request_json)
        .map_err(|e| PyValueError::new_err(format!("invalid fit request JSON: {e}")))?;
    let registry = AnalyticalModelRegistry::new_builtin();
    let result = registry.fit(model_id, &request).map_err(map_model_error)?;
    serde_json::to_string(&result)
        .map_err(|e| PyRuntimeError::new_err(format!("serialization error: {e}")))
}

#[pyfunction]
fn validate_json(model_id: &str, request_json: &str) -> PyResult<String> {
    let request: ValidateRequest = serde_json::from_str(request_json)
        .map_err(|e| PyValueError::new_err(format!("invalid validate request JSON: {e}")))?;
    let registry = AnalyticalModelRegistry::new_builtin();
    let result = registry
        .validate(model_id, &request)
        .map_err(map_model_error)?;
    serde_json::to_string(&result)
        .map_err(|e| PyRuntimeError::new_err(format!("serialization error: {e}")))
}

#[pyfunction]
fn inspect_saved_record_json(record_json: &str) -> PyResult<String> {
    let record: SavedModelRecordInput = serde_json::from_str(record_json)
        .map_err(|e| PyValueError::new_err(format!("invalid saved model record JSON: {e}")))?;
    let registry = AnalyticalModelRegistry::new_builtin();
    let report = assess_saved_model_record(&registry, &record);
    serde_json::to_string(&report)
        .map_err(|e| PyRuntimeError::new_err(format!("serialization error: {e}")))
}

#[pyfunction]
fn implementation_version() -> &'static str {
    fullmag_analytical_models::IMPLEMENTATION_VERSION
}

#[pyfunction]
fn contract_version() -> &'static str {
    fullmag_analytical_models::ANALYTICAL_CONTRACT_VERSION
}

#[pymodule]
fn _fullmag_analytical(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(list_manifests_json, m)?)?;
    m.add_function(wrap_pyfunction!(get_manifest_json, m)?)?;
    m.add_function(wrap_pyfunction!(evaluate_json, m)?)?;
    m.add_function(wrap_pyfunction!(fit_json, m)?)?;
    m.add_function(wrap_pyfunction!(validate_json, m)?)?;
    m.add_function(wrap_pyfunction!(inspect_saved_record_json, m)?)?;
    m.add_function(wrap_pyfunction!(implementation_version, m)?)?;
    m.add_function(wrap_pyfunction!(contract_version, m)?)?;
    Ok(())
}
