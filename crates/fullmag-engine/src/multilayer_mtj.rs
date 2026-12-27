//! Multilayer MTJ interface interactions (IEC, exchange bias, interfacial PMA) for CPU reference
//! evaluation and snapshot/energy accounting parity.

use crate::MU0;
use fullmag_ir::{
    ResolvedFdmExchangeBiasIR, ResolvedFdmInterfacialAnisotropyIR,
    ResolvedFdmInterlayerCouplingIR,
};

/// Read-only per-layer state view consumed by multilayer MTJ interface evaluators.
#[derive(Clone, Copy)]
pub struct MtjLayerView<'a> {
    pub magnetization: &'a [[f64; 3]],
    pub active_mask: Option<&'a [bool]>,
    pub ms_scalar: f64,
    pub ms_field: Option<&'a [f64]>,
    pub cell_volume_m3: f64,
}

impl<'a> MtjLayerView<'a> {
    #[inline]
    fn is_active(&self, cell: usize) -> bool {
        self.active_mask
            .is_none_or(|mask| mask.get(cell).copied().unwrap_or(false))
    }

    #[inline]
    fn ms_at(&self, cell: usize) -> f64 {
        self.ms_field
            .and_then(|field| field.get(cell).copied())
            .unwrap_or(self.ms_scalar)
    }
}

/// Output fields (A/m per layer) and energy deltas (J per layer) from MTJ interface terms.
#[derive(Debug, Clone, Default)]
pub struct MtjMultilayerAccumulation {
    pub fields: Vec<Vec<[f64; 3]>>,
    pub exchange_energy_delta_j: Vec<f64>,
    pub anisotropy_energy_delta_j: Vec<f64>,
}

/// Live per-face VCMA modulation attached to one entry of `interfacial_anisotropies`.
///
/// Modulates `K_{s,eff}(f) = K_s + vcma_xi_j_per_v_m * (delta_phi_v[f] / barrier_thickness_m)`
/// where `delta_phi_v[f] = Phi^- - Phi^+` [V] is aligned with
/// `interfacial_anisotropies[ipma_index].target_cell_ids`.
#[derive(Debug, Clone, Copy)]
pub struct MtjVcmaModulation<'a> {
    pub ipma_index: usize,
    pub vcma_xi_j_per_v_m: f64,
    pub barrier_thickness_m: f64,
    pub delta_phi_v: &'a [f64],
}

#[inline]
fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Accumulate exact SI variational fields and energies for multilayer IEC ($J_1, J_2$),
/// static unidirectional + rotatable exchange bias ($J_{\mathrm{eb}}, K_{\mathrm{rot}}$), and
/// zero-VCMA interfacial PMA ($K_s$).
pub fn accumulate_multilayer_mtj_fields_and_energies(
    layers: &[MtjLayerView<'_>],
    interlayer_couplings: &[ResolvedFdmInterlayerCouplingIR],
    exchange_bias_interfaces: &[ResolvedFdmExchangeBiasIR],
    interfacial_anisotropies: &[ResolvedFdmInterfacialAnisotropyIR],
) -> MtjMultilayerAccumulation {
    accumulate_multilayer_mtj_fields_and_energies_with_vcma(
        layers,
        interlayer_couplings,
        exchange_bias_interfaces,
        interfacial_anisotropies,
        None,
    )
}

/// Accumulate exact SI variational fields and energies for multilayer IEC ($J_1, J_2$),
/// static unidirectional + rotatable exchange bias ($J_{\mathrm{eb}}, K_{\mathrm{rot}}$), and
/// interfacial PMA ($K_s$) with optional live per-face VCMA modulation
/// ($\Delta K_s = \xi_{\mathrm{VCMA}} \Delta\Phi_f / t_b$).
pub fn accumulate_multilayer_mtj_fields_and_energies_with_vcma(
    layers: &[MtjLayerView<'_>],
    interlayer_couplings: &[ResolvedFdmInterlayerCouplingIR],
    exchange_bias_interfaces: &[ResolvedFdmExchangeBiasIR],
    interfacial_anisotropies: &[ResolvedFdmInterfacialAnisotropyIR],
    vcma_modulations: Option<&[MtjVcmaModulation<'_>]>,
) -> MtjMultilayerAccumulation {
    let mut out = MtjMultilayerAccumulation {
        fields: layers
            .iter()
            .map(|layer| vec![[0.0; 3]; layer.magnetization.len()])
            .collect(),
        exchange_energy_delta_j: vec![0.0; layers.len()],
        anisotropy_energy_delta_j: vec![0.0; layers.len()],
    };

    visit_mtj_interfaces(
        layers,
        interlayer_couplings,
        exchange_bias_interfaces,
        interfacial_anisotropies,
        vcma_modulations,
        Some(&mut out),
        |_, _, _| {},
    );
    out
}

/// Visit interface energy in joules per native cell without forming the effective field.
/// Each side receives half the two-body coupling energy, matching the layer totals.
pub fn visit_multilayer_mtj_face_energies(
    layers: &[MtjLayerView<'_>],
    interlayer_couplings: &[ResolvedFdmInterlayerCouplingIR],
    exchange_bias_interfaces: &[ResolvedFdmExchangeBiasIR],
    interfacial_anisotropies: &[ResolvedFdmInterfacialAnisotropyIR],
    vcma_modulations: Option<&[MtjVcmaModulation<'_>]>,
    add_energy: impl FnMut(usize, usize, f64),
) {
    visit_mtj_interfaces(
        layers,
        interlayer_couplings,
        exchange_bias_interfaces,
        interfacial_anisotropies,
        vcma_modulations,
        None,
        add_energy,
    );
}

fn visit_mtj_interfaces(
    layers: &[MtjLayerView<'_>],
    interlayer_couplings: &[ResolvedFdmInterlayerCouplingIR],
    exchange_bias_interfaces: &[ResolvedFdmExchangeBiasIR],
    interfacial_anisotropies: &[ResolvedFdmInterfacialAnisotropyIR],
    vcma_modulations: Option<&[MtjVcmaModulation<'_>]>,
    mut out: Option<&mut MtjMultilayerAccumulation>,
    mut add_energy: impl FnMut(usize, usize, f64),
) {
    for iec in interlayer_couplings {
        let li = iec.lower_layer_index as usize;
        let ui = iec.upper_layer_index as usize;
        if li >= layers.len() || ui >= layers.len() || li == ui {
            continue;
        }
        if iec.local_samples.is_empty() && iec.j1_j_per_m2 == 0.0 && iec.j2_j_per_m2 == 0.0 {
            continue;
        }
        let lower_view = &layers[li];
        let upper_view = &layers[ui];
        let mut pair_energy = 0.0;
        for (i, ((&cl_u32, &cu_u32), &area)) in iec
            .lower_cell_ids
            .iter()
            .zip(iec.upper_cell_ids.iter())
            .zip(iec.face_areas_m2.iter())
            .enumerate()
        {
            let (j1, j2) = if iec.local_samples.is_empty() {
                (iec.j1_j_per_m2, iec.j2_j_per_m2)
            } else {
                let s = &iec.local_samples[i];
                (s.j1_j_per_m2, s.j2_j_per_m2)
            };
            let cl = cl_u32 as usize;
            let cu = cu_u32 as usize;
            if cl >= lower_view.magnetization.len() || cu >= upper_view.magnetization.len() {
                continue;
            }
            if !lower_view.is_active(cl) || !upper_view.is_active(cu) {
                continue;
            }
            let ms_l = lower_view.ms_at(cl);
            let ms_u = upper_view.ms_at(cu);
            if ms_l <= 0.0 || ms_u <= 0.0 {
                continue;
            }
            let ml = lower_view.magnetization[cl];
            let mu = upper_view.magnetization[cu];
            // Match the CUDA IEC dot product and single rounding of the
            // derivative. Near J1 + 2 J2 c = 0 the residual can be one ulp
            // of J1, so a rounded product before the sum is not equivalent.
            let m_dot = ml[2].mul_add(mu[2], ml[1].mul_add(mu[1], ml[0] * mu[0]));
            let face_energy = -area * (j1 * m_dot + j2 * m_dot * m_dot);
            add_energy(li, cl, 0.5 * face_energy);
            add_energy(ui, cu, 0.5 * face_energy);
            let Some(out) = out.as_deref_mut() else {
                continue;
            };
            pair_energy += face_energy;

            let d_coeff = area * (2.0 * j2).mul_add(m_dot, j1);
            let scale_l = d_coeff / (MU0 * ms_l * lower_view.cell_volume_m3);
            let scale_u = d_coeff / (MU0 * ms_u * upper_view.cell_volume_m3);

            out.fields[li][cl][0] += scale_l * mu[0];
            out.fields[li][cl][1] += scale_l * mu[1];
            out.fields[li][cl][2] += scale_l * mu[2];

            out.fields[ui][cu][0] += scale_u * ml[0];
            out.fields[ui][cu][1] += scale_u * ml[1];
            out.fields[ui][cu][2] += scale_u * ml[2];
        }
        if let Some(out) = out.as_deref_mut() {
            out.exchange_energy_delta_j[li] += 0.5 * pair_energy;
            out.exchange_energy_delta_j[ui] += 0.5 * pair_energy;
        }
    }

    for eb in exchange_bias_interfaces {
        let li = eb.target_layer_index as usize;
        if li >= layers.len() || (eb.j_eb_j_per_m2 == 0.0 && eb.k_rot_j_per_m2 == 0.0) {
            continue;
        }
        let view = &layers[li];
        let p = eb.direction_unit;
        let mut eb_energy = 0.0;
        for (&cell_u32, &area) in eb.target_cell_ids.iter().zip(eb.face_areas_m2.iter()) {
            let cell = cell_u32 as usize;
            if cell >= view.magnetization.len() || !view.is_active(cell) {
                continue;
            }
            let ms = view.ms_at(cell);
            if ms <= 0.0 {
                continue;
            }
            let m = view.magnetization[cell];
            let mp = dot3(m, p);
            let face_energy = area * (-eb.j_eb_j_per_m2 * mp - eb.k_rot_j_per_m2 * mp * mp);
            add_energy(li, cell, face_energy);
            let Some(out) = out.as_deref_mut() else {
                continue;
            };
            eb_energy += face_energy;

            let scale = area * (eb.j_eb_j_per_m2 + 2.0 * eb.k_rot_j_per_m2 * mp)
                / (MU0 * ms * view.cell_volume_m3);
            out.fields[li][cell][0] += scale * p[0];
            out.fields[li][cell][1] += scale * p[1];
            out.fields[li][cell][2] += scale * p[2];
        }
        if let Some(out) = out.as_deref_mut() {
            out.exchange_energy_delta_j[li] += eb_energy;
        }
    }

    for (ipma_idx, ipma) in interfacial_anisotropies.iter().enumerate() {
        let li = ipma.target_layer_index as usize;
        let vcma = vcma_modulations
            .and_then(|mods| mods.iter().find(|entry| entry.ipma_index == ipma_idx));
        let vcma_active = vcma.is_some_and(|entry| {
            entry.vcma_xi_j_per_v_m.is_finite()
                && entry.vcma_xi_j_per_v_m != 0.0
                && entry.barrier_thickness_m.is_finite()
                && entry.barrier_thickness_m > 0.0
        });
        if li >= layers.len() || (ipma.k_s_j_per_m2 == 0.0 && !vcma_active) {
            continue;
        }
        let view = &layers[li];
        let n = ipma.normal_unit;
        let mut ipma_energy = 0.0;
        for (face_idx, (&cell_u32, &area)) in ipma
            .target_cell_ids
            .iter()
            .zip(ipma.face_areas_m2.iter())
            .enumerate()
        {
            let cell = cell_u32 as usize;
            if cell >= view.magnetization.len() || !view.is_active(cell) {
                continue;
            }
            let ms = view.ms_at(cell);
            if ms <= 0.0 {
                continue;
            }
            let k_s_eff = if let Some(entry) = vcma.filter(|_| vcma_active) {
                let delta_phi = entry.delta_phi_v.get(face_idx).copied().unwrap_or(0.0);
                if !delta_phi.is_finite() {
                    continue;
                }
                ipma.k_s_j_per_m2
                    + entry.vcma_xi_j_per_v_m * (delta_phi / entry.barrier_thickness_m)
            } else {
                ipma.k_s_j_per_m2
            };
            if k_s_eff == 0.0 {
                continue;
            }
            let m = view.magnetization[cell];
            let mn = dot3(m, n);
            let face_energy = -area * k_s_eff * mn * mn;
            add_energy(li, cell, face_energy);
            let Some(out) = out.as_deref_mut() else {
                continue;
            };
            ipma_energy += face_energy;

            let scale = 2.0 * area * k_s_eff * mn / (MU0 * ms * view.cell_volume_m3);
            out.fields[li][cell][0] += scale * n[0];
            out.fields[li][cell][1] += scale * n[1];
            out.fields[li][cell][2] += scale * n[2];
        }
        if let Some(out) = out.as_deref_mut() {
            out.anisotropy_energy_delta_j[li] += ipma_energy;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn normalize(v: [f64; 3]) -> [f64; 3] {
        let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        [v[0] / n, v[1] / n, v[2] / n]
    }

    fn make_ipma(
        id: &str,
        target_layer_index: u32,
        target_cell_ids: Vec<u32>,
        face_areas_m2: Vec<f64>,
        k_s_j_per_m2: f64,
        normal_unit: [f64; 3],
    ) -> ResolvedFdmInterfacialAnisotropyIR {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "target_layer_index": target_layer_index,
            "target_cell_ids": target_cell_ids,
            "face_areas_m2": face_areas_m2,
            "k_s_j_per_m2": k_s_j_per_m2,
            "normal_unit": normal_unit,
        }))
        .expect("valid ResolvedFdmInterfacialAnisotropyIR test fixture")
    }

    #[test]
    fn mtj_multilayer_energy_gradient_adjacent_to_iec_cancellation() {
        let j = 0.2e-3;
        let area = 1e-16;
        let ms = 1e6;
        let thickness = 4e-9;
        let pair = ResolvedFdmInterlayerCouplingIR {
            coupling_id: "canted".into(),
            lower_layer_index: 0,
            upper_layer_index: 1,
            lower_cell_ids: vec![0],
            upper_cell_ids: vec![0],
            face_areas_m2: vec![area],
            j1_j_per_m2: j,
            j2_j_per_m2: -j,
            local_samples: vec![],
            spacer: None,
        };
        let half = 0.5_f64;
        for c in [f64::from_bits(half.to_bits() - 1), half, f64::from_bits(half.to_bits() + 1)] {
            let spins = [[[1.0, 0.0, 0.0]], [[c, (1.0 - c * c).sqrt(), 0.0]]];
            let layers = spins.each_ref().map(|m| MtjLayerView {
                magnetization: m,
                active_mask: None,
                ms_scalar: ms,
                ms_field: None,
                cell_volume_m3: area * thickness,
            });
            let fields = accumulate_multilayer_mtj_fields_and_energies(
                &layers, std::slice::from_ref(&pair), &[], &[],
            ).fields;
            // Independent factorization. Subtracting these adjacent binary64
            // cosines is exact, including the zero at the canted minimum.
            let expected = -2.0 * j * (c - half) / (MU0 * ms * thickness);
            assert!((fields[1][0][0] - expected).abs() <= 4.0 * f64::EPSILON * expected.abs());
        }
    }

    #[test]
    fn mtj_multilayer_energy_gradient() {
        let m0 = vec![normalize([0.6, 0.7, 0.35]), normalize([-0.2, 0.9, 0.4])];
        let m1 = vec![normalize([-0.3, -0.8, 0.5]), normalize([0.5, -0.4, 0.75])];
        let ms0 = 1.25e6;
        let ms1 = 1.10e6;
        let v0 = 5e-9 * 5e-9 * 2.0e-9;
        let v1 = 5e-9 * 5e-9 * 2.6e-9;
        let area = 25.0e-18;

        let iec = vec![ResolvedFdmInterlayerCouplingIR {
            local_samples: Vec::new(),
            spacer: None,
            coupling_id: "iec".to_string(),
            lower_layer_index: 0,
            upper_layer_index: 1,
            lower_cell_ids: vec![0, 1],
            upper_cell_ids: vec![1, 0],
            face_areas_m2: vec![area, area],
            j1_j_per_m2: -0.65e-3,
            j2_j_per_m2: -0.12e-3,
        }];
        let eb = vec![ResolvedFdmExchangeBiasIR {
            id: "eb".to_string(),
            target_layer_index: 0,
            target_cell_ids: vec![0, 1],
            face_areas_m2: vec![area, area],
            j_eb_j_per_m2: 0.81e-3,
            k_rot_j_per_m2: 0.09e-3,
            direction_unit: [0.0, 1.0, 0.0],
        }];
        let ipma = vec![make_ipma(
            "ipma",
            1,
            vec![0, 1],
            vec![area, area],
            0.45e-3,
            [0.0, 0.0, 1.0],
        )];

        let views = [
            MtjLayerView {
                magnetization: &m0,
                active_mask: None,
                ms_scalar: ms0,
                ms_field: None,
                cell_volume_m3: v0,
            },
            MtjLayerView {
                magnetization: &m1,
                active_mask: None,
                ms_scalar: ms1,
                ms_field: None,
                cell_volume_m3: v1,
            },
        ];
        let mut cell_energies = vec![vec![0.0; m0.len()], vec![0.0; m1.len()]];
        let base = accumulate_multilayer_mtj_fields_and_energies(&views, &iec, &eb, &ipma);
        visit_multilayer_mtj_face_energies(
            &views,
            &iec,
            &eb,
            &ipma,
            None,
            |layer, cell, joules| {
                cell_energies[layer][cell] += joules;
            },
        );
        for (lower, upper) in [(0, 1), (1, 0)] {
            let c = dot3(m0[lower], m1[upper]);
            let half_iec = -0.5 * area * (iec[0].j1_j_per_m2 * c + iec[0].j2_j_per_m2 * c * c);
            let my = m0[lower][1];
            let lower_energy =
                half_iec - area * (eb[0].j_eb_j_per_m2 * my + eb[0].k_rot_j_per_m2 * my * my);
            let upper_energy = half_iec - area * ipma[0].k_s_j_per_m2 * m1[upper][2].powi(2);
            for (actual, expected) in [
                (cell_energies[0][lower], lower_energy),
                (cell_energies[1][upper], upper_energy),
            ] {
                assert!((actual - expected).abs() <= 1e-14 * expected.abs());
            }
        }
        for (i, joules) in cell_energies.iter().enumerate() {
            let expected = base.exchange_energy_delta_j[i] + base.anisotropy_energy_delta_j[i];
            assert!((joules.iter().sum::<f64>() - expected).abs() <= 1e-14 * expected.abs());
        }

        let total_e = |layers_m: [&Vec<[f64; 3]>; 2]| -> f64 {
            let v = [
                MtjLayerView {
                    magnetization: layers_m[0],
                    active_mask: None,
                    ms_scalar: ms0,
                    ms_field: None,
                    cell_volume_m3: v0,
                },
                MtjLayerView {
                    magnetization: layers_m[1],
                    active_mask: None,
                    ms_scalar: ms1,
                    ms_field: None,
                    cell_volume_m3: v1,
                },
            ];
            let mut energy = 0.0;
            visit_multilayer_mtj_face_energies(&v, &iec, &eb, &ipma, None, |_, _, joules| {
                energy += joules
            });
            energy
        };

        let eps = 1.0e-4;
        for (layer_idx, (ms, vol)) in [(ms0, v0), (ms1, v1)].into_iter().enumerate() {
            for cell in 0..2 {
                for comp in 0..3 {
                    let mut p0 = m0.clone();
                    let mut p1 = m1.clone();
                    let mut q0 = m0.clone();
                    let mut q1 = m1.clone();
                    if layer_idx == 0 {
                        p0[cell][comp] += eps;
                        q0[cell][comp] -= eps;
                    } else {
                        p1[cell][comp] += eps;
                        q1[cell][comp] -= eps;
                    }
                    let de_dm = (total_e([&p0, &p1]) - total_e([&q0, &q1])) / (2.0 * eps);
                    let expected_h = -de_dm / (MU0 * ms * vol);
                    let actual_h = base.fields[layer_idx][cell][comp];
                    let scale = expected_h.abs().max(actual_h.abs()).max(1.0);
                    assert!(
                        (actual_h - expected_h).abs() / scale < 1.0e-9,
                        "layer={layer_idx} cell={cell} comp={comp}: actual={actual_h} expected={expected_h}"
                    );
                }
            }
        }
    }

    #[test]
    fn mtj_multilayer_vcma_energy_gradient_and_zero_ks_modulation() {
        let m0 = vec![normalize([0.3, 0.5, 0.8]), normalize([-0.4, 0.6, -0.68])];
        let ms0 = 1.15e6_f64;
        let v0 = 5e-9 * 5e-9 * 2.0e-9;
        let area = 25.0e-18;
        let delta_phi = [0.42_f64, -0.25_f64];
        let xi = 60.0e-15_f64; // 60 fJ/(V*m)
        let t_b = 1.0e-9_f64;

        // Exercise zero base K_s so VCMA modulation alone drives the interfacial term.
        let ipma = vec![make_ipma(
            "ipma_vcma",
            0,
            vec![0, 1],
            vec![area, area],
            0.0,
            [0.0, 0.0, 1.0],
        )];
        let vcma = [MtjVcmaModulation {
            ipma_index: 0,
            vcma_xi_j_per_v_m: xi,
            barrier_thickness_m: t_b,
            delta_phi_v: &delta_phi,
        }];

        let view = [MtjLayerView {
            magnetization: &m0,
            active_mask: None,
            ms_scalar: ms0,
            ms_field: None,
            cell_volume_m3: v0,
        }];
        let none_acc =
            accumulate_multilayer_mtj_fields_and_energies_with_vcma(&view, &[], &[], &ipma, None);
        let legacy_acc = accumulate_multilayer_mtj_fields_and_energies(&view, &[], &[], &ipma);
        assert_eq!(none_acc.fields, legacy_acc.fields);
        assert_eq!(
            none_acc.anisotropy_energy_delta_j,
            legacy_acc.anisotropy_energy_delta_j
        );

        let base = accumulate_multilayer_mtj_fields_and_energies_with_vcma(
            &view,
            &[],
            &[],
            &ipma,
            Some(&vcma),
        );
        let expected_e: f64 = (0..2)
            .map(|i| -area * (xi * delta_phi[i] / t_b) * m0[i][2] * m0[i][2])
            .sum();
        assert!(
            (base.anisotropy_energy_delta_j[0] - expected_e).abs()
                <= expected_e.abs().max(1.0) * 1.0e-13
        );

        let eps = 1.0e-5_f64;
        for cell in 0..2 {
            for comp in 0..3 {
                let mut mp = m0.clone();
                let mut mq = m0.clone();
                mp[cell][comp] += eps;
                mq[cell][comp] -= eps;
                let vp = [MtjLayerView {
                    magnetization: &mp,
                    active_mask: None,
                    ms_scalar: ms0,
                    ms_field: None,
                    cell_volume_m3: v0,
                }];
                let vq = [MtjLayerView {
                    magnetization: &mq,
                    active_mask: None,
                    ms_scalar: ms0,
                    ms_field: None,
                    cell_volume_m3: v0,
                }];
                let ep = accumulate_multilayer_mtj_fields_and_energies_with_vcma(
                    &vp,
                    &[],
                    &[],
                    &ipma,
                    Some(&vcma),
                )
                .anisotropy_energy_delta_j[0];
                let eq = accumulate_multilayer_mtj_fields_and_energies_with_vcma(
                    &vq,
                    &[],
                    &[],
                    &ipma,
                    Some(&vcma),
                )
                .anisotropy_energy_delta_j[0];
                let expected_h = -((ep - eq) / (2.0 * eps)) / (MU0 * ms0 * v0);
                let actual_h = base.fields[0][cell][comp];
                let scale = expected_h.abs().max(actual_h.abs()).max(1.0);
                assert!(
                    (actual_h - expected_h).abs() / scale < 1.0e-9,
                    "vcma cell={cell} comp={comp}: actual={actual_h} expected={expected_h}"
                );
            }
        }
    }
}
