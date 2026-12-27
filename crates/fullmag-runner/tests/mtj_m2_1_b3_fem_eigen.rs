use std::collections::BTreeMap;
use std::f64::consts::PI;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

use fullmag_ir::mixed_certificate_v3::{
    validate_mixed_layer_topology_certificate_v3_against_mesh, MixedLayerTopologyCertificateV3IR,
};
use fullmag_ir::plan::{BackendPlanIR, RequestedFemDemagIR};
use fullmag_ir::{
    validate_mesh_for_execution, AxialCapSelectorIR, BackendTarget, CouplingCapabilityPolicyIR,
    CouplingEndpointIR, CouplingIR, CouplingKindIR, CouplingParametersIR, DiscretizationHintsIR,
    DynamicsIR, EigenDampingPolicyIR, EigenNormalizationIR, EigenOperatorConfigIR, EigenOperatorIR,
    EigenTargetIR, EnergyTermIR, EquilibriumSourceIR, ExchangeBiasAfModelIR,
    ExchangeBiasInterfaceIR, ExecutionMode, ExecutionPrecision, FdmDemagHintsIR, FdmHintsIR,
    FemAirboxTargetIR, FemCellMeshPartIR, FemCellTypeIR, FemDomainMeshAssetIR,
    FemDomainRegionMarkerIR, FemFacetRoleIR, FemFacetTypeIR, FemSharedDomainBuildReportIR,
    GeometryAssetsIR, GeometryEntryIR, GeometryIR, InitialMagnetizationIR, InterfacialAnisotropyIR,
    KSamplingIR, MagnetIR, MagnetostaticBoundaryConditionIR, MaterialIR, MeshIR, OutputIR,
    ProblemIR, RegionIR, RelaxStopIR, RelaxationAlgorithmIR, SamplingIR,
    SpinWaveBoundaryConditionIR, StudyIR, SurfaceSelectorIR, TextureMappingIR,
    TextureTransform3DIR,
};
use fullmag_plan::{plan, validate_mtj_problem_legality};
use fullmag_runner::{
    run_planned_problem, run_planned_problem_with_callback_and_fem_mesh_identity_and_relax_handoff,
    run_problem, AcceptedFemRelaxExactArtifacts, AcceptedFemRelaxStageHandoff,
    CertifiedFemEquilibriumFields, FemMeshPayload, FemRelaxationProducerProvenance,
    RecomputedFemLinearizationCertificateV1, RunStatus, StepAction,
    FEM_RELAXATION_PRODUCER_PROVENANCE_RELATIVE_PATH,
};
use num_complex::Complex64;
use rustfft::FftPlanner;
use sha2::{Digest, Sha256};

const GAMMA_LLG: f64 = 2.211e5;
#[cfg(any(feature = "fem-native", feature = "fem-gpu"))]
const MU0: f64 = 4.0 * PI * 1.0e-7;

const T_PL_M: f64 = 4.0e-9;
const T_RU_M: f64 = 1.0e-9;
const T_RL_M: f64 = 4.0e-9;
const T_MGO_M: f64 = 1.0e-9;
const T_FL_M: f64 = 20.0e-9;
const TOTAL_PILLAR_H_M: f64 = T_PL_M + T_RU_M + T_RL_M + T_MGO_M + T_FL_M; // 30 nm

const R_BASE_M: f64 = 100.0e-9;
const R_TOP_CONE_M: f64 = 75.0e-9;

const MS_PL: f64 = 1.15e6;
const AEX_PL: f64 = 22.0e-12;
const ALPHA_PL: f64 = 0.05;

const MS_RL: f64 = 1.15e6;
const AEX_RL: f64 = 16.0e-12;
const ALPHA_RL: f64 = 0.05;

const MS_FL: f64 = 600.0e3;
const AEX_FL: f64 = 13.0e-12;
const ALPHA_FL: f64 = 0.015;

const RKKY_J1: f64 = -0.70e-3;
const EB_J: f64 = 1.0e-3;
const VORTEX_CORE_R_M: f64 = 15.0e-9;

static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "fullmag-mtj-m21-b3-{prefix}-{}-{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp output dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn sha256_prefixed(bytes: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(bytes))
}

fn normalize3(v: [f64; 3]) -> [f64; 3] {
    let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if n > 0.0 {
        [v[0] / n, v[1] / n, v[2] / n]
    } else {
        [0.0, 0.0, 0.0]
    }
}

fn cross3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn tri_area_m2(nodes: &[[f64; 3]], tri: [u32; 3]) -> f64 {
    let a = nodes[tri[0] as usize];
    let b = nodes[tri[1] as usize];
    let c = nodes[tri[2] as usize];
    let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let ac = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
    let cp = cross3(ab, ac);
    0.5 * (cp[0] * cp[0] + cp[1] * cp[1] + cp[2] * cp[2]).sqrt()
}

#[cfg(any(feature = "fem-native", feature = "fem-gpu"))]
fn make_tangent_frame(m0: [f64; 3]) -> ([f64; 3], [f64; 3]) {
    let m = normalize3(m0);
    let ax = m[0].abs();
    let ay = m[1].abs();
    let az = m[2].abs();
    let ref_vec = if ax <= ay && ax <= az {
        [1.0, 0.0, 0.0]
    } else if ay <= az {
        [0.0, 1.0, 0.0]
    } else {
        [0.0, 0.0, 1.0]
    };
    let e1 = normalize3(cross3(m, ref_vec));
    let e2 = normalize3(cross3(m, e1));
    (e1, e2)
}

#[derive(Clone)]
struct CoaxialB3MeshFixture {
    tapered: bool,
    mesh: MeshIR,
    modal_mesh: MeshIR,
    cert: MixedLayerTopologyCertificateV3IR,
    region_markers: Vec<FemDomainRegionMarkerIR>,
    n_mag: usize,
    n_nodes: usize,
    fl_node_range: (usize, usize),
    pl_node_range: (usize, usize),
    rl_node_range: (usize, usize),
    ms_per_elem: Vec<f64>,
    a_ex_per_elem: Vec<f64>,
    alpha_per_node: Vec<f64>,
    m0_init_xyz: Vec<f64>,
    eb_facets: Vec<([u32; 3], f64)>,
    rkky_pairs: Vec<([u32; 3], [u32; 3], f64)>,
    mgo_fl_facets: Vec<([u32; 3], f64)>,
    ru_spacer_elems: Vec<u32>,
    mgo_spacer_elems: Vec<u32>,
    robin_beta: f64,
}

fn build_coaxial_b3_shared_domain_mesh(tapered: bool) -> CoaxialB3MeshFixture {
    static CYL_FIXTURE: OnceLock<CoaxialB3MeshFixture> = OnceLock::new();
    static CONE_FIXTURE: OnceLock<CoaxialB3MeshFixture> = OnceLock::new();
    let cell = if tapered {
        &CONE_FIXTURE
    } else {
        &CYL_FIXTURE
    };
    cell.get_or_init(|| generate_coaxial_b3_shared_domain_mesh(tapered))
        .clone()
}

fn generate_coaxial_b3_shared_domain_mesh(tapered: bool) -> CoaxialB3MeshFixture {
    #[derive(serde::Deserialize)]
    struct GeneratedB3V3 {
        mesh: MeshIR,
        cert: MixedLayerTopologyCertificateV3IR,
    }

    let gen_dir = TempDirGuard::new(if tapered { "gen-b3-cone" } else { "gen-b3-cyl" });
    let gen_script_path = gen_dir.path().join("gen_b3_mesh.py");
    let out_json_path = gen_dir.path().join("b3_mesh.json");
    let tapered_py = if tapered { "True" } else { "False" };

    let gen_script = format!(
        r#"import json
import sys

from fullmag.meshing._gmsh_swept import (
    CoaxialStackLayerSpec,
    generate_swept_frustum_stack_mesh,
)
from fullmag.meshing._gmsh_types import AirboxOptions, MeshOptions

tapered = {tapered_py}
r_bot = {R_BASE_M:.17e}
r_top = {R_TOP_CONE_M:.17e} if tapered else {R_BASE_M:.17e}
total_h = {TOTAL_PILLAR_H_M:.17e}


def r_at(z: float) -> float:
    s = max(0.0, min(1.0, z / total_h))
    return r_bot + (r_top - r_bot) * s


def mat(ms: float, aex: float, alpha: float) -> dict:
    return {{
        "Ms": ms,
        "Aex": aex,
        "alpha": alpha,
        "Ku1": 0.0,
        "anisotropy_axis": [0.0, 0.0, 1.0],
    }}


z_pl0 = 0.0
z_pl1 = {T_PL_M:.17e}
z_rl0 = z_pl1 + {T_RU_M:.17e}
z_rl1 = z_rl0 + {T_RL_M:.17e}
z_fl0 = z_rl1 + {T_MGO_M:.17e}
z_fl1 = z_fl0 + {T_FL_M:.17e}

specs = [
    CoaxialStackLayerSpec(
        object_id="pl",
        z_bottom_m=z_pl0,
        z_top_m=z_pl1,
        radius_bottom_m=r_at(z_pl0),
        radius_top_m=r_at(z_pl1),
        n_layers=2,
        body_marker=1,
        material_marker=1,
        material_values=mat({MS_PL:.17e}, {AEX_PL:.17e}, {ALPHA_PL:.17e}),
        bottom_interface_name="Gamma_IrMn",
    ),
    CoaxialStackLayerSpec(
        object_id="ru_spacer",
        z_bottom_m=z_pl1,
        z_top_m=z_rl0,
        radius_bottom_m=r_at(z_pl1),
        radius_top_m=r_at(z_rl0),
        n_layers=1,
        body_marker=0,
        material_marker=0,
        is_spacer=True,
        spacer_kind="metallic_ohmic",
        top_interface_name="Gamma_Ru",
    ),
    CoaxialStackLayerSpec(
        object_id="rl",
        z_bottom_m=z_rl0,
        z_top_m=z_rl1,
        radius_bottom_m=r_at(z_rl0),
        radius_top_m=r_at(z_rl1),
        n_layers=2,
        body_marker=2,
        material_marker=2,
        material_values=mat({MS_RL:.17e}, {AEX_RL:.17e}, {ALPHA_RL:.17e}),
        contact_with_below="spacer_coupled",
    ),
    CoaxialStackLayerSpec(
        object_id="mgo_spacer",
        z_bottom_m=z_rl1,
        z_top_m=z_fl0,
        radius_bottom_m=r_at(z_rl1),
        radius_top_m=r_at(z_fl0),
        n_layers=1,
        body_marker=0,
        material_marker=0,
        is_spacer=True,
        spacer_kind="tunnel_barrier",
        top_interface_name="Gamma_MgO",
    ),
    CoaxialStackLayerSpec(
        object_id="fl",
        z_bottom_m=z_fl0,
        z_top_m=z_fl1,
        radius_bottom_m=r_at(z_fl0),
        radius_top_m=r_at(z_fl1),
        n_layers=4,
        body_marker=3,
        material_marker=3,
        material_values=mat({MS_FL:.17e}, {AEX_FL:.17e}, {ALPHA_FL:.17e}),
        contact_with_below="spacer_coupled",
    ),
]

mesh = generate_swept_frustum_stack_mesh(
    specs,
    hmax=6.0e-9,
    airbox=AirboxOptions(
        size=(720.0e-9, 720.0e-9, 720.0e-9),
        center=(0.0, 0.0, 0.5 * total_h),
        maximum_element_size=60.0e-9,
        boundary_marker=2,
        grading_ratio=1.3,
    ),
    options=MeshOptions(algorithm_3d=1),
    interface_marker=10,
    outer_boundary_marker=2,
    first_named_interface_marker=101,
    use_gmsh_2d=True,
)
mesh_name = "mtj-b3-cone-v3-shared-airbox" if tapered else "mtj-b3-cylinder-v3-shared-airbox"
cert = mesh.mixed_layer_topology_certificate
assert cert is not None, "expected mixed_layer_topology_certificate.v3"
payload = {{"mesh": mesh.to_ir(mesh_name), "cert": cert.to_dict()}}
with open(sys.argv[1], "w", encoding="utf-8") as fh:
    json.dump(payload, fh)
"#
    );
    fs::write(&gen_script_path, gen_script).expect("write gen_b3_mesh.py");

    let gen_out = std::process::Command::new("python3")
        .arg(&gen_script_path)
        .arg(&out_json_path)
        .output()
        .expect("invoke python3 gen_b3_mesh.py");
    assert!(
        gen_out.status.success(),
        "gen_b3_mesh.py failed ({}):\nstdout:\n{}\nstderr:\n{}",
        gen_out.status,
        String::from_utf8_lossy(&gen_out.stdout),
        String::from_utf8_lossy(&gen_out.stderr)
    );

    let raw_bytes = fs::read(&out_json_path).expect("read generated b3_mesh.json");
    let GeneratedB3V3 { mesh, cert } =
        serde_json::from_slice(&raw_bytes).expect("decode generated B3 MeshIR + v3 cert");

    validate_mesh_for_execution(&mesh).expect("B3 shared-domain mesh must validate");
    validate_mixed_layer_topology_certificate_v3_against_mesh(&mesh, &cert)
        .unwrap_or_else(|errs| panic!("B3 v3 certificate validation failed: {errs:?}"));

    let find_region = |object_id: &str| {
        cert.magnetic_regions
            .iter()
            .find(|r| r.object_id == object_id)
            .unwrap_or_else(|| panic!("missing {object_id:?} magnetic region in v3 cert"))
    };
    let pl_reg = find_region("pl");
    let rl_reg = find_region("rl");
    let fl_reg = find_region("fl");
    assert_eq!(
        pl_reg.node_count % 3,
        0,
        "expected 3 z-planes in PL region, got node_count={}",
        pl_reg.node_count
    );
    let n_disk = (pl_reg.node_count / 3) as usize;
    assert_eq!(rl_reg.node_count as usize, 3 * n_disk);
    assert_eq!(fl_reg.node_count as usize, 5 * n_disk);

    let pl_range = (0usize, 3 * n_disk);
    let rl_range = (3 * n_disk, 6 * n_disk);
    let fl_range = (6 * n_disk, 11 * n_disk);
    let n_mag = 11 * n_disk;
    let n_nodes = mesh.nodes.len();
    assert!(
        n_nodes > n_mag,
        "expected nonmagnetic air nodes beyond n_mag={n_mag}, got n_nodes={n_nodes}"
    );

    let n_elems = mesh.cells.types.len();
    let mut ms_per_elem = vec![0.0_f64; n_elems];
    let mut a_ex_per_elem = vec![0.0_f64; n_elems];
    let mut ru_spacer_elems = Vec::new();
    let mut mgo_spacer_elems = Vec::new();
    let mut seen_mag = vec![false; n_mag];

    for ord in 0..n_elems {
        let ct = mesh.cells.types[ord];
        let part = mesh.cells.mesh_parts[ord];
        let m = mesh.element_markers[ord];
        let cell_nodes = mesh.cells.item_nodes(ord).expect("valid cell_nodes");
        match m {
            1 | 2 | 3 => {
                assert_eq!(
                    part,
                    FemCellMeshPartIR::Magnetic,
                    "cell {ord} with marker {m} must have Magnetic part"
                );
                let (range, ms, a_ex) = match m {
                    1 => (pl_range, MS_PL, AEX_PL),
                    2 => (rl_range, MS_RL, AEX_RL),
                    3 => (fl_range, MS_FL, AEX_FL),
                    _ => unreachable!(),
                };
                ms_per_elem[ord] = ms;
                a_ex_per_elem[ord] = a_ex;
                for &nid in cell_nodes {
                    let idx = nid as usize;
                    assert!(
                        idx >= range.0 && idx < range.1,
                        "magnetic cell {ord} (marker={m}) node {idx} outside prefix range {range:?}"
                    );
                    seen_mag[idx] = true;
                }
            }
            0 => {
                assert_ne!(
                    part,
                    FemCellMeshPartIR::Magnetic,
                    "marker-0 cell {ord} must not have Magnetic part"
                );
                if ct == FemCellTypeIR::Prism6 {
                    let mean_z: f64 = cell_nodes
                        .iter()
                        .map(|&nid| mesh.nodes[nid as usize][2])
                        .sum::<f64>()
                        / (cell_nodes.len() as f64);
                    if mean_z < 6.0e-9 {
                        ru_spacer_elems.push(ord as u32);
                    } else {
                        mgo_spacer_elems.push(ord as u32);
                    }
                }
            }
            other => panic!("unexpected element marker {other} at cell {ord}"),
        }
    }
    assert!(
        seen_mag.iter().all(|&v| v),
        "magnetic prefix 0..{n_mag} contains unreferenced node(s)"
    );

    let find_iface = |name: &str| {
        cert.interface_markers
            .iter()
            .find(|im| im.marker_name == name)
            .unwrap_or_else(|| panic!("missing interface marker {name:?} in v3 cert"))
    };
    let gamma_irmn = find_iface("Gamma_IrMn");
    let gamma_ru = find_iface("Gamma_Ru");
    let gamma_mgo = find_iface("Gamma_MgO");

    let eb_facets: Vec<([u32; 3], f64)> = gamma_irmn
        .single_sided_facets
        .iter()
        .map(|f| (f.nodes, f.area_m2))
        .collect();
    let rkky_pairs: Vec<([u32; 3], [u32; 3], f64)> = gamma_ru
        .facet_pairs
        .iter()
        .map(|p| (p.minus_nodes, p.plus_nodes, p.area_m2))
        .collect();
    let mgo_fl_facets: Vec<([u32; 3], f64)> = gamma_mgo
        .facet_pairs
        .iter()
        .map(|p| (p.plus_nodes, tri_area_m2(&mesh.nodes, p.plus_nodes)))
        .collect();

    assert_eq!(
        ru_spacer_elems.len(),
        rkky_pairs.len(),
        "Ru spacer prism count must match Gamma_Ru facet pairs"
    );
    assert_eq!(
        mgo_spacer_elems.len(),
        mgo_fl_facets.len(),
        "MgO spacer prism count must match Gamma_MgO facet pairs"
    );

    // Modal shared-domain mesh uses binary cell markers (1 for magnetic, 0 for air/spacers)
    let mut modal_mesh = mesh.clone();
    modal_mesh.element_markers = mesh
        .cells
        .mesh_parts
        .iter()
        .map(|&p| if p == FemCellMeshPartIR::Magnetic { 1 } else { 0 })
        .collect();

    let mut alpha_per_node = vec![0.0_f64; n_nodes];
    let mut m0_init_xyz = vec![0.0_f64; 3 * n_nodes];
    for i in 0..n_nodes {
        if i >= pl_range.0 && i < pl_range.1 {
            alpha_per_node[i] = ALPHA_PL;
            m0_init_xyz[3 * i + 1] = 1.0; // PL +y
        } else if i >= rl_range.0 && i < rl_range.1 {
            alpha_per_node[i] = ALPHA_RL;
            m0_init_xyz[3 * i + 1] = -1.0; // RL -y
        } else if i >= fl_range.0 && i < fl_range.1 {
            alpha_per_node[i] = ALPHA_FL;
            let x = mesh.nodes[i][0];
            let y = mesh.nodes[i][1];
            let r = (x * x + y * y).sqrt();
            let mz = if VORTEX_CORE_R_M > 0.0 {
                let s = r / VORTEX_CORE_R_M;
                (-s * s * 2.0).exp().clamp(0.0, 1.0)
            } else {
                0.0
            };
            let m_in = (1.0 - mz * mz).max(0.0).sqrt();
            let v = if r > 1.0e-18 {
                normalize3([-m_in * (y / r), m_in * (x / r), mz])
            } else {
                [0.0, 0.0, 1.0]
            };
            m0_init_xyz[3 * i] = v[0];
            m0_init_xyz[3 * i + 1] = v[1];
            m0_init_xyz[3 * i + 2] = v[2];
        } else {
            m0_init_xyz[3 * i + 2] = 1.0;
        }
    }

    let air_min = cert.airbox_bounds_min_m;
    let air_max = cert.airbox_bounds_max_m;
    let max_extent = [
        air_max[0] - air_min[0],
        air_max[1] - air_min[1],
        air_max[2] - air_min[2],
    ]
    .into_iter()
    .fold(0.0_f64, f64::max);
    let robin_beta = 2.0 / (0.5 * max_extent);

    let region_markers = vec![
        FemDomainRegionMarkerIR {
            geometry_name: "pl".to_string(),
            marker: 1,
        },
        FemDomainRegionMarkerIR {
            geometry_name: "rl".to_string(),
            marker: 2,
        },
        FemDomainRegionMarkerIR {
            geometry_name: "fl".to_string(),
            marker: 3,
        },
    ];

    CoaxialB3MeshFixture {
        tapered,
        mesh,
        modal_mesh,
        cert,
        region_markers,
        n_mag,
        n_nodes,
        fl_node_range: fl_range,
        pl_node_range: pl_range,
        rl_node_range: rl_range,
        ms_per_elem,
        a_ex_per_elem,
        alpha_per_node,
        m0_init_xyz,
        eb_facets,
        rkky_pairs,
        mgo_fl_facets,
        ru_spacer_elems,
        mgo_spacer_elems,
        robin_beta,
    }
}

fn build_b3_problem_ir(
    fixture: Option<&CoaxialB3MeshFixture>,
    tapered: bool,
    fem: bool,
    vortex_offset_x: f64,
    with_vcma: bool,
) -> ProblemIR {
    let r_at_z = |z: f64| -> f64 {
        if !tapered {
            R_BASE_M
        } else {
            let s = (z / TOTAL_PILLAR_H_M).clamp(0.0, 1.0);
            R_BASE_M + (R_TOP_CONE_M - R_BASE_M) * s
        }
    };
    let make_layer_geom = |name: &str, z0: f64, z1: f64| -> GeometryEntryIR {
        let h = z1 - z0;
        let zc = 0.5 * (z0 + z1);
        let base = if tapered {
            GeometryEntryIR::Cone {
                name: format!("{name}_cone"),
                radius_bottom: r_at_z(z0),
                radius_top: r_at_z(z1),
                height: h,
                axis: [0.0, 0.0, 1.0],
            }
        } else {
            GeometryEntryIR::Cylinder {
                name: format!("{name}_cyl"),
                radius: R_BASE_M,
                height: h,
                axis: [0.0, 0.0, 1.0],
            }
        };
        GeometryEntryIR::Translate {
            name: name.to_string(),
            base: Box::new(base),
            by: [0.0, 0.0, zc],
        }
    };

    let z_pl0 = 0.0;
    let z_pl1 = T_PL_M;
    let z_rl0 = z_pl1 + T_RU_M;
    let z_rl1 = z_rl0 + T_RL_M;
    let z_fl0 = z_rl1 + T_MGO_M;
    let z_fl1 = z_fl0 + T_FL_M;

    let mut ir = ProblemIR::bootstrap_example();
    ir.problem_meta.name = if tapered {
        "mtj_b3_cone_fem".to_string()
    } else if fem {
        "mtj_b3_cylinder_fem".to_string()
    } else {
        "mtj_b3_cylinder_fdm".to_string()
    };
    ir.regions = vec![
        RegionIR {
            name: "pl_reg".to_string(),
            geometry: "pl".to_string(),
        },
        RegionIR {
            name: "rl_reg".to_string(),
            geometry: "rl".to_string(),
        },
        RegionIR {
            name: "fl_reg".to_string(),
            geometry: "fl".to_string(),
        },
    ];
    ir.geometry = GeometryIR {
        entries: vec![
            make_layer_geom("pl", z_pl0, z_pl1),
            make_layer_geom("rl", z_rl0, z_rl1),
            make_layer_geom("fl", z_fl0, z_fl1),
        ],
    };
    ir.materials = vec![
        MaterialIR {
            name: "SAF_PL".to_string(),
            saturation_magnetisation: MS_PL,
            exchange_stiffness: AEX_PL,
            damping: ALPHA_PL,
            ..Default::default()
        },
        MaterialIR {
            name: "SAF_RL".to_string(),
            saturation_magnetisation: MS_RL,
            exchange_stiffness: AEX_RL,
            damping: ALPHA_RL,
            ..Default::default()
        },
        MaterialIR {
            name: "FL_Vortex".to_string(),
            saturation_magnetisation: MS_FL,
            exchange_stiffness: AEX_FL,
            damping: ALPHA_FL,
            ..Default::default()
        },
    ];
    let vortex_init = InitialMagnetizationIR::PresetTexture {
        preset_kind: "vortex".to_string(),
        preset_version: 2,
        preset_params: BTreeMap::from([
            ("circulation".to_string(), serde_json::json!(1)),
            ("core_polarity".to_string(), serde_json::json!(1)),
            ("core_radius".to_string(), serde_json::json!(VORTEX_CORE_R_M)),
            ("plane".to_string(), serde_json::json!("xy")),
        ]),
        mapping: TextureMappingIR::default(),
        texture_transform: TextureTransform3DIR {
            translation: [vortex_offset_x, 0.0, 0.0],
            ..TextureTransform3DIR::default()
        },
    };
    ir.magnets = vec![
        MagnetIR {
            name: "pl".to_string(),
            object_id: Some("pl".to_string()),
            region: "pl_reg".to_string(),
            material: "SAF_PL".to_string(),
            initial_magnetization: Some(InitialMagnetizationIR::Uniform {
                value: [0.0, 1.0, 0.0],
            }),
            absorbing_boundary: None,
        },
        MagnetIR {
            name: "rl".to_string(),
            object_id: Some("rl".to_string()),
            region: "rl_reg".to_string(),
            material: "SAF_RL".to_string(),
            initial_magnetization: Some(InitialMagnetizationIR::Uniform {
                value: [0.0, -1.0, 0.0],
            }),
            absorbing_boundary: None,
        },
        MagnetIR {
            name: "fl".to_string(),
            object_id: Some("fl".to_string()),
            region: "fl_reg".to_string(),
            material: "FL_Vortex".to_string(),
            initial_magnetization: Some(vortex_init),
            absorbing_boundary: None,
        },
    ];
    ir.energy_terms = vec![
        EnergyTermIR::Exchange,
        EnergyTermIR::Demag {
            realization: if fem {
                RequestedFemDemagIR::PoissonRobin
            } else {
                RequestedFemDemagIR::Auto
            },
        },
    ];
    ir.mtj_schema_version = Some("1.0.0".to_string());
    ir.couplings = vec![CouplingIR {
        coupling_id: "saf_ru_rkky".to_string(),
        kind: CouplingKindIR::InterlayerExchange,
        source: CouplingEndpointIR::Surface {
            object: "pl".to_string(),
            selector: "auto_facing".to_string(),
        },
        target: CouplingEndpointIR::Surface {
            object: "rl".to_string(),
            selector: "auto_facing".to_string(),
        },
        enabled: true,
        parameters: CouplingParametersIR::InterlayerExchange {
            binding: None,
            j1: RKKY_J1,
            j2: None,
        },
        capability_policy: CouplingCapabilityPolicyIR::RequireRuntime,
    }];
    ir.exchange_bias_interfaces = vec![ExchangeBiasInterfaceIR {
        id: "eb_pl_bottom".to_string(),
        schema_version: "mtj_exchange_bias.v1".to_string(),
        formula_version: "exchange_bias_unidirectional.fullmag.v1".to_string(),
        surface_selector: SurfaceSelectorIR::AxialCap {
            object_id: "pl".to_string(),
            cap: AxialCapSelectorIR::Bottom,
        },
        j_eb: EB_J,
        k_rot: 0.0,
        direction: [0.0, 1.0, 0.0],
        af_model: ExchangeBiasAfModelIR::StaticUnidirectional,
        af_thickness_m: None,
        af_anisotropy_j_per_m3: None,
        af_grain_size_m: None,
        af_seed: None,
        enabled: true,
    }];
    if with_vcma {
        ir.interfacial_anisotropies = vec![InterfacialAnisotropyIR {
            id: "ipma_fl".to_string(),
            schema_version: "mtj_interfacial_anisotropy.v1".to_string(),
            formula_version: "interfacial_pma_vcma.fullmag.v1".to_string(),
            surface_selector: SurfaceSelectorIR::AxialCap {
                object_id: "fl".to_string(),
                cap: AxialCapSelectorIR::Bottom,
            },
            k_s: 0.25e-3,
            vcma_xi: 30.0e-15,
            barrier_thickness: Some(T_MGO_M),
            normal: [0.0, 0.0, 1.0],
            tunnel_barrier_id: None,
            enabled: true,
        }];
        ir.problem_meta.runtime_metadata.insert(
            "mtj_prescribed_barrier_voltage_v".to_string(),
            serde_json::json!(0.4),
        );
    }

    ir.backend_policy.execution_precision = ExecutionPrecision::Double;
    ir.validation_profile.execution_mode = ExecutionMode::Strict;
    if fem {
        ir.study = StudyIR::TimeEvolution {
            dynamics: DynamicsIR::Llg {
                gyromagnetic_ratio: GAMMA_LLG,
                integrator: "rk4".to_string(),
                fixed_timestep: Some(1.0e-14),
                adaptive_timestep: None,
                field_refresh: None,
                mechanics: None,
            },
            sampling: SamplingIR {
                table_autosave: None,
                stage_autosave: None,
                outputs: vec![OutputIR::Scalar {
                    name: "E_total".to_string(),
                    every_seconds: 1.0e-12,
                }],
            },
            mechanics: None,
        };
        ir.backend_policy.requested_backend = BackendTarget::Fem;
        ir.backend_policy.discretization_hints = Some(DiscretizationHintsIR {
            fdm: None,
            fem: Some(
                serde_json::from_value(serde_json::json!({
                    "order": 1,
                    "hmax": 6.0e-9,
                }))
                .expect("valid FemHintsIR"),
            ),
            hybrid: None,
        });
        let fix = fixture.expect("FEM problem requires shared-domain fixture");
        ir.geometry_assets = Some(GeometryAssetsIR {
            fem_mesh_assets: Vec::new(),
            fem_domain_mesh_asset: Some(FemDomainMeshAssetIR {
                mesh_source: None,
                mesh: Some(fix.mesh.clone()),
                region_markers: fix.region_markers.clone(),
                object_region_markers: Vec::new(),
                build_report: Some(FemSharedDomainBuildReportIR {
                    build_mode: "shared_domain".to_string(),
                    fallbacks_triggered: Some(Vec::new()),
                    effective_airbox_target: Some(FemAirboxTargetIR {
                        hmax: Some(60.0e-9),
                        hmin: None,
                        growth_rate: None,
                    }),
                    effective_airbox_hmax: Some(60.0e-9),
                    effective_per_object_targets: std::collections::HashMap::new(),
                    region_markers: fix.region_markers.clone(),
                    object_region_markers: Vec::new(),
                    used_size_field_kinds: Vec::new(),
                    size_fields_realized: Vec::new(),
                    operation_statuses: Vec::new(),
                    thin_film_diagnostics: Vec::new(),
                    magnetic_submesh_signatures: Vec::new(),
                    selector_resolution: Vec::new(),
                    orphan_entities: Vec::new(),
                    rejected_element_types: Vec::new(),
                    degraded: false,
                    authored_regions_count: Some(3),
                    realized_regions_count: Some(3),
                    mixed_layer_topology_certificate: None,
                    mixed_layer_topology_certificate_v2: None,
                    mixed_layer_topology_certificate_v3: Some(fix.cert.clone()),
                    pure_prism_topology_certificate: None,
                    mixed_topology_provenance: None,
                    mesh_statistics: None,
                }),
            }),
            fdm_grid_assets: Vec::new(),
        });
    } else {
        ir.backend_policy.requested_backend = BackendTarget::Fdm;
        ir.backend_policy.discretization_hints = Some(DiscretizationHintsIR {
            fdm: Some(FdmHintsIR {
                cell: [5.0e-9, 5.0e-9, 4.0e-9],
                default_cell: Some([5.0e-9, 5.0e-9, 4.0e-9]),
                per_magnet: None,
                demag: Some(FdmDemagHintsIR {
                    strategy: "multilayer_convolution".to_string(),
                    mode: "three_d".to_string(),
                    fft_backend: "auto".to_string(),
                    common_cells: None,
                    common_cells_xy: None,
                    common_cell_size: None,
                }),
                boundary_correction: None,
                boundary_phi_floor: None,
                boundary_delta_min: None,
                projection_policy: None,
            }),
            fem: None,
            hybrid: None,
        });
    }
    ir
}

struct ModalCanonicalDigestBuilder(Vec<u8>);

impl ModalCanonicalDigestBuilder {
    fn new(schema: &str) -> Self {
        let mut builder = Self(Vec::new());
        builder.add_string("schema", schema);
        builder
    }

    fn add_field(&mut self, name: &str, kind: u8, value: &[u8]) {
        self.0.extend_from_slice(&(name.len() as u64).to_be_bytes());
        self.0.extend_from_slice(name.as_bytes());
        self.0.push(kind);
        self.0.extend_from_slice(&(value.len() as u64).to_be_bytes());
        self.0.extend_from_slice(value);
    }

    fn add_string(&mut self, name: &str, value: &str) {
        self.add_field(name, 1, value.as_bytes());
    }

    fn add_u64(&mut self, name: &str, value: u64) {
        self.add_field(name, 2, &value.to_be_bytes());
    }

    fn digest(&self) -> String {
        sha256_prefixed(&self.0)
    }
}

struct OpenAirboxV6Binding {
    mesh_generation_identity: String,
    mag_part_identity: String,
    scalar_part_identity: String,
    mag_topo_fp: String,
    scalar_topo_fp: String,
    mag_region_ids: Vec<u32>,
    scalar_region_ids: Vec<u32>,
    mag_axis_masks: Vec<u32>,
    scalar_axis_masks: Vec<u32>,
    mag_class_ids: Vec<u64>,
    scalar_class_ids: Vec<u64>,
    mag_class_digest_strings: Vec<String>,
    scalar_class_digest_strings: Vec<String>,
    canonical_preimage: String,
    canonical_preimage_sha256: String,
    magnetic_class_digest_sha256: String,
    scalar_class_digest_sha256: String,
    scalar_reduced_node: Vec<u32>,
    magnetic_reduced_node: Vec<u32>,
    map_binding_digest: String,
}

fn build_open_airbox_v6_identity_binding(fix: &CoaxialB3MeshFixture) -> OpenAirboxV6Binding {
    let n_mag = fix.n_mag;
    let n_nodes = fix.n_nodes;
    let mesh_generation_identity = format!(
        "mesh_gen:{}:v3",
        if fix.tapered { "cone" } else { "cyl" }
    );
    let mag_part_identity = "magnetic:mtj".to_string();
    let scalar_part_identity = "airbox:mtj".to_string();

    let mag_topo_fp = fix.cert.topology_fingerprint.clone();
    let scalar_topo_fp = sha256_prefixed(
        serde_json::json!({
            "element_markers": fix.modal_mesh.element_markers,
            "boundary_markers": fix.modal_mesh.boundary_markers,
            "periodic_boundary_pairs": [],
        })
        .to_string()
        .as_bytes(),
    );

    let mag_region_ids = vec![1u32; n_mag];
    let scalar_region_ids = vec![2u32; n_nodes];
    let mag_axis_masks = vec![0u32; n_mag];
    let scalar_axis_masks = vec![0u32; n_nodes];

    let append_text = |out: &mut String, name: &str, value: &str| {
        out.push_str(&format!("{name}={}:{value}\n", value.len()));
    };

    let build_identity_part = |part_role_str: &str,
                               part_id: &str,
                               topo_fp: &str,
                               region_ids: &[u32]| {
        let mut digests = Vec::with_capacity(region_ids.len());
        let mut ids = Vec::with_capacity(region_ids.len());
        let mut agg = "periodic_modal_equivalence_classes.v1\n".to_string();
        agg.push_str("schema=periodic_mesh_certificate.v6\n");
        for (i, &reg) in region_ids.iter().enumerate() {
            let mut p = "periodic_modal_equivalence_class.v1\n".to_string();
            p.push_str("schema=periodic_mesh_certificate.v6\n");
            p.push_str(&format!("part_role={part_role_str}\n"));
            append_text(&mut p, "part_identity", part_id);
            append_text(&mut p, "topology_fingerprint", topo_fp);
            p.push_str(&format!("canonical_class_id={i}\n"));
            p.push_str("member_count=1\n");
            p.push_str(&format!("member={i},region={reg},boundary_axis_mask=0\n"));
            let d = sha256_prefixed(p.as_bytes());
            agg.push_str(&format!("class={i},members=1,digest={d}\n"));
            ids.push(i as u64);
            digests.push(d);
        }
        (ids, digests, sha256_prefixed(agg.as_bytes()))
    };

    let (mag_class_ids, mag_class_digest_strings, magnetic_class_digest_sha256) =
        build_identity_part("magnetic", &mag_part_identity, &mag_topo_fp, &mag_region_ids);
    let (scalar_class_ids, scalar_class_digest_strings, scalar_class_digest_sha256) =
        build_identity_part(
            "scalar_airbox",
            &scalar_part_identity,
            &scalar_topo_fp,
            &scalar_region_ids,
        );

    let mut preimage = "periodic_modal_equivalence_map_binding.v1\n".to_string();
    preimage.push_str("schema=periodic_mesh_certificate.v6\n");
    append_text(
        &mut preimage,
        "mesh_generation_identity",
        &mesh_generation_identity,
    );
    let append_view = |pre: &mut String,
                       prefix: &str,
                       part_role_str: &str,
                       part_id: &str,
                       topo_fp: &str,
                       region_ids: &[u32],
                       role_reg: u32,
                       role_part: u32,
                       digests: &[String]| {
        pre.push_str(&format!("{prefix}.part_role={part_role_str}\n"));
        append_text(pre, &format!("{prefix}.part_identity"), part_id);
        append_text(pre, &format!("{prefix}.topology_fingerprint"), topo_fp);
        pre.push_str(&format!("{prefix}.node_count={}\n", region_ids.len()));
        pre.push_str(&format!("{prefix}.region_role={role_reg},{role_part}\n"));
        for (i, &reg) in region_ids.iter().enumerate() {
            pre.push_str(&format!(
                "{prefix}.node={i},region={reg},boundary_axis_mask=0\n"
            ));
        }
        for (i, d) in digests.iter().enumerate() {
            pre.push_str(&format!("{prefix}.class={i},members=1,digest={d}\n"));
        }
    };
    append_view(
        &mut preimage,
        "magnetic",
        "magnetic",
        &mag_part_identity,
        &mag_topo_fp,
        &mag_region_ids,
        1,
        1,
        &mag_class_digest_strings,
    );
    append_view(
        &mut preimage,
        "scalar",
        "scalar_airbox",
        &scalar_part_identity,
        &scalar_topo_fp,
        &scalar_region_ids,
        2,
        2,
        &scalar_class_digest_strings,
    );
    let canonical_preimage_sha256 = sha256_prefixed(preimage.as_bytes());

    let scalar_reduced_node: Vec<u32> = (0..n_nodes as u32).collect();
    let mut magnetic_reduced_node = vec![u32::MAX; n_nodes];
    for i in 0..n_mag {
        magnetic_reduced_node[i] = i as u32;
    }

    let mut mb = ModalCanonicalDigestBuilder::new("shared_domain_map_binding.v1");
    mb.add_string("mesh_generation_identity", &mesh_generation_identity);
    mb.add_string(
        "node_order_contract",
        "scalar_global_nodes_authoritative;magnetic_compact_exact_prefix",
    );
    mb.add_u64("scalar_global_node_count", n_nodes as u64);
    mb.add_u64("magnetic_compact_node_count", n_mag as u64);
    for node in 0..n_nodes {
        mb.add_u64(
            &format!("global_node_magnetic_marker[{node}]"),
            u64::from(node < n_mag),
        );
    }
    for node in 0..n_mag {
        mb.add_u64(
            &format!("magnetic_compact_source_global_node[{node}]"),
            node as u64,
        );
    }
    mb.add_string("magnetic_part_identity", &mag_part_identity);
    mb.add_string("airbox_part_identity", &scalar_part_identity);
    mb.add_u64("certificate_binding_status", 1);
    mb.add_string("certificate_binding_reason", "none");
    mb.add_string("v6_canonical_preimage_sha256", &canonical_preimage_sha256);
    mb.add_string(
        "v6_magnetic_class_digest_sha256",
        &magnetic_class_digest_sha256,
    );
    mb.add_string("v6_scalar_class_digest_sha256", &scalar_class_digest_sha256);
    mb.add_u64(
        "cell_marker_count",
        fix.modal_mesh.element_markers.len() as u64,
    );
    for (idx, &m) in fix.modal_mesh.element_markers.iter().enumerate() {
        mb.add_u64(&format!("cell_marker[{idx}]"), m as u64);
    }
    for (name, ids) in [("magnetic", &mag_class_ids), ("scalar", &scalar_class_ids)] {
        mb.add_u64(&format!("{name}_canonical_class_id_count"), ids.len() as u64);
        for (idx, &val) in ids.iter().enumerate() {
            mb.add_u64(&format!("{name}_canonical_class_id[{idx}]"), val);
        }
    }
    mb.add_u64("scalar_reduced_class_count", n_nodes as u64);
    mb.add_u64("magnetic_reduced_class_count", n_mag as u64);
    for node in 0..n_nodes {
        mb.add_u64(
            &format!("scalar_reduced_node[{node}]"),
            scalar_reduced_node[node] as u64,
        );
        mb.add_u64(
            &format!("magnetic_reduced_node[{node}]"),
            magnetic_reduced_node[node] as u64,
        );
    }

    OpenAirboxV6Binding {
        mesh_generation_identity,
        mag_part_identity,
        scalar_part_identity,
        mag_topo_fp,
        scalar_topo_fp,
        mag_region_ids,
        scalar_region_ids,
        mag_axis_masks,
        scalar_axis_masks,
        mag_class_ids,
        scalar_class_ids,
        mag_class_digest_strings,
        scalar_class_digest_strings,
        canonical_preimage: preimage,
        canonical_preimage_sha256,
        magnetic_class_digest_sha256,
        scalar_class_digest_sha256,
        scalar_reduced_node,
        magnetic_reduced_node,
        map_binding_digest: mb.digest(),
    }
}

fn hann_zero_padded_peak_hz(samples: &[f64], dt_s: f64, f_min_hz: f64, f_max_hz: f64) -> f64 {
    let n = samples.len();
    assert!(n >= 32, "FFT series too short: {n}");
    let mean = samples.iter().sum::<f64>() / (n as f64);
    let n_fft = 16384usize.max(n.next_power_of_two() * 4);
    let mut buf = vec![Complex64::new(0.0, 0.0); n_fft];
    for (i, &val) in samples.iter().enumerate() {
        let w = 0.5 * (1.0 - (2.0 * PI * (i as f64) / ((n - 1) as f64)).cos());
        buf[i] = Complex64::new((val - mean) * w, 0.0);
    }
    let mut planner = FftPlanner::<f64>::new();
    let fft = planner.plan_fft_forward(n_fft);
    fft.process(&mut buf);

    let df = 1.0 / ((n_fft as f64) * dt_s);
    let k_lo = ((f_min_hz / df).floor() as usize).max(1);
    let k_hi = ((f_max_hz / df).ceil() as usize).min(n_fft / 2 - 2);
    assert!(k_hi > k_lo + 1, "invalid frequency search band");

    let mut best_k = k_lo;
    let mut best_p = -1.0_f64;
    for k in k_lo..=k_hi {
        let p = buf[k].norm_sqr();
        if p > best_p {
            best_p = p;
            best_k = k;
        }
    }
    let p_m = buf[best_k - 1].norm_sqr().sqrt();
    let p_0 = buf[best_k].norm_sqr().sqrt();
    let p_p = buf[best_k + 1].norm_sqr().sqrt();
    let denom = p_m - 2.0 * p_0 + p_p;
    let delta = if denom.abs() > 1.0e-30 {
        (0.5 * (p_m - p_p) / denom).clamp(-0.5, 0.5)
    } else {
        0.0
    };
    ((best_k as f64) + delta) * df
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
struct FdmGyroProbeResult {
    dx_m: f64,
    dz_m: f64,
    device: String,
    f_gyro_hz: f64,
    max_mz_relaxed: f64,
    r_core_m: f64,
    polarity: i32,
    chirality: i32,
    mean_m_theta: f64,
    n_periods: f64,
    window_s: f64,
    fl_mx_span: f64,
}

fn analyze_fdm_fl_vortex_state(
    fl_m: &[[f64; 3]],
    layer: &fullmag_ir::FdmLayerPlanIR,
    radius_m: f64,
) -> (i32, i32, f64, f64, f64) {
    let [nx, ny, nz] = [
        layer.native_grid[0] as usize,
        layer.native_grid[1] as usize,
        layer.native_grid[2] as usize,
    ];
    assert_eq!(fl_m.len(), nx * ny * nz, "FL cell count mismatch");
    let mut max_abs_mz = -1.0_f64;
    let mut peak_mz = 0.0_f64;
    let mut weighted_x = 0.0_f64;
    let mut weighted_y = 0.0_f64;
    let mut weight_sum = 0.0_f64;
    let mut fallback_pos = [0.0_f64, 0.0_f64];

    for iz in 0..nz {
        for iy in 0..ny {
            for ix in 0..nx {
                let idx = ix + nx * (iy + ny * iz);
                if !layer
                    .native_active_mask
                    .as_deref()
                    .is_none_or(|mask| mask[idx])
                {
                    continue;
                }
                let x = layer.native_origin[0] + (ix as f64 + 0.5) * layer.native_cell_size[0];
                let y = layer.native_origin[1] + (iy as f64 + 0.5) * layer.native_cell_size[1];
                let mz = fl_m[idx][2];
                if mz.abs() > max_abs_mz {
                    max_abs_mz = mz.abs();
                    peak_mz = mz;
                    fallback_pos = [x, y];
                }
                if mz.abs() >= 0.5 {
                    let w = mz.powi(4);
                    weighted_x += w * x;
                    weighted_y += w * y;
                    weight_sum += w;
                }
            }
        }
    }
    let (xc, yc) = if weight_sum > 1.0e-12 {
        (weighted_x / weight_sum, weighted_y / weight_sum)
    } else {
        (fallback_pos[0], fallback_pos[1])
    };
    let r_core = xc.hypot(yc);
    let polarity = if peak_mz >= 0.0 { 1 } else { -1 };

    let mut m_theta_sum = 0.0_f64;
    let mut m_theta_cnt = 0usize;
    for iz in 0..nz {
        for iy in 0..ny {
            for ix in 0..nx {
                let idx = ix + nx * (iy + ny * iz);
                if !layer
                    .native_active_mask
                    .as_deref()
                    .is_none_or(|mask| mask[idx])
                {
                    continue;
                }
                let x = layer.native_origin[0] + (ix as f64 + 0.5) * layer.native_cell_size[0] - xc;
                let y = layer.native_origin[1] + (iy as f64 + 0.5) * layer.native_cell_size[1] - yc;
                let r = x.hypot(y);
                if r > 0.25 * radius_m {
                    let m = fl_m[idx];
                    m_theta_sum += (-y * m[0] + x * m[1]) / r;
                    m_theta_cnt += 1;
                }
            }
        }
    }
    let mean_m_theta = if m_theta_cnt > 0 {
        m_theta_sum / (m_theta_cnt as f64)
    } else {
        0.0
    };
    let chirality = if mean_m_theta >= 0.0 { 1 } else { -1 };
    (polarity, chirality, peak_mz, r_core, mean_m_theta)
}

fn build_fdm_200nm_cyl_problem_ir(dx_m: f64, dz_m: f64, radius_m: f64) -> ProblemIR {
    let mut ir = build_b3_problem_ir(None, false, false, 0.0, false);
    ir.problem_meta.name = format!("mtj_b3_200nm_fdm_{:.1}nm", dx_m * 1e9);
    let z_pl0 = 0.0;
    let z_pl1 = T_PL_M;
    let z_rl0 = z_pl1 + T_RU_M;
    let z_rl1 = z_rl0 + T_RL_M;
    let z_fl0 = z_rl1 + T_MGO_M;
    let z_fl1 = z_fl0 + T_FL_M;
    let make_cyl = |name: &str, z0: f64, z1: f64| -> GeometryEntryIR {
        GeometryEntryIR::Translate {
            name: name.to_string(),
            base: Box::new(GeometryEntryIR::Cylinder {
                name: format!("{name}_cyl"),
                radius: radius_m,
                height: z1 - z0,
                axis: [0.0, 0.0, 1.0],
            }),
            by: [0.0, 0.0, 0.5 * (z0 + z1)],
        }
    };
    ir.geometry = GeometryIR {
        entries: vec![
            make_cyl("pl", z_pl0, z_pl1),
            make_cyl("rl", z_rl0, z_rl1),
            make_cyl("fl", z_fl0, z_fl1),
        ],
    };
    if let Some(InitialMagnetizationIR::PresetTexture { preset_params, .. }) =
        &mut ir.magnets[2].initial_magnetization
    {
        preset_params.insert("core_radius".to_string(), serde_json::json!(15.0e-9));
    }
    ir.backend_policy.discretization_hints = Some(DiscretizationHintsIR {
        fdm: Some(FdmHintsIR {
            cell: [dx_m, dx_m, dz_m],
            default_cell: Some([dx_m, dx_m, dz_m]),
            per_magnet: None,
            demag: Some(FdmDemagHintsIR {
                strategy: "multilayer_convolution".to_string(),
                mode: "three_d".to_string(),
                fft_backend: "auto".to_string(),
                common_cells: None,
                common_cells_xy: None,
                common_cell_size: None,
            }),
            boundary_correction: None,
            boundary_phi_floor: None,
            boundary_delta_min: None,
            projection_policy: None,
        }),
        fem: None,
        hybrid: None,
    });
    ir
}

fn relax_and_kick_fdm_200nm_cyl(
    dx_m: f64,
    dz_m: f64,
    device: &str,
) -> Result<(Vec<Vec<[f64; 3]>>, i32, i32, f64, f64, f64), String> {
    let radius_m = 100.0e-9_f64;
    let mut ir_relax = build_fdm_200nm_cyl_problem_ir(dx_m, dz_m, radius_m);
    ir_relax.study = StudyIR::Relaxation {
        algorithm: RelaxationAlgorithmIR::ProjectedGradientBb,
        dynamics: None,
        stop: RelaxStopIR {
            torque_tolerance_apm: Some(1.0),
            energy_tolerance_j: None,
            max_steps: Some(4000),
            max_relaxation_time_s: None,
        },
        sampling: SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: Vec::new(),
        },
        mechanics: None,
    };
    ir_relax.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({ "device": device }),
    );
    let relax_plan =
        plan(&ir_relax).map_err(|errs| format!("FDM relax plan failed: {errs:?}"))?;
    let m_plan = match &relax_plan.backend_plan {
        BackendPlanIR::FdmMultilayer(m) => m,
        other => {
            return Err(format!("expected FdmMultilayer plan, got {other:?}"));
        }
    };
    let mut layer_ranges = Vec::with_capacity(m_plan.layers.len());
    let mut cursor = 0usize;
    let mut fl_idx = None;
    for (idx, layer) in m_plan.layers.iter().enumerate() {
        let len = layer
            .native_grid
            .iter()
            .map(|&v| v as usize)
            .product::<usize>();
        if layer.magnet_name == "fl" {
            fl_idx = Some(idx);
        }
        layer_ranges.push((cursor, cursor + len));
        cursor += len;
    }
    let fl_idx = fl_idx.ok_or_else(|| "missing FL layer in FdmMultilayer plan".to_string())?;
    let layers_summary: Vec<String> = m_plan
        .layers
        .iter()
        .map(|l| {
            format!(
                "{}:ng={:?},ncs={:?},cg={:?},ccs={:?}",
                l.magnet_name,
                l.native_grid,
                l.native_cell_size,
                l.convolution_grid,
                l.convolution_cell_size
            )
        })
        .collect();
    eprintln!(
        "[B1 FDM {device} dx={:.1}nm dz={:.1}nm] common_cells={:?} layers=[{}]",
        dx_m * 1e9,
        dz_m * 1e9,
        m_plan.common_cells,
        layers_summary.join("; ")
    );

    let relax_dir = TempDirGuard::new(&format!("fdm-200nm-relax-{device}"));
    let relax_res = run_planned_problem(&ir_relax, &relax_plan, 1.0e-12, relax_dir.path())
        .map_err(|e| format!("FDM {device} relax failed: {}", e.message))?;
    if relax_res.status != RunStatus::Completed {
        return Err(format!("FDM {device} relax status {:?}", relax_res.status));
    }
    if relax_res.final_magnetization.len() != cursor {
        return Err(format!(
            "FDM final_magnetization len {} != expected {cursor}",
            relax_res.final_magnetization.len()
        ));
    }

    let (fl_lo, fl_hi) = layer_ranges[fl_idx];
    let fl_relaxed = &relax_res.final_magnetization[fl_lo..fl_hi];
    let fl_layer = &m_plan.layers[fl_idx];
    let (pol, chir, max_mz, r_core, mean_m_theta) =
        analyze_fdm_fl_vortex_state(fl_relaxed, fl_layer, radius_m);
    eprintln!(
        "[B1 FDM {device} dx={:.1}nm dz={:.1}nm relax] converged={:?} max_mz={max_mz:.4} pol={pol} C={chir} r_core={:.2}nm (lim {:.1}nm) <m_theta>={mean_m_theta:.4}",
        dx_m * 1e9,
        dz_m * 1e9,
        relax_res.completion.as_ref().map(|c| c.converged),
        r_core * 1e9,
        0.45 * radius_m * 1e9,
    );
    if pol != 1 || chir != 1 || max_mz < 0.90 || r_core >= 0.45 * radius_m {
        return Err(format!(
            "FDM relaxed FL state is not an interior (+1,+1) vortex: pol={pol}, C={chir}, max_mz={max_mz:.4}, r_core={:.2}nm",
            r_core * 1e9
        ));
    }

    // Apply small uniform linear +x tangent kick (~0.02) to active FL cells while keeping PL/RL relaxed.
    let mut kicked_per_layer: Vec<Vec<[f64; 3]>> = Vec::with_capacity(m_plan.layers.len());
    for (idx, &(lo, hi)) in layer_ranges.iter().enumerate() {
        let mut layer_m = relax_res.final_magnetization[lo..hi].to_vec();
        if idx == fl_idx {
            for (c_idx, m) in layer_m.iter_mut().enumerate() {
                let active = fl_layer
                    .native_active_mask
                    .as_deref()
                    .is_none_or(|mask| mask[c_idx]);
                if !active {
                    *m = [0.0, 0.0, 0.0];
                    continue;
                }
                let kick = [0.02_f64, 0.0, 0.0];
                let proj = dot3(kick, *m);
                *m = normalize3([
                    m[0] + kick[0] - proj * m[0],
                    m[1] + kick[1] - proj * m[1],
                    m[2] + kick[2] - proj * m[2],
                ]);
            }
        }
        kicked_per_layer.push(layer_m);
    }
    Ok((kicked_per_layer, pol, chir, max_mz, r_core, mean_m_theta))
}

fn run_fdm_b3_td_mx_series(
    dx_m: f64,
    dz_m: f64,
    device: &str,
    integrator: &str,
    dt_s: f64,
    sample_dt_s: f64,
    window_s: f64,
    init_per_layer: &[Vec<[f64; 3]>],
) -> Result<(Vec<f64>, Vec<f64>, Vec<f64>), String> {
    let radius_m = 100.0e-9_f64;
    let mut ir_td = build_fdm_200nm_cyl_problem_ir(dx_m, dz_m, radius_m);
    for (idx, magnet) in ir_td.magnets.iter_mut().enumerate() {
        magnet.initial_magnetization = Some(InitialMagnetizationIR::SampledField {
            values: init_per_layer[idx].clone(),
        });
    }
    ir_td.study = StudyIR::TimeEvolution {
        dynamics: DynamicsIR::Llg {
            gyromagnetic_ratio: GAMMA_LLG,
            integrator: integrator.to_string(),
            fixed_timestep: Some(dt_s),
            adaptive_timestep: None,
            field_refresh: None,
            mechanics: None,
        },
        sampling: SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![OutputIR::Scalar {
                name: "E_total".to_string(),
                every_seconds: sample_dt_s,
            }],
        },
        mechanics: None,
    };
    ir_td.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({ "device": device }),
    );
    let td_plan = plan(&ir_td).map_err(|errs| format!("FDM TD plan failed: {errs:?}"))?;
    let td_dir = TempDirGuard::new(&format!("fdm-200nm-td-{device}"));
    let td_res = run_planned_problem(&ir_td, &td_plan, window_s, td_dir.path())
        .map_err(|e| format!("FDM {device} TD failed: {}", e.message))?;
    if td_res.status != RunStatus::Completed {
        return Err(format!("FDM {device} TD status {:?}", td_res.status));
    }

    let mut times_s = Vec::with_capacity(td_res.steps.len());
    let mut mx_fl_series = Vec::with_capacity(td_res.steps.len());
    let mut energies_j = Vec::with_capacity(td_res.steps.len());
    for st in &td_res.steps {
        if st.step <= 1 {
            continue;
        }
        if times_s
            .last()
            .is_some_and(|&prev_t| (st.time - prev_t) < 0.5 * sample_dt_s)
        {
            // Skip tiny terminal floating-point roundoff step appended at exact window_s end.
            continue;
        }
        let mx_fl = st
            .per_object_scalars
            .get("fl")
            .and_then(|m| m.get("mx"))
            .copied()
            .ok_or_else(|| format!("missing per_object_scalars['fl']['mx'] at step {}", st.step))?;
        if !st.time.is_finite() || !mx_fl.is_finite() || !st.e_total.is_finite() {
            return Err(format!(
                "non-finite FDM TD scalar at step {}: t={} mx={} e_total={}",
                st.step, st.time, mx_fl, st.e_total
            ));
        }
        times_s.push(st.time);
        mx_fl_series.push(mx_fl);
        energies_j.push(st.e_total);
    }
    Ok((times_s, mx_fl_series, energies_j))
}

fn measure_fdm_b3_gyrotropic_hz_at_dx(
    dx_m: f64,
    dz_m: f64,
    device: &str,
) -> Result<FdmGyroProbeResult, String> {
    let (kicked_per_layer, pol, chir, max_mz, r_core, mean_m_theta) =
        relax_and_kick_fdm_200nm_cyl(dx_m, dz_m, device)?;

    let (integrator, dt_s, sample_dt_s) = if device == "gpu" {
        let dt_gpu = if dx_m >= 4.9e-9 && dz_m >= 3.9e-9 {
            1.0e-13_f64
        } else if dz_m >= 3.9e-9 {
            8.0e-14_f64
        } else {
            5.0e-14_f64
        };
        ("heun", dt_gpu, 10.0e-12_f64)
    } else if dx_m >= 4.9e-9 && dz_m >= 3.9e-9 {
        ("rk4", 4.0e-13_f64, 10.0e-12_f64)
    } else {
        ("rk4", 2.0e-13_f64, 10.0e-12_f64)
    };
    let window_s = 14.0e-9; // ~7.75 periods for 200 nm 4nm-SAF vortex f_G ~ 0.554 GHz
    let (times_s, mx_fl_series, energies_j) = run_fdm_b3_td_mx_series(
        dx_m,
        dz_m,
        device,
        integrator,
        dt_s,
        sample_dt_s,
        window_s,
        &kicked_per_layer,
    )?;

    if times_s.len() < 120 {
        return Err(format!("expected >= 120 FDM FL samples, got {}", times_s.len()));
    }
    let e_first = energies_j[0];
    let e_last = *energies_j.last().unwrap();
    if e_last > e_first + 1.0e-19 {
        return Err(format!(
            "FDM {device} TD total energy grew (Heun/RK4 instability): e_first={e_first:.6e} -> e_last={e_last:.6e}"
        ));
    }
    let dt_actual = times_s[1] - times_s[0];
    for w in times_s.windows(2) {
        let d = w[1] - w[0];
        if (d - dt_actual).abs() > 1.0e-3 * dt_actual {
            return Err(format!("non-uniform FDM sample dt: {d:.6e} vs {dt_actual:.6e}"));
        }
    }
    let mx_min = mx_fl_series.iter().copied().fold(f64::INFINITY, f64::min);
    let mx_max = mx_fl_series.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let f_g = hann_zero_padded_peak_hz(&mx_fl_series, dt_actual, 0.15e9, 2.0e9);
    let total_t = *times_s.last().unwrap() - times_s[0];
    let n_periods = total_t * f_g;
    eprintln!(
        "[B1 FDM {device} dx={:.1}nm dz={:.1}nm FFT ({integrator} dt={dt_s:.2e})] samples={} dt={:.3e} T={:.2}ns e0={e_first:.4e}->e1={e_last:.4e} mx_range=[{:.5},{:.5}] span={:.5} f_G={:.6} GHz periods={:.2}",
        dx_m * 1e9,
        dz_m * 1e9,
        mx_fl_series.len(),
        dt_actual,
        total_t * 1e9,
        mx_min,
        mx_max,
        mx_max - mx_min,
        f_g * 1e-9,
        n_periods
    );
    if !f_g.is_finite() || f_g <= 0.15e9 || f_g >= 2.0e9 || n_periods < 6.0 {
        return Err(format!(
            "FDM gyrotropic measurement invalid: f_G={f_g:.3e} Hz, periods={n_periods:.2}"
        ));
    }
    Ok(FdmGyroProbeResult {
        dx_m,
        dz_m,
        device: device.to_string(),
        f_gyro_hz: f_g,
        max_mz_relaxed: max_mz,
        r_core_m: r_core,
        polarity: pol,
        chirality: chir,
        mean_m_theta,
        n_periods,
        window_s: total_t,
        fl_mx_span: mx_max - mx_min,
    })
}

#[test]
fn b3_fdm_200nm_vortex_convergence_probe() {
    let required_cuda = std::env::var("FULLMAG_REQUIRE_CUDA_TESTS")
        .ok()
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
    if !fullmag_runner::is_native_fdm_cuda_available() {
        assert!(
            !required_cuda,
            "FULLMAG_REQUIRE_CUDA_TESTS=1 but CUDA FDM runtime is unavailable"
        );
        eprintln!("skipping B1 CUDA FDM convergence probe: CUDA unavailable");
        return;
    }

    let gpu_5nm = measure_fdm_b3_gyrotropic_hz_at_dx(5.0e-9, 4.0e-9, "gpu")
        .expect("FDM CUDA 5nm dz=4nm 200 nm probe must succeed");
    let gpu_4nm = measure_fdm_b3_gyrotropic_hz_at_dx(4.0e-9, 4.0e-9, "gpu")
        .expect("FDM CUDA 4nm dz=4nm 200 nm probe must succeed");
    let gpu_5nm_dz2 = measure_fdm_b3_gyrotropic_hz_at_dx(5.0e-9, 2.0e-9, "gpu")
        .expect("FDM CUDA 5nm dz=2nm 200 nm probe must succeed");

    for res in [&gpu_5nm, &gpu_4nm, &gpu_5nm_dz2] {
        assert!(
            res.polarity == 1
                && res.chirality == 1
                && res.max_mz_relaxed >= 0.90
                && res.r_core_m < 45.0e-9,
            "FDM CUDA {:.1}nm relaxed state not an interior (+1,+1) vortex: {res:?}",
            res.dx_m * 1e9
        );
        assert!(
            res.n_periods >= 6.0,
            "FDM CUDA {:.1}nm expected >= 6.0 periods, got {:.2}",
            res.dx_m * 1e9,
            res.n_periods
        );
    }

    let in_plane_diff = (gpu_5nm.f_gyro_hz - gpu_4nm.f_gyro_hz).abs() / gpu_4nm.f_gyro_hz;
    let vertical_dz_diff =
        (gpu_5nm.f_gyro_hz - gpu_5nm_dz2.f_gyro_hz).abs() / gpu_5nm_dz2.f_gyro_hz;
    eprintln!(
        "[B1 FDM CUDA convergence] f_5nm_dz4={:.6} GHz (r_core={:.2}nm, periods={:.2}, span={:.5}) vs f_4nm_dz4={:.6} GHz (r_core={:.2}nm, periods={:.2}, span={:.5}) -> in_plane_diff={:.3}%; f_5nm_dz2={:.6} GHz -> dz_diff={:.3}%",
        gpu_5nm.f_gyro_hz * 1e-9,
        gpu_5nm.r_core_m * 1e9,
        gpu_5nm.n_periods,
        gpu_5nm.fl_mx_span,
        gpu_4nm.f_gyro_hz * 1e-9,
        gpu_4nm.r_core_m * 1e9,
        gpu_4nm.n_periods,
        gpu_4nm.fl_mx_span,
        in_plane_diff * 100.0,
        gpu_5nm_dz2.f_gyro_hz * 1e-9,
        vertical_dz_diff * 100.0
    );
    assert!(
        in_plane_diff < 0.02,
        "200 nm FDM CUDA dx=5nm ({:.6} GHz) vs dx=4nm ({:.6} GHz) failed < 2% convergence: {:.3}%",
        gpu_5nm.f_gyro_hz * 1e-9,
        gpu_4nm.f_gyro_hz * 1e-9,
        in_plane_diff * 100.0
    );
    assert!(
        vertical_dz_diff < 0.05,
        "200 nm FDM CUDA dz=4nm ({:.6} GHz) vs dz=2nm ({:.6} GHz) exceeded 5%: {:.3}%",
        gpu_5nm.f_gyro_hz * 1e-9,
        gpu_5nm_dz2.f_gyro_hz * 1e-9,
        vertical_dz_diff * 100.0
    );

    // Fast CPU vs CUDA parity cross-check at dx=5nm, dz=4nm (PG-BB relax + 5 ps Heun trajectory)
    let (kicked_gpu, pol_gpu, chir_gpu, max_mz_gpu, r_core_gpu, m_theta_gpu) =
        relax_and_kick_fdm_200nm_cyl(5.0e-9, 4.0e-9, "gpu")
            .expect("FDM GPU 5nm relax for parity");
    let (_kicked_cpu, pol_cpu, chir_cpu, max_mz_cpu, r_core_cpu, m_theta_cpu) =
        relax_and_kick_fdm_200nm_cyl(5.0e-9, 4.0e-9, "cpu")
            .expect("FDM CPU 5nm relax for parity");
    assert_eq!(pol_cpu, pol_gpu);
    assert_eq!(chir_cpu, chir_gpu);
    assert!(
        (max_mz_cpu - max_mz_gpu).abs() < 1.0e-3 && (r_core_cpu - r_core_gpu).abs() < 0.2e-9,
        "FDM PG-BB relax CPU vs GPU mismatch: CPU(max_mz={max_mz_cpu:.5}, r_core={:.3}nm, <mt>={m_theta_cpu:.5}) vs GPU(max_mz={max_mz_gpu:.5}, r_core={:.3}nm, <mt>={m_theta_gpu:.5})",
        r_core_cpu * 1e9,
        r_core_gpu * 1e9
    );

    let (t_gpu, mx_gpu, _) = run_fdm_b3_td_mx_series(
        5.0e-9,
        4.0e-9,
        "gpu",
        "heun",
        1.0e-13,
        1.0e-12,
        5.0e-12,
        &kicked_gpu,
    )
    .expect("FDM GPU 5 ps Heun parity trajectory");
    let (t_cpu, mx_cpu, _) = run_fdm_b3_td_mx_series(
        5.0e-9,
        4.0e-9,
        "cpu",
        "heun",
        1.0e-13,
        1.0e-12,
        5.0e-12,
        &kicked_gpu,
    )
    .expect("FDM CPU 5 ps Heun parity trajectory");
    assert_eq!(t_gpu.len(), t_cpu.len(), "CPU vs GPU sample count mismatch");
    assert!(t_gpu.len() >= 5, "expected >= 5 1ps samples, got {}", t_gpu.len());
    let max_mx_diff = mx_gpu
        .iter()
        .zip(mx_cpu.iter())
        .map(|(a, b)| (a - b).abs())
        .fold(0.0_f64, f64::max);
    eprintln!(
        "[B1 FDM CPU<->CUDA parity] relax_d_mz={:.2e} relax_d_rcore={:.3}nm td_5ps_samples={} max|mx_cpu-mx_gpu|={max_mx_diff:.3e}",
        (max_mz_cpu - max_mz_gpu).abs(),
        (r_core_cpu - r_core_gpu).abs() * 1e9,
        t_gpu.len()
    );
    assert!(
        max_mx_diff <= 1.0e-7,
        "FDM CPU vs CUDA 5 ps <mx_FL>(t) diff {max_mx_diff:.3e} > 1e-7"
    );
}

#[allow(dead_code)]
fn measure_fdm_b3_gyrotropic_hz() -> f64 {
    let required_cuda = std::env::var("FULLMAG_REQUIRE_CUDA_TESTS")
        .ok()
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
    if fullmag_runner::is_native_fdm_cuda_available() {
        measure_fdm_b3_gyrotropic_hz_at_dx(5.0e-9, 4.0e-9, "gpu")
            .expect("FDM CUDA 5nm dz=4nm reference")
            .f_gyro_hz
    } else {
        assert!(
            !required_cuda,
            "FULLMAG_REQUIRE_CUDA_TESTS=1 but CUDA FDM runtime is unavailable"
        );
        measure_fdm_b3_gyrotropic_hz_at_dx(5.0e-9, 4.0e-9, "cpu")
            .expect("FDM CPU 5nm dz=4nm reference")
            .f_gyro_hz
    }
}

#[test]
fn b3_coaxial_cylinder_and_cone_v3_certificates_and_fdm_reference() {
    for tapered in [false, true] {
        let fix = build_coaxial_b3_shared_domain_mesh(tapered);
        let binding = build_open_airbox_v6_identity_binding(&fix);
        assert_eq!(binding.scalar_reduced_node.len(), fix.n_nodes);
        assert_eq!(binding.magnetic_reduced_node.len(), fix.n_nodes);
        assert!(
            fix.cert
                .scaled_jacobian_p05_by_family
                .values()
                .all(|&v| v >= 0.1),
            "all v3 families must exceed p05 >= 0.1: {:?}",
            fix.cert.scaled_jacobian_p05_by_family
        );

        let fem_ir = build_b3_problem_ir(Some(&fix), tapered, true, 0.0, false);
        validate_mtj_problem_legality(&fem_ir, BackendTarget::Fem, false)
            .unwrap_or_else(|errs| panic!("tapered={tapered} MTJ legality failed: {errs:?}"));
        let planned = plan(&fem_ir).unwrap_or_else(|errs| {
            panic!("tapered={tapered} fullmag_plan::plan failed: {errs:?}")
        });
        assert!(
            matches!(planned.backend_plan, BackendPlanIR::Fem(_)),
            "tapered={tapered}: expected BackendPlanIR::Fem, got {:?}",
            planned.backend_plan
        );
    }

    let fdm_ir = build_fdm_200nm_cyl_problem_ir(5.0e-9, 4.0e-9, R_BASE_M);
    validate_mtj_problem_legality(&fdm_ir, BackendTarget::Fdm, true)
        .unwrap_or_else(|errs| panic!("FDM MTJ legality failed: {errs:?}"));
    let fdm_planned = plan(&fdm_ir).expect("200 nm FDM plan must succeed");
    assert!(
        matches!(fdm_planned.backend_plan, BackendPlanIR::FdmMultilayer(_)),
        "expected BackendPlanIR::FdmMultilayer, got {:?}",
        fdm_planned.backend_plan
    );
}

#[test]
fn b3_fem_eigen_enforces_require_cuda_env_guard() {
    let required = std::env::var("FULLMAG_REQUIRE_CUDA_TESTS")
        .ok()
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
    if required {
        assert!(
            cfg!(feature = "fem-gpu"),
            "FULLMAG_REQUIRE_CUDA_TESTS=1 requires compiling with `--features fem-gpu`"
        );
        assert!(
            fullmag_runner::is_native_fem_gpu_available(),
            "FULLMAG_REQUIRE_CUDA_TESTS=1 but fullmag_runner::is_native_fem_gpu_available() returned false"
        );
    }
}

#[cfg(any(feature = "fem-native", feature = "fem-gpu"))]
mod native_b3_fem_eigen_tests {
    use super::*;
    use fullmag_fem_sys as ffi;
    use std::ffi::{CStr, CString};
    use std::os::raw::c_char;

    struct NativeFemMeshFfi {
        nodes_xyz: Vec<f64>,
        cell_types: Vec<u32>,
        cell_offsets: Vec<u32>,
        cell_nodes: Vec<u32>,
        cell_global_ordinals: Vec<u64>,
        cell_markers: Vec<u32>,
        facet_types: Vec<u32>,
        facet_roles: Vec<u32>,
        facet_offsets: Vec<u32>,
        facet_nodes: Vec<u32>,
        facet_global_ordinals: Vec<u64>,
        facet_markers: Vec<u32>,
    }

    impl NativeFemMeshFfi {
        fn new(mesh: &MeshIR) -> Self {
            assert!(mesh.quadratic_geometry.is_none(), "linear MTJ fixture required");
            let mut nodes_xyz = Vec::with_capacity(mesh.nodes.len() * 3);
            for p in &mesh.nodes {
                nodes_xyz.extend_from_slice(p);
            }
            let cell_types = mesh
                .cells
                .types
                .iter()
                .map(|c| match c {
                    FemCellTypeIR::Tet4 => ffi::FULLMAG_FEM_CELL_TET4,
                    FemCellTypeIR::Prism6 => ffi::FULLMAG_FEM_CELL_PRISM6,
                    FemCellTypeIR::Pyramid5 => ffi::FULLMAG_FEM_CELL_PYRAMID5,
                    FemCellTypeIR::Hex8 => ffi::FULLMAG_FEM_CELL_HEX8,
                })
                .collect();
            let facet_types = mesh
                .facets
                .types
                .iter()
                .map(|f| match f {
                    FemFacetTypeIR::Tri3 => ffi::FULLMAG_FEM_FACET_TRI3,
                    FemFacetTypeIR::Quad4 => ffi::FULLMAG_FEM_FACET_QUAD4,
                })
                .collect();
            let facet_roles = mesh
                .facets
                .roles
                .iter()
                .map(|r| match r {
                    FemFacetRoleIR::Exterior => ffi::FULLMAG_FEM_FACET_ROLE_EXTERIOR,
                    FemFacetRoleIR::MaterialInterface => {
                        ffi::FULLMAG_FEM_FACET_ROLE_MATERIAL_INTERFACE
                    }
                    FemFacetRoleIR::PeriodicSeam => ffi::FULLMAG_FEM_FACET_ROLE_PERIODIC_SEAM,
                })
                .collect();
            Self {
                nodes_xyz,
                cell_types,
                cell_offsets: mesh.cells.offsets.iter().map(|&v| v as u32).collect(),
                cell_nodes: mesh.cells.nodes.clone(),
                cell_global_ordinals: mesh.cells.global_ordinals.clone(),
                cell_markers: mesh.element_markers.clone(),
                facet_types,
                facet_roles,
                facet_offsets: mesh.facets.offsets.iter().map(|&v| v as u32).collect(),
                facet_nodes: mesh.facets.nodes.clone(),
                facet_global_ordinals: mesh.facets.global_ordinals.clone(),
                facet_markers: mesh.boundary_markers.clone(),
            }
        }

        fn descriptor(&self) -> ffi::fullmag_fem_mesh_desc {
            ffi::fullmag_fem_mesh_desc {
                abi_version: ffi::FULLMAG_FEM_MESH_DESC_ABI_VERSION,
                struct_size: std::mem::size_of::<ffi::fullmag_fem_mesh_desc>() as u32,
                nodes_xyz: self.nodes_xyz.as_ptr(),
                nodes_xyz_len: self.nodes_xyz.len() as u64,
                cell_types: self.cell_types.as_ptr(),
                cell_types_len: self.cell_types.len() as u64,
                cell_offsets: self.cell_offsets.as_ptr(),
                cell_offsets_len: self.cell_offsets.len() as u64,
                cell_nodes: self.cell_nodes.as_ptr(),
                cell_nodes_len: self.cell_nodes.len() as u64,
                cell_global_ordinals: self.cell_global_ordinals.as_ptr(),
                cell_global_ordinals_len: self.cell_global_ordinals.len() as u64,
                cell_markers: self.cell_markers.as_ptr(),
                cell_markers_len: self.cell_markers.len() as u64,
                facet_types: self.facet_types.as_ptr(),
                facet_types_len: self.facet_types.len() as u64,
                facet_roles: self.facet_roles.as_ptr(),
                facet_roles_len: self.facet_roles.len() as u64,
                facet_offsets: self.facet_offsets.as_ptr(),
                facet_offsets_len: self.facet_offsets.len() as u64,
                facet_nodes: self.facet_nodes.as_ptr(),
                facet_nodes_len: self.facet_nodes.len() as u64,
                facet_global_ordinals: self.facet_global_ordinals.as_ptr(),
                facet_global_ordinals_len: self.facet_global_ordinals.len() as u64,
                facet_markers: self.facet_markers.as_ptr(),
                facet_markers_len: self.facet_markers.len() as u64,
                periodic_node_pairs: std::ptr::null(),
                periodic_node_pairs_len: 0,
                periodic_boundary_pair_markers: std::ptr::null(),
                periodic_boundary_pair_markers_len: 0,
                geometry_edges: std::ptr::null(),
                geometry_edges_len: 0,
                geometry_points_m: std::ptr::null(),
                geometry_points_m_len: 0,
            }
        }
    }

    struct BackendHandleGuard(*mut ffi::fullmag_fem_backend);

    impl Drop for BackendHandleGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    ffi::fullmag_fem_backend_destroy(self.0);
                }
            }
        }
    }

    impl BackendHandleGuard {
        fn last_error(&self) -> String {
            if self.0.is_null() {
                return "null backend handle".to_string();
            }
            unsafe {
                let p = ffi::fullmag_fem_backend_last_error(self.0);
                if p.is_null() {
                    "unknown FEM error".to_string()
                } else {
                    CStr::from_ptr(p).to_string_lossy().into_owned()
                }
            }
        }
    }

    fn create_native_fem_handle(
        fix: &CoaxialB3MeshFixture,
        mesh_ffi: &NativeFemMeshFfi,
        m0_xyz: &[f64],
        alpha_per_node: &[f64],
        dt_seconds: f64,
        precession_enabled: bool,
        configure_mtj: bool,
        use_gpu: bool,
    ) -> BackendHandleGuard {
        let dev_cstr = if use_gpu { c"cuda" } else { c"cpu" };
        let mut ms_per_node = vec![MS_FL; fix.n_nodes];
        for n in fix.pl_node_range.0..fix.pl_node_range.1 {
            ms_per_node[n] = MS_PL;
        }
        for n in fix.rl_node_range.0..fix.rl_node_range.1 {
            ms_per_node[n] = MS_RL;
        }
        for n in fix.fl_node_range.0..fix.fl_node_range.1 {
            ms_per_node[n] = MS_FL;
        }
        let mut a_per_node = vec![0.0_f64; fix.n_nodes];
        for n in fix.pl_node_range.0..fix.pl_node_range.1 {
            a_per_node[n] = AEX_PL;
        }
        for n in fix.rl_node_range.0..fix.rl_node_range.1 {
            a_per_node[n] = AEX_RL;
        }
        for n in fix.fl_node_range.0..fix.fl_node_range.1 {
            a_per_node[n] = AEX_FL;
        }

        let body_markers = [1u32, 2u32, 3u32];
        let mut body_nodes = Vec::new();
        let mut body_offsets = vec![0u64];
        for r in [fix.pl_node_range, fix.rl_node_range, fix.fl_node_range] {
            for n in r.0..r.1 {
                body_nodes.push(n as u32);
            }
            body_offsets.push(body_nodes.len() as u64);
        }
        let body_aabb = |range: (usize, usize)| -> ([f64; 3], [f64; 3]) {
            let mut bmin = [f64::INFINITY; 3];
            let mut bmax = [f64::NEG_INFINITY; 3];
            for n in range.0..range.1 {
                let p = fix.mesh.nodes[n];
                for ax in 0..3 {
                    bmin[ax] = bmin[ax].min(p[ax]);
                    bmax[ax] = bmax[ax].max(p[ax]);
                }
            }
            (bmin, bmax)
        };
        let aabb_gap = |a: ([f64; 3], [f64; 3]), b: ([f64; 3], [f64; 3])| -> f64 {
            let mut sq = 0.0_f64;
            for ax in 0..3 {
                let g = if a.1[ax] < b.0[ax] {
                    b.0[ax] - a.1[ax]
                } else if b.1[ax] < a.0[ax] {
                    a.0[ax] - b.1[ax]
                } else {
                    0.0
                };
                sq += g * g;
            }
            sq.sqrt()
        };
        let aabb_pl = body_aabb(fix.pl_node_range);
        let aabb_rl = body_aabb(fix.rl_node_range);
        let aabb_fl = body_aabb(fix.fl_node_range);
        let gap_01 = aabb_gap(aabb_pl, aabb_rl);
        let gap_02 = aabb_gap(aabb_pl, aabb_fl);
        let gap_12 = aabb_gap(aabb_rl, aabb_fl);

        let v2_pair_a = [0u32, 0u32, 1u32];
        let v2_pair_b = [1u32, 2u32, 2u32];
        let v2_pair_gap = [gap_01, gap_02, gap_12];
        let v2_pair_state = [ffi::FULLMAG_FEM_MIXED_BODY_CONTACT_SEPARATED; 3];
        let cert_v2 = ffi::fullmag_fem_mixed_body_certificate_v2 {
            abi_version: ffi::FULLMAG_FEM_MIXED_BODY_CERTIFICATE_V2_ABI_VERSION,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_mixed_body_certificate_v2>() as u32,
            body_count: 3,
            body_markers: body_markers.as_ptr(),
            body_node_offsets: body_offsets.as_ptr(),
            body_node_offsets_len: body_offsets.len() as u64,
            body_node_indices: body_nodes.as_ptr(),
            body_node_index_count: body_nodes.len() as u64,
            pair_count: 3,
            pair_body_a: v2_pair_a.as_ptr(),
            pair_body_b: v2_pair_b.as_ptr(),
            pair_min_gap_m: v2_pair_gap.as_ptr(),
            pair_contact_state: v2_pair_state.as_ptr(),
        };

        let plan_base = ffi::fullmag_fem_plan_desc {
            mesh: mesh_ffi.descriptor(),
            material: ffi::fullmag_fem_material_desc {
                saturation_magnetisation: MS_FL,
                exchange_stiffness: AEX_FL,
                damping: ALPHA_FL,
                gyromagnetic_ratio: GAMMA_LLG,
            },
            fe_order: 1,
            hmax: 6.0e-9,
            precision: ffi::fullmag_fem_precision::FULLMAG_FEM_PRECISION_DOUBLE,
            integrator: ffi::fullmag_fem_integrator::FULLMAG_FEM_INTEGRATOR_RK4,
            enable_exchange: 1,
            enable_demag: 1,
            has_external_field: 0,
            external_field_am: [0.0, 0.0, 0.0],
            demag_solver: ffi::fullmag_fem_solver_config {
                solver: ffi::fullmag_fem_linear_solver::FULLMAG_FEM_LINEAR_SOLVER_CG,
                preconditioner: ffi::fullmag_fem_preconditioner::FULLMAG_FEM_PRECONDITIONER_AMG,
                relative_tolerance: 1.0e-9,
                has_absolute_tolerance: 1,
                absolute_tolerance: 1.0e-12,
                max_iterations: 500,
                print_level: 0,
            },
            air_box_factor: 3.5,
            demag_realization:
                ffi::fullmag_fem_demag_realization::FULLMAG_FEM_DEMAG_AIRBOX_ROBIN,
            poisson_boundary_marker: 2,
            robin_beta_mode: 2,
            robin_beta_factor: 2.0,
            initial_magnetization_xyz: m0_xyz.as_ptr(),
            initial_magnetization_len: m0_xyz.len() as u64,
            dt_seconds,
            adaptive_config: std::ptr::null(),
            field_refresh: ffi::fullmag_fem_field_refresh_policy {
                has_demag_interval_s: 0,
                demag_interval_s: 0.0,
            },
            relax_stop: ffi::fullmag_fem_relax_stop {
                has_torque_tolerance_apm: 0,
                torque_tolerance_apm: 0.0,
                has_energy_tolerance_j: 0,
                energy_tolerance_j: 0.0,
                has_max_steps: 0,
                max_steps: 0,
                has_max_pseudotime_s: 0,
                max_pseudotime_s: 0.0,
                has_max_physical_time_s: 0,
                max_physical_time_s: 0.0,
            },
            has_uniaxial_anisotropy: 0,
            uniaxial_anisotropy_constant: 0.0,
            uniaxial_anisotropy_k2: 0.0,
            anisotropy_axis: [0.0, 0.0, 1.0],
            has_interfacial_dmi: 0,
            dmi_constant: 0.0,
            dmi_interface_normal: [0.0, 0.0, 1.0],
            has_bulk_dmi: 0,
            bulk_dmi_constant: 0.0,
            has_cubic_anisotropy: 0,
            cubic_kc1: 0.0,
            cubic_kc2: 0.0,
            cubic_kc3: 0.0,
            cubic_axis1: [1.0, 0.0, 0.0],
            cubic_axis2: [0.0, 1.0, 0.0],
            ms_field: ms_per_node.as_ptr(),
            ms_field_len: ms_per_node.len() as u64,
            a_field: a_per_node.as_ptr(),
            a_field_len: a_per_node.len() as u64,
            alpha_field: alpha_per_node.as_ptr(),
            alpha_field_len: alpha_per_node.len() as u64,
            ku_field: std::ptr::null(),
            ku_field_len: 0,
            ku2_field: std::ptr::null(),
            ku2_field_len: 0,
            anisotropy_axis_x_field: std::ptr::null(),
            anisotropy_axis_x_field_len: 0,
            anisotropy_axis_y_field: std::ptr::null(),
            anisotropy_axis_y_field_len: 0,
            anisotropy_axis_z_field: std::ptr::null(),
            anisotropy_axis_z_field_len: 0,
            dind_field: std::ptr::null(),
            dind_field_len: 0,
            dbulk_field: std::ptr::null(),
            dbulk_field_len: 0,
            kc1_field: std::ptr::null(),
            kc1_field_len: 0,
            kc2_field: std::ptr::null(),
            kc2_field_len: 0,
            kc3_field: std::ptr::null(),
            kc3_field_len: 0,
            ms_element_field: std::ptr::null(),
            ms_element_field_len: 0,
            a_element_field: std::ptr::null(),
            a_element_field_len: 0,
            has_zhang_li_stt: 0,
            has_slonczewski_stt: 0,
            stt_current_density_am2: [0.0, 0.0, 0.0],
            stt_degree: 0.0,
            stt_beta: 0.0,
            stt_spin_polarization: [0.0, 0.0, 1.0],
            stt_lambda: 0.0,
            stt_epsilon_prime: 0.0,
            stt_free_layer_thickness: 0.0,
            stt_current_sign: 0.0,
            has_oersted_cylinder: 0,
            oersted_current: 0.0,
            oersted_radius: 0.0,
            oersted_center: [0.0, 0.0, 0.0],
            oersted_axis: [0.0, 0.0, 1.0],
            oersted_field_xyz: std::ptr::null(),
            oersted_field_len: 0,
            oersted_time_dep_kind: 0,
            oersted_time_dep_freq: 0.0,
            oersted_time_dep_phase: 0.0,
            oersted_time_dep_offset: 0.0,
            oersted_time_dep_t_on: 0.0,
            oersted_time_dep_t_off: 0.0,
            temperature: 0.0,
            has_magnetoelastic: 0,
            mel_b1: 0.0,
            mel_b2: 0.0,
            mel_uniform_strain: 0,
            mel_strain_voigt: std::ptr::null(),
            mel_strain_len: 0,
            gpu_device_index: if use_gpu { 0 } else { -1 },
            thermal_seed: 0,
            mfem_device_string: dev_cstr.as_ptr(),
            gpu_demag_mode: if use_gpu {
                ffi::fullmag_fem_gpu_demag_mode::FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_POISSON as i32
            } else {
                0
            },
            use_consistent_mass: 0,
            eager_initial_effective_field: 1,
            has_precession_enabled: 1,
            precession_enabled: i32::from(precession_enabled),
            regional_field_drives: std::ptr::null(),
            regional_field_drive_count: 0,
            stage_start_time_s: 0.0,
            stt_formula_version: 0,
            stt_realization_version: 0,
            stt_operator_version: 0,
            stt_stack_normal: [0.0, 0.0, 1.0],
            stt_lande_g: 2.0,
            stt_active_node_mask: std::ptr::null(),
            stt_active_node_mask_len: 0,
            stt_active_element_mask: std::ptr::null(),
            stt_active_element_mask_len: 0,
            has_prescribed_sot: 0,
            sot_formula_version: 0,
            sot_current_density_am2: 0.0,
            sot_xi_dl: 0.0,
            sot_xi_fl: 0.0,
            sot_thickness: 0.0,
            sot_envelope_value: 1.0,
            sot_sigma: [0.0, 0.0, 1.0],
            sot_active_node_mask: std::ptr::null(),
            sot_active_node_mask_len: 0,
            sot_envelope: ffi::fullmag_fem_sot_envelope_desc {
                abi_version: 0,
                struct_size: 0,
                kind: 0,
                time_origin: 0,
                amplitude: 0.0,
                frequency_hz: 0.0,
                phase_rad: 0.0,
                offset: 0.0,
                t_on_s: 0.0,
                t_off_s: 0.0,
                center_s: 0.0,
                bandwidth_hz: 0.0,
                points: std::ptr::null(),
                point_count: 0,
            },
            frozen_mask: std::ptr::null(),
            frozen_mask_len: 0,
            frozen_reference_xyz: std::ptr::null(),
            frozen_reference_len: 0,
        };

        let v2 = ffi::fullmag_fem_plan_desc_v2 {
            abi_version: ffi::FULLMAG_FEM_PLAN_DESC_V2_ABI_VERSION,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_plan_desc_v2>() as u32,
            base: plan_base,
            has_rotated_interfacial_dmi: 0,
            rotated_interfacial_dmi_constant: 0.0,
        };
        let v3 = ffi::fullmag_fem_plan_desc_v3 {
            abi_version: ffi::FULLMAG_FEM_PLAN_DESC_V3_ABI_VERSION,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_plan_desc_v3>() as u32,
            base: v2,
            mixed_body_certificate_v2: &cert_v2,
        };
        let v4 = ffi::fullmag_fem_plan_desc_v4 {
            abi_version: ffi::FULLMAG_FEM_PLAN_DESC_V4_ABI_VERSION,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_plan_desc_v4>() as u32,
            base: v3,
            poisson_boundary_marker: 2,
            reserved: 0,
        };
        let v5 = ffi::fullmag_fem_plan_desc_v5 {
            abi_version: ffi::FULLMAG_FEM_PLAN_DESC_V5_ABI_VERSION,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_plan_desc_v5>() as u32,
            gpu_demag_solver_strategy: ffi::FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_AUTO,
            reserved: 0,
            base: v4,
        };

        let raw = unsafe { ffi::fullmag_fem_backend_create_v6(&v5, std::ptr::null()) };
        if raw.is_null() {
            let err_msg = unsafe {
                let p = ffi::fullmag_fem_backend_last_error(std::ptr::null_mut());
                if p.is_null() {
                    "unknown global FEM error".to_string()
                } else {
                    CStr::from_ptr(p).to_string_lossy().into_owned()
                }
            };
            panic!("fullmag_fem_backend_create_v6 returned null: {err_msg}");
        }
        let handle = BackendHandleGuard(raw);

        if configure_mtj {
            let mut iec_minus = Vec::with_capacity(fix.rkky_pairs.len() * 3);
            let mut iec_plus = Vec::with_capacity(fix.rkky_pairs.len() * 3);
            let mut iec_areas = Vec::with_capacity(fix.rkky_pairs.len());
            for &(m, p, area) in &fix.rkky_pairs {
                iec_minus.extend_from_slice(&m);
                iec_plus.extend_from_slice(&p);
                iec_areas.push(area);
            }
            let iec_desc = ffi::mtj_interfaces::fullmag_fem_mtj_interlayer_coupling_desc_v1 {
                prefix: ffi::FullmagAbiPrefixV1::new(
                    std::mem::size_of::<
                        ffi::mtj_interfaces::fullmag_fem_mtj_interlayer_coupling_desc_v1,
                    >(),
                    0,
                ),
                j1_j_per_m2: RKKY_J1,
                j2_j_per_m2: 0.0,
                pair_count: fix.rkky_pairs.len() as u64,
                minus_nodes: iec_minus.as_ptr(),
                minus_nodes_len: iec_minus.len() as u64,
                plus_nodes: iec_plus.as_ptr(),
                plus_nodes_len: iec_plus.len() as u64,
                facet_areas_m2: iec_areas.as_ptr(),
                facet_areas_m2_len: iec_areas.len() as u64,
            };

            let mut eb_nodes = Vec::with_capacity(fix.eb_facets.len() * 3);
            let mut eb_areas = Vec::with_capacity(fix.eb_facets.len());
            for &(f, area) in &fix.eb_facets {
                eb_nodes.extend_from_slice(&f);
                eb_areas.push(area);
            }
            let eb_desc = ffi::mtj_interfaces::fullmag_fem_mtj_exchange_bias_desc_v1 {
                prefix: ffi::FullmagAbiPrefixV1::new(
                    std::mem::size_of::<
                        ffi::mtj_interfaces::fullmag_fem_mtj_exchange_bias_desc_v1,
                    >(),
                    0,
                ),
                af_model: ffi::mtj_interfaces::FULLMAG_FEM_EXCHANGE_BIAS_AF_STATIC_UNIDIRECTIONAL,
                reserved: 0,
                j_eb_j_per_m2: EB_J,
                k_rot_j_per_m2: 0.0,
                direction: [0.0, 1.0, 0.0],
                facet_count: fix.eb_facets.len() as u64,
                facet_nodes: eb_nodes.as_ptr(),
                facet_nodes_len: eb_nodes.len() as u64,
                facet_areas_m2: eb_areas.as_ptr(),
                facet_areas_m2_len: eb_areas.len() as u64,
            };

            let body_basis = [
                ffi::mtj_interfaces::FULLMAG_FEM_MIXED_BODY_V3_BASIS_BODY_OWNED_P1,
                ffi::mtj_interfaces::FULLMAG_FEM_MIXED_BODY_V3_BASIS_BODY_OWNED_P1,
                ffi::mtj_interfaces::FULLMAG_FEM_MIXED_BODY_V3_BASIS_BODY_OWNED_P1,
            ];
            let sp_kind = [
                ffi::mtj_interfaces::FULLMAG_FEM_SPACER_KIND_METALLIC_OHMIC,
                ffi::mtj_interfaces::FULLMAG_FEM_SPACER_KIND_TUNNEL_BARRIER,
            ];
            let sp_lo = [0u32, 1u32];
            let sp_hi = [1u32, 2u32];
            let mut sp_elems =
                Vec::with_capacity(fix.ru_spacer_elems.len() + fix.mgo_spacer_elems.len());
            sp_elems.extend_from_slice(&fix.ru_spacer_elems);
            sp_elems.extend_from_slice(&fix.mgo_spacer_elems);
            let sp_offsets = [
                0u64,
                fix.ru_spacer_elems.len() as u64,
                sp_elems.len() as u64,
            ];
            let pair_a = [0u32, 0u32, 1u32];
            let pair_b = [1u32, 2u32, 2u32];
            let pair_gap = [gap_01, gap_02, gap_12];
            let pair_state = [
                ffi::mtj_interfaces::FULLMAG_FEM_MIXED_BODY_V3_CONTACT_SPACER_COUPLED,
                ffi::mtj_interfaces::FULLMAG_FEM_MIXED_BODY_V3_CONTACT_SEPARATED,
                ffi::mtj_interfaces::FULLMAG_FEM_MIXED_BODY_V3_CONTACT_SPACER_COUPLED,
            ];
            let pair_shared = [0u64, 0u64, 0u64];
            let pair_sp_idx = [0u32, u32::MAX, 1u32];
            let pair_iface_idx = [1u32, u32::MAX, 2u32];

            let gamma_irmn = fix
                .cert
                .interface_markers
                .iter()
                .find(|m| m.marker_name == "Gamma_IrMn")
                .expect("Gamma_IrMn interface marker");
            let gamma_ru = fix
                .cert
                .interface_markers
                .iter()
                .find(|m| m.marker_name == "Gamma_Ru")
                .expect("Gamma_Ru interface marker");
            let gamma_mgo = fix
                .cert
                .interface_markers
                .iter()
                .find(|m| m.marker_name == "Gamma_MgO")
                .expect("Gamma_MgO interface marker");

            let mut mgo_m_nodes = Vec::new();
            let mut mgo_p_nodes = Vec::new();
            let mut mgo_areas = Vec::new();
            let mut mgo_tot_area = 0.0_f64;
            for fp in &gamma_mgo.facet_pairs {
                mgo_m_nodes.extend_from_slice(&fp.minus_nodes);
                mgo_p_nodes.extend_from_slice(&fp.plus_nodes);
                mgo_areas.push(fp.area_m2);
                mgo_tot_area += fp.area_m2;
            }

            let iface_descs = [
                ffi::mtj_interfaces::fullmag_fem_mixed_body_interface_v3_desc {
                    prefix: ffi::FullmagAbiPrefixV1::new(
                        std::mem::size_of::<
                            ffi::mtj_interfaces::fullmag_fem_mixed_body_interface_v3_desc,
                        >(),
                        0,
                    ),
                    pairing_kind: ffi::mtj_interfaces::FULLMAG_FEM_INTERFACE_PAIRING_SINGLE_SIDED,
                    minus_body_index: 0,
                    plus_body_index: u32::MAX,
                    minus_facet_marker: gamma_irmn.minus_facet_marker,
                    plus_facet_marker: gamma_irmn.plus_facet_marker.unwrap_or(0),
                    reserved0: 0,
                    unit_normal: [0.0, 0.0, -1.0],
                    facet_count: fix.eb_facets.len() as u64,
                    minus_facet_nodes: eb_nodes.as_ptr(),
                    minus_facet_nodes_len: eb_nodes.len() as u64,
                    plus_facet_nodes: std::ptr::null(),
                    plus_facet_nodes_len: 0,
                    facet_areas_m2: eb_areas.as_ptr(),
                    facet_areas_m2_len: eb_areas.len() as u64,
                    total_area_m2: gamma_irmn.area_m2,
                    max_in_plane_offset_m: gamma_irmn.max_in_plane_offset_m,
                },
                ffi::mtj_interfaces::fullmag_fem_mixed_body_interface_v3_desc {
                    prefix: ffi::FullmagAbiPrefixV1::new(
                        std::mem::size_of::<
                            ffi::mtj_interfaces::fullmag_fem_mixed_body_interface_v3_desc,
                        >(),
                        0,
                    ),
                    pairing_kind:
                        ffi::mtj_interfaces::FULLMAG_FEM_INTERFACE_PAIRING_MATCHED_FACET_PAIR,
                    minus_body_index: 0,
                    plus_body_index: 1,
                    minus_facet_marker: gamma_ru.minus_facet_marker,
                    plus_facet_marker: gamma_ru.plus_facet_marker.unwrap_or(0),
                    reserved0: 0,
                    unit_normal: [0.0, 0.0, 1.0],
                    facet_count: fix.rkky_pairs.len() as u64,
                    minus_facet_nodes: iec_minus.as_ptr(),
                    minus_facet_nodes_len: iec_minus.len() as u64,
                    plus_facet_nodes: iec_plus.as_ptr(),
                    plus_facet_nodes_len: iec_plus.len() as u64,
                    facet_areas_m2: iec_areas.as_ptr(),
                    facet_areas_m2_len: iec_areas.len() as u64,
                    total_area_m2: gamma_ru.area_m2,
                    max_in_plane_offset_m: gamma_ru.max_in_plane_offset_m,
                },
                ffi::mtj_interfaces::fullmag_fem_mixed_body_interface_v3_desc {
                    prefix: ffi::FullmagAbiPrefixV1::new(
                        std::mem::size_of::<
                            ffi::mtj_interfaces::fullmag_fem_mixed_body_interface_v3_desc,
                        >(),
                        0,
                    ),
                    pairing_kind:
                        ffi::mtj_interfaces::FULLMAG_FEM_INTERFACE_PAIRING_MATCHED_FACET_PAIR,
                    minus_body_index: 1,
                    plus_body_index: 2,
                    minus_facet_marker: gamma_mgo.minus_facet_marker,
                    plus_facet_marker: gamma_mgo.plus_facet_marker.unwrap_or(0),
                    reserved0: 0,
                    unit_normal: [0.0, 0.0, 1.0],
                    facet_count: mgo_areas.len() as u64,
                    minus_facet_nodes: mgo_m_nodes.as_ptr(),
                    minus_facet_nodes_len: mgo_m_nodes.len() as u64,
                    plus_facet_nodes: mgo_p_nodes.as_ptr(),
                    plus_facet_nodes_len: mgo_p_nodes.len() as u64,
                    facet_areas_m2: mgo_areas.as_ptr(),
                    facet_areas_m2_len: mgo_areas.len() as u64,
                    total_area_m2: mgo_tot_area,
                    max_in_plane_offset_m: gamma_mgo.max_in_plane_offset_m,
                },
            ];

            let cert_v3 = ffi::mtj_interfaces::fullmag_fem_mixed_body_certificate_v3 {
                prefix: ffi::FullmagAbiPrefixV1::new(
                    std::mem::size_of::<ffi::mtj_interfaces::fullmag_fem_mixed_body_certificate_v3>(),
                    0,
                ),
                body_count: 3,
                body_markers: body_markers.as_ptr(),
                body_material_basis: body_basis.as_ptr(),
                body_node_offsets: body_offsets.as_ptr(),
                body_node_offsets_len: body_offsets.len() as u64,
                body_node_indices: body_nodes.as_ptr(),
                body_node_index_count: body_nodes.len() as u64,
                spacer_count: 2,
                spacer_kind: sp_kind.as_ptr(),
                spacer_lower_body_index: sp_lo.as_ptr(),
                spacer_upper_body_index: sp_hi.as_ptr(),
                spacer_element_offsets: sp_offsets.as_ptr(),
                spacer_element_offsets_len: sp_offsets.len() as u64,
                spacer_element_indices: sp_elems.as_ptr(),
                spacer_element_index_count: sp_elems.len() as u64,
                pair_count: 3,
                pair_body_a: pair_a.as_ptr(),
                pair_body_b: pair_b.as_ptr(),
                pair_min_gap_m: pair_gap.as_ptr(),
                pair_contact_state: pair_state.as_ptr(),
                pair_shared_node_count: pair_shared.as_ptr(),
                pair_spacer_index: pair_sp_idx.as_ptr(),
                pair_interface_index: pair_iface_idx.as_ptr(),
                tie_pair_count: 0,
                tie_pairs: std::ptr::null(),
                tie_pairs_len: 0,
                interface_count: iface_descs.len() as u64,
                interfaces: iface_descs.as_ptr(),
                scaled_jacobian_p05: fix
                    .cert
                    .scaled_jacobian_p05_by_family
                    .values()
                    .copied()
                    .min_by(f64::total_cmp)
                    .unwrap_or(0.25),
                has_airbox: 1,
                reserved: 0,
            };

            let cfg = ffi::mtj_interfaces::fullmag_fem_mtj_interfaces_config_v1 {
                prefix: ffi::FullmagAbiPrefixV1::new(
                    std::mem::size_of::<ffi::mtj_interfaces::fullmag_fem_mtj_interfaces_config_v1>(),
                    0,
                ),
                iec_count: 1,
                iec_terms: &iec_desc,
                eb_count: 1,
                eb_terms: &eb_desc,
                ipma_count: 0,
                ipma_terms: std::ptr::null(),
                mixed_certificate_v3: &cert_v3,
                barrier_voltage_view: std::ptr::null(),
                refresh_effective_fields: 1,
                reserved: 0,
            };
            let rc = unsafe { ffi::mtj_interfaces::fullmag_fem_mtj_configure_interfaces_v1(handle.0, &cfg) };
            assert_eq!(
                rc,
                ffi::FULLMAG_FEM_OK,
                "fullmag_fem_mtj_configure_interfaces_v1 failed: {}",
                handle.last_error()
            );
        }
        handle
    }

    fn copy_field_f64_len(
        handle: &BackendHandleGuard,
        obs: ffi::fullmag_fem_observable,
        len: usize,
    ) -> Vec<f64> {
        let mut out = vec![0.0_f64; len];
        let rc = unsafe {
            ffi::fullmag_fem_backend_copy_field_f64(handle.0, obs, out.as_mut_ptr(), out.len() as u64)
        };
        assert_eq!(
            rc,
            ffi::FULLMAG_FEM_OK,
            "copy_field_f64({obs:?}) failed: {}",
            handle.last_error()
        );
        out
    }

    fn copy_vec_field(handle: &BackendHandleGuard, obs: ffi::fullmag_fem_observable, n_nodes: usize) -> Vec<f64> {
        copy_field_f64_len(handle, obs, 3 * n_nodes)
    }

    fn copy_linearization_vec_field(
        handle: &BackendHandleGuard,
        obs: ffi::fullmag_fem_observable,
        n_nodes: usize,
    ) -> Vec<f64> {
        let mut out = vec![0.0_f64; 3 * n_nodes];
        let rc = unsafe {
            ffi::fullmag_fem_backend_copy_linearization_field_f64(
                handle.0,
                obs,
                out.as_mut_ptr(),
                out.len() as u64,
            )
        };
        assert_eq!(
            rc,
            ffi::FULLMAG_FEM_OK,
            "copy_linearization_field_f64({obs:?}) failed: {}",
            handle.last_error()
        );
        out
    }

    fn copy_scalar_field(handle: &BackendHandleGuard, obs: ffi::fullmag_fem_observable, n_nodes: usize) -> Vec<f64> {
        copy_field_f64_len(handle, obs, n_nodes)
    }

    fn assert_fem_fl_interior_vortex(fix: &CoaxialB3MeshFixture, m0_xyz: &[f64], ctx: &str) {
        assert!(
            m0_xyz.len() >= 3 * fix.n_mag,
            "assert_fem_fl_interior_vortex({ctx}): m0_xyz len {} < 3*n_mag {}",
            m0_xyz.len(),
            3 * fix.n_mag
        );
        let r_top = if fix.tapered { R_TOP_CONE_M } else { R_BASE_M };
        let mut max_abs_mz = -1.0_f64;
        let mut peak_mz = 0.0_f64;
        let mut weighted_x = 0.0_f64;
        let mut weighted_y = 0.0_f64;
        let mut weight_sum = 0.0_f64;
        let mut fallback_pos = [0.0_f64, 0.0_f64];
        for n in fix.fl_node_range.0..fix.fl_node_range.1 {
            let p = fix.mesh.nodes[n];
            let mz = m0_xyz[3 * n + 2];
            if mz.abs() > max_abs_mz {
                max_abs_mz = mz.abs();
                peak_mz = mz;
                fallback_pos = [p[0], p[1]];
            }
            if mz.abs() >= 0.5 {
                let w = mz.powi(4);
                weighted_x += w * p[0];
                weighted_y += w * p[1];
                weight_sum += w;
            }
        }
        let (xc, yc) = if weight_sum > 1.0e-12 {
            (weighted_x / weight_sum, weighted_y / weight_sum)
        } else {
            (fallback_pos[0], fallback_pos[1])
        };
        let r_core = xc.hypot(yc);
        let polarity = if peak_mz >= 0.0 { 1 } else { -1 };

        let mut m_theta_sum = 0.0_f64;
        let mut m_theta_cnt = 0usize;
        for n in fix.fl_node_range.0..fix.fl_node_range.1 {
            let p = fix.mesh.nodes[n];
            let dx = p[0] - xc;
            let dy = p[1] - yc;
            let r = dx.hypot(dy);
            if r > 0.25 * r_top {
                m_theta_sum += (-dy * m0_xyz[3 * n] + dx * m0_xyz[3 * n + 1]) / r;
                m_theta_cnt += 1;
            }
        }
        let mean_m_theta = if m_theta_cnt > 0 {
            m_theta_sum / (m_theta_cnt as f64)
        } else {
            0.0
        };
        let chirality = if mean_m_theta >= 0.0 { 1 } else { -1 };
        eprintln!(
            "[B3 FEM vortex {ctx}] tapered={} pol={polarity} C={chirality} peak_mz={peak_mz:.4} r_core={:.2}nm (lim {:.1}nm) <m_theta>={mean_m_theta:.4}",
            fix.tapered,
            r_core * 1e9,
            0.45 * r_top * 1e9
        );
        assert!(
            polarity == 1 && chirality == 1 && peak_mz >= 0.90 && r_core < 0.45 * r_top,
            "FEM FL equilibrium ({ctx}, tapered={}) is not an interior (+1,+1) vortex: pol={polarity}, C={chirality}, peak_mz={peak_mz:.4}, r_core={:.2}nm, lim={:.1}nm, <m_theta>={mean_m_theta:.4}",
            fix.tapered,
            r_core * 1e9,
            0.45 * r_top * 1e9
        );
    }

    #[derive(Clone, serde::Serialize, serde::Deserialize)]
    struct B3EquilibriumState {
        m0_xyz: Vec<f64>,
        h_eff0_xyz: Vec<f64>,
        h_vol0_xyz: Vec<f64>,
        h_demag0_xyz: Vec<f64>,
        phi0: Vec<f64>,
        max_torque_apm: f64,
    }

    fn compute_relaxed_b3_equilibrium(fix: &CoaxialB3MeshFixture) -> B3EquilibriumState {
        let td_mesh_ffi = NativeFemMeshFfi::new(&fix.mesh);
        let relax_alpha = vec![0.5_f64; fix.n_nodes];
        let handle = create_native_fem_handle(
            fix,
            &td_mesh_ffi,
            &fix.m0_init_xyz,
            &relax_alpha,
            1.0e-12,
            false,
            true,
            false,
        );

        let mut stats: ffi::fullmag_fem_step_stats = unsafe { std::mem::zeroed() };
        let run_relax_phase = |phase_name: &str,
                               algo: ffi::fullmag_fem_relax_algorithm,
                               max_iters: usize,
                               min_iters: usize,
                               stats: &mut ffi::fullmag_fem_step_stats| {
            let mut prev_step = stats.step;
            for step_idx in 0..max_iters {
                let rc = unsafe { ffi::fullmag_fem_backend_relax_step(handle.0, algo, stats) };
                assert_eq!(
                    rc,
                    ffi::FULLMAG_FEM_OK,
                    "{phase_name} relax_step {step_idx} failed: {}",
                    handle.last_error()
                );
                let stalled = step_idx > 0 && stats.step == prev_step;
                let converged = step_idx >= min_iters && stats.max_torque_Apm <= 1.0;
                if stalled {
                    let m_cur = copy_vec_field(
                        &handle,
                        ffi::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_M,
                        fix.n_nodes,
                    );
                    let h_cur = copy_vec_field(
                        &handle,
                        ffi::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_EFF,
                        fix.n_nodes,
                    );
                    let mut best_node = 0usize;
                    let mut best_torque = -1.0_f64;
                    for n in 0..fix.n_mag {
                        let c = cross3(
                            [m_cur[3 * n], m_cur[3 * n + 1], m_cur[3 * n + 2]],
                            [h_cur[3 * n], h_cur[3 * n + 1], h_cur[3 * n + 2]],
                        );
                        let t = (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt();
                        if t > best_torque {
                            best_torque = t;
                            best_node = n;
                        }
                    }
                    let layer = if (fix.pl_node_range.0..fix.pl_node_range.1).contains(&best_node) {
                        "pl"
                    } else if (fix.rl_node_range.0..fix.rl_node_range.1).contains(&best_node) {
                        "rl"
                    } else if (fix.fl_node_range.0..fix.fl_node_range.1).contains(&best_node) {
                        "fl"
                    } else {
                        "other"
                    };
                    eprintln!(
                        "[B3 relax stall] tapered={} phase={phase_name} argmax_node={} ({layer}) xyz={:?} max_node_torque={:.3e}",
                        fix.tapered,
                        best_node,
                        fix.mesh.nodes[best_node],
                        best_torque
                    );
                    break;
                }
                prev_step = stats.step;
                if converged {
                    break;
                }
            }
        };

        run_relax_phase(
            "PGBB",
            ffi::fullmag_fem_relax_algorithm::FULLMAG_FEM_RELAX_PROJECTED_GRADIENT_BB,
            6000,
            1,
            &mut stats,
        );
        eprintln!(
            "[B3 relax done] tapered={} final_step={} max_torque={:.3e} E={:.6e}",
            fix.tapered, stats.step, stats.max_torque_Apm, stats.total_energy_joules
        );
        assert!(
            stats.max_torque_Apm.is_finite() && stats.max_torque_Apm <= 1.0,
            "B3 PGBB relaxation torque did not converge cleanly: max_torque={} A/m",
            stats.max_torque_Apm
        );

        let mut m0_xyz = copy_vec_field(
            &handle,
            ffi::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_M,
            fix.n_nodes,
        );
        for n in fix.n_mag..fix.n_nodes {
            m0_xyz[3 * n] = 0.0;
            m0_xyz[3 * n + 1] = 0.0;
            m0_xyz[3 * n + 2] = 1.0;
        }
        for n in 0..fix.n_mag {
            let u = normalize3([m0_xyz[3 * n], m0_xyz[3 * n + 1], m0_xyz[3 * n + 2]]);
            m0_xyz[3 * n] = u[0];
            m0_xyz[3 * n + 1] = u[1];
            m0_xyz[3 * n + 2] = u[2];
        }
        assert_fem_fl_interior_vortex(fix, &m0_xyz, "direct_pgbb");

        let h_eff0_xyz = copy_linearization_vec_field(
            &handle,
            ffi::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_EFF,
            fix.n_nodes,
        );
        let mut max_torque_apm = 0.0_f64;
        for n in 0..fix.n_mag {
            let m0 = [m0_xyz[3 * n], m0_xyz[3 * n + 1], m0_xyz[3 * n + 2]];
            let h = [h_eff0_xyz[3 * n], h_eff0_xyz[3 * n + 1], h_eff0_xyz[3 * n + 2]];
            let h_par = dot3(m0, h);
            let tx = h[0] - h_par * m0[0];
            let ty = h[1] - h_par * m0[1];
            let tz = h[2] - h_par * m0[2];
            let t_norm = (tx * tx + ty * ty + tz * tz).sqrt();
            if t_norm > max_torque_apm {
                max_torque_apm = t_norm;
            }
        }
        assert!(
            max_torque_apm.is_finite() && max_torque_apm <= 1.0,
            "B3 nodal transverse H_eff exceeds 1.0 A/m: {max_torque_apm}"
        );
        let h_demag0_xyz = copy_linearization_vec_field(
            &handle,
            ffi::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_DEMAG,
            fix.n_nodes,
        );
        let phi0 = copy_scalar_field(
            &handle,
            ffi::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_DEMAG_PHI,
            fix.n_nodes,
        );

        // Separate volume-only probe (ZERO MTJ surface interfaces -> zero double counting!)
        let vol_probe = create_native_fem_handle(
            fix,
            &td_mesh_ffi,
            &m0_xyz,
            &fix.alpha_per_node,
            1.0e-12,
            false,
            false,
            false,
        );
        let h_vol0_xyz = copy_linearization_vec_field(
            &vol_probe,
            ffi::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_EFF,
            fix.n_nodes,
        );

        let mean_m = |range: (usize, usize)| -> [f64; 3] {
            let mut acc = [0.0_f64; 3];
            let cnt = (range.1 - range.0) as f64;
            for n in range.0..range.1 {
                acc[0] += m0_xyz[3 * n];
                acc[1] += m0_xyz[3 * n + 1];
                acc[2] += m0_xyz[3 * n + 2];
            }
            [acc[0] / cnt, acc[1] / cnt, acc[2] / cnt]
        };
        let pl_mean = mean_m(fix.pl_node_range);
        let rl_mean = mean_m(fix.rl_node_range);
        let fl_mean = mean_m(fix.fl_node_range);
        let mut fl_min_mz = f64::INFINITY;
        let mut fl_max_mz = f64::NEG_INFINITY;
        let mut fl_max_node = fix.fl_node_range.0;
        for n in fix.fl_node_range.0..fix.fl_node_range.1 {
            let mz = m0_xyz[3 * n + 2];
            if mz < fl_min_mz {
                fl_min_mz = mz;
            }
            if mz > fl_max_mz {
                fl_max_mz = mz;
                fl_max_node = n;
            }
        }
        eprintln!(
            "[B3 eq state] tapered={} PL=[{:.3},{:.3},{:.3}] RL=[{:.3},{:.3},{:.3}] FL=[{:.3},{:.3},{:.3}] FL_mz=[{:.3},{:.3}] FL_core_xyz=[{:.3e},{:.3e},{:.3e}]",
            fix.tapered,
            pl_mean[0],
            pl_mean[1],
            pl_mean[2],
            rl_mean[0],
            rl_mean[1],
            rl_mean[2],
            fl_mean[0],
            fl_mean[1],
            fl_mean[2],
            fl_min_mz,
            fl_max_mz,
            fix.mesh.nodes[fl_max_node][0],
            fix.mesh.nodes[fl_max_node][1],
            fix.mesh.nodes[fl_max_node][2]
        );

        B3EquilibriumState {
            m0_xyz,
            h_eff0_xyz,
            h_vol0_xyz,
            h_demag0_xyz,
            phi0,
            max_torque_apm,
        }
    }

    struct TdFftModes {
        dt_sample_s: f64,
        f_gyro_hz: f64,
        q_gyro_fft: Vec<Complex64>,
        f_sw_hz: f64,
        q_sw_fft: Vec<Complex64>,
    }

    fn run_linear_td_2d_fft(
        fix: &CoaxialB3MeshFixture,
        eq: &B3EquilibriumState,
        tangent_frames: &[f64],
        use_gpu: bool,
    ) -> TdFftModes {
        let td_mesh_ffi = NativeFemMeshFfi::new(&fix.mesh);
        let mut m_kick = eq.m0_xyz.clone();
        for n in fix.fl_node_range.0..fix.fl_node_range.1 {
            let p = fix.mesh.nodes[n];
            let r = p[0].hypot(p[1]);
            let theta = p[1].atan2(p[0]);
            let m0 = [m_kick[3 * n], m_kick[3 * n + 1], m_kick[3 * n + 2]];
            // Small linear gyrotropic (+x uniform core tilt) + azimuthal m=1 spin-wave kick
            let sw = 0.025 * (theta.cos()) * ((PI * r / R_BASE_M).sin().max(0.2));
            let kick_raw = [0.022, sw, 0.0];
            let proj = dot3(kick_raw, m0);
            let kicked = normalize3([
                m0[0] + kick_raw[0] - proj * m0[0],
                m0[1] + kick_raw[1] - proj * m0[1],
                m0[2] + kick_raw[2] - proj * m0[2],
            ]);
            m_kick[3 * n] = kicked[0];
            m_kick[3 * n + 1] = kicked[1];
            m_kick[3 * n + 2] = kicked[2];
        }

        let dt_step_s = 2.0e-13;
        let sample_stride = 50usize; // dt_sample = 10 ps
        let n_steps = 70_000usize; // T = 14.0 ns
        let dt_sample_s = dt_step_s * (sample_stride as f64);

        let td_handle = create_native_fem_handle(
            fix,
            &td_mesh_ffi,
            &m_kick,
            &fix.alpha_per_node,
            dt_step_s,
            true,
            true,
            use_gpu,
        );

        let n_samples = n_steps / sample_stride;
        let mut fl_mx_series = Vec::with_capacity(n_samples);
        let mut q_traces = vec![Vec::<f64>::with_capacity(n_samples); 2 * fix.n_mag];
        let mut stats: ffi::fullmag_fem_step_stats = unsafe { std::mem::zeroed() };
        let fl_count = (fix.fl_node_range.1 - fix.fl_node_range.0) as f64;

        for step_idx in 0..n_steps {
            let rc = unsafe { ffi::fullmag_fem_backend_step(td_handle.0, dt_step_s, &mut stats) };
            assert_eq!(
                rc,
                ffi::FULLMAG_FEM_OK,
                "TD RK4 step {step_idx} failed: {}",
                td_handle.last_error()
            );
            assert!(
                stats.total_energy_joules.is_finite(),
                "TD RK4 step {step_idx} total energy non-finite: {}",
                stats.total_energy_joules
            );
            if (step_idx + 1) % sample_stride == 0 {
                let m_cur = copy_vec_field(
                    &td_handle,
                    ffi::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_M,
                    fix.n_nodes,
                );
                let mut sum_mx = 0.0;
                for n in 0..fix.n_mag {
                    let dm = [
                        m_cur[3 * n] - eq.m0_xyz[3 * n],
                        m_cur[3 * n + 1] - eq.m0_xyz[3 * n + 1],
                        m_cur[3 * n + 2] - eq.m0_xyz[3 * n + 2],
                    ];
                    if n >= fix.fl_node_range.0 && n < fix.fl_node_range.1 {
                        sum_mx += dm[0];
                    }
                    let e1 = [
                        tangent_frames[6 * n],
                        tangent_frames[6 * n + 1],
                        tangent_frames[6 * n + 2],
                    ];
                    let e2 = [
                        tangent_frames[6 * n + 3],
                        tangent_frames[6 * n + 4],
                        tangent_frames[6 * n + 5],
                    ];
                    q_traces[2 * n].push(dot3(dm, e1));
                    q_traces[2 * n + 1].push(dot3(dm, e2));
                }
                fl_mx_series.push(sum_mx / fl_count);
            }
        }

        // Spatial-mean + quadratic-norm power spectrum for gyrotropic (0.15-2.0 GHz) & SW (2-16 GHz)
        let mx_min = fl_mx_series.iter().copied().fold(f64::INFINITY, f64::min);
        let mx_max = fl_mx_series.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let f_gyro_hz = hann_zero_padded_peak_hz(&fl_mx_series, dt_sample_s, 0.15e9, 2.0e9);
        let total_window_s = ((n_samples - 1) as f64) * dt_sample_s;
        let n_periods = total_window_s * f_gyro_hz;
        eprintln!(
            "[B3 FEM TD diag] tapered={} len={} periods={:.2} mx_first={:.3e} mx_last={:.3e} mx_min={:.3e} mx_max={:.3e}",
            fix.tapered,
            fl_mx_series.len(),
            n_periods,
            fl_mx_series[0],
            fl_mx_series[fl_mx_series.len() - 1],
            mx_min,
            mx_max
        );
        assert!(
            n_periods >= 6.0,
            "FEM TD gyrotropic window too short for tapered={}: periods={n_periods:.2} < 6.0 (f_gyro={:.4} GHz)",
            fix.tapered,
            f_gyro_hz * 1e-9
        );

        let n_fft = 16384usize;
        let df = 1.0 / ((n_fft as f64) * dt_sample_s);
        let k_lo = ((2.0e9 / df).floor() as usize).max(1);
        let k_hi = ((16.0e9 / df).ceil() as usize).min(n_fft / 2 - 2);
        let mut total_power = vec![0.0_f64; k_hi - k_lo + 1];
        let mut planner = FftPlanner::<f64>::new();
        let fft = planner.plan_fft_forward(n_fft);
        let m_len = n_samples;
        for dof in 0..(2 * fix.n_mag) {
            let sig = &q_traces[dof];
            let mean = sig.iter().sum::<f64>() / (m_len as f64);
            let mut buf = vec![Complex64::new(0.0, 0.0); n_fft];
            for (i, &val) in sig.iter().enumerate() {
                let w = 0.5 * (1.0 - (2.0 * PI * (i as f64) / ((m_len - 1) as f64)).cos());
                buf[i] = Complex64::new((val - mean) * w, 0.0);
            }
            fft.process(&mut buf);
            for (idx, k) in (k_lo..=k_hi).enumerate() {
                total_power[idx] += buf[k].norm_sqr();
            }
        }
        let mut best_off = 0usize;
        for i in 1..total_power.len() {
            if total_power[i] > total_power[best_off] {
                best_off = i;
            }
        }
        let f_sw_hz = ((k_lo + best_off) as f64) * df;

        // Reconstruct complex spatial mode at exact f_peak using Hann-windowed temporal DFT (e^{-i 2 pi f t})
        let extract_spatial_mode = |f_hz: f64| -> Vec<Complex64> {
            let mut mode = Vec::with_capacity(2 * fix.n_mag);
            for dof in 0..(2 * fix.n_mag) {
                let sig = &q_traces[dof];
                let mean = sig.iter().sum::<f64>() / (m_len as f64);
                let mut acc = Complex64::new(0.0, 0.0);
                for (i, &val) in sig.iter().enumerate() {
                    let w = 0.5 * (1.0 - (2.0 * PI * (i as f64) / ((m_len - 1) as f64)).cos());
                    let t = ((i + 1) as f64) * dt_sample_s;
                    let phase = -2.0 * PI * f_hz * t;
                    acc += Complex64::new((val - mean) * w, 0.0) * Complex64::from_polar(1.0, phase);
                }
                mode.push(acc);
            }
            mode
        };

        TdFftModes {
            dt_sample_s,
            f_gyro_hz,
            q_gyro_fft: extract_spatial_mode(f_gyro_hz),
            f_sw_hz,
            q_sw_fft: extract_spatial_mode(f_sw_hz),
        }
    }

    fn complex_mac(u: &[Complex64], v: &[Complex64]) -> f64 {
        assert_eq!(u.len(), v.len());
        let mut dot = Complex64::new(0.0, 0.0);
        let mut nu = 0.0_f64;
        let mut nv = 0.0_f64;
        for (a, b) in u.iter().zip(v.iter()) {
            dot += a.conj() * (*b);
            nu += a.norm_sqr();
            nv += b.norm_sqr();
        }
        if nu <= 1.0e-30 || nv <= 1.0e-30 {
            return 0.0;
        }
        dot.norm_sqr() / (nu * nv)
    }

    struct MtjEigenSolveOut {
        freq_hz: f64,
        lambda_per_s: Complex64,
        decay_rate_per_s: f64,
        q_vec: Vec<Complex64>,
        relative_residual: f64,
        mode_relative_residual: f64,
        magnetic_block_backward_error: f64,
        poisson_block_backward_error: f64,
        slepc_reported_backward_error: f64,
        used_cudss_mtype_general: bool,
        used_cudss_mtype_hermitian: bool,
        is_non_hermitian: bool,
        cpu_fallback_used: bool,
        solver_adapter: String,
        diagnostics_json: String,
    }

    fn cstr_buf(buf: &[c_char]) -> String {
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let bytes: Vec<u8> = buf[..len].iter().map(|&c| c as u8).collect();
        String::from_utf8_lossy(&bytes).into_owned()
    }

    #[allow(clippy::too_many_arguments)]
    fn solve_mtj_full2x2(
        fix: &CoaxialB3MeshFixture,
        binding: &OpenAirboxV6Binding,
        eq: &B3EquilibriumState,
        tangent_frames: &[f64],
        target_hz: f64,
        f_min_hz: f64,
        f_max_hz: f64,
        exec_target: i32,
        include_gilbert: bool,
        ipma_vcma: Option<(f64, f64, f64)>, // (ks0, xi, delta_phi0)
        stt: Option<(f64, f64, f64, f64)>,  // (tau_fl, tau_dl, dtau_fl_dc0, dtau_dl_dc0)
        require_cudss_general_flag: bool,
    ) -> Result<MtjEigenSolveOut, String> {
        let modal_mesh_ffi = NativeFemMeshFfi::new(&fix.modal_mesh);
        let mesh_desc = modal_mesh_ffi.descriptor();

        let make_cstr = |s: &str| CString::new(s.as_bytes()).expect("valid CString");
        let boundary_kind = make_cstr("robin");
        let dummy_sha = "sha256:1111111111111111111111111111111111111111111111111111111111111111";
        let acc_sha = "sha256:2222222222222222222222222222222222222222222222222222222222222222";
        let eq_digest = make_cstr(dummy_sha);
        let lin_digest = make_cstr(dummy_sha);
        let cert_digest = make_cstr(dummy_sha);
        let cert_schema = make_cstr("periodic_mesh_certificate.v6");
        let map_digest = make_cstr(&binding.map_binding_digest);
        let mesh_gen_id = make_cstr(&binding.mesh_generation_identity);
        let can_pre = make_cstr(&binding.canonical_preimage);
        let can_sha = make_cstr(&binding.canonical_preimage_sha256);
        let mag_cls_sha = make_cstr(&binding.magnetic_class_digest_sha256);
        let scl_cls_sha = make_cstr(&binding.scalar_class_digest_sha256);
        let mag_part_id = make_cstr(&binding.mag_part_identity);
        let air_part_id = make_cstr(&binding.scalar_part_identity);
        let mag_topo = make_cstr(&binding.mag_topo_fp);
        let scl_topo = make_cstr(&binding.scalar_topo_fp);
        let reason_none = make_cstr("none");
        let target_kind = make_cstr("nearest_frequency");

        let mag_cls_cstrs: Vec<CString> = binding
            .mag_class_digest_strings
            .iter()
            .map(|s| make_cstr(s))
            .collect();
        let mag_cls_digests: Vec<ffi::FullmagFemModalCertificateV6ClassDigest> = binding
            .mag_class_ids
            .iter()
            .zip(&mag_cls_cstrs)
            .map(|(&id, cs)| ffi::FullmagFemModalCertificateV6ClassDigest {
                canonical_class_id: id,
                member_count: 1,
                sha256: cs.as_ptr(),
            })
            .collect();
        let scl_cls_cstrs: Vec<CString> = binding
            .scalar_class_digest_strings
            .iter()
            .map(|s| make_cstr(s))
            .collect();
        let scl_cls_digests: Vec<ffi::FullmagFemModalCertificateV6ClassDigest> = binding
            .scalar_class_ids
            .iter()
            .zip(&scl_cls_cstrs)
            .map(|(&id, cs)| ffi::FullmagFemModalCertificateV6ClassDigest {
                canonical_class_id: id,
                member_count: 1,
                sha256: cs.as_ptr(),
            })
            .collect();
        let mag_role = ffi::FullmagFemModalCertificateV6RegionRole {
            region_id: 1,
            part_role: 1,
        };
        let scl_role = ffi::FullmagFemModalCertificateV6RegionRole {
            region_id: 2,
            part_role: 2,
        };
        let make_view = |view_kind: u32,
                         part_role: u32,
                         part_id: *const c_char,
                         topo: *const c_char,
                         rids: &[u32],
                         masks: &[u32],
                         role: &ffi::FullmagFemModalCertificateV6RegionRole,
                         eids: &[u64],
                         edigs: &[ffi::FullmagFemModalCertificateV6ClassDigest]| {
            ffi::FullmagFemModalCertificateV6View {
                view_kind,
                part_role,
                part_identity: part_id,
                topology_fingerprint: topo,
                node_count: rids.len() as u64,
                region_ids: rids.as_ptr(),
                boundary_axis_masks: masks.as_ptr(),
                region_roles: role as *const _,
                region_role_count: 1,
                generator_relations: std::ptr::null(),
                generator_relation_count: 0,
                closure_relations: std::ptr::null(),
                closure_relation_count: 0,
                require_complete_closure: 1,
                expected_class_ids: eids.as_ptr(),
                expected_class_id_count: eids.len() as u64,
                expected_class_digests: edigs.as_ptr(),
                expected_class_digest_count: edigs.len() as u64,
            }
        };
        let cert_v6_req = ffi::FullmagFemModalCertificateV6BindingRequest {
            schema_version: cert_schema.as_ptr(),
            mesh_magnetic: make_view(
                1,
                1,
                mag_part_id.as_ptr(),
                mag_topo.as_ptr(),
                &binding.mag_region_ids,
                &binding.mag_axis_masks,
                &mag_role,
                &binding.mag_class_ids,
                &mag_cls_digests,
            ),
            payload_magnetic: make_view(
                2,
                1,
                mag_part_id.as_ptr(),
                mag_topo.as_ptr(),
                &binding.mag_region_ids,
                &binding.mag_axis_masks,
                &mag_role,
                &binding.mag_class_ids,
                &mag_cls_digests,
            ),
            mesh_scalar: make_view(
                1,
                2,
                air_part_id.as_ptr(),
                scl_topo.as_ptr(),
                &binding.scalar_region_ids,
                &binding.scalar_axis_masks,
                &scl_role,
                &binding.scalar_class_ids,
                &scl_cls_digests,
            ),
            payload_scalar: make_view(
                2,
                2,
                air_part_id.as_ptr(),
                scl_topo.as_ptr(),
                &binding.scalar_region_ids,
                &binding.scalar_axis_masks,
                &scl_role,
                &binding.scalar_class_ids,
                &scl_cls_digests,
            ),
        };

        let mut term_mask = ffi::FULLMAG_FEM_MODAL_LINEARIZATION_TERM_EXCHANGE
            | ffi::FULLMAG_FEM_MODAL_LINEARIZATION_TERM_FIELD
            | ffi::FULLMAG_FEM_MODAL_LINEARIZATION_TERM_DEMAG
            | ffi::mtj_eigen::FULLMAG_FEM_MODAL_LINEARIZATION_TERM_INTERLAYER_EXCHANGE
            | ffi::mtj_eigen::FULLMAG_FEM_MODAL_LINEARIZATION_TERM_EXCHANGE_BIAS;
        let mut mtj_flags = ffi::mtj_eigen::FULLMAG_FEM_MODAL_MTJ_FLAG_LUMPED_MASS;

        let rkky_ffi: Vec<ffi::mtj_eigen::FullmagFemModalRkkyFacetPairV1> = fix
            .rkky_pairs
            .iter()
            .map(|&(m, p, area)| ffi::mtj_eigen::FullmagFemModalRkkyFacetPairV1 {
                minus_nodes: m,
                plus_nodes: p,
                area_m2: area,
                j1_j_per_m2: RKKY_J1,
                j2_j_per_m2: 0.0,
            })
            .collect();
        let eb_ffi: Vec<ffi::mtj_eigen::FullmagFemModalExchangeBiasFacetV1> = fix
            .eb_facets
            .iter()
            .map(|&(nodes, area)| ffi::mtj_eigen::FullmagFemModalExchangeBiasFacetV1 {
                nodes,
                reserved0: 0,
                area_m2: area,
                j_eb_j_per_m2: EB_J,
                k_rot_j_per_m2: 0.0,
                u_eb_xyz: [0.0, 1.0, 0.0],
            })
            .collect();

        let ipma_ffi: Vec<ffi::mtj_eigen::FullmagFemModalIpmaVcmaFacetV1> =
            if let Some((ks0, xi, dphi0)) = ipma_vcma {
                term_mask |=
                    ffi::mtj_eigen::FULLMAG_FEM_MODAL_LINEARIZATION_TERM_INTERFACIAL_ANISOTROPY;
                fix.mgo_fl_facets
                    .iter()
                    .map(|&(nodes, area)| ffi::mtj_eigen::FullmagFemModalIpmaVcmaFacetV1 {
                        nodes,
                        reserved0: 0,
                        area_m2: area,
                        ks0_j_per_m2: ks0,
                        xi_vcma_j_per_v_m: xi,
                        delta_phi0_v: dphi0,
                        t_barrier_m: T_MGO_M,
                        n_hat_xyz: [0.0, 0.0, 1.0],
                    })
                    .collect()
            } else {
                Vec::new()
            };

        let stt_ffi: Vec<ffi::mtj_eigen::FullmagFemModalSttFacetPairV1> =
            if let Some((tau_fl, tau_dl, dtau_fl_dc0, dtau_dl_dc0)) = stt {
                term_mask |= ffi::mtj_eigen::FULLMAG_FEM_MODAL_LINEARIZATION_TERM_LINEARIZED_STT;
                if tau_fl != 0.0 || dtau_fl_dc0 != 0.0 {
                    mtj_flags |= ffi::mtj_eigen::FULLMAG_FEM_MODAL_MTJ_FLAG_INCLUDE_FL_STT;
                }
                if tau_dl != 0.0 || dtau_dl_dc0 != 0.0 {
                    mtj_flags |= ffi::mtj_eigen::FULLMAG_FEM_MODAL_MTJ_FLAG_INCLUDE_DL_STT
                        | ffi::mtj_eigen::FULLMAG_FEM_MODAL_MTJ_FLAG_NON_HERMITIAN;
                }
                let gamma_mgo = fix
                    .cert
                    .interface_markers
                    .iter()
                    .find(|m| m.marker_name == "Gamma_MgO")
                    .expect("Gamma_MgO interface marker");
                fix.mgo_fl_facets
                    .iter()
                    .enumerate()
                    .map(|(k, &(fl_nodes, area))| {
                        let m_pair = &gamma_mgo.facet_pairs[k];
                        assert_eq!(m_pair.plus_nodes, fl_nodes);
                        let fl0 = fl_nodes[0] as usize;
                        let fl_m = normalize3([
                            eq.m0_xyz[3 * fl0],
                            eq.m0_xyz[3 * fl0 + 1],
                            eq.m0_xyz[3 * fl0 + 2],
                        ]);
                        let rl_nodes = m_pair.minus_nodes;
                        let n0 = rl_nodes[0] as usize;
                        let rl_m = normalize3([
                            eq.m0_xyz[3 * n0],
                            eq.m0_xyz[3 * n0 + 1],
                            eq.m0_xyz[3 * n0 + 2],
                        ]);
                        ffi::mtj_eigen::FullmagFemModalSttFacetPairV1 {
                            fl_nodes,
                            rl_nodes,
                            fl_active: 1,
                            rl_active: 0,
                            fl_receives_torque: 1,
                            rl_receives_torque: 0,
                            area_m2: area,
                            tau_fl_j_per_m2: tau_fl,
                            tau_dl_j_per_m2: tau_dl,
                            dtau_fl_dc0_j_per_m2: dtau_fl_dc0,
                            dtau_dl_dc0_j_per_m2: dtau_dl_dc0,
                            fl_equilibrium_m0_xyz: fl_m,
                            rl_equilibrium_m0_xyz: rl_m,
                        }
                    })
                    .collect()
            } else {
                Vec::new()
            };

        if include_gilbert {
            mtj_flags |= ffi::mtj_eigen::FULLMAG_FEM_MODAL_MTJ_FLAG_INCLUDE_GILBERT_DAMPING
                | ffi::mtj_eigen::FULLMAG_FEM_MODAL_MTJ_FLAG_NON_HERMITIAN;
        }
        if require_cudss_general_flag {
            mtj_flags |= ffi::mtj_eigen::FULLMAG_FEM_MODAL_MTJ_FLAG_REQUIRE_CUDSS_GENERAL;
        }

        let mut h_eff0_effective = eq.h_eff0_xyz.clone();
        if let Some((tau_fl, tau_dl, _, _)) = stt {
            if tau_fl != 0.0 || tau_dl != 0.0 {
                let mut ms_node_weight = vec![0.0_f64; fix.n_nodes];
                let z_pts = [0.5 - 0.5 / 3.0_f64.sqrt(), 0.5 + 0.5 / 3.0_f64.sqrt()];
                let tri_pts = [
                    (1.0 / 6.0, 1.0 / 6.0),
                    (2.0 / 3.0, 1.0 / 6.0),
                    (1.0 / 6.0, 2.0 / 3.0),
                ];
                let sub3 = |a: [f64; 3], b: [f64; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
                for (e, &cell_type) in fix.modal_mesh.cells.types.iter().enumerate() {
                    let ms_elem = fix.ms_per_elem[e];
                    if !(ms_elem > 0.0) {
                        continue;
                    }
                    assert_eq!(cell_type, FemCellTypeIR::Prism6, "expected Prism6 magnetic cell");
                    let nodes = fix
                        .modal_mesh
                        .cells
                        .item_nodes(e)
                        .expect("valid Prism6 cell nodes");
                    let pts: [[f64; 3]; 6] =
                        std::array::from_fn(|k| fix.modal_mesh.nodes[nodes[k] as usize]);
                    for &z in &z_pts {
                        for &(xi, eta) in &tri_pts {
                            let s0 = 1.0 - xi - eta;
                            let s1 = xi;
                            let s2 = eta;
                            let b0 = sub3(pts[1], pts[0]);
                            let b1 = sub3(pts[4], pts[3]);
                            let dx_dxi = [
                                (1.0 - z) * b0[0] + z * b1[0],
                                (1.0 - z) * b0[1] + z * b1[1],
                                (1.0 - z) * b0[2] + z * b1[2],
                            ];
                            let c0 = sub3(pts[2], pts[0]);
                            let c1 = sub3(pts[5], pts[3]);
                            let dx_deta = [
                                (1.0 - z) * c0[0] + z * c1[0],
                                (1.0 - z) * c0[1] + z * c1[1],
                                (1.0 - z) * c0[2] + z * c1[2],
                            ];
                            let d0 = sub3(pts[3], pts[0]);
                            let d1 = sub3(pts[4], pts[1]);
                            let d2 = sub3(pts[5], pts[2]);
                            let dx_dzeta = [
                                s0 * d0[0] + s1 * d1[0] + s2 * d2[0],
                                s0 * d0[1] + s1 * d1[1] + s2 * d2[1],
                                s0 * d0[2] + s1 * d1[2] + s2 * d2[2],
                            ];
                            let det_j = dot3(cross3(dx_dxi, dx_deta), dx_dzeta).abs();
                            let w = 0.5 * (1.0 / 6.0) * det_j * ms_elem;
                            let shape6 = [
                                (1.0 - z) * s0,
                                (1.0 - z) * s1,
                                (1.0 - z) * s2,
                                z * s0,
                                z * s1,
                                z * s2,
                            ];
                            for (a, &phi_a) in shape6.iter().enumerate() {
                                ms_node_weight[nodes[a] as usize] += phi_a * w;
                            }
                        }
                    }
                }
                let mut f_stt0_xyz = vec![0.0_f64; 3 * fix.n_nodes];
                let stt_shapes = [
                    [2.0 / 3.0, 1.0 / 6.0, 1.0 / 6.0],
                    [1.0 / 6.0, 2.0 / 3.0, 1.0 / 6.0],
                    [1.0 / 6.0, 1.0 / 6.0, 2.0 / 3.0],
                ];
                for facet in &stt_ffi {
                    let w_p = facet.area_m2 / 3.0;
                    let m20 = normalize3(facet.rl_equilibrium_m0_xyz);
                    for shape in &stt_shapes {
                        let mut m10 = [0.0_f64; 3];
                        for (b, &sb) in shape.iter().enumerate() {
                            let n_idx = facet.fl_nodes[b] as usize;
                            for axis in 0..3 {
                                m10[axis] += sb * eq.m0_xyz[3 * n_idx + axis];
                            }
                        }
                        let m1_x_m2 = cross3(m10, m20);
                        for (a, &sa) in shape.iter().enumerate() {
                            let node = facet.fl_nodes[a] as usize;
                            for axis in 0..3 {
                                f_stt0_xyz[3 * node + axis] +=
                                    w_p * sa * (-tau_fl * m20[axis] - tau_dl * m1_x_m2[axis]);
                            }
                        }
                    }
                }
                for n in 0..fix.n_mag {
                    let w_ms = ms_node_weight[n];
                    if !(w_ms > 0.0) {
                        continue;
                    }
                    let inv = 1.0 / (MU0 * w_ms);
                    let h_stt0 = [
                        f_stt0_xyz[3 * n] * inv,
                        f_stt0_xyz[3 * n + 1] * inv,
                        f_stt0_xyz[3 * n + 2] * inv,
                    ];
                    let m0 = [eq.m0_xyz[3 * n], eq.m0_xyz[3 * n + 1], eq.m0_xyz[3 * n + 2]];
                    let h_par = dot3(m0, h_stt0);
                    for axis in 0..3 {
                        h_eff0_effective[3 * n + axis] -= h_stt0[axis] - h_par * m0[axis];
                    }
                }
            }
        }

        let dg0 = ffi::mtj_eigen::FullmagFemModalDg0MaterialFieldV1 {
            prefix: ffi::FullmagAbiPrefixV1::new(
                std::mem::size_of::<ffi::mtj_eigen::FullmagFemModalDg0MaterialFieldV1>(),
                0,
            ),
            element_count: fix.modal_mesh.cells.types.len() as u64,
            ms_per_element_a_per_m: fix.ms_per_elem.as_ptr(),
            a_ex_per_element_j_per_m: fix.a_ex_per_elem.as_ptr(),
        };

        let ext_schema = make_cstr(ffi::mtj_eigen::FULLMAG_FEM_MODAL_MTJ_EXTENSION_V1_SCHEMA);
        let ext_digest = make_cstr(acc_sha);
        let mtj_ext = ffi::mtj_eigen::FullmagFemModalMtjExtensionV1 {
            prefix: ffi::FullmagAbiPrefixV1::new(
                std::mem::size_of::<ffi::mtj_eigen::FullmagFemModalMtjExtensionV1>(),
                0,
            ),
            mtj_flags,
            reserved0: 0,
            schema_version: ext_schema.as_ptr(),
            mtj_extension_digest: ext_digest.as_ptr(),
            dg0_materials: &dg0,
            volume_only_h_eff0_xyz: eq.h_vol0_xyz.as_ptr(),
            volume_only_h_eff0_xyz_count: eq.h_vol0_xyz.len() as u64,
            rkky_facet_pairs: rkky_ffi.as_ptr(),
            rkky_facet_pair_count: rkky_ffi.len() as u64,
            exchange_bias_facets: eb_ffi.as_ptr(),
            exchange_bias_facet_count: eb_ffi.len() as u64,
            ipma_vcma_facets: if ipma_ffi.is_empty() {
                std::ptr::null()
            } else {
                ipma_ffi.as_ptr()
            },
            ipma_vcma_facet_count: ipma_ffi.len() as u64,
            stt_facet_pairs: if stt_ffi.is_empty() {
                std::ptr::null()
            } else {
                stt_ffi.as_ptr()
            },
            stt_facet_pair_count: stt_ffi.len() as u64,
        };

        let h_ext0_zero = vec![0.0_f64; 3 * fix.n_nodes];
        let lin_desc = ffi::FullmagFemModalLinearizationDescriptor {
            abi_version: ffi::FULLMAG_FEM_MODAL_LINEARIZATION_DESCRIPTOR_V1_ABI_VERSION,
            reserved0: 0,
            struct_size: std::mem::size_of::<ffi::FullmagFemModalLinearizationDescriptor>() as u64,
            schema_version: c"modal_linearization_descriptor.v1".as_ptr(),
            node_count: fix.n_nodes as u64,
            tangent_dof_count: (2 * fix.n_nodes) as u64,
            coordinate_unit: c"m".as_ptr(),
            magnetisation_unit: c"A/m".as_ptr(),
            time_unit: c"s".as_ptr(),
            frequency_unit: c"Hz".as_ptr(),
            angular_frequency_unit: c"rad/s".as_ptr(),
            linearization_state_digest: lin_digest.as_ptr(),
            equilibrium_digest: eq_digest.as_ptr(),
            exchange_term_digest: eq_digest.as_ptr(),
            field_term_digest: eq_digest.as_ptr(),
            anisotropy_term_digest: std::ptr::null(),
            dmi_term_digest: std::ptr::null(),
            demag_term_digest: eq_digest.as_ptr(),
            operator_input_digest: eq_digest.as_ptr(),
            demag_provider_signature: eq_digest.as_ptr(),
            term_presence_mask: term_mask,
            reserved_contract_flags: 0,
            tangent_frame_xyz: tangent_frames.as_ptr(),
            tangent_frame_xyz_count: tangent_frames.len() as u64,
            equilibrium_m0_xyz: eq.m0_xyz.as_ptr(),
            equilibrium_m0_xyz_count: eq.m0_xyz.len() as u64,
            effective_field_h_eff0_xyz: h_eff0_effective.as_ptr(),
            effective_field_h_eff0_xyz_count: h_eff0_effective.len() as u64,
            external_field_h_ext0_xyz: h_ext0_zero.as_ptr(),
            external_field_h_ext0_xyz_count: h_ext0_zero.len() as u64,
            alpha_per_node: fix.alpha_per_node.as_ptr(),
            alpha_per_node_count: fix.alpha_per_node.len() as u64,
            uniaxial_axis_xyz: std::ptr::null(),
            uniaxial_axis_xyz_count: 0,
            uniaxial_anisotropy_field_a_per_m: std::ptr::null(),
            uniaxial_anisotropy_field_count: 0,
            saturation_magnetisation_a_per_m: std::ptr::null(),
            saturation_magnetisation_count: 0,
            uniform_saturation_magnetisation_a_per_m: MS_FL,
            exchange_edges: std::ptr::null(),
            exchange_edge_count: 0,
            dmi_elements: std::ptr::null(),
            dmi_element_count: 0,
            dmi_lumped_mass: std::ptr::null(),
            dmi_lumped_mass_count: 0,
            dmi_ms_field: std::ptr::null(),
            dmi_ms_field_count: 0,
            dmi_uniform_ms: 0.0,
        };

        let ex_mat = ffi::FullmagFemModalExchangeMaterialView {
            abi_version: ffi::FULLMAG_FEM_MODAL_EXCHANGE_MATERIAL_VIEW_V1_ABI_VERSION,
            reserved0: 0,
            struct_size: std::mem::size_of::<ffi::FullmagFemModalExchangeMaterialView>() as u64,
            schema_version: c"modal_exchange_material_view.v1".as_ptr(),
            material_kind: ffi::FULLMAG_FEM_MODAL_EXCHANGE_MATERIAL_KIND_AEX,
            reserved1: 0,
            exchange_stiffness_j_per_m: AEX_FL,
        };

        let acc_cert_sha = make_cstr(acc_sha);
        let eq_id = make_cstr("equilibrium_artifact.v7:b3-mtj");
        let producer = make_cstr("test:mtj_m2_1_b3_fem_eigen");
        let demag_model = make_cstr("poisson_robin");
        let bias_id = make_cstr("bias:0");

        let shared_payload = ffi::FullmagFemModalSharedDomainPayload {
            abi_version: ffi::FULLMAG_FEM_FREQUENCY_DOMAIN_ABI_VERSION,
            struct_size: std::mem::size_of::<ffi::FullmagFemModalSharedDomainPayload>() as u32,
            mesh: &mesh_desc,
            equilibrium_m0_xyz: eq.m0_xyz.as_ptr(),
            equilibrium_m0_xyz_count: eq.m0_xyz.len() as u64,
            saturation_magnetisation_a_per_m: std::ptr::null(),
            saturation_magnetisation_count: 0,
            uniform_saturation_magnetisation_a_per_m: MS_FL,
            gamma0_m_per_a_s: GAMMA_LLG,
            magnetic_a_qq_csr: ffi::FullmagFemCsrMatrixView {
                row_count: 0,
                column_count: 0,
                row_offsets: std::ptr::null(),
                row_offsets_len: 0,
                column_indices: std::ptr::null(),
                column_indices_len: 0,
                values: std::ptr::null(),
                values_len: 0,
            },
            scalar_reduced_node: binding.scalar_reduced_node.as_ptr(),
            scalar_reduced_node_count: fix.n_nodes as u64,
            magnetic_reduced_node: binding.magnetic_reduced_node.as_ptr(),
            magnetic_reduced_node_count: fix.n_mag as u64,
            magnetic_pair_count: 0,
            airbox_pair_count: 0,
            boundary_kind: boundary_kind.as_ptr(),
            robin_beta: fix.robin_beta,
            boundary_marker: 2,
            equilibrium_digest: eq_digest.as_ptr(),
            mesh_certificate_digest: cert_digest.as_ptr(),
            mesh_certificate_schema: cert_schema.as_ptr(),
            linearization_state_digest: lin_digest.as_ptr(),
            linearization_m0_xyz: eq.m0_xyz.as_ptr(),
            linearization_m0_xyz_count: eq.m0_xyz.len() as u64,
            linearization_h_eff0_xyz: h_eff0_effective.as_ptr(),
            linearization_h_eff0_xyz_count: h_eff0_effective.len() as u64,
            linearization_h_demag0_xyz: eq.h_demag0_xyz.as_ptr(),
            linearization_h_demag0_xyz_count: eq.h_demag0_xyz.len() as u64,
            linearization_phi0: eq.phi0.as_ptr(),
            linearization_phi0_count: eq.phi0.len() as u64,
            equilibrium_id: eq_id.as_ptr(),
            mesh_snapshot_id: eq_digest.as_ptr(),
            material_snapshot_id: eq_digest.as_ptr(),
            physics_snapshot_id: eq_digest.as_ptr(),
            boundary_snapshot_id: eq_digest.as_ptr(),
            producer_run_id: producer.as_ptr(),
            equilibrium_content_sha256: eq_digest.as_ptr(),
            demag_model: demag_model.as_ptr(),
            m0_norm_tolerance: 1.0e-8,
            equilibrium_torque_relative_tolerance: 0.0,
            mesh_certificate_map_binding_digest: map_digest.as_ptr(),
            boundary_gauge_digest: eq_digest.as_ptr(),
            bias_field_sample_index: 0,
            bias_field_sample_id: bias_id.as_ptr(),
            bias_field_sample_signature: eq_digest.as_ptr(),
            magnetic_part_identity: mag_part_id.as_ptr(),
            airbox_part_identity: air_part_id.as_ptr(),
            mesh_generation_identity: mesh_gen_id.as_ptr(),
            canonical_preimage: can_pre.as_ptr(),
            canonical_preimage_len: binding.canonical_preimage.len() as u64,
            canonical_preimage_sha256: can_sha.as_ptr(),
            magnetic_class_digest_sha256: mag_cls_sha.as_ptr(),
            scalar_class_digest_sha256: scl_cls_sha.as_ptr(),
            certificate_binding_status: ffi::FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_ACCEPTED,
            certificate_binding_reason: reason_none.as_ptr(),
            certificate_binding_v6: &cert_v6_req,
            linearization_descriptor: &lin_desc,
            exchange_material_view: &ex_mat,
            acceptance_criterion: c"torque".as_ptr(),
            acceptance_metric_kind: c"max_torque_apm".as_ptr(),
            acceptance_unit: c"A/m".as_ptr(),
            acceptance_metric_value: eq.max_torque_apm,
            acceptance_threshold: (eq.max_torque_apm * 1.1).max(2.0),
            acceptance_certificate_sha256: acc_cert_sha.as_ptr(),
            interactions_extension: std::ptr::null(),
        };

        let solve_req = ffi::mtj_eigen::FullmagFemModalMtjSolveRequestV1 {
            prefix: ffi::FullmagAbiPrefixV1::new(
                std::mem::size_of::<ffi::mtj_eigen::FullmagFemModalMtjSolveRequestV1>(),
                0,
            ),
            shared_domain_payload: &shared_payload,
            mtj_extension: &mtj_ext,
            target_kind: target_kind.as_ptr(),
            target_frequency_hz: target_hz,
            frequency_min_hz: f_min_hz,
            frequency_max_hz: f_max_hz,
            residual_tolerance: 1.0e-9,
            requested_mode_count: 1,
            max_outer_iterations: 128,
            max_linear_iterations: 256,
            execution_target: exec_target,
            include_gilbert_damping: i32::from(include_gilbert),
            export_eigenvectors: 1,
            alpha_uniform: ALPHA_FL,
            gamma0_m_per_a_s: GAMMA_LLG,
            mu0_t_m_a: MU0,
        };

        struct ResultGuard(Box<ffi::mtj_eigen::FullmagFemModalMtjSolveResultV1>);
        impl Drop for ResultGuard {
            fn drop(&mut self) {
                unsafe {
                    ffi::mtj_eigen::fullmag_fem_modal_mtj_result_v1_destroy(&mut *self.0);
                }
            }
        }
        let mut res = ResultGuard(Box::default());
        let rc = unsafe {
            ffi::mtj_eigen::fullmag_fem_modal_mtj_shared_domain_solve_v1(&solve_req, &mut *res.0)
        };
        if rc != ffi::FULLMAG_FEM_OK || res.0.status != ffi::FULLMAG_FEM_OK {
            return Err(format!(
                "solve failed (rc={rc}, status={}): err='{}' stop='{}' diag='{}'",
                res.0.status,
                cstr_buf(&res.0.error_message),
                cstr_buf(&res.0.stop_reason),
                cstr_buf(&res.0.diagnostics_json)
            ));
        }

        let n_modes = res.0.accepted_mode_count as usize;
        assert!(n_modes >= 1, "expected at least one accepted eigenmode");
        let (f_hz, lam_re, lam_im, decay_rate, q_vec, mode_rel_res) = unsafe {
            let fs = std::slice::from_raw_parts(res.0.frequency_hz, n_modes);
            let res_re = std::slice::from_raw_parts(res.0.eigenvalue_real_per_s, n_modes);
            let res_im = std::slice::from_raw_parts(res.0.eigenvalue_imag_rad_per_s, n_modes);
            let dec = std::slice::from_raw_parts(res.0.decay_rate_per_s, n_modes);
            let mut best_m = 0usize;
            for m in 1..n_modes {
                if (fs[m] - target_hz).abs() < (fs[best_m] - target_hz).abs() {
                    best_m = m;
                }
            }
            let mode_rel_res = if !res.0.mode_relative_residuals.is_null() {
                std::slice::from_raw_parts(res.0.mode_relative_residuals, n_modes)[best_m]
            } else {
                res.0.relative_residual
            };
            let q_dof = res.0.q_dof_count as usize;
            let raw_q = std::slice::from_raw_parts(res.0.mode_q_real_imag, res.0.mode_q_real_imag_len as usize);
            let base = best_m * 2 * q_dof;
            let mut q = Vec::with_capacity(q_dof);
            for k in 0..q_dof {
                q.push(Complex64::new(raw_q[base + 2 * k], raw_q[base + 2 * k + 1]));
            }
            (fs[best_m], res_re[best_m], res_im[best_m], dec[best_m], q, mode_rel_res)
        };

        let relative_residual = res.0.relative_residual;
        let magnetic_block_backward_error = res.0.magnetic_block_backward_error;
        let poisson_block_backward_error = res.0.poisson_block_backward_error;
        let slepc_reported_backward_error = res.0.slepc_reported_backward_error;
        let is_gpu_target =
            exec_target == ffi::mtj_eigen::FULLMAG_FEM_MODAL_MTJ_EXECUTION_GPU;
        let slepc_be_ok = if is_gpu_target {
            slepc_reported_backward_error.is_nan()
                || (slepc_reported_backward_error.is_finite()
                    && slepc_reported_backward_error >= 0.0)
        } else {
            slepc_reported_backward_error.is_finite() && slepc_reported_backward_error >= 0.0
        };
        assert!(
            relative_residual.is_finite()
                && (0.0..=1.0e-6).contains(&relative_residual)
                && mode_rel_res.is_finite()
                && (0.0..=1.0e-6).contains(&mode_rel_res)
                && magnetic_block_backward_error.is_finite()
                && magnetic_block_backward_error >= 0.0
                && poisson_block_backward_error.is_finite()
                && poisson_block_backward_error >= 0.0
                && slepc_be_ok,
            "honest SLEPc residual/backward-error check failed: rel_res={relative_residual:.3e} mode_rel_res={mode_rel_res:.3e} mag_be={magnetic_block_backward_error:.3e} poi_be={poisson_block_backward_error:.3e} slepc_be={slepc_reported_backward_error:.3e} gpu={is_gpu_target}"
        );

        Ok(MtjEigenSolveOut {
            freq_hz: f_hz,
            lambda_per_s: Complex64::new(lam_re, lam_im),
            decay_rate_per_s: decay_rate,
            q_vec,
            relative_residual,
            mode_relative_residual: mode_rel_res,
            magnetic_block_backward_error,
            poisson_block_backward_error,
            slepc_reported_backward_error,
            used_cudss_mtype_general: res.0.used_cudss_mtype_general != 0,
            used_cudss_mtype_hermitian: res.0.used_cudss_mtype_hermitian != 0,
            is_non_hermitian: res.0.is_non_hermitian != 0,
            cpu_fallback_used: res.0.cpu_fallback_used != 0,
            solver_adapter: cstr_buf(&res.0.solver_adapter),
            diagnostics_json: cstr_buf(&res.0.diagnostics_json),
        })
    }

    fn verify_planned_fem_b3_stage_execution(fix: &CoaxialB3MeshFixture, device: &str) {
        let mut ir = build_b3_problem_ir(Some(fix), fix.tapered, true, 0.0, false);
        ir.study = StudyIR::TimeEvolution {
            dynamics: DynamicsIR::Llg {
                gyromagnetic_ratio: GAMMA_LLG,
                integrator: "rk4".to_string(),
                fixed_timestep: Some(1.0e-14),
                adaptive_timestep: None,
                field_refresh: None,
                mechanics: None,
            },
            sampling: SamplingIR {
                table_autosave: None,
                stage_autosave: None,
                outputs: vec![OutputIR::Scalar {
                    name: "E_total".to_string(),
                    every_seconds: 1.0e-12,
                }],
            },
            mechanics: None,
        };
        ir.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(),
            serde_json::json!({ "device": device }),
        );
        let dir = TempDirGuard::new(&format!("planned-fem-{device}"));
        let res = run_problem(&ir, 2.0e-12, dir.path())
            .expect("planned FEM B3 TimeEvolution stage must succeed");
        assert_eq!(res.status, RunStatus::Completed);
    }

    fn verify_planned_fem_b3_public_relax_to_eigenmodes(
        fix: &CoaxialB3MeshFixture,
        device: &str,
        reference_freq_hz: f64,
    ) -> f64 {
        let label = if fix.tapered {
            "tapered Cone"
        } else {
            "straight cylinder"
        };
        let tag = if fix.tapered { "cone" } else { "cyl" };
        let mut ir_relax = build_b3_problem_ir(Some(fix), fix.tapered, true, 0.0, false);
        ir_relax.study = StudyIR::Relaxation {
            algorithm: RelaxationAlgorithmIR::ProjectedGradientBb,
            dynamics: None,
            stop: RelaxStopIR {
                torque_tolerance_apm: Some(0.1),
                energy_tolerance_j: None,
                max_steps: Some(6000),
                max_relaxation_time_s: None,
            },
            sampling: SamplingIR {
                outputs: Vec::new(),
                table_autosave: None,
                stage_autosave: None,
            },
            mechanics: None,
        };
        ir_relax.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(),
            serde_json::json!({ "device": device }),
        );
        let relax_plan = plan(&ir_relax).expect("plan FEM B3 Relaxation must succeed");
        let source_fem_plan = match &relax_plan.backend_plan {
            BackendPlanIR::Fem(fem) => fem,
            other => panic!("expected FEM relaxation plan, got {other:?}"),
        };
        let relax_dir = TempDirGuard::new(&format!("planned-fem-relax-{tag}-{device}"));
        let relax_res = run_planned_problem(&ir_relax, &relax_plan, 1.0e-12, relax_dir.path())
            .expect("planned FEM B3 Relaxation stage must succeed");
        assert_eq!(relax_res.status, RunStatus::Completed);
        let completion = relax_res
            .completion
            .as_ref()
            .expect("planned FEM B3 Relaxation must return StageCompletionIR");
        assert!(
            completion.converged,
            "{label} ({device}) planned FEM B3 Relaxation did not converge: reason={:?}, metric={:?} (threshold={:?})",
            completion.reason,
            completion.metric_value,
            completion.threshold
        );
        let mut flat_m = Vec::with_capacity(relax_res.final_magnetization.len() * 3);
        for v in &relax_res.final_magnetization {
            flat_m.extend_from_slice(v);
        }
        assert_fem_fl_interior_vortex(fix, &flat_m, &format!("public_relax_{device}"));

        let accepted_path = CertifiedFemEquilibriumFields::accepted_artifact_path_for_plan(
            &source_fem_plan.material,
            source_fem_plan.mtj_interfaces.as_ref(),
        );
        let (certified_path, certificate_path) =
            CertifiedFemEquilibriumFields::artifact_paths_for_plan(
                &source_fem_plan.material,
                source_fem_plan.mtj_interfaces.as_ref(),
            );
        assert!(
            accepted_path.ends_with(".v3.json")
                && certified_path.ends_with(".v3.json")
                && certificate_path.ends_with(".v3.json"),
            "MTJ B3 relaxation must select R4 .v3 sidecars: accepted={accepted_path}, certified={certified_path}, cert={certificate_path}"
        );

        let read_artifact = |root: &Path, rel_path: &str| -> Vec<u8> {
            fs::read(root.join(rel_path)).unwrap_or_else(|err| {
                panic!("missing B3 planned artifact {rel_path}: {err}")
            })
        };
        let accepted_fields_json = read_artifact(relax_dir.path(), accepted_path);
        let certified_fields_json = read_artifact(relax_dir.path(), certified_path);
        let recomputed_certificate_json = read_artifact(relax_dir.path(), certificate_path);
        let producer_provenance_json = read_artifact(
            relax_dir.path(),
            FEM_RELAXATION_PRODUCER_PROVENANCE_RELATIVE_PATH,
        );

        let accepted_fields: CertifiedFemEquilibriumFields =
            serde_json::from_slice(&accepted_fields_json).expect("decode accepted v3 fields");
        let certified_fields: CertifiedFemEquilibriumFields =
            serde_json::from_slice(&certified_fields_json).expect("decode certified v3 fields");
        let recomputed_certificate: RecomputedFemLinearizationCertificateV1 =
            serde_json::from_slice(&recomputed_certificate_json).expect("decode v3 certificate");
        let producer_provenance: FemRelaxationProducerProvenance =
            serde_json::from_slice(&producer_provenance_json)
                .expect("decode producer_provenance.v1.json");

        assert_eq!(
            accepted_fields.schema_version,
            "CertifiedFemEquilibriumFields.v3"
        );
        assert_eq!(
            certified_fields.schema_version,
            "CertifiedFemEquilibriumFields.v3"
        );
        assert_eq!(
            recomputed_certificate.schema_version,
            "RecomputedFemLinearizationCertificate.v3"
        );
        let h_mtj = certified_fields
            .h_mtj_a_per_m
            .as_ref()
            .expect("MTJ B3 certified equilibrium fields must include h_mtj_a_per_m");
        assert_eq!(h_mtj.len(), fix.n_nodes);
        let h_mtj_max = h_mtj
            .iter()
            .map(|v| (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt())
            .fold(0.0_f64, f64::max);
        assert!(
            h_mtj_max > 1.0e2,
            "{label} ({device}) h_mtj_a_per_m max amplitude {h_mtj_max:.3e} must be non-zero"
        );

        if device == "gpu" {
            let relax_meta: serde_json::Value =
                serde_json::from_slice(&read_artifact(relax_dir.path(), "metadata.json"))
                    .expect("decode relax metadata.json");
            let rel_prov = &relax_meta["execution_provenance"];
            assert_eq!(rel_prov["execution_engine"], "fem_native_gpu");
            assert_eq!(
                rel_prov["execution_resolution"]["resolved_execution"]["backend"],
                "fem"
            );
            assert_eq!(
                rel_prov["execution_resolution"]["resolved_execution"]["device"],
                "gpu"
            );
            assert_eq!(rel_prov["execution_resolution"]["fallback_occurred"], false);
            assert!(rel_prov.get("resolved_fallback").is_none_or(|v| v.is_null()));
        }

        let source_mesh = FemMeshPayload::from(source_fem_plan);
        let exact_artifacts = AcceptedFemRelaxExactArtifacts {
            accepted_fields_json,
            certified_fields_json,
            recomputed_certificate_json,
        };
        let source_run_id = producer_provenance.source_run_id.clone();
        let source_stage_id = producer_provenance.source_stage_id.clone();
        let source_stage_kind = producer_provenance.source_stage_kind.clone();
        let handoff = AcceptedFemRelaxStageHandoff::from_completed_relax_verified_with_exact_artifacts_and_provenance(
            &source_run_id,
            &source_stage_id,
            &source_stage_kind,
            true,
            source_fem_plan,
            &source_mesh,
            completion,
            relax_res.final_magnetization.clone(),
            accepted_fields,
            certified_fields,
            recomputed_certificate,
            exact_artifacts,
            producer_provenance,
            producer_provenance_json,
        )
        .expect("verified MTJ B3 relax->eigen handoff must construct cleanly");

        if device == "gpu" && std::env::var_os("FULLMAG_RUNTIME_PROVENANCE").is_some() {
            let fullmag_bin = std::env::var_os("FULLMAG_PACKAGED_BIN")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("/opt/fullmag/package/bin/fullmag-bin"));
            assert!(
                fullmag_bin.exists(),
                "packaged CLI binary {} must exist when FULLMAG_RUNTIME_PROVENANCE is active",
                fullmag_bin.display()
            );

            let cli_dir = TempDirGuard::new(&format!("planned-fem-eigen-cli-{tag}-gpu"));
            let mesh_json_path = cli_dir.path().join("mesh.json");
            let cert_json_path = cli_dir.path().join("cert.json");
            let report_json_path = cli_dir.path().join("build_report.json");
            let artifact_path = cli_dir.path().join("b3_mesh.fullmag-mesh");
            let save_script_path = cli_dir.path().join("save_b3_mesh.py");
            let run_script_path = cli_dir.path().join("run_b3_gpu.py");
            let out_zarr = cli_dir.path().join("out.zarr");
            let ws_dir = cli_dir.path().join("ws");
            fs::create_dir_all(&ws_dir).expect("create B3 GPU CLI workspace directory");

            fs::write(
                &mesh_json_path,
                serde_json::to_vec(&fix.mesh).expect("serialize fix.mesh for B3 CLI"),
            )
            .expect("write B3 mesh.json");
            fs::write(
                &cert_json_path,
                serde_json::to_vec(&fix.cert).expect("serialize fix.cert for B3 CLI"),
            )
            .expect("write B3 cert.json");
            let build_report = ir_relax
                .geometry_assets
                .as_ref()
                .expect("ir_relax geometry_assets missing")
                .fem_domain_mesh_asset
                .as_ref()
                .expect("ir_relax fem_domain_mesh_asset missing")
                .build_report
                .as_ref()
                .expect("ir_relax fem_domain_mesh_asset.build_report missing");
            fs::write(
                &report_json_path,
                serde_json::to_vec(build_report).expect("serialize B3 build_report"),
            )
            .expect("write B3 build_report.json");

            let save_script = r#"import dataclasses
import json
import sys

from fullmag.meshing._gmsh_types import MixedLayerTopologyCertificateV3
from fullmag.meshing.persistence import mesh_data_from_ir, save_mesh_artifact
from fullmag.model.problem import _mesh_boundary_semantic_map

mesh_json_path, cert_json_path, report_json_path, artifact_path = sys.argv[1:5]
with open(mesh_json_path, encoding="utf-8") as fh:
    mesh_ir = json.load(fh)
with open(cert_json_path, encoding="utf-8") as fh:
    cert_dict = json.load(fh)
with open(report_json_path, encoding="utf-8") as fh:
    build_report = json.load(fh)

mesh = mesh_data_from_ir(mesh_ir)
cert = MixedLayerTopologyCertificateV3.from_dict(cert_dict)
mesh = dataclasses.replace(mesh, mixed_layer_topology_certificate=cert)
boundary_map = _mesh_boundary_semantic_map(mesh)
assert set(boundary_map.values()) == {2, 10, 101, 102, 103, 104, 105}, boundary_map

save_mesh_artifact(
    artifact_path,
    mesh=mesh,
    mesh_name="study_domain",
    authoring_document={},
    region_markers=[
        {"geometry_name": "pl", "marker": 1},
        {"geometry_name": "rl", "marker": 2},
        {"geometry_name": "fl", "marker": 3},
    ],
    boundary_map=boundary_map,
    build_report=build_report,
)
"#;
            fs::write(&save_script_path, save_script).expect("write save_b3_mesh.py");

            let save_out = std::process::Command::new("python3")
                .arg(&save_script_path)
                .arg(&mesh_json_path)
                .arg(&cert_json_path)
                .arg(&report_json_path)
                .arg(&artifact_path)
                .output()
                .expect("invoke python3 save_b3_mesh.py");
            assert!(
                save_out.status.success(),
                "save_b3_mesh.py failed ({}):\nstdout:\n{}\nstderr:\n{}",
                save_out.status,
                String::from_utf8_lossy(&save_out.stdout),
                String::from_utf8_lossy(&save_out.stderr)
            );
            assert!(
                artifact_path.exists(),
                "b3_mesh.fullmag-mesh must be created at {}",
                artifact_path.display()
            );

            let air_min = fix.cert.airbox_bounds_min_m;
            let air_max = fix.cert.airbox_bounds_max_m;
            let air_size = [
                air_max[0] - air_min[0],
                air_max[1] - air_min[1],
                air_max[2] - air_min[2],
            ];
            let air_center = [
                0.5 * (air_min[0] + air_max[0]),
                0.5 * (air_min[1] + air_max[1]),
                0.5 * (air_min[2] + air_max[2]),
            ];
            let r_at_z = |z: f64| -> f64 {
                if !fix.tapered {
                    R_BASE_M
                } else {
                    let s = (z / TOTAL_PILLAR_H_M).clamp(0.0, 1.0);
                    R_BASE_M + (R_TOP_CONE_M - R_BASE_M) * s
                }
            };
            let z_pl0 = 0.0;
            let z_pl1 = T_PL_M;
            let z_rl0 = z_pl1 + T_RU_M;
            let z_rl1 = z_rl0 + T_RL_M;
            let z_fl0 = z_rl1 + T_MGO_M;
            let z_fl1 = z_fl0 + T_FL_M;
            let make_py_shape = |name: &str, z0: f64, z1: f64| -> String {
                let h = z1 - z0;
                let zc = 0.5 * (z0 + z1);
                if fix.tapered {
                    format!(
                        "fm.shapes.cone(radius_bottom={:.17e}, radius_top={:.17e}, height={:.17e}, axis=(0.0, 0.0, 1.0), center=(0.0, 0.0, {:.17e}), name=\"{name}\")",
                        r_at_z(z0),
                        r_at_z(z1),
                        h,
                        zc,
                    )
                } else {
                    format!(
                        "fm.shapes.cylinder(radius={:.17e}, height={:.17e}, center=(0.0, 0.0, {:.17e}), name=\"{name}\")",
                        R_BASE_M, h, zc,
                    )
                }
            };
            let study_name = if fix.tapered {
                "mtj_b3_cone_fem"
            } else {
                "mtj_b3_cylinder_fem"
            };
            let pl_shape = make_py_shape("pl", z_pl0, z_pl1);
            let rl_shape = make_py_shape("rl", z_rl0, z_rl1);
            let fl_shape = make_py_shape("fl", z_fl0, z_fl1);
            let artifact_lit = serde_json::to_string(
                artifact_path
                    .to_str()
                    .expect("UTF-8 B3 mesh artifact path"),
            )
            .expect("serialize artifact path");

            let run_script = format!(
                r#"import fullmag as fm

st = fm.study("{study_name}")
st.engine("fem")
st.device("gpu", precision="double")
st.mode("strict")
st.solver(gamma={GAMMA_LLG:.17e}, integrator="rk4", fix_dt=1.0e-14)
st.objects.mesh.defaults(hmax=6.0e-9)
st.universe(
    mode="manual",
    size=({:.17e}, {:.17e}, {:.17e}),
    center=({:.17e}, {:.17e}, {:.17e}),
)
st.universe.mesh(hmax=60.0e-9)

pl = st.geometry({pl_shape}, name="pl", object_id="pl", geometry_name="pl")
pl.Ms = {MS_PL:.17e}
pl.Aex = {AEX_PL:.17e}
pl.alpha = {ALPHA_PL:.17e}
pl.m = fm.init.UniformMagnetization((0.0, 1.0, 0.0))

rl = st.geometry({rl_shape}, name="rl", object_id="rl", geometry_name="rl")
rl.Ms = {MS_RL:.17e}
rl.Aex = {AEX_RL:.17e}
rl.alpha = {ALPHA_RL:.17e}
rl.m = fm.init.UniformMagnetization((0.0, -1.0, 0.0))

fl = st.geometry({fl_shape}, name="fl", object_id="fl", geometry_name="fl")
fl.Ms = {MS_FL:.17e}
fl.Aex = {AEX_FL:.17e}
fl.alpha = {ALPHA_FL:.17e}
fl.m = fm.texture.vortex(circulation=1, core_polarity=1, core_radius={VORTEX_CORE_R_M:.17e}, plane="xy")

st.exchange()
st.demag(realization="poisson_robin")
st.couplings.interlayer_exchange(
    pl,
    rl,
    J1={RKKY_J1:.17e},
    J2=0.0,
    surface_selector="auto_facing",
    coupling_id="saf_ru_rkky",
)
st.add(
    fm.ExchangeBiasInterface(
        target=pl,
        surface_selector=fm.SurfaceSelector.axial_cap("pl", "bottom"),
        J_eb={EB_J:.17e},
        direction=(0.0, 1.0, 0.0),
        af_model="static_unidirectional",
    )
)
st.domain_mesh({artifact_lit}, region_markers={{"pl": 1, "rl": 2, "fl": 3}})
st.save("spectrum")
st.stages.add_minimize(method="bb", max_steps=6000, tolA=0.1)
st.stages.add_eigenmodes(
    count=1,
    operator="full_2x2",
    include_demag=True,
    equilibrium_source="relax",
    normalization="unit_l2",
    damping_policy="ignore",
    k_vector=(0.0, 0.0, 0.0),
    bc="free",
    magnetostatic_bc="open_airbox_k0",
    target="nearest",
    target_frequency={reference_freq_hz:.17e},
)
"#,
                air_size[0],
                air_size[1],
                air_size[2],
                air_center[0],
                air_center[1],
                air_center[2],
            );
            fs::write(&run_script_path, run_script).expect("write run_b3_gpu.py");

            let mut cli_cmd = std::process::Command::new(&fullmag_bin);
            cli_cmd
                .arg(&run_script_path)
                .arg("--headless")
                .arg("--output-dir")
                .arg(&out_zarr)
                .arg("--workspace-root")
                .arg(&ws_dir)
                .env_remove("FULLMAG_API_PORT")
                .env_remove("FULLMAG_FEM_LIB_DIR")
                .env_remove("FULLMAG_FDM_LIB_DIR");
            if let Ok(ld_path) = std::env::var("LD_LIBRARY_PATH") {
                let filtered: Vec<&str> = ld_path
                    .split(':')
                    .filter(|entry| {
                        !entry.is_empty()
                            && !entry.starts_with("/build/tmp/fem-build")
                            && !entry.starts_with("/build/tmp/fdm-lib")
                    })
                    .collect();
                if filtered.is_empty() {
                    cli_cmd.env_remove("LD_LIBRARY_PATH");
                } else {
                    cli_cmd.env("LD_LIBRARY_PATH", filtered.join(":"));
                }
            }
            let cli_out = cli_cmd
                .output()
                .unwrap_or_else(|err| {
                    panic!(
                        "failed to launch packaged CLI {}: {err}",
                        fullmag_bin.display()
                    )
                });
            assert!(
                cli_out.status.success(),
                "packaged GPU CLI {} failed ({}):\nstdout:\n{}\nstderr:\n{}",
                fullmag_bin.display(),
                cli_out.status,
                String::from_utf8_lossy(&cli_out.stdout),
                String::from_utf8_lossy(&cli_out.stderr)
            );

            let gens_dir = out_zarr.join("artifacts/frequency_domain/generations");
            let mut gen_dirs: Vec<PathBuf> = fs::read_dir(&gens_dir)
                .unwrap_or_else(|err| panic!("missing {}: {err}", gens_dir.display()))
                .filter_map(|entry| entry.ok().map(|e| e.path()))
                .filter(|path| path.is_dir() && path.join("eigen/spectrum.v2.json").is_file())
                .collect();
            gen_dirs.sort();
            let gen_dir = gen_dirs.pop().unwrap_or_else(|| {
                panic!(
                    "expected generation dir containing eigen/spectrum.v2.json under {}",
                    gens_dir.display()
                )
            });

            let spectrum_bytes = fs::read(gen_dir.join("eigen/spectrum.v2.json"))
                .expect("read CLI eigen/spectrum.v2.json");
            let spectrum_v2: serde_json::Value =
                serde_json::from_slice(&spectrum_bytes).expect("decode CLI eigen/spectrum.v2.json");
            let freq_hz = spectrum_v2["samples"][0]["modes"][0]["frequency_hz"]
                .as_f64()
                .expect("CLI eigen/spectrum.v2.json samples[0].modes[0].frequency_hz must be present");
            let rel_diff = (freq_hz - reference_freq_hz).abs() / reference_freq_hz;
            eprintln!(
                "[B3 public Relax->Eigenmodes gpu-cli] {label}: f_pub={:.6} GHz vs ref={:.6} GHz (diff={:.4}%)",
                freq_hz * 1e-9,
                reference_freq_hz * 1e-9,
                rel_diff * 100.0
            );
            assert!(
                freq_hz.is_finite() && freq_hz > 0.0 && rel_diff <= 0.02,
                "{label} (gpu-cli) public Relax->Eigenmodes frequency {freq_hz:.6} Hz differs from reference {reference_freq_hz:.6} Hz by {:.3}% (> 2%)",
                rel_diff * 100.0
            );

            let meta_bytes =
                fs::read(gen_dir.join("metadata.json")).expect("read CLI generation metadata.json");
            let eigen_meta: serde_json::Value =
                serde_json::from_slice(&meta_bytes).expect("decode CLI generation metadata.json");
            let eigen_prov = &eigen_meta["execution_provenance"];
            assert_eq!(
                eigen_prov["execution_resolution"]["resolved_execution"]["backend"],
                "fem"
            );
            assert_eq!(
                eigen_prov["execution_resolution"]["resolved_execution"]["device"],
                "gpu"
            );
            assert_eq!(eigen_prov["execution_resolution"]["fallback_occurred"], false);
            assert!(eigen_prov.get("resolved_fallback").is_none_or(|v| v.is_null()));
            let engine = eigen_prov["execution_engine"]
                .as_str()
                .expect("CLI eigen GPU execution_engine string");
            assert_eq!(
                engine, "fem_eigen_native_gpu",
                "expected fem_eigen_native_gpu provenance, got {engine}"
            );

            let solver_diag_bytes = fs::read(gen_dir.join("eigen/diagnostics/solver.v1.json"))
                .expect("read CLI eigen/diagnostics/solver.v1.json");
            let solver_diag: serde_json::Value =
                serde_json::from_slice(&solver_diag_bytes).expect("decode CLI solver.v1.json");
            assert_eq!(
                solver_diag["execution_lane"], "production_gpu",
                "expected production_gpu solver diagnostics lane, got {solver_diag}"
            );
            return freq_hz;
        }

        let mut ir_eigen = build_b3_problem_ir(Some(fix), fix.tapered, true, 0.0, false);
        let sampled_equilibrium = InitialMagnetizationIR::SampledField {
            values: relax_res.final_magnetization.clone(),
        };
        for magnet in &mut ir_eigen.magnets {
            magnet.initial_magnetization = Some(sampled_equilibrium.clone());
        }
        ir_eigen.study = StudyIR::Eigenmodes {
            dynamics: DynamicsIR::Llg {
                gyromagnetic_ratio: GAMMA_LLG,
                integrator: "rk4".to_string(),
                fixed_timestep: Some(1.0e-14),
                adaptive_timestep: None,
                field_refresh: None,
                mechanics: None,
            },
            operator: EigenOperatorConfigIR {
                kind: EigenOperatorIR::Full2x2,
                include_demag: true,
            },
            count: 1,
            target: EigenTargetIR::Nearest {
                frequency_hz: reference_freq_hz,
            },
            equilibrium: EquilibriumSourceIR::RelaxedInitialState,
            k_sampling: Some(KSamplingIR::Single {
                k_vector: [0.0, 0.0, 0.0],
            }),
            bias_field_sweep: None,
            normalization: EigenNormalizationIR::UnitL2,
            damping_policy: EigenDampingPolicyIR::Ignore,
            spin_wave_bc: SpinWaveBoundaryConditionIR::default(),
            magnetostatic_bc: MagnetostaticBoundaryConditionIR::OpenAirboxK0,
            mode_tracking: None,
            sampling: SamplingIR {
                outputs: vec![OutputIR::EigenSpectrum {
                    quantity: "eigenfrequency".to_string(),
                    scope: None,
                    fourier_projection: None,
                }],
                table_autosave: None,
                stage_autosave: None,
            },
            include_mechanics: false,
            equilibrium_mechanics: None,
            mechanical_damping_policy: None,
        };
        ir_eigen.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(),
            serde_json::json!({ "device": device }),
        );
        let eigen_plan = plan(&ir_eigen).expect("plan FEM B3 Eigenmodes must succeed");
        let eigen_dir = TempDirGuard::new(&format!("planned-fem-eigen-{tag}-{device}"));
        let eigen_res = run_planned_problem_with_callback_and_fem_mesh_identity_and_relax_handoff(
            &ir_eigen,
            &eigen_plan,
            None,
            1.0e-12,
            eigen_dir.path(),
            u64::MAX,
            Some(&handoff),
            |_| StepAction::Continue,
        )
        .expect("planned FEM B3 Eigenmodes stage must succeed");
        assert_eq!(eigen_res.status, RunStatus::Completed);

        let eigen_capture = fullmag_runner::artifact_generation::capture(eigen_dir.path())
            .expect("capture FEM B3 Eigenmodes artifact generation")
            .expect("FEM B3 Eigenmodes must publish an immutable artifact generation");
        assert!(
            eigen_capture.is_immutable(),
            "FEM B3 Eigenmodes must publish an immutable v2 artifact generation"
        );
        let read_eigen_member = |rel_path: &str| -> Vec<u8> {
            eigen_capture
                .read_member(eigen_dir.path(), rel_path)
                .unwrap_or_else(|err| {
                    panic!("missing B3 immutable eigen artifact {rel_path}: {err}")
                })
        };

        let spectrum_v2: serde_json::Value =
            serde_json::from_slice(&read_eigen_member("eigen/spectrum.v2.json"))
                .expect("decode eigen/spectrum.v2.json");
        let freq_hz = spectrum_v2["samples"][0]["modes"][0]["frequency_hz"]
            .as_f64()
            .expect("eigen/spectrum.v2.json samples[0].modes[0].frequency_hz must be present");
        let rel_diff = (freq_hz - reference_freq_hz).abs() / reference_freq_hz;
        eprintln!(
            "[B3 public Relax->Eigenmodes {device}] {label}: f_pub={:.6} GHz vs ref={:.6} GHz (diff={:.4}%)",
            freq_hz * 1e-9,
            reference_freq_hz * 1e-9,
            rel_diff * 100.0
        );
        assert!(
            freq_hz.is_finite() && freq_hz > 0.0 && rel_diff <= 0.02,
            "{label} ({device}) public Relax->Eigenmodes frequency {freq_hz:.6} Hz differs from reference {reference_freq_hz:.6} Hz by {:.3}% (> 2%)",
            rel_diff * 100.0
        );

        let eigen_meta: serde_json::Value =
            serde_json::from_slice(&read_eigen_member("metadata.json"))
                .expect("decode eigen metadata.json");
        let eigen_prov = &eigen_meta["execution_provenance"];
        assert_eq!(
            eigen_prov["execution_resolution"]["resolved_execution"]["backend"],
            "fem"
        );
        assert_eq!(
            eigen_prov["execution_resolution"]["resolved_execution"]["device"],
            device
        );
        assert_eq!(eigen_prov["execution_resolution"]["fallback_occurred"], false);
        assert!(eigen_prov.get("resolved_fallback").is_none_or(|v| v.is_null()));
        if device == "gpu" {
            let engine = eigen_prov["execution_engine"]
                .as_str()
                .expect("eigen GPU execution_engine string");
            assert_eq!(
                engine, "fem_eigen_native_gpu",
                "expected fem_eigen_native_gpu provenance, got {engine}"
            );
            let solver_diag: serde_json::Value =
                serde_json::from_slice(&read_eigen_member("eigen/diagnostics/solver.v1.json"))
                    .expect("decode eigen/diagnostics/solver.v1.json");
            assert_eq!(
                solver_diag["execution_lane"], "production_gpu",
                "expected production_gpu solver diagnostics lane, got {solver_diag}"
            );
        }
        freq_hz
    }

    #[derive(serde::Serialize, serde::Deserialize)]
    struct B3ParityEqCase {
        tapered: bool,
        eq: B3EquilibriumState,
    }

    #[derive(serde::Serialize, serde::Deserialize)]
    struct B3ParityTdCase {
        tapered: bool,
        dt_sample_s: f64,
        f_gyro_hz: f64,
        q_gyro_re_im: Vec<[f64; 2]>,
        f_sw_hz: f64,
        q_sw_re_im: Vec<[f64; 2]>,
    }

    #[derive(serde::Serialize, serde::Deserialize)]
    struct B3ParityTdBundle {
        f_g_fdm: f64,
        cases: Vec<B3ParityTdCase>,
    }

    #[test]
    fn b3_straight_cylinder_and_tapered_cone_fem_full2x2_vs_2d_fft_and_fdm_parity() {
        match std::env::var("FULLMAG_B3_PARITY_SUBPROCESS_ROLE")
            .ok()
            .as_deref()
        {
            None => {
                let handoff_dir = TempDirGuard::new("b3-parity-handoff");
                let exe = std::env::current_exe().expect("current test executable");
                for role in ["cpu_eq", "gpu_td", "cpu_modal"] {
                    let out = std::process::Command::new(&exe)
                        .args([
                            "--exact",
                            "native_b3_fem_eigen_tests::b3_straight_cylinder_and_tapered_cone_fem_full2x2_vs_2d_fft_and_fdm_parity",
                            "--nocapture",
                        ])
                        .env("FULLMAG_B3_PARITY_SUBPROCESS_ROLE", role)
                        .env("FULLMAG_B3_PARITY_HANDOFF_DIR", handoff_dir.path())
                        .output()
                        .unwrap_or_else(|e| panic!("spawn B3 parity {role} subprocess failed: {e}"));
                    let stdout = String::from_utf8_lossy(&out.stdout);
                    let stderr = String::from_utf8_lossy(&out.stderr);
                    if !stdout.is_empty() {
                        print!("{stdout}");
                    }
                    if !stderr.is_empty() {
                        eprint!("{stderr}");
                    }
                    assert!(
                        out.status.success(),
                        "isolated B3 parity {role} subprocess failed ({})",
                        out.status
                    );
                }
            }
            Some("cpu_eq") => {
                let handoff_dir = PathBuf::from(
                    std::env::var("FULLMAG_B3_PARITY_HANDOFF_DIR")
                        .expect("FULLMAG_B3_PARITY_HANDOFF_DIR required in cpu_eq role"),
                );
                let mut eq_cases = Vec::with_capacity(2);
                for tapered in [false, true] {
                    let fix = build_coaxial_b3_shared_domain_mesh(tapered);
                    if !tapered {
                        verify_planned_fem_b3_stage_execution(&fix, "cpu");
                    }
                    let eq = compute_relaxed_b3_equilibrium(&fix);
                    eq_cases.push(B3ParityEqCase { tapered, eq });
                }
                let json = serde_json::to_vec(&eq_cases).expect("serialize B3 eq handoff");
                fs::write(handoff_dir.join("eq_handoff.json"), json)
                    .expect("write B3 eq_handoff.json");
            }
            Some("gpu_td") => {
                let handoff_dir = PathBuf::from(
                    std::env::var("FULLMAG_B3_PARITY_HANDOFF_DIR")
                        .expect("FULLMAG_B3_PARITY_HANDOFF_DIR required in gpu_td role"),
                );
                let eq_bytes = fs::read(handoff_dir.join("eq_handoff.json"))
                    .expect("read B3 eq_handoff.json");
                let eq_cases: Vec<B3ParityEqCase> =
                    serde_json::from_slice(&eq_bytes).expect("decode B3 eq_handoff.json");

                let required = std::env::var("FULLMAG_REQUIRE_CUDA_TESTS")
                    .ok()
                    .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
                #[cfg(feature = "fem-gpu")]
                let fem_gpu_avail = fullmag_runner::is_native_fem_gpu_available();
                #[cfg(not(feature = "fem-gpu"))]
                let fem_gpu_avail = false;
                if required {
                    assert!(
                        fem_gpu_avail,
                        "FULLMAG_REQUIRE_CUDA_TESTS=1 but native FEM GPU runtime is unavailable"
                    );
                }
                let use_gpu = fem_gpu_avail;

                let f_g_fdm = measure_fdm_b3_gyrotropic_hz();
                eprintln!("[B3] FDM reference f_G = {:.4} GHz", f_g_fdm * 1e-9);

                let mut td_cases = Vec::with_capacity(eq_cases.len());
                for case in eq_cases {
                    let label = if case.tapered {
                        "tapered Cone"
                    } else {
                        "straight cylinder"
                    };
                    let fix = build_coaxial_b3_shared_domain_mesh(case.tapered);
                    let mut tangent_frames = Vec::with_capacity(6 * fix.n_nodes);
                    for n in 0..fix.n_nodes {
                        let (e1, e2) = make_tangent_frame([
                            case.eq.m0_xyz[3 * n],
                            case.eq.m0_xyz[3 * n + 1],
                            case.eq.m0_xyz[3 * n + 2],
                        ]);
                        tangent_frames.extend_from_slice(&e1);
                        tangent_frames.extend_from_slice(&e2);
                    }
                    let td = run_linear_td_2d_fft(&fix, &case.eq, &tangent_frames, use_gpu);
                    eprintln!(
                        "[B3 FEM TD 2D-FFT gpu={use_gpu}] {label}: dt_sample={:.1} ps, f_G_fft={:.4} GHz, f_sw_fft={:.4} GHz",
                        td.dt_sample_s * 1e12,
                        td.f_gyro_hz * 1e-9,
                        td.f_sw_hz * 1e-9
                    );
                    td_cases.push(B3ParityTdCase {
                        tapered: case.tapered,
                        dt_sample_s: td.dt_sample_s,
                        f_gyro_hz: td.f_gyro_hz,
                        q_gyro_re_im: td.q_gyro_fft.iter().map(|c| [c.re, c.im]).collect(),
                        f_sw_hz: td.f_sw_hz,
                        q_sw_re_im: td.q_sw_fft.iter().map(|c| [c.re, c.im]).collect(),
                    });
                }
                let bundle = B3ParityTdBundle {
                    f_g_fdm,
                    cases: td_cases,
                };
                let json = serde_json::to_vec(&bundle).expect("serialize B3 td handoff");
                fs::write(handoff_dir.join("td_handoff.json"), json)
                    .expect("write B3 td_handoff.json");
            }
            Some("cpu_modal") => {
                let handoff_dir = PathBuf::from(
                    std::env::var("FULLMAG_B3_PARITY_HANDOFF_DIR")
                        .expect("FULLMAG_B3_PARITY_HANDOFF_DIR required in cpu_modal role"),
                );
                let eq_bytes = fs::read(handoff_dir.join("eq_handoff.json"))
                    .expect("read B3 eq_handoff.json");
                let eq_cases: Vec<B3ParityEqCase> =
                    serde_json::from_slice(&eq_bytes).expect("decode B3 eq_handoff.json");
                let td_bytes = fs::read(handoff_dir.join("td_handoff.json"))
                    .expect("read B3 td_handoff.json");
                let td_bundle: B3ParityTdBundle =
                    serde_json::from_slice(&td_bytes).expect("decode B3 td_handoff.json");
                assert_eq!(eq_cases.len(), td_bundle.cases.len());

                let f_g_fdm = td_bundle.f_g_fdm;
                let mut f_g_fem_cyl = 0.0_f64;
                let mut f_g_fem_cone = 0.0_f64;

                for (eq_case, td_case) in eq_cases.into_iter().zip(td_bundle.cases.into_iter()) {
                    assert_eq!(eq_case.tapered, td_case.tapered);
                    let tapered = eq_case.tapered;
                    let label = if tapered {
                        "tapered Cone"
                    } else {
                        "straight cylinder"
                    };
                    let fix = build_coaxial_b3_shared_domain_mesh(tapered);
                    let binding = build_open_airbox_v6_identity_binding(&fix);
                    let eq = eq_case.eq;
                    let q_gyro_fft: Vec<Complex64> = td_case
                        .q_gyro_re_im
                        .iter()
                        .map(|&[re, im]| Complex64::new(re, im))
                        .collect();
                    let q_sw_fft: Vec<Complex64> = td_case
                        .q_sw_re_im
                        .iter()
                        .map(|&[re, im]| Complex64::new(re, im))
                        .collect();

                    let mut tangent_frames = Vec::with_capacity(6 * fix.n_nodes);
                    for n in 0..fix.n_nodes {
                        let (e1, e2) = make_tangent_frame([
                            eq.m0_xyz[3 * n],
                            eq.m0_xyz[3 * n + 1],
                            eq.m0_xyz[3 * n + 2],
                        ]);
                        tangent_frames.extend_from_slice(&e1);
                        tangent_frames.extend_from_slice(&e2);
                    }

                    // Conservative Full2x2 on CPU (PETSc/SLEPc) for gyrotropic core mode
                    let cpu_gyro = solve_mtj_full2x2(
                        &fix,
                        &binding,
                        &eq,
                        &tangent_frames,
                        td_case.f_gyro_hz,
                        0.5 * td_case.f_gyro_hz,
                        1.5 * td_case.f_gyro_hz,
                        ffi::mtj_eigen::FULLMAG_FEM_MODAL_MTJ_EXECUTION_CPU,
                        false,
                        None,
                        None,
                        false,
                    )
                    .expect("CPU Full2x2 gyrotropic solve must succeed");

                    let rel_err_g =
                        (cpu_gyro.freq_hz - td_case.f_gyro_hz).abs() / td_case.f_gyro_hz;
                    let mac_g = complex_mac(&cpu_gyro.q_vec, &q_gyro_fft);
                    eprintln!(
                        "[B3 FEM Full2x2 CPU] {label} Gyro: f_fem={:.4} GHz, err={:.3}%, MAC={:.4}, rel_res={:.2e}, mode_rel={:.2e}, mag_be={:.2e}, poi_be={:.2e}, slepc_be={:.2e}",
                        cpu_gyro.freq_hz * 1e-9,
                        rel_err_g * 100.0,
                        mac_g,
                        cpu_gyro.relative_residual,
                        cpu_gyro.mode_relative_residual,
                        cpu_gyro.magnetic_block_backward_error,
                        cpu_gyro.poisson_block_backward_error,
                        cpu_gyro.slepc_reported_backward_error
                    );
                    assert!(
                        rel_err_g < 0.02,
                        "{label} gyrotropic |f_fem - f_fft|/f_fft = {:.4} >= 0.02",
                        rel_err_g
                    );
                    assert!(
                        mac_g >= 0.90,
                        "{label} gyrotropic Complex MAC = {mac_g:.4} < 0.90"
                    );
                    let _pub_cpu_hz = verify_planned_fem_b3_public_relax_to_eigenmodes(
                        &fix,
                        "cpu",
                        cpu_gyro.freq_hz,
                    );

                    // Conservative Full2x2 on CPU (PETSc/SLEPc) for higher GHz spin-wave mode
                    let cpu_sw = solve_mtj_full2x2(
                        &fix,
                        &binding,
                        &eq,
                        &tangent_frames,
                        td_case.f_sw_hz,
                        0.7 * td_case.f_sw_hz,
                        1.3 * td_case.f_sw_hz,
                        ffi::mtj_eigen::FULLMAG_FEM_MODAL_MTJ_EXECUTION_CPU,
                        false,
                        None,
                        None,
                        false,
                    )
                    .expect("CPU Full2x2 spin-wave solve must succeed");
                    let rel_err_sw = (cpu_sw.freq_hz - td_case.f_sw_hz).abs() / td_case.f_sw_hz;
                    let mac_sw = complex_mac(&cpu_sw.q_vec, &q_sw_fft);
                    eprintln!(
                        "[B3 FEM Full2x2 CPU] {label} SW: f_fem={:.4} GHz, err={:.3}%, MAC={:.4}, rel_res={:.2e}, mode_rel={:.2e}, slepc_be={:.2e}",
                        cpu_sw.freq_hz * 1e-9,
                        rel_err_sw * 100.0,
                        mac_sw,
                        cpu_sw.relative_residual,
                        cpu_sw.mode_relative_residual,
                        cpu_sw.slepc_reported_backward_error
                    );
                    assert!(
                        rel_err_sw < 0.02,
                        "{label} spin-wave |f_fem - f_fft|/f_fft = {:.4} >= 0.02",
                        rel_err_sw
                    );
                    assert!(
                        mac_sw >= 0.90,
                        "{label} spin-wave Complex MAC = {mac_sw:.4} < 0.90"
                    );

                    if !tapered {
                        f_g_fem_cyl = cpu_gyro.freq_hz;
                        let fdm_fem_diff = (cpu_gyro.freq_hz - f_g_fdm).abs() / f_g_fdm;
                        eprintln!(
                            "[B3 FDM<->FEM] straight cylinder: f_fdm={:.4} GHz, f_fem={:.4} GHz, diff={:.3}%",
                            f_g_fdm * 1e-9,
                            cpu_gyro.freq_hz * 1e-9,
                            fdm_fem_diff * 100.0
                        );
                        assert!(
                            fdm_fem_diff <= 0.03,
                            "FDM<->FEM straight cylinder parity {:.4} exceeds 3%",
                            fdm_fem_diff
                        );
                    } else {
                        f_g_fem_cone = cpu_gyro.freq_hz;
                    }
                }

                // Tapered Cone (`100 -> 75 nm`) shifts gyrotropic frequency vs straight Cylinder (`100 nm`)
                assert!(
                    (f_g_fem_cone - f_g_fem_cyl).abs() / f_g_fem_cyl > 0.03,
                    "tapered Cone f_G ({:.4} GHz) must visibly shift from straight Cylinder f_G ({:.4} GHz)",
                    f_g_fem_cone * 1e-9,
                    f_g_fem_cyl * 1e-9
                );
            }
            Some(other) => panic!("unexpected FULLMAG_B3_PARITY_SUBPROCESS_ROLE='{other}'"),
        }
    }

    #[cfg(feature = "fem-gpu")]
    #[derive(serde::Serialize, serde::Deserialize)]
    struct B3Phase1CaseHandoff {
        tapered: bool,
        m0_xyz: Vec<f64>,
        h_eff0_xyz: Vec<f64>,
        h_vol0_xyz: Vec<f64>,
        h_demag0_xyz: Vec<f64>,
        phi0: Vec<f64>,
        max_torque_apm: f64,
        cpu_cons_freq_hz: f64,
        cpu_cons_q_re_im: Vec<[f64; 2]>,
        cpu_nh_pos_lambda_re_im: [f64; 2],
        public_cpu_eigen_hz: f64,
    }

    #[cfg(feature = "fem-gpu")]
    #[test]
    fn b3_gpu_cudss_hermitian_vs_general_cpu_parity_and_non_hermitian_stt_polarity() {
        let ipma_cfg = Some((0.25e-3, 30.0e-15, 0.40));
        let stt_pos = Some((0.002e-3, 0.003e-3, 0.0, 0.0005e-3));
        let stt_neg = Some((-0.002e-3, -0.003e-3, 0.0, -0.0005e-3));
        let target_g = 0.55e9;
        let band_lo_hz = 0.15e9;
        let band_hi_hz = 2.0e9;

        match std::env::var("FULLMAG_B3_SUBPROCESS_ROLE").ok().as_deref() {
            None => {
                let handoff_dir = TempDirGuard::new("b3-cpu-gpu-handoff");
                let handoff_path = handoff_dir.path().join("phase1_cpu.json");
                let exe = std::env::current_exe().expect("current test executable");

                for role in ["cpu", "gpu"] {
                    let out = std::process::Command::new(&exe)
                        .args([
                            "--exact",
                            "native_b3_fem_eigen_tests::b3_gpu_cudss_hermitian_vs_general_cpu_parity_and_non_hermitian_stt_polarity",
                            "--nocapture",
                        ])
                        .env("FULLMAG_B3_SUBPROCESS_ROLE", role)
                        .env("FULLMAG_B3_HANDOFF_PATH", &handoff_path)
                        .output()
                        .unwrap_or_else(|e| panic!("spawn B3 {role} subprocess failed: {e}"));
                    let stdout = String::from_utf8_lossy(&out.stdout);
                    let stderr = String::from_utf8_lossy(&out.stderr);
                    if !stdout.is_empty() {
                        print!("{stdout}");
                    }
                    if !stderr.is_empty() {
                        eprint!("{stderr}");
                    }
                    assert!(
                        out.status.success(),
                        "isolated B3 {role} subprocess failed ({})",
                        out.status
                    );
                }
            }
            Some("cpu") => {
                let handoff_path = PathBuf::from(
                    std::env::var("FULLMAG_B3_HANDOFF_PATH")
                        .expect("FULLMAG_B3_HANDOFF_PATH required in cpu role"),
                );
                let mut handoffs = Vec::with_capacity(2);
                for tapered in [false, true] {
                    let fix = build_coaxial_b3_shared_domain_mesh(tapered);
                    let binding = build_open_airbox_v6_identity_binding(&fix);
                    let eq = compute_relaxed_b3_equilibrium(&fix);
                    let mut tangent_frames = Vec::with_capacity(6 * fix.n_nodes);
                    for n in 0..fix.n_nodes {
                        let (e1, e2) = make_tangent_frame([
                            eq.m0_xyz[3 * n],
                            eq.m0_xyz[3 * n + 1],
                            eq.m0_xyz[3 * n + 2],
                        ]);
                        tangent_frames.extend_from_slice(&e1);
                        tangent_frames.extend_from_slice(&e2);
                    }

                    let cpu_cons = solve_mtj_full2x2(
                        &fix,
                        &binding,
                        &eq,
                        &tangent_frames,
                        target_g,
                        band_lo_hz,
                        band_hi_hz,
                        ffi::mtj_eigen::FULLMAG_FEM_MODAL_MTJ_EXECUTION_CPU,
                        false,
                        None,
                        None,
                        false,
                    )
                    .expect("CPU conservative B3 solve");

                    let cpu_nh_pos = solve_mtj_full2x2(
                        &fix,
                        &binding,
                        &eq,
                        &tangent_frames,
                        cpu_cons.freq_hz,
                        band_lo_hz,
                        band_hi_hz,
                        ffi::mtj_eigen::FULLMAG_FEM_MODAL_MTJ_EXECUTION_CPU,
                        true,
                        ipma_cfg,
                        stt_pos,
                        false,
                    )
                    .expect("CPU non-Hermitian +J solve");

                    let public_cpu_eigen_hz = verify_planned_fem_b3_public_relax_to_eigenmodes(
                        &fix,
                        "cpu",
                        cpu_cons.freq_hz,
                    );

                    handoffs.push(B3Phase1CaseHandoff {
                        tapered,
                        m0_xyz: eq.m0_xyz,
                        h_eff0_xyz: eq.h_eff0_xyz,
                        h_vol0_xyz: eq.h_vol0_xyz,
                        h_demag0_xyz: eq.h_demag0_xyz,
                        phi0: eq.phi0,
                        max_torque_apm: eq.max_torque_apm,
                        cpu_cons_freq_hz: cpu_cons.freq_hz,
                        cpu_cons_q_re_im: cpu_cons
                            .q_vec
                            .iter()
                            .map(|c| [c.re, c.im])
                            .collect(),
                        cpu_nh_pos_lambda_re_im: [
                            cpu_nh_pos.lambda_per_s.re,
                            cpu_nh_pos.lambda_per_s.im,
                        ],
                        public_cpu_eigen_hz,
                    });
                }
                let json = serde_json::to_vec(&handoffs).expect("serialize B3 Phase 1 handoff");
                fs::write(&handoff_path, json).expect("write B3 Phase 1 handoff file");
            }
            Some("gpu") => {
                let required = std::env::var("FULLMAG_REQUIRE_CUDA_TESTS")
                    .ok()
                    .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
                if !fullmag_runner::is_native_fem_gpu_available() {
                    assert!(
                        !required,
                        "FULLMAG_REQUIRE_CUDA_TESTS=1 but native FEM GPU runtime is unavailable"
                    );
                    eprintln!("skipping b3 GPU cuDSS tests: native FEM GPU unavailable");
                    return;
                }

                let handoff_path = PathBuf::from(
                    std::env::var("FULLMAG_B3_HANDOFF_PATH")
                        .expect("FULLMAG_B3_HANDOFF_PATH required in gpu role"),
                );
                let bytes = fs::read(&handoff_path).expect("read B3 Phase 1 handoff file");
                let handoffs: Vec<B3Phase1CaseHandoff> =
                    serde_json::from_slice(&bytes).expect("decode B3 Phase 1 handoff");
                assert_eq!(handoffs.len(), 2, "expected cylinder and cone CPU handoffs");

                let mut reconstructed_cases = Vec::with_capacity(handoffs.len());
                for h in handoffs {
                    let label = if h.tapered {
                        "tapered Cone"
                    } else {
                        "straight cylinder"
                    };
                    let fix = build_coaxial_b3_shared_domain_mesh(h.tapered);
                    let binding = build_open_airbox_v6_identity_binding(&fix);
                    let eq = B3EquilibriumState {
                        m0_xyz: h.m0_xyz,
                        h_eff0_xyz: h.h_eff0_xyz,
                        h_vol0_xyz: h.h_vol0_xyz,
                        h_demag0_xyz: h.h_demag0_xyz,
                        phi0: h.phi0,
                        max_torque_apm: h.max_torque_apm,
                    };
                    let mut tangent_frames = Vec::with_capacity(6 * fix.n_nodes);
                    for n in 0..fix.n_nodes {
                        let (e1, e2) = make_tangent_frame([
                            eq.m0_xyz[3 * n],
                            eq.m0_xyz[3 * n + 1],
                            eq.m0_xyz[3 * n + 2],
                        ]);
                        tangent_frames.extend_from_slice(&e1);
                        tangent_frames.extend_from_slice(&e2);
                    }
                    let cpu_cons_q_vec: Vec<Complex64> = h
                        .cpu_cons_q_re_im
                        .iter()
                        .map(|&[re, im]| Complex64::new(re, im))
                        .collect();
                    let cpu_nh_pos_lambda = Complex64::new(
                        h.cpu_nh_pos_lambda_re_im[0],
                        h.cpu_nh_pos_lambda_re_im[1],
                    );

                    // 1. Conservative GPU mode MUST preserve CUDSS_MTYPE_HERMITIAN, zero fallback, and CPU<->GPU <= 1e-6
                    let gpu_cons = solve_mtj_full2x2(
                        &fix,
                        &binding,
                        &eq,
                        &tangent_frames,
                        target_g,
                        band_lo_hz,
                        band_hi_hz,
                        ffi::mtj_eigen::FULLMAG_FEM_MODAL_MTJ_EXECUTION_GPU,
                        false,
                        None,
                        None,
                        false,
                    )
                    .expect("GPU conservative B3 solve (no CPU fallback allowed)");

                    assert!(!gpu_cons.is_non_hermitian);
                    assert!(
                        gpu_cons.used_cudss_mtype_hermitian && !gpu_cons.used_cudss_mtype_general,
                        "{label} conservative GPU solve must use CUDSS_MTYPE_HERMITIAN: diag={}",
                        gpu_cons.diagnostics_json
                    );
                    assert!(
                        !gpu_cons.cpu_fallback_used,
                        "{label} forced GPU solve reported cpu_fallback_used=true"
                    );
                    assert_eq!(gpu_cons.solver_adapter, "k0_poisson_airbox_gpu_petsc_slepc");

                    let rel_parity =
                        (gpu_cons.freq_hz - h.cpu_cons_freq_hz).abs() / h.cpu_cons_freq_hz;
                    let mac_parity = complex_mac(&gpu_cons.q_vec, &cpu_cons_q_vec);
                    eprintln!(
                        "[B3 GPU cons parity] {label}: f_cpu={:.6} GHz, f_gpu={:.6} GHz, rel={rel_parity:.3e}, MAC={mac_parity:.8}",
                        h.cpu_cons_freq_hz * 1e-9,
                        gpu_cons.freq_hz * 1e-9
                    );
                    assert!(
                        rel_parity <= 1.0e-6,
                        "{label} conservative CPU<->GPU frequency parity {rel_parity:.3e} > 1e-6"
                    );
                    assert!(
                        mac_parity >= 0.999999,
                        "{label} conservative CPU<->GPU MAC {mac_parity:.8} < 0.999999"
                    );

                    // 2. Non-Hermitian GPU mode (Gilbert + iPMA/VCMA + DL/FL-STT) MUST use CUDSS_MTYPE_GENERAL
                    let gpu_nh_pos = solve_mtj_full2x2(
                        &fix,
                        &binding,
                        &eq,
                        &tangent_frames,
                        h.cpu_cons_freq_hz,
                        band_lo_hz,
                        band_hi_hz,
                        ffi::mtj_eigen::FULLMAG_FEM_MODAL_MTJ_EXECUTION_GPU,
                        true,
                        ipma_cfg,
                        stt_pos,
                        true,
                    )
                    .expect("GPU non-Hermitian +J solve must use CUDSS_MTYPE_GENERAL without CPU fallback");

                    assert!(gpu_nh_pos.is_non_hermitian);
                    assert!(
                        gpu_nh_pos.used_cudss_mtype_general && !gpu_nh_pos.used_cudss_mtype_hermitian,
                        "{label} non-Hermitian GPU solve must use CUDSS_MTYPE_GENERAL: diag={}",
                        gpu_nh_pos.diagnostics_json
                    );
                    assert!(!gpu_nh_pos.cpu_fallback_used);

                    let nh_rel = (gpu_nh_pos.lambda_per_s - cpu_nh_pos_lambda).norm()
                        / cpu_nh_pos_lambda.norm().max(1.0);
                    eprintln!(
                        "[B3 GPU non-Hermitian parity] {label}: nh_rel={nh_rel:.3e}"
                    );
                    assert!(
                        nh_rel <= 1.0e-6,
                        "{label} non-Hermitian CPU<->GPU complex eigenvalue parity {nh_rel:.3e} > 1e-6"
                    );

                    // Gilbert-only reference vs +/-J DL-STT damping shifts have opposite signs
                    let gpu_nh_gilbert = solve_mtj_full2x2(
                        &fix,
                        &binding,
                        &eq,
                        &tangent_frames,
                        h.cpu_cons_freq_hz,
                        band_lo_hz,
                        band_hi_hz,
                        ffi::mtj_eigen::FULLMAG_FEM_MODAL_MTJ_EXECUTION_GPU,
                        true,
                        ipma_cfg,
                        None,
                        true,
                    )
                    .expect("GPU non-Hermitian Gilbert-only baseline");

                    let gpu_nh_neg = solve_mtj_full2x2(
                        &fix,
                        &binding,
                        &eq,
                        &tangent_frames,
                        h.cpu_cons_freq_hz,
                        band_lo_hz,
                        band_hi_hz,
                        ffi::mtj_eigen::FULLMAG_FEM_MODAL_MTJ_EXECUTION_GPU,
                        true,
                        ipma_cfg,
                        stt_neg,
                        true,
                    )
                    .expect("GPU non-Hermitian -J solve");

                    assert!(gpu_nh_neg.used_cudss_mtype_general && !gpu_nh_neg.cpu_fallback_used);

                    let delta_gamma_pos =
                        gpu_nh_pos.decay_rate_per_s - gpu_nh_gilbert.decay_rate_per_s;
                    let delta_gamma_neg =
                        gpu_nh_neg.decay_rate_per_s - gpu_nh_gilbert.decay_rate_per_s;
                    eprintln!(
                        "[B3 GPU DL-STT polarity] {label}: dGamma(+J)={delta_gamma_pos:.3e}, dGamma(-J)={delta_gamma_neg:.3e}"
                    );
                    assert!(
                        delta_gamma_pos * delta_gamma_neg < 0.0
                            && delta_gamma_pos.abs() > 1.0e4
                            && delta_gamma_neg.abs() > 1.0e4,
                        "{label} opposite DL-STT polarities must shift effective linewidth in opposite signs: +J={delta_gamma_pos:.3e}, -J={delta_gamma_neg:.3e}"
                    );

                    reconstructed_cases.push((label, fix, h.public_cpu_eigen_hz));
                }

                // Planned GPU TimeEvolution and public Relax -> Eigenmodes stages (no CPU runtime touched in this process)
                verify_planned_fem_b3_stage_execution(&reconstructed_cases[0].1, "gpu");
                for (label, fix, public_cpu_eigen_hz) in &reconstructed_cases {
                    let public_gpu_eigen_hz = verify_planned_fem_b3_public_relax_to_eigenmodes(
                        fix,
                        "gpu",
                        *public_cpu_eigen_hz,
                    );
                    let rel_cpu_gpu =
                        (public_gpu_eigen_hz - *public_cpu_eigen_hz).abs() / *public_cpu_eigen_hz;
                    eprintln!(
                        "[B3 public Relax->Eigenmodes CPU<->GPU] {label}: f_cpu={:.6} GHz vs f_gpu={:.6} GHz, rel={rel_cpu_gpu:.3e}",
                        *public_cpu_eigen_hz * 1e-9,
                        public_gpu_eigen_hz * 1e-9
                    );
                    assert!(
                        rel_cpu_gpu <= 1.0e-6,
                        "{label} public Relax->Eigenmodes CPU ({:.6} GHz) vs GPU ({:.6} GHz) parity {rel_cpu_gpu:.3e} > 1e-6",
                        *public_cpu_eigen_hz * 1e-9,
                        public_gpu_eigen_hz * 1e-9
                    );
                }
            }
            Some(other) => panic!("unexpected FULLMAG_B3_SUBPROCESS_ROLE='{other}'"),
        }
    }
}
