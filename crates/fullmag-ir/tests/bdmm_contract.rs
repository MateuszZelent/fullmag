use fullmag_ir::*;
use serde_json::json;

fn bdmm_plan() -> FdmEigenPlanIR {
    let mut base = FdmPlanIR::default();
    base.grid.cells = [4, 1, 2];
    base.cell_size = [5e-9, 20e-9, 2e-9];
    base.region_mask = vec![0; 8];
    base.initial_magnetization = vec![[1.0, 0.0, 0.0]; 8];
    base.material.saturation_magnetisation = 800e3;
    base.material.exchange_stiffness = 13e-12;
    base.enable_exchange = true;
    base.enable_demag = true;
    base.gyromagnetic_ratio = 221100.0;
    base.periodicity = Some(FdmPeriodicityIR {
        axes: [
            AxisBoundary::Periodic,
            AxisBoundary::Periodic,
            AxisBoundary::Open,
        ],
        demag: FdmDemagPeriodicityIR::Open,
        image_counts: None,
    });
    FdmEigenPlanIR {
        fdm_base: base,
        elastodynamics: None,
        operator: EigenOperatorConfigIR {
            kind: EigenOperatorIR::Bdmm(BlochBasisIR {
                harmonics: Some(1),
                thickness_modes: Some(2),
            }),
            include_demag: true,
        },
        count: 2,
        target: EigenTargetIR::Lowest,
        equilibrium: EquilibriumSourceIR::Provided,
        equilibrium_mechanics: None,
        k_sampling: Some(KSamplingIR::Single {
            k_vector: [-1e7, 0.0, 0.0],
        }),
        normalization: EigenNormalizationIR::UnitL2,
        damping_policy: EigenDampingPolicyIR::Ignore,
        mechanical_damping_policy: None,
        spin_wave_bc: SpinWaveBoundaryConditionIR::Legacy(SpinWaveBoundaryKindIR::Floquet),
        bdmm_interfaces: Vec::new(),
    }
}

#[test]
fn bdmm_wire_format_is_strict_and_preserves_full_basis() {
    let full = EigenOperatorIR::Bdmm(BlochBasisIR::default());
    assert!(full.is_fem_full_tangent());
    assert_eq!(full.fem_diagnostic_name(), "bdmm");
    assert!(EigenOperatorIR::Full2x2.is_fem_full_tangent());
    assert!(!EigenOperatorIR::LinearizedLlg.is_fem_full_tangent());
    assert!(!EigenOperatorIR::Bdmm(BlochBasisIR {
        harmonics: Some(0),
        thickness_modes: None,
    }).is_fem_full_tangent());
    assert_eq!(
        serde_json::to_value(full).unwrap(),
        json!({"bdmm": {"harmonics": null, "thickness_modes": null}})
    );
    assert!(serde_json::from_value::<EigenOperatorIR>(
        json!({"bdmm": {"harmonics": 0, "thickness_modes": 1, "other": true}})
    )
    .is_err());
    assert_eq!(
        serde_json::from_value::<EigenOperatorIR>(json!({"bdmm": {"harmonics": 0}})).unwrap(),
        EigenOperatorIR::Bdmm(BlochBasisIR {
            harmonics: Some(0),
            thickness_modes: None
        })
    );
}

#[test]
fn bdmm_runtime_contract_checks_basis_fields_and_interfaces() {
    let plan = bdmm_plan();
    assert_eq!(plan.validate_bdmm(), Ok(()));
    let mut invalid = plan.clone();
    invalid.normalization = EigenNormalizationIR::UnitMaxAmplitude;
    assert!(invalid.validate_bdmm().is_err());
    let mut invalid = plan.clone();
    invalid.fdm_base.material.ms_field = Some(vec![800e3; 7]);
    assert!(invalid.validate_bdmm().is_err());
    let mut invalid = plan.clone();
    invalid.operator.kind = EigenOperatorIR::Bdmm(BlochBasisIR {
        harmonics: Some(2),
        thickness_modes: None,
    });
    assert!(invalid.validate_bdmm().is_err());
    let mut invalid = plan.clone();
    invalid.k_sampling = Some(KSamplingIR::Single {
        k_vector: [-2e8, 0.0, 0.0],
    });
    assert!(invalid.validate_bdmm().is_err());
    let mut invalid = plan.clone();
    invalid.bdmm_interfaces = vec![
        BdmmInterfaceIR {
            lower: 0,
            upper: 1,
            j1: 1e-3,
            j2: 2e-4,
        },
        BdmmInterfaceIR {
            lower: 0,
            upper: 1,
            j1: 1e-3,
            j2: 0.0,
        },
    ];
    assert!(invalid.validate_bdmm().is_err());
    let mut valid = plan;
    valid.bdmm_interfaces = vec![BdmmInterfaceIR {
        lower: 0,
        upper: 1,
        j1: 1e-3,
        j2: 2e-4,
    }];
    valid.target = EigenTargetIR::Nearest { frequency_hz: 0.0 };
    assert_eq!(valid.validate_bdmm(), Ok(()));
}

#[test]
fn bdmm_brillouin_edge_accepts_roundoff_in_both_directions() {
    let edge = std::f64::consts::PI;
    let rounded_outward = f64::from_bits(edge.to_bits() + 1);
    let outside = edge * (1.0 + 16.0 * f64::EPSILON);
    for sign in [-1.0, 1.0] {
        assert!(bdmm_wavevector_in_first_bz(
            &[sign * rounded_outward, sign * rounded_outward, 0.0], 1, [1.0; 3],
        ));
        assert!(!bdmm_wavevector_in_first_bz(&[sign * outside, 0.0, 0.0], 1, [1.0; 3]));
    }
}
