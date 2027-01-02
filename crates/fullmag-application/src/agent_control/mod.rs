//! Transport-neutral application port for Fullmag MCP `observer.v1` (P02).
//!
//! `Observer` decouples protocol transport (`fullmag-mcp`) from session state,
//! runtime ownership, and persistence (`fullmag-api`). Future P10–P20 phases
//! extend this namespace with sibling modules (`archive`, `operations`,
//! `authoring`, `planning`, `execution`, `evidence`, `analysis`, `campaigns`)
//! without changing `Observer` or `LiveRef`.

pub mod identity;
pub mod observation;

pub use identity::{
    validate_cursor_handle, validate_domain_id, validate_sha256_hex, DecimalU64, FiniteF64,
    GrantId, GrantProfile, GrantView, IdentityError, LiveRef, ObserverPermission, Principal,
    PrincipalId, ReadContext, RevisionSet, SessionPin, MAX_CURSOR_HANDLE_CHARS,
    MAX_DOMAIN_ID_BYTES, OBSERVER_AUDIENCE,
};
pub use observation::{
    AllowedSiParameter, Availability, DiagnosticEntry, DiagnosticSeverity,
    DiagnosticSeverityFilter, DiagnosticsPage, DiagnosticsQuery, ExecutedExecutionTier,
    ExecutionEvidence, ExecutionFallbackRecord, ExecutionModeCode, ExecutionQuery,
    ExecutionSummary, ExecutionTier, ModelMaterialSummary, ModelObjectSummary, ModelQuery,
    ModelSummary, Observation, ObservationData, ObservationSource, OperationAvailability,
    PerformanceQuery, PerformanceSummary, QualificationStatus, QualificationSummary,
    QuantityValueStatus, RateMeasurement, ReadError, ReadQuery, RequestedExecutionTier,
    ResolvedExecutionTier, ResultsQuery, ResultsSummary, SafeParamValue, ScalarObservation,
    ScalarQuantityEntry, ScriptDiskState, ScriptDivergenceReason, ScriptMetadata, ScriptQuery,
    ScriptSceneSyncState, ScriptSourceKind, SessionActiveLaneSummary, SessionSourceAvailability,
    SessionSummary, SiParameterValue, SolverStageSummary, SolverStatusQuery, StageMetric,
    StageMetricName, StageResultRef, StageStopReasonCode, StageTimingsMs, StepRange, WarningCode,
    DEFAULT_PAGE_LIMIT, MAX_DIAGNOSTICS_SCAN, MAX_PAGE_LIMIT, MAX_RESULT_REFS, MAX_RESULT_SCALARS,
    MAX_STAGE_IDS,
};

use std::future::Future;
use std::pin::Pin;

/// Pinned, sendable future returned by [`Observer::read`].
pub type ReadFuture<'a> = Pin<Box<dyn Future<Output = Result<Observation, ReadError>> + Send + 'a>>;

/// Transport-neutral read-only observer port implemented by `fullmag-api`.
pub trait Observer: Send + Sync {
    fn read<'a>(&'a self, ctx: ReadContext, query: ReadQuery) -> ReadFuture<'a>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use std::sync::Arc;

    #[test]
    fn decimal_u64_enforces_canonical_range_and_format() {
        let cases = [
            (0_u64, "0"),
            (1_u64, "1"),
            (9_007_199_254_740_993_u64, "9007199254740993"), // 2^53 + 1
            (u64::MAX, "18446744073709551615"),
        ];
        for (num, text) in cases {
            let encoded = serde_json::to_string(&DecimalU64::new(num)).expect("serialize");
            assert_eq!(encoded, format!("\"{text}\""));
            let decoded: DecimalU64 = serde_json::from_str(&encoded).expect("deserialize");
            assert_eq!(decoded.value(), num);
        }

        for invalid in [
            "\"\"",
            "\"00\"",
            "\"01\"",
            "\"+1\"",
            "\"-1\"",
            "\" 1\"",
            "\"18446744073709551616\"", // u64::MAX + 1
            "\"99999999999999999999999\"",
            "42", // JSON number instead of canonical string
            "null",
        ] {
            let res: Result<DecimalU64, _> = serde_json::from_str(invalid);
            assert!(res.is_err(), "must reject non-canonical decimal: {invalid}");
        }
    }

    #[test]
    fn finite_f64_rejects_nan_and_infinities() {
        assert!(FiniteF64::new(f64::NAN).is_err());
        assert!(FiniteF64::new(f64::INFINITY).is_err());
        assert!(FiniteF64::new(f64::NEG_INFINITY).is_err());
        assert_eq!(FiniteF64::new(-0.0).expect("zero").value().to_bits(), 0.0_f64.to_bits());
        let val = FiniteF64::new(0.0007).expect("finite");
        let json = serde_json::to_string(&val).expect("serialize");
        let roundtrip: FiniteF64 = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(roundtrip, val);
    }

    #[test]
    fn model_query_rejects_object_id_with_cursor_and_out_of_range_limit() {
        let live_ref = LiveRef {
            api_instance_id: "api-a".into(),
            session_id: "s-1".into(),
            session_epoch: "sci-a".into(),
            request_scope_epoch: "ctx-a:1".into(),
            scene_revision: Some(DecimalU64::new(1)),
            script_revision: None,
            run_id: None,
            attempt_id: None,
            ownership_epoch: None,
        };
        let conflicting = ReadQuery::GetModel(ModelQuery {
            expected: live_ref.clone(),
            object_id: Some("obj-1".into()),
            cursor: Some("cur-1".into()),
            limit: Some(10),
        });
        assert_eq!(conflicting.validate(), Err(ReadError::InvalidFilter));

        let zero_limit = ReadQuery::GetModel(ModelQuery {
            expected: live_ref.clone(),
            object_id: None,
            cursor: None,
            limit: Some(0),
        });
        assert_eq!(zero_limit.validate(), Err(ReadError::InvalidFilter));

        let oversized_limit = ReadQuery::GetModel(ModelQuery {
            expected: live_ref,
            object_id: None,
            cursor: None,
            limit: Some(26),
        });
        assert_eq!(oversized_limit.validate(), Err(ReadError::InvalidFilter));
    }

    #[test]
    fn stage_metric_separates_torque_and_rhs_units() {
        assert_eq!(StageMetricName::MaxTorqueApm.unit(), "A/m");
        assert_eq!(StageMetricName::MaxTorqueT.unit(), "T");
        assert_eq!(StageMetricName::MaxRhsNormPerS.unit(), "1/s");
        assert_eq!(StageMetricName::TotalEnergyPlateauRangeJ.unit(), "J");
        assert_eq!(StageMetricName::RelaxationTimeS.unit(), "s");
        assert_eq!(StageMetricName::Steps.unit(), "1");
        assert_eq!(StageMetricName::NumericalStagnation.unit(), "1");
        assert_eq!(StageMetricName::RepresentabilityStationary.unit(), "1");
        assert_eq!(StageMetricName::MaxResidualL2.unit(), "1");
        assert_eq!(StageMetricName::ResidualRelativeL2.unit(), "1");
        assert_eq!(StageMetricName::KspResidualNorm.unit(), "1");

        let mismatched = StageMetric {
            name: StageMetricName::MaxTorqueApm,
            value: FiniteF64::new(1e-4).unwrap(),
            unit: "T".into(),
            threshold: None,
        };
        assert!(mismatched.validate().is_err());

        let fem_mismatched = StageMetric {
            name: StageMetricName::MaxResidualL2,
            value: FiniteF64::new(1e-10).unwrap(),
            unit: "A/m".into(),
            threshold: None,
        };
        assert!(fem_mismatched.validate().is_err());

        // StageTimingsMs keeps `rhs_ms` distinct from `integrator_ms` (R16).
        let timings = StageTimingsMs {
            total_step_ms: Some(FiniteF64::new(4.0).unwrap()),
            rhs_ms: Some(FiniteF64::new(3.2).unwrap()),
            exchange_ms: Some(FiniteF64::new(0.8).unwrap()),
            demag_ms: Some(FiniteF64::new(2.0).unwrap()),
            local_fields_ms: Some(FiniteF64::new(0.4).unwrap()),
            integrator_ms: None,
            publish_ms: None,
        };
        let encoded = serde_json::to_value(&timings).expect("serialize StageTimingsMs");
        assert_eq!(encoded["rhs_ms"], serde_json::json!(3.2));
        assert!(encoded.get("integrator_ms").is_none());
        let decoded: StageTimingsMs = serde_json::from_value(encoded).expect("roundtrip");
        assert_eq!(decoded, timings);
    }

    #[test]
    fn observer_trait_is_object_safe_and_send_sync() {
        struct DummyObserver;
        impl Observer for DummyObserver {
            fn read<'a>(&'a self, _ctx: ReadContext, _query: ReadQuery) -> ReadFuture<'a> {
                Box::pin(async move { Err(ReadError::ScopeStale) })
            }
        }
        let obs: Arc<dyn Observer> = Arc::new(DummyObserver);
        let ctx = ReadContext {
            request_id: "req-1".into(),
            principal: Principal::new(
                PrincipalId::parse("operator-1").unwrap(),
                OBSERVER_AUDIENCE,
            )
            .unwrap(),
            grant_id: GrantId::parse("grant-1").unwrap(),
            profile: GrantProfile::ObserverV1,
            policy_revision: DecimalU64::new(1),
            permissions: BTreeSet::from([ObserverPermission::SessionRead]),
            session_pin: SessionPin {
                api_instance_id: "api-1".into(),
                session_id: "s-1".into(),
                session_epoch: "sci-1".into(),
                request_scope_epoch: "ctx-1:1".into(),
            },
        };
        let _view = ctx.grant_view();
        let _fut = obs.read(ctx, ReadQuery::GetSession);
    }

    #[test]
    fn execution_mode_matches_canonical_ir_vocabulary() {
        assert_eq!(ExecutionModeCode::parse("strict"), Some(ExecutionModeCode::Strict));
        assert_eq!(ExecutionModeCode::parse("extended"), Some(ExecutionModeCode::Extended));
        assert_eq!(ExecutionModeCode::parse("hybrid"), Some(ExecutionModeCode::Hybrid));
        assert_eq!(ExecutionModeCode::parse("relax"), None);
        assert_eq!(ExecutionModeCode::parse(""), None);

        assert_eq!(
            ExecutionModeCode::from(fullmag_ir::ExecutionMode::Strict),
            ExecutionModeCode::Strict
        );
        assert_eq!(
            ExecutionModeCode::from(fullmag_ir::ExecutionMode::Extended),
            ExecutionModeCode::Extended
        );
        assert_eq!(
            ExecutionModeCode::from(fullmag_ir::ExecutionMode::Hybrid),
            ExecutionModeCode::Hybrid
        );

        let serialized = serde_json::to_string(&ExecutionModeCode::Strict).expect("serialize");
        assert_eq!(serialized, "\"strict\"");
        assert!(serde_json::from_str::<ExecutionModeCode>("\"relax\"").is_err());
    }

    #[test]
    fn domain_id_enforces_utf8_byte_limit() {
        // 128 two-byte Polish characters = 256 UTF-8 bytes -> accepted.
        let exact_256_bytes = "ż".repeat(128);
        assert_eq!(exact_256_bytes.len(), 256);
        assert!(validate_domain_id(&exact_256_bytes, "id").is_ok());

        // 129 two-byte Polish characters = 258 UTF-8 bytes (still only 129 chars!) -> rejected.
        let over_256_bytes = "ż".repeat(129);
        assert_eq!(over_256_bytes.chars().count(), 129);
        assert_eq!(over_256_bytes.len(), 258);
        assert!(matches!(
            validate_domain_id(&over_256_bytes, "id"),
            Err(IdentityError::TooLong {
                max_bytes: 256,
                actual_bytes: 258,
                ..
            })
        ));
    }
}
