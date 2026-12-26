//! Milestone 2.1 FEM MTJ surface/interface runner lowering and C ABI bridge.
//!
//! Packs resolved FEM MTJ interfaces (`interlayer_couplings`, `exchange_bias_interfaces`,
//! `interfacial_anisotropies`) and `mixed_layer_topology_certificate.v3` into
//! `fullmag_fem_mtj_interfaces_config_v1` descriptors for `libfullmag_fem`, and
//! provides mixed `Tet4`/`Prism6`/`Pyramid5`/`Hex8` DG0 element-to-node scalar
//! projection helpers for host preview metadata.

use crate::types::RunError;
mod ffi {
    pub use fullmag_fem_sys::*;
    pub use fullmag_fem_sys::mtj_interfaces::*;
}
use fullmag_ir::{FemCellTypeIR, FemPlanIR};
use std::collections::{BTreeSet, HashMap};
use std::ffi::CStr;

pub(super) fn plan_has_mtj_interfaces(plan: &FemPlanIR) -> bool {
    plan.mtj_interfaces.as_ref().is_some_and(|mtj| {
        !mtj.interlayer_couplings.is_empty()
            || !mtj.exchange_bias_interfaces.is_empty()
            || !mtj.interfacial_anisotropies.is_empty()
            || mtj.tunnel_transport.is_some()
    })
}

pub(super) fn plan_has_v3_certificate(plan: &FemPlanIR) -> bool {
    plan.mesh_build_report
        .as_ref()
        .and_then(|report| report.mixed_layer_topology_certificate_v3.as_ref())
        .is_some()
}

pub(super) fn effective_ms_element_field(plan: &FemPlanIR) -> Option<&[f64]> {
    plan.ms_element_field.as_deref().or_else(|| {
        if plan.material.ms_field.is_some() {
            return None;
        }
        plan.mtj_interfaces
            .as_ref()
            .and_then(|mtj| mtj.ms_element_field.as_deref())
    })
}

pub(super) fn effective_a_element_field(plan: &FemPlanIR) -> Option<&[f64]> {
    plan.a_element_field.as_deref().or_else(|| {
        if plan.material.a_field.is_some() {
            return None;
        }
        plan.mtj_interfaces
            .as_ref()
            .and_then(|mtj| mtj.a_element_field.as_deref())
    })
}

fn tet_volume_abs(nodes: &[[f64; 3]], tet: [u32; 4]) -> Result<f64, RunError> {
    let fetch = |id: u32| -> Result<[f64; 3], RunError> {
        nodes.get(id as usize).copied().ok_or_else(|| RunError {
            message: format!("native FEM DG0 projection references out-of-range node {id}"),
        })
    };
    let a = fetch(tet[0])?;
    let b = fetch(tet[1])?;
    let c = fetch(tet[2])?;
    let d = fetch(tet[3])?;
    let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let ac = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
    let ad = [d[0] - a[0], d[1] - a[1], d[2] - a[2]];
    let cross = [
        ac[1] * ad[2] - ac[2] * ad[1],
        ac[2] * ad[0] - ac[0] * ad[2],
        ac[0] * ad[1] - ac[1] * ad[0],
    ];
    Ok((ab[0] * cross[0] + ab[1] * cross[1] + ab[2] * cross[2]).abs() / 6.0)
}

pub(super) fn prism6_nodal_lumped_volumes(
    nodes: &[[f64; 3]],
    elem_nodes: &[u32],
) -> Result<[f64; 6], RunError> {
    if elem_nodes.len() != 6 {
        return Err(RunError {
            message: "prism6 element must have 6 nodes".to_string(),
        });
    }
    let fetch = |id: u32| -> Result<[f64; 3], RunError> {
        nodes.get(id as usize).copied().ok_or_else(|| RunError {
            message: format!("native FEM prism6 projection references missing node {id}"),
        })
    };
    let mut coords = [[0.0; 3]; 6];
    for i in 0..6 {
        coords[i] = fetch(elem_nodes[i])?;
    }

    // 6-point degree-4 symmetric triangle rule on (L0, L1, L2) x 3-point Gauss-Legendre
    // on zeta in [-1, 1] -> exact for tapered bilinear/trilinear frustum prism6.
    const A1: f64 = 0.816_847_572_980_459;
    const B1: f64 = 0.091_576_213_509_771;
    const W1: f64 = 0.109_951_743_655_322;
    const A2: f64 = 0.108_103_018_168_070;
    const B2: f64 = 0.445_948_490_915_965;
    const W2: f64 = 0.223_381_589_678_011;
    const TRI_BARY: [[f64; 3]; 6] = [
        [A1, B1, B1],
        [B1, A1, B1],
        [B1, B1, A1],
        [A2, B2, B2],
        [B2, A2, B2],
        [B2, B2, A2],
    ];
    const TRI_W: [f64; 6] = [W1, W1, W1, W2, W2, W2]; // weights sum to 1 (ref area = 1/2 absorbed below -> multiply by 0.5)
    const GL3_ZETA: [f64; 3] = [-0.774_596_669_241_483_4, 0.0, 0.774_596_669_241_483_4];
    const GL3_W: [f64; 3] = [5.0 / 9.0, 8.0 / 9.0, 5.0 / 9.0];

    let mut lumped = [0.0_f64; 6];
    let mut total_vol = 0.0_f64;
    for (&zeta, &wz) in GL3_ZETA.iter().zip(GL3_W.iter()) {
        let zm = 0.5 * (1.0 - zeta);
        let zp = 0.5 * (1.0 + zeta);
        let dz_m = -0.5;
        let dz_p = 0.5;
        for (&lam, &wt_tri) in TRI_BARY.iter().zip(TRI_W.iter()) {
            let n_vals = [
                lam[0] * zm,
                lam[1] * zm,
                lam[2] * zm,
                lam[0] * zp,
                lam[1] * zp,
                lam[2] * zp,
            ];
            let d_xi = [
                -zm, zm, 0.0, -zp, zp, 0.0,
            ];
            let d_eta = [
                -zm, 0.0, zm, -zp, 0.0, zp,
            ];
            let d_zeta = [
                lam[0] * dz_m,
                lam[1] * dz_m,
                lam[2] * dz_m,
                lam[0] * dz_p,
                lam[1] * dz_p,
                lam[2] * dz_p,
            ];

            let mut j = [[0.0_f64; 3]; 3];
            for k in 0..6 {
                for axis in 0..3 {
                    j[axis][0] += coords[k][axis] * d_xi[k];
                    j[axis][1] += coords[k][axis] * d_eta[k];
                    j[axis][2] += coords[k][axis] * d_zeta[k];
                }
            }
            let det = j[0][0] * (j[1][1] * j[2][2] - j[1][2] * j[2][1])
                - j[0][1] * (j[1][0] * j[2][2] - j[1][2] * j[2][0])
                + j[0][2] * (j[1][0] * j[2][1] - j[1][1] * j[2][0]);
            let wq = 0.5 * wt_tri * wz * det.abs();
            total_vol += wq;
            for k in 0..6 {
                lumped[k] += wq * n_vals[k];
            }
        }
    }
    if !total_vol.is_finite() || total_vol <= 0.0 {
        return Err(RunError {
            message: "native FEM prism6 DG0 projection element has non-positive volume".to_string(),
        });
    }
    Ok(lumped)
}

pub(super) fn project_mixed_element_scalars_to_nodes(
    mesh: &fullmag_ir::MeshIR,
    element_values: &[f64],
) -> Result<Vec<f64>, RunError> {
    let elem_count = mesh.cell_count();
    if element_values.len() != elem_count {
        return Err(RunError {
            message: format!(
                "native FEM mixed DG0 projection received {} coefficients for {} elements",
                element_values.len(),
                elem_count
            ),
        });
    }
    let mixed_air_domain = mesh.element_markers.iter().any(|marker| *marker == 0)
        && mesh.element_markers.iter().any(|marker| *marker != 0);
    let mut weighted_values = vec![0.0_f64; mesh.nodes.len()];
    let mut lumped_volumes = vec![0.0_f64; mesh.nodes.len()];

    for (elem_idx, &value) in element_values.iter().enumerate() {
        if mixed_air_domain
            && mesh
                .element_markers
                .get(elem_idx)
                .is_some_and(|marker| *marker == 0)
        {
            continue;
        }
        if !value.is_finite() || value < 0.0 {
            return Err(RunError {
                message: format!(
                    "native FEM mixed DG0 projection coefficient at element {elem_idx} must be finite and non-negative"
                ),
            });
        }
        let cell_type = mesh.cells.types.get(elem_idx).copied().ok_or_else(|| RunError {
            message: format!("missing cell type at element {elem_idx}"),
        })?;
        let elem_nodes = mesh.cells.item_nodes(elem_idx).ok_or_else(|| RunError {
            message: format!("missing cell nodes at element {elem_idx}"),
        })?;
        match cell_type {
            FemCellTypeIR::Tet4 => {
                let vol = tet_volume_abs(
                    &mesh.nodes,
                    [elem_nodes[0], elem_nodes[1], elem_nodes[2], elem_nodes[3]],
                )?;
                if !vol.is_finite() || vol <= 0.0 {
                    return Err(RunError {
                        message: format!(
                            "native FEM mixed DG0 projection tet4 element {elem_idx} has non-positive volume"
                        ),
                    });
                }
                let node_w = 0.25 * vol;
                for &nid in elem_nodes {
                    let idx = nid as usize;
                    weighted_values[idx] += node_w * value;
                    lumped_volumes[idx] += node_w;
                }
            }
            FemCellTypeIR::Prism6 => {
                let lumped = prism6_nodal_lumped_volumes(&mesh.nodes, elem_nodes)?;
                for (&nid, &node_w) in elem_nodes.iter().zip(lumped.iter()) {
                    let idx = nid as usize;
                    weighted_values[idx] += node_w * value;
                    lumped_volumes[idx] += node_w;
                }
            }
            FemCellTypeIR::Pyramid5 => {
                if elem_nodes.len() != 5 {
                    return Err(RunError {
                        message: "pyramid5 element must have 5 nodes".to_string(),
                    });
                }
                let t0 = tet_volume_abs(
                    &mesh.nodes,
                    [elem_nodes[0], elem_nodes[1], elem_nodes[2], elem_nodes[4]],
                )?;
                let t1 = tet_volume_abs(
                    &mesh.nodes,
                    [elem_nodes[0], elem_nodes[2], elem_nodes[3], elem_nodes[4]],
                )?;
                let vol = t0 + t1;
                let node_w = vol / 5.0;
                for &nid in elem_nodes {
                    let idx = nid as usize;
                    weighted_values[idx] += node_w * value;
                    lumped_volumes[idx] += node_w;
                }
            }
            FemCellTypeIR::Hex8 => {
                return Err(RunError {
                    message: "native FEM mixed DG0 projection does not support hex8 elements"
                        .to_string(),
                });
            }
        }
    }

    Ok(weighted_values
        .into_iter()
        .zip(lumped_volumes)
        .map(|(wval, w)| if w > 0.0 { wval / w } else { 0.0 })
        .collect())
}

struct PackedMixedV3InterfaceStorage {
    minus_nodes: Vec<u32>,
    plus_nodes: Vec<u32>,
    areas: Vec<f64>,
}

struct PackedMixedCertificateV3 {
    body_markers: Vec<u32>,
    body_material_basis: Vec<u32>,
    body_node_offsets: Vec<u64>,
    body_node_indices: Vec<u32>,
    spacer_kind: Vec<u32>,
    spacer_lower_body_index: Vec<u32>,
    spacer_upper_body_index: Vec<u32>,
    spacer_element_offsets: Vec<u64>,
    spacer_element_indices: Vec<u32>,
    pair_body_a: Vec<u32>,
    pair_body_b: Vec<u32>,
    pair_min_gap_m: Vec<f64>,
    pair_contact_state: Vec<u32>,
    pair_shared_node_count: Vec<u64>,
    pair_spacer_index: Vec<u32>,
    pair_interface_index: Vec<u32>,
    tie_pairs: Vec<u32>,
    _iface_storage: Vec<PackedMixedV3InterfaceStorage>,
    interfaces: Vec<ffi::fullmag_fem_mixed_body_interface_v3_desc>,
    scaled_jacobian_p05: f64,
    has_airbox: i32,
}

impl PackedMixedCertificateV3 {
    fn from_plan(plan: &FemPlanIR) -> Result<Option<Self>, RunError> {
        let Some(cert) = plan
            .mesh_build_report
            .as_ref()
            .and_then(|report| report.mixed_layer_topology_certificate_v3.as_ref())
        else {
            return Ok(None);
        };
        if plan.mesh.element_markers.len() != plan.mesh.cells.types.len() {
            return Err(RunError {
                message: "mixed-body certificate v3 requires one element marker per realized cell"
                    .to_string(),
            });
        }

        let mut body_markers = Vec::with_capacity(cert.magnetic_regions.len());
        let mut body_material_basis = Vec::with_capacity(cert.magnetic_regions.len());
        let mut body_node_offsets = vec![0u64];
        let mut body_node_indices = Vec::new();
        let mut body_index_by_object = HashMap::<&str, u32>::new();

        for (body_idx, region) in cert.magnetic_regions.iter().enumerate() {
            if body_index_by_object
                .insert(region.object_id.as_str(), body_idx as u32)
                .is_some()
            {
                return Err(RunError {
                    message: format!(
                        "mixed-body v3 certificate repeats magnetic object '{}'",
                        region.object_id
                    ),
                });
            }
            let basis = match region.material_basis.as_str() {
                "body_owned_p1" => ffi::FULLMAG_FEM_MIXED_BODY_V3_BASIS_BODY_OWNED_P1,
                "element_dg0" => ffi::FULLMAG_FEM_MIXED_BODY_V3_BASIS_ELEMENT_DG0,
                other => {
                    return Err(RunError {
                        message: format!(
                            "mixed-body v3 certificate region '{}' has unsupported material_basis '{}'",
                            region.object_id, other
                        ),
                    });
                }
            };
            body_markers.push(region.body_marker);
            body_material_basis.push(basis);

            let mut nodes = BTreeSet::new();
            for cell in 0..plan.mesh.cells.types.len() {
                if plan.mesh.element_markers[cell] != region.body_marker {
                    continue;
                }
                let cell_nodes = plan.mesh.cells.item_nodes(cell).ok_or_else(|| RunError {
                    message: format!(
                        "mixed-body v3 certificate cannot read cell nodes for cell {cell}"
                    ),
                })?;
                nodes.extend(cell_nodes.iter().copied());
            }
            if nodes.is_empty() {
                return Err(RunError {
                    message: format!(
                        "mixed-body v3 region '{}' (marker {}) owns zero elements",
                        region.object_id, region.body_marker
                    ),
                });
            }
            body_node_indices.extend(nodes);
            body_node_offsets.push(body_node_indices.len() as u64);
        }

        let mut spacer_kind = Vec::with_capacity(cert.spacer_regions.len());
        let mut spacer_lower_body_index = Vec::with_capacity(cert.spacer_regions.len());
        let mut spacer_upper_body_index = Vec::with_capacity(cert.spacer_regions.len());
        let mut spacer_element_offsets = vec![0u64];
        let mut spacer_element_indices = Vec::new();
        let mut spacer_index_by_id = HashMap::<&str, u32>::new();

        for (s_idx, sp) in cert.spacer_regions.iter().enumerate() {
            spacer_index_by_id.insert(sp.spacer_id.as_str(), s_idx as u32);
            let kind = match sp.spacer_kind.as_str() {
                "metallic_ohmic" => ffi::FULLMAG_FEM_SPACER_KIND_METALLIC_OHMIC,
                "tunnel_barrier" => ffi::FULLMAG_FEM_SPACER_KIND_TUNNEL_BARRIER,
                "insulating" => ffi::FULLMAG_FEM_SPACER_KIND_INSULATING,
                other => {
                    return Err(RunError {
                        message: format!(
                            "mixed-body v3 spacer '{}' has unsupported spacer_kind '{}'",
                            sp.spacer_id, other
                        ),
                    });
                }
            };
            let lower_idx = *body_index_by_object
                .get(sp.lower_object_id.as_str())
                .ok_or_else(|| RunError {
                    message: format!(
                        "mixed-body v3 spacer '{}' references unknown lower_object_id '{}'",
                        sp.spacer_id, sp.lower_object_id
                    ),
                })?;
            let upper_idx = *body_index_by_object
                .get(sp.upper_object_id.as_str())
                .ok_or_else(|| RunError {
                    message: format!(
                        "mixed-body v3 spacer '{}' references unknown upper_object_id '{}'",
                        sp.spacer_id, sp.upper_object_id
                    ),
                })?;
            spacer_kind.push(kind);
            spacer_lower_body_index.push(lower_idx);
            spacer_upper_body_index.push(upper_idx);

            let tol = (1.0e-9 * sp.thickness_m.abs().max(1.0e-12)).max(1.0e-14);
            let z_lo = sp.z_bounds_m[0] - tol;
            let z_hi = sp.z_bounds_m[1] + tol;
            let mut matched_elements = Vec::new();
            for cell in 0..plan.mesh.cells.types.len() {
                if plan.mesh.cells.types[cell] != FemCellTypeIR::Prism6
                    || plan.mesh.element_markers[cell] != 0
                {
                    continue;
                }
                let Some(cnodes) = plan.mesh.cells.item_nodes(cell) else {
                    continue;
                };
                if cnodes.iter().all(|&n| {
                    plan.mesh
                        .nodes
                        .get(n as usize)
                        .is_some_and(|p| p[2] >= z_lo && p[2] <= z_hi)
                }) {
                    matched_elements.push(cell as u32);
                }
            }
            if matched_elements.is_empty() {
                return Err(RunError {
                    message: format!(
                        "mixed-body v3 spacer '{}' matched zero nonmagnetic prism6 cells in [{}, {}]",
                        sp.spacer_id, sp.z_bounds_m[0], sp.z_bounds_m[1]
                    ),
                });
            }
            spacer_element_indices.extend(matched_elements);
            spacer_element_offsets.push(spacer_element_indices.len() as u64);
        }

        let mut iface_index_by_name = HashMap::<&str, u32>::new();
        let mut iface_storage = Vec::with_capacity(cert.interface_markers.len());
        let mut interfaces = Vec::with_capacity(cert.interface_markers.len());
        for (idx, iface) in cert.interface_markers.iter().enumerate() {
            iface_index_by_name.insert(iface.marker_name.as_str(), idx as u32);
            let pairing_kind = match iface.pairing_kind.as_str() {
                "single_sided" => ffi::FULLMAG_FEM_INTERFACE_PAIRING_SINGLE_SIDED,
                "conformal_shared" => ffi::FULLMAG_FEM_INTERFACE_PAIRING_CONFORMAL_SHARED,
                "matched_facet_pair" => ffi::FULLMAG_FEM_INTERFACE_PAIRING_MATCHED_FACET_PAIR,
                "split_coincident_pair" => {
                    ffi::FULLMAG_FEM_INTERFACE_PAIRING_SPLIT_COINCIDENT_PAIR
                }
                other => {
                    return Err(RunError {
                        message: format!(
                            "mixed-body v3 interface '{}' has unsupported pairing_kind '{}'",
                            iface.marker_name, other
                        ),
                    });
                }
            };
            let minus_body = *body_index_by_object
                .get(iface.minus_object_id.as_str())
                .ok_or_else(|| RunError {
                    message: format!(
                        "mixed-body v3 interface '{}' references unknown minus_object_id '{}'",
                        iface.marker_name, iface.minus_object_id
                    ),
                })?;
            let plus_body = if let Some(ref plus_id) = iface.plus_object_id {
                *body_index_by_object.get(plus_id.as_str()).ok_or_else(|| RunError {
                    message: format!(
                        "mixed-body v3 interface '{}' references unknown plus_object_id '{}'",
                        iface.marker_name, plus_id
                    ),
                })?
            } else {
                u32::MAX
            };

            let mut minus_nodes = Vec::new();
            let mut plus_nodes = Vec::new();
            let mut areas = Vec::new();
            if !iface.facet_pairs.is_empty() {
                for p in &iface.facet_pairs {
                    minus_nodes.extend_from_slice(&p.minus_nodes);
                    plus_nodes.extend_from_slice(&p.plus_nodes);
                    areas.push(p.area_m2);
                }
            } else {
                for f in &iface.single_sided_facets {
                    minus_nodes.extend_from_slice(&f.nodes);
                    areas.push(f.area_m2);
                }
            }
            iface_storage.push(PackedMixedV3InterfaceStorage {
                minus_nodes,
                plus_nodes,
                areas,
            });
            let st = iface_storage.last().unwrap();
            interfaces.push(ffi::fullmag_fem_mixed_body_interface_v3_desc {
                prefix: ffi::FullmagAbiPrefixV1::new(
                    std::mem::size_of::<ffi::fullmag_fem_mixed_body_interface_v3_desc>(),
                    0,
                ),
                pairing_kind,
                minus_body_index: minus_body,
                plus_body_index: plus_body,
                minus_facet_marker: iface.minus_facet_marker,
                plus_facet_marker: iface.plus_facet_marker.unwrap_or(0),
                reserved0: 0,
                unit_normal: iface.unit_normal,
                facet_count: iface.facet_count,
                minus_facet_nodes: st.minus_nodes.as_ptr(),
                minus_facet_nodes_len: st.minus_nodes.len() as u64,
                plus_facet_nodes: if st.plus_nodes.is_empty() {
                    std::ptr::null()
                } else {
                    st.plus_nodes.as_ptr()
                },
                plus_facet_nodes_len: st.plus_nodes.len() as u64,
                facet_areas_m2: if st.areas.is_empty() {
                    std::ptr::null()
                } else {
                    st.areas.as_ptr()
                },
                facet_areas_m2_len: st.areas.len() as u64,
                total_area_m2: iface.area_m2,
                max_in_plane_offset_m: iface.max_in_plane_offset_m,
            });
        }

        let mut pair_body_a = Vec::with_capacity(cert.body_separation_pairs.len());
        let mut pair_body_b = Vec::with_capacity(cert.body_separation_pairs.len());
        let mut pair_min_gap_m = Vec::with_capacity(cert.body_separation_pairs.len());
        let mut pair_contact_state = Vec::with_capacity(cert.body_separation_pairs.len());
        let mut pair_shared_node_count = Vec::with_capacity(cert.body_separation_pairs.len());
        let mut pair_spacer_index = Vec::with_capacity(cert.body_separation_pairs.len());
        let mut pair_interface_index = Vec::with_capacity(cert.body_separation_pairs.len());

        for pair in &cert.body_separation_pairs {
            let ba = *body_index_by_object
                .get(pair.body_a.as_str())
                .ok_or_else(|| RunError {
                    message: format!(
                        "mixed-body v3 separation pair references unknown body '{}'",
                        pair.body_a
                    ),
                })?;
            let bb = *body_index_by_object
                .get(pair.body_b.as_str())
                .ok_or_else(|| RunError {
                    message: format!(
                        "mixed-body v3 separation pair references unknown body '{}'",
                        pair.body_b
                    ),
                })?;
            let (a, b) = if ba < bb { (ba, bb) } else { (bb, ba) };
            let state = match pair.contact_state.as_str() {
                "separated" => ffi::FULLMAG_FEM_MIXED_BODY_V3_CONTACT_SEPARATED,
                "spacer_coupled" => ffi::FULLMAG_FEM_MIXED_BODY_V3_CONTACT_SPACER_COUPLED,
                "touching_conformal" => ffi::FULLMAG_FEM_MIXED_BODY_V3_CONTACT_TOUCHING_CONFORMAL,
                "touching_split_interface" => {
                    ffi::FULLMAG_FEM_MIXED_BODY_V3_CONTACT_TOUCHING_SPLIT_INTERFACE
                }
                other => {
                    return Err(RunError {
                        message: format!(
                            "mixed-body v3 pair contact_state '{other}' is unsupported"
                        ),
                    });
                }
            };
            let sp_idx = match pair.spacer_id.as_deref() {
                Some(id) => *spacer_index_by_id.get(id).ok_or_else(|| RunError {
                    message: format!(
                        "mixed-body v3 pair references unknown spacer_id '{id}'"
                    ),
                })?,
                None if pair.contact_state == "spacer_coupled" => cert
                    .spacer_regions
                    .iter()
                    .enumerate()
                    .find(|(_, sp)| {
                        (sp.lower_object_id == pair.body_a && sp.upper_object_id == pair.body_b)
                            || (sp.lower_object_id == pair.body_b
                                && sp.upper_object_id == pair.body_a)
                    })
                    .map(|(idx, _)| idx as u32)
                    .unwrap_or(u32::MAX),
                None => u32::MAX,
            };
            let if_idx = match pair.interface_marker_name.as_deref() {
                Some(name) => *iface_index_by_name.get(name).ok_or_else(|| RunError {
                    message: format!(
                        "mixed-body v3 pair references unknown interface_marker_name '{name}'"
                    ),
                })?,
                None if sp_idx != u32::MAX => cert
                    .spacer_regions
                    .get(sp_idx as usize)
                    .and_then(|sp| iface_index_by_name.get(sp.interface_marker_name.as_str()))
                    .copied()
                    .unwrap_or(u32::MAX),
                None => u32::MAX,
            };
            pair_body_a.push(a);
            pair_body_b.push(b);
            pair_min_gap_m.push(pair.min_gap_m);
            pair_contact_state.push(state);
            pair_shared_node_count.push(pair.shared_node_count);
            pair_spacer_index.push(sp_idx);
            pair_interface_index.push(if_idx);
        }

        let mut tie_pairs = Vec::with_capacity(cert.scalar_potential_tie_pairs.len() * 2);
        for &[u, v] in &cert.scalar_potential_tie_pairs {
            tie_pairs.push(u);
            tie_pairs.push(v);
        }

        let scaled_jacobian_p05 = cert
            .scaled_jacobian_p05_by_family
            .values()
            .copied()
            .fold(f64::INFINITY, f64::min);
        let has_airbox = i32::from(
            cert.air_volume_m3 > 0.0
                || matches!(
                    plan.domain_mesh_mode,
                    fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir
                ),
        );

        Ok(Some(Self {
            body_markers,
            body_material_basis,
            body_node_offsets,
            body_node_indices,
            spacer_kind,
            spacer_lower_body_index,
            spacer_upper_body_index,
            spacer_element_offsets,
            spacer_element_indices,
            pair_body_a,
            pair_body_b,
            pair_min_gap_m,
            pair_contact_state,
            pair_shared_node_count,
            pair_spacer_index,
            pair_interface_index,
            tie_pairs,
            _iface_storage: iface_storage,
            interfaces,
            scaled_jacobian_p05: if scaled_jacobian_p05.is_finite() {
                scaled_jacobian_p05
            } else {
                0.0
            },
            has_airbox,
        }))
    }

    fn descriptor(&self) -> ffi::fullmag_fem_mixed_body_certificate_v3 {
        ffi::fullmag_fem_mixed_body_certificate_v3 {
            prefix: ffi::FullmagAbiPrefixV1::new(
                std::mem::size_of::<ffi::fullmag_fem_mixed_body_certificate_v3>(),
                0,
            ),
            body_count: self.body_markers.len() as u64,
            body_markers: self.body_markers.as_ptr(),
            body_material_basis: self.body_material_basis.as_ptr(),
            body_node_offsets: self.body_node_offsets.as_ptr(),
            body_node_offsets_len: self.body_node_offsets.len() as u64,
            body_node_indices: self.body_node_indices.as_ptr(),
            body_node_index_count: self.body_node_indices.len() as u64,
            spacer_count: self.spacer_kind.len() as u64,
            spacer_kind: if self.spacer_kind.is_empty() {
                std::ptr::null()
            } else {
                self.spacer_kind.as_ptr()
            },
            spacer_lower_body_index: if self.spacer_lower_body_index.is_empty() {
                std::ptr::null()
            } else {
                self.spacer_lower_body_index.as_ptr()
            },
            spacer_upper_body_index: if self.spacer_upper_body_index.is_empty() {
                std::ptr::null()
            } else {
                self.spacer_upper_body_index.as_ptr()
            },
            spacer_element_offsets: if self.spacer_kind.is_empty() {
                std::ptr::null()
            } else {
                self.spacer_element_offsets.as_ptr()
            },
            spacer_element_offsets_len: if self.spacer_kind.is_empty() {
                0
            } else {
                self.spacer_element_offsets.len() as u64
            },
            spacer_element_indices: if self.spacer_element_indices.is_empty() {
                std::ptr::null()
            } else {
                self.spacer_element_indices.as_ptr()
            },
            spacer_element_index_count: self.spacer_element_indices.len() as u64,
            pair_count: self.pair_body_a.len() as u64,
            pair_body_a: if self.pair_body_a.is_empty() {
                std::ptr::null()
            } else {
                self.pair_body_a.as_ptr()
            },
            pair_body_b: if self.pair_body_b.is_empty() {
                std::ptr::null()
            } else {
                self.pair_body_b.as_ptr()
            },
            pair_min_gap_m: if self.pair_min_gap_m.is_empty() {
                std::ptr::null()
            } else {
                self.pair_min_gap_m.as_ptr()
            },
            pair_contact_state: if self.pair_contact_state.is_empty() {
                std::ptr::null()
            } else {
                self.pair_contact_state.as_ptr()
            },
            pair_shared_node_count: if self.pair_shared_node_count.is_empty() {
                std::ptr::null()
            } else {
                self.pair_shared_node_count.as_ptr()
            },
            pair_spacer_index: if self.pair_spacer_index.is_empty() {
                std::ptr::null()
            } else {
                self.pair_spacer_index.as_ptr()
            },
            pair_interface_index: if self.pair_interface_index.is_empty() {
                std::ptr::null()
            } else {
                self.pair_interface_index.as_ptr()
            },
            tie_pair_count: (self.tie_pairs.len() / 2) as u64,
            tie_pairs: if self.tie_pairs.is_empty() {
                std::ptr::null()
            } else {
                self.tie_pairs.as_ptr()
            },
            tie_pairs_len: self.tie_pairs.len() as u64,
            interface_count: self.interfaces.len() as u64,
            interfaces: if self.interfaces.is_empty() {
                std::ptr::null()
            } else {
                self.interfaces.as_ptr()
            },
            scaled_jacobian_p05: self.scaled_jacobian_p05,
            has_airbox: self.has_airbox,
            reserved: 0,
        }
    }
}

pub(super) fn session_key_signature(plan: &FemPlanIR) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    let mix = |acc: &mut u64, v: u64| {
        *acc ^= v;
        *acc = acc.wrapping_mul(0x100000001b3);
    };
    if let Some(mtj) = plan.mtj_interfaces.as_ref() {
        mix(&mut h, 1);
        mix(&mut h, mtj.interlayer_couplings.len() as u64);
        for c in &mtj.interlayer_couplings {
            mix(&mut h, c.j1_j_per_m2.to_bits());
            mix(&mut h, c.j2_j_per_m2.to_bits());
            if let Some(map) = c.spacer.as_ref().and_then(|s| s.spatial.as_ref()) {
                for b in map.map_sha256.bytes().chain(map.law_sha256.bytes()).chain(map.samples_sha256.bytes()) {
                    mix(&mut h, u64::from(b));
                }
            }
            for area in &c.facet_areas_m2 {
                mix(&mut h, area.to_bits());
            }
            if let Some(spacer) = &c.spacer {
                for z in spacer.z_bounds_m {
                    mix(&mut h, z.to_bits());
                }
                for key in [&spacer.object_id, &spacer.geometry_id, &spacer.material,
                            &spacer.lower_object_id, &spacer.upper_object_id] {
                    mix(&mut h, key.len() as u64);
                    for byte in key.bytes() {
                        mix(&mut h, u64::from(byte));
                    }
                }
                mix(&mut h, spacer.prism_count as u64);
            }
            mix(&mut h, c.minus_facet_nodes.len() as u64);
            for &[a, b, d] in &c.minus_facet_nodes {
                mix(&mut h, u64::from(a));
                mix(&mut h, u64::from(b));
                mix(&mut h, u64::from(d));
            }
            for &[a, b, d] in &c.plus_facet_nodes {
                mix(&mut h, u64::from(a));
                mix(&mut h, u64::from(b));
                mix(&mut h, u64::from(d));
            }
        }
        mix(&mut h, mtj.exchange_bias_interfaces.len() as u64);
        for e in &mtj.exchange_bias_interfaces {
            mix(&mut h, e.j_eb_j_per_m2.to_bits());
            mix(&mut h, e.k_rot_j_per_m2.to_bits());
            for v in e.direction_unit {
                mix(&mut h, v.to_bits());
            }
            mix(&mut h, e.facet_nodes.len() as u64);
            for &[a, b, d] in &e.facet_nodes {
                mix(&mut h, u64::from(a));
                mix(&mut h, u64::from(b));
                mix(&mut h, u64::from(d));
            }
        }
        mix(&mut h, mtj.interfacial_anisotropies.len() as u64);
        for a in &mtj.interfacial_anisotropies {
            mix(&mut h, a.k_s_j_per_m2.to_bits());
            mix(&mut h, a.vcma_xi_j_per_v_m.to_bits());
            mix(&mut h, a.barrier_thickness_m.unwrap_or(0.0).to_bits());
            mix(&mut h, a.prescribed_delta_phi_v.unwrap_or(0.0).to_bits());
            for v in a.normal_unit {
                mix(&mut h, v.to_bits());
            }
            mix(&mut h, a.facet_nodes.len() as u64);
            for &[n0, n1, n2] in &a.facet_nodes {
                mix(&mut h, u64::from(n0));
                mix(&mut h, u64::from(n1));
                mix(&mut h, u64::from(n2));
            }
        }
        if let Some(tr) = mtj.tunnel_transport.as_ref() {
            mix(&mut h, 5);
            mix(&mut h, tr.minus_terminal_potential_v.to_bits());
            mix(&mut h, tr.plus_terminal_potential_v.to_bits());
            mix(&mut h, u64::from(tr.enable_interface_stt));
            mix(&mut h, u64::from(tr.bind_vcma_voltage_view));
            mix(&mut h, tr.tunnel_barriers.len() as u64);
            for tb in &tr.tunnel_barriers {
                mix(&mut h, tb.g_p_s_per_m2.to_bits());
                mix(&mut h, tb.g_ap_s_per_m2.to_bits());
                mix(&mut h, tb.torkance_dl_a1.to_bits());
                mix(&mut h, tb.torkance_dl_a2.to_bits());
                mix(&mut h, tb.torkance_fl_b0.to_bits());
                mix(&mut h, tb.torkance_fl_b1.to_bits());
                mix(&mut h, tb.torkance_fl_b2.to_bits());
                mix(&mut h, tb.v_breakdown_v.to_bits());
                mix(&mut h, u64::from(tb.reaction_on_reference));
            }
        }
    }
    if let Some(ms_dg0) = effective_ms_element_field(plan) {
        mix(&mut h, 3);
        mix(&mut h, ms_dg0.len() as u64);
        for &v in ms_dg0 {
            mix(&mut h, v.to_bits());
        }
    }
    if let Some(a_dg0) = effective_a_element_field(plan) {
        mix(&mut h, 4);
        mix(&mut h, a_dg0.len() as u64);
        for &v in a_dg0 {
            mix(&mut h, v.to_bits());
        }
    }
    if let Some(cert) = plan
        .mesh_build_report
        .as_ref()
        .and_then(|r| r.mixed_layer_topology_certificate_v3.as_ref())
    {
        mix(&mut h, 2);
        for b in cert.certificate_digest.bytes() {
            mix(&mut h, u64::from(b));
        }
    }
    h
}

pub(super) fn configure_from_plan(
    handle: *mut ffi::fullmag_fem_backend,
    plan: &FemPlanIR,
) -> Result<(), RunError> {
    if !plan_has_mtj_interfaces(plan) && !plan_has_v3_certificate(plan) {
        return Ok(());
    }

    let packed_cert = PackedMixedCertificateV3::from_plan(plan)?;
    let cert_desc = packed_cert.as_ref().map(PackedMixedCertificateV3::descriptor);

    let mut iec_minus_storage = Vec::<Vec<u32>>::new();
    let mut iec_plus_storage = Vec::<Vec<u32>>::new();
    let mut iec_descs = Vec::<ffi::fullmag_fem_mtj_interlayer_coupling_desc_v1>::new();

    let mut eb_nodes_storage = Vec::<Vec<u32>>::new();
    let mut eb_descs = Vec::<ffi::fullmag_fem_mtj_exchange_bias_desc_v1>::new();

    let mut ipma_nodes_storage = Vec::<Vec<u32>>::new();
    let mut ipma_static_dphi_storage = Vec::<Vec<f64>>::new();
    let mut ipma_descs = Vec::<ffi::fullmag_fem_mtj_interfacial_anisotropy_desc_v1>::new();

    if let Some(mtj) = plan.mtj_interfaces.as_ref() {
        for iec in &mtj.interlayer_couplings {
            let mut m_flat = Vec::with_capacity(iec.minus_facet_nodes.len() * 3);
            let mut p_flat = Vec::with_capacity(iec.plus_facet_nodes.len() * 3);
            for &[a, b, c] in &iec.minus_facet_nodes {
                m_flat.extend_from_slice(&[a, b, c]);
            }
            for &[a, b, c] in &iec.plus_facet_nodes {
                p_flat.extend_from_slice(&[a, b, c]);
            }
            iec_minus_storage.push(m_flat);
            iec_plus_storage.push(p_flat);
            let m_ref = iec_minus_storage.last().unwrap();
            let p_ref = iec_plus_storage.last().unwrap();
            iec_descs.push(ffi::fullmag_fem_mtj_interlayer_coupling_desc_v1 {
                prefix: ffi::FullmagAbiPrefixV1::new(
                    std::mem::size_of::<ffi::fullmag_fem_mtj_interlayer_coupling_desc_v1>(),
                    ffi::FULLMAG_MTJ_FEAT_INTERLAYER_EXCHANGE,
                ),
                j1_j_per_m2: iec.j1_j_per_m2,
                j2_j_per_m2: iec.j2_j_per_m2,
                pair_count: iec.minus_facet_nodes.len() as u64,
                minus_nodes: m_ref.as_ptr(),
                minus_nodes_len: m_ref.len() as u64,
                plus_nodes: p_ref.as_ptr(),
                plus_nodes_len: p_ref.len() as u64,
                facet_areas_m2: iec.facet_areas_m2.as_ptr(),
                facet_areas_m2_len: iec.facet_areas_m2.len() as u64,
            });
        }

        for eb in &mtj.exchange_bias_interfaces {
            let mut f_flat = Vec::with_capacity(eb.facet_nodes.len() * 3);
            for &[a, b, c] in &eb.facet_nodes {
                f_flat.extend_from_slice(&[a, b, c]);
            }
            eb_nodes_storage.push(f_flat);
            let f_ref = eb_nodes_storage.last().unwrap();
            eb_descs.push(ffi::fullmag_fem_mtj_exchange_bias_desc_v1 {
                prefix: ffi::FullmagAbiPrefixV1::new(
                    std::mem::size_of::<ffi::fullmag_fem_mtj_exchange_bias_desc_v1>(),
                    ffi::FULLMAG_MTJ_FEAT_EXCHANGE_BIAS,
                ),
                af_model: ffi::FULLMAG_FEM_EXCHANGE_BIAS_AF_STATIC_UNIDIRECTIONAL,
                reserved: 0,
                j_eb_j_per_m2: eb.j_eb_j_per_m2,
                k_rot_j_per_m2: eb.k_rot_j_per_m2,
                direction: eb.direction_unit,
                facet_count: eb.facet_nodes.len() as u64,
                facet_nodes: f_ref.as_ptr(),
                facet_nodes_len: f_ref.len() as u64,
                facet_areas_m2: eb.facet_areas_m2.as_ptr(),
                facet_areas_m2_len: eb.facet_areas_m2.len() as u64,
            });
        }

        for ipma in &mtj.interfacial_anisotropies {
            let mut f_flat = Vec::with_capacity(ipma.facet_nodes.len() * 3);
            for &[a, b, c] in &ipma.facet_nodes {
                f_flat.extend_from_slice(&[a, b, c]);
            }
            let dphi_vec = if let Some(val) = ipma.prescribed_delta_phi_v {
                vec![val; ipma.facet_nodes.len()]
            } else {
                Vec::new()
            };
            ipma_nodes_storage.push(f_flat);
            ipma_static_dphi_storage.push(dphi_vec);
            let f_ref = ipma_nodes_storage.last().unwrap();
            let dphi_ref = ipma_static_dphi_storage.last().unwrap();
            ipma_descs.push(ffi::fullmag_fem_mtj_interfacial_anisotropy_desc_v1 {
                prefix: ffi::FullmagAbiPrefixV1::new(
                    std::mem::size_of::<ffi::fullmag_fem_mtj_interfacial_anisotropy_desc_v1>(),
                    ffi::FULLMAG_MTJ_FEAT_IPMA_VCMA,
                ),
                ks0_j_per_m2: ipma.k_s_j_per_m2,
                xi_vcma_j_per_vm: ipma.vcma_xi_j_per_v_m,
                barrier_thickness_m: ipma.barrier_thickness_m.unwrap_or(0.0),
                normal: ipma.normal_unit,
                facet_count: ipma.facet_nodes.len() as u64,
                facet_nodes: f_ref.as_ptr(),
                facet_nodes_len: f_ref.len() as u64,
                facet_areas_m2: ipma.facet_areas_m2.as_ptr(),
                facet_areas_m2_len: ipma.facet_areas_m2.len() as u64,
                static_delta_phi_per_facet: if dphi_ref.is_empty() {
                    std::ptr::null()
                } else {
                    dphi_ref.as_ptr()
                },
                static_delta_phi_len: dphi_ref.len() as u64,
                m_dependent_nonvariational: i32::from(
                    ipma.tunnel_barrier_id.is_some() && ipma.vcma_xi_j_per_v_m != 0.0,
                ),
                reserved: 0,
            });
        }
    }

    let mut cfg_features = 0_u64;
    if !iec_descs.is_empty() {
        cfg_features |= ffi::FULLMAG_MTJ_FEAT_INTERLAYER_EXCHANGE;
    }
    if !eb_descs.is_empty() {
        cfg_features |= ffi::FULLMAG_MTJ_FEAT_EXCHANGE_BIAS;
    }
    if !ipma_descs.is_empty() {
        cfg_features |= ffi::FULLMAG_MTJ_FEAT_IPMA_VCMA;
    }

    let cfg = ffi::fullmag_fem_mtj_interfaces_config_v1 {
        prefix: ffi::FullmagAbiPrefixV1::new(
            std::mem::size_of::<ffi::fullmag_fem_mtj_interfaces_config_v1>(),
            cfg_features,
        ),
        iec_count: iec_descs.len() as u64,
        iec_terms: if iec_descs.is_empty() {
            std::ptr::null()
        } else {
            iec_descs.as_ptr()
        },
        eb_count: eb_descs.len() as u64,
        eb_terms: if eb_descs.is_empty() {
            std::ptr::null()
        } else {
            eb_descs.as_ptr()
        },
        ipma_count: ipma_descs.len() as u64,
        ipma_terms: if ipma_descs.is_empty() {
            std::ptr::null()
        } else {
            ipma_descs.as_ptr()
        },
        mixed_certificate_v3: cert_desc
            .as_ref()
            .map_or(std::ptr::null(), |d| d as *const _),
        barrier_voltage_view: std::ptr::null(),
        refresh_effective_fields: if plan
            .mtj_interfaces
            .as_ref()
            .is_some_and(|m| m.tunnel_transport.is_some())
        {
            0
        } else {
            1
        },
        reserved: 0,
    };

    let terms = plan.mtj_interfaces.as_ref()
        .map_or(&[][..], |m| m.interlayer_couplings.as_slice());
    let samples = crate::iec_samples::pack(6, terms.iter().map(|c| (
        c.facet_areas_m2.len(), c.j1_j_per_m2, c.j2_j_per_m2,
        c.local_samples.as_slice(), c.spacer.as_ref(),
    )))?;
    let rc = unsafe {
        if let Some(local) = &samples {
            ffi::fullmag_fem_mtj_configure_interfaces_v2(
                handle, &cfg, local.j1.len() as u64, local.j1.as_ptr(), local.j2.as_ptr(),
            )
        } else {
            ffi::fullmag_fem_mtj_configure_interfaces_v1(handle, &cfg)
        }
    };
    if rc != ffi::FULLMAG_FEM_OK {
        let msg = unsafe {
            let err = ffi::fullmag_fem_backend_last_error(handle);
            if !err.is_null() {
                CStr::from_ptr(err).to_string_lossy().to_string()
            } else {
                "FEM MTJ interface configuration failed".to_string()
            }
        };
        return Err(RunError { message: msg });
    }
    Ok(())
}

#[allow(dead_code)]
pub(super) fn variational_energy_joules(
    handle: *mut ffi::fullmag_fem_backend,
) -> Result<f64, RunError> {
    let mut state = ffi::fullmag_fem_mtj_interfaces_state_v1 {
        prefix: ffi::FullmagAbiPrefixV1::new(
            std::mem::size_of::<ffi::fullmag_fem_mtj_interfaces_state_v1>(),
            0,
        ),
        ..Default::default()
    };
    let rc = unsafe { ffi::fullmag_fem_mtj_query_interfaces_state_v1(handle, &mut state) };
    if rc != ffi::FULLMAG_FEM_OK {
        let msg = unsafe {
            let err = ffi::fullmag_fem_backend_last_error(handle);
            if !err.is_null() {
                CStr::from_ptr(err).to_string_lossy().to_string()
            } else {
                "fullmag_fem_mtj_query_interfaces_state_v1 failed".to_string()
            }
        };
        return Err(RunError { message: msg });
    }
    Ok(state.variational_energy_j)
}
