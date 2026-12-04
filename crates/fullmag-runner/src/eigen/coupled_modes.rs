//! Serialization of the unscaled magnetoelastic eigenvectors returned by the native pencils.
use crate::{AuxiliaryArtifact, RunError};
use serde_json::{json, Value};

fn error(message: impl Into<String>) -> RunError {
    RunError { message: message.into() }
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a.into_iter().zip(b).map(|(x, y)| x * y).sum()
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn unit(v: [f64; 3]) -> [f64; 3] {
    let n = dot(v, v).sqrt();
    v.map(|x| x / n)
}

fn perpendicular(reference: [f64; 3], m: [f64; 3]) -> [f64; 3] {
    let projection = dot(reference, m);
    unit(std::array::from_fn(|i| reference[i] - projection * m[i]))
}

#[derive(Clone, Copy)]
enum Frame { Fem, Fdm }

fn cartesian_mode(m0: &[[f64; 3]], q: &[f64], frame: Frame) -> Result<Vec<f64>, RunError> {
    if q.len() % 4 != 0 || (!m0.is_empty() && m0.len() != q.len() / 4) {
        return Err(error("Native tangent field does not match the equilibrium node count"));
    }
    let mut cartesian = Vec::with_capacity(q.len() / 4 * 6);
    for (node, pair) in q.chunks_exact(4).enumerate() {
        if pair.iter().all(|&x| x == 0.0) {
            cartesian.extend_from_slice(&[0.0; 6]);
            continue;
        }
        if pair.iter().any(|x| !x.is_finite()) {
            return Err(error("Nonfinite native tangent field"));
        }
        let m = m0.get(node)
            .ok_or_else(|| error("Missing equilibrium for a nonzero tangent field"))?;
        let norm = dot(*m, *m).sqrt();
        if !norm.is_finite() || norm < 1e-12 {
            return Err(error("Invalid equilibrium for a nonzero tangent field"));
        }
        let m = m.map(|x| x / norm);
        // Match build_tangent_frames_masked (FEM) and build_tangent_basis (FDM).
        let e1 = match frame {
            Frame::Fem if m[2].abs() <= 0.9 => unit(cross([0.0, 0.0, 1.0], m)),
            Frame::Fdm if m[0].abs() > 0.9 => perpendicular([0.0, 1.0, 0.0], m),
            _ => perpendicular([1.0, 0.0, 0.0], m),
        };
        let e2 = unit(cross(m, e1));
        for c in 0..3 {
            cartesian.push(e1[c] * pair[0] + e2[c] * pair[2]);
            cartesian.push(e1[c] * pair[1] + e2[c] * pair[3]);
        }
    }
    Ok(cartesian)
}

/// Parent-vertex periodic envelopes in the native FEM tangent-frame convention.
pub(crate) fn fem_cartesian_mode(m0: &[[f64; 3]], q: &[f64]) -> Result<Vec<f64>, RunError> {
    cartesian_mode(m0, q, Frame::Fem)
}

fn binary(artifacts: &mut Vec<AuxiliaryArtifact>, dir: &str, name: &str, layout: Value, values: &[f64])
    -> Result<Value, RunError>
{
    if values.iter().any(|x| !x.is_finite()) {
        return Err(error(format!("Nonfinite coupled eigenmode field {name}")));
    }
    let path = format!("{dir}/{name}.bin");
    let bytes = values.iter().flat_map(|x| x.to_le_bytes()).collect();
    artifacts.push(AuxiliaryArtifact { relative_path: path.clone(), bytes });
    Ok(json!({ "path": path, "dtype": "<f8", "complex_order": ["real", "imag"], "layout": layout }))
}

fn prefix(sample: usize, mode: usize) -> String {
    format!("eigen/mode_fields/sample_{sample:04}/mode_{mode:04}")
}

fn link(mode: &mut Value, fields: Value, vector: &Value, nodes: usize, quantity: &str, sample: usize, raw: usize) {
    mode["mode_fields"] = fields;
    mode["mode_field_id"] = json!(format!("analysis:eigen:sample-{sample:04}:mode-{raw:04}"));
    mode["value_kind"] = json!("complex_spatial_vector");
    mode["component_basis"] = json!("global_xyz");
    mode["component_count"] = json!(3);
    mode["components"] = json!(["x", "y", "z"]);
    mode["compatibility_binary_payload_path"] = vector["path"].clone();
    mode["mode_field_sample_count"] = json!(nodes);
    mode["complex_pair_count"] = json!(3 * nodes);
    mode["payload_value_count"] = json!(6 * nodes);
    mode["storage_format"] = json!("binary_compatibility_exports");
    mode["payload_encoding"] = json!("f64_interleaved_real_imag_xyz");
    mode["binary_layout"] = json!("complex_f64_pairs_little_endian");
    mode["available_views"] = json!(["complex", "real", "imag", "abs", "amplitude", "phase", "phase_rotated_real"]);
    mode["default_view"] = json!("phase_rotated_real");
    mode["default_phase_rad"] = json!(0.0);
    mode["mode_field_quantity"] = json!(quantity);
    mode["normalization"] = json!("native_eigenvector_in_unscaled_physical_coordinates");
    mode["time_convention"] = json!("exp_plus_i_omega_t");
}

pub(crate) fn write_fem_mode(
    artifacts: &mut Vec<AuxiliaryArtifact>, metadata: &mut Value, sample: usize, mode: usize,
    n: usize, m0: &[[f64; 3]], native: &[f64], mesh_identity: &Value, elastic_only: bool,
) -> Result<(), RunError> {
    let count = n.checked_mul(10).ok_or_else(|| error("FEM coupled mode size overflow"))?;
    let data = native.get(..count).ok_or_else(|| error("Incomplete native FEM parent-node eigenvector"))?;
    let dir = prefix(sample, mode);
    let (q, u) = data.split_at(4 * n);
    let q_entry = binary(artifacts, &dir, "q", json!({
        "shape": [n, 2, 2], "location": "parent_vertex", "basis": "local_tangent_e1_e2", "unit": "1"
    }), q)?;
    // A purely elastic mode already has the Cartesian viewer's exact parent-node layout.
    let u_name = if elastic_only { "vector" } else { "u" };
    let u_entry = binary(artifacts, &dir, u_name, json!({
        "shape": [n, 3, 2], "location": "parent_vertex", "basis": "global_xyz", "unit": "m"
    }), u)?;
    let (quantity, vector) = if elastic_only {
        ("displacement", u_entry.clone())
    } else {
        let xyz = fem_cartesian_mode(m0, q)?;
        let vector = binary(artifacts, &dir, "vector", json!({
            "shape": [n, 3, 2], "location": "parent_vertex", "basis": "global_xyz", "unit": "1"
        }), &xyz)?;
        ("delta_m", vector)
    };
    let mut fields = json!({ "q": q_entry, "u": u_entry });
    fields[quantity] = vector.clone();
    link(metadata, fields, &vector, n, quantity, sample, mode);
    metadata["source_mesh_identity"] = mesh_identity.clone();
    metadata["spatial_representation"] = json!("periodic_bloch_envelope");
    metadata["bloch_phase_convention"] = json!("exp_minus_i_k_dot_r");
    Ok(())
}

pub(crate) struct FdmModeGrid<'a> {
    pub origin_m: [f64; 3],
    pub cell_m: [f64; 3],
    pub m0: &'a [[f64; 3]],
    pub magnetic_layers: &'a [usize],
    pub periodic_z: bool,
    pub fixed_bottom: bool,
    pub fixed_top: bool,
}

pub(crate) fn write_fdm_mode(
    artifacts: &mut Vec<AuxiliaryArtifact>, metadata: &mut Value, sample: usize, mode: usize,
    grid: &FdmModeGrid<'_>, k: [f64; 3], nq: usize, nu: usize, native: &[f64],
) -> Result<(), RunError> {
    let nz = grid.m0.len();
    let faces = nz + usize::from(!grid.periodic_z);
    let bottom = usize::from(!grid.periodic_z && grid.fixed_bottom);
    let top = usize::from(!grid.periodic_z && grid.fixed_top);
    if nz == 0 || nq != 2 * grid.magnetic_layers.len() || nu != 2 * nz + faces - bottom - top
        || native.len() < 2 * (nq + nu)
    {
        return Err(error("Native FDM coupled eigenvector disagrees with magnetic layers or free Virieux faces"));
    }
    let mut q = vec![0.0; 4 * nz];
    for (&layer, pair) in grid.magnetic_layers.iter().zip(native[..2 * nq].chunks_exact(4)) {
        let dst = q.get_mut(4 * layer..4 * layer + 4)
            .ok_or_else(|| error("Magnetic layer outside the mechanical grid"))?;
        dst.copy_from_slice(pair);
    }
    let u = &native[2 * nq..2 * (nq + nu)];
    let (ux, yz) = u.split_at(2 * nz);
    let (uy, free_uz) = yz.split_at(2 * nz);
    let mut uz = vec![0.0; 2 * faces];
    uz[2 * bottom..2 * (faces - top)].copy_from_slice(free_uz);

    let dir = prefix(sample, mode);
    let center = [0.5; 3];
    let q_entry = binary(artifacts, &dir, "q", json!({
        "shape": [nz, 2, 2], "unit": "1", "basis": "local_tangent_e1_e2",
        "location": "layer_center", "offset_cell": center, "magnetic_layers": grid.magnetic_layers
    }), &q)?;
    let mut fields = json!({ "q": q_entry });
    for (key, values, offset, location) in [
        ("ux", ux, [0.0, 0.5, 0.5], "x_face"),
        ("uy", uy, [0.5, 0.0, 0.5], "y_face"),
        ("uz", uz.as_slice(), [0.5, 0.5, 0.0], "z_face"),
    ] {
        fields[key] = binary(artifacts, &dir, key, json!({
            "shape": [values.len() / 2, 2], "unit": "m", "location": location, "offset_cell": offset
        }), values)?;
    }
    let acoustic = grid.magnetic_layers.is_empty();
    let xyz = if acoustic {
        // Cell-centered Cartesian view of the same staggered phasors. The z wrap carries the physical Bloch phase.
        let mut centered = Vec::with_capacity(6 * nz);
        let cx = (0.5 * k[0] * grid.cell_m[0]).cos();
        let cy = (0.5 * k[1] * grid.cell_m[1]).cos();
        let (sin, cos) = (-k[2] * nz as f64 * grid.cell_m[2]).sin_cos();
        for z in 0..nz {
            let next = if z + 1 < faces {
                [uz[2 * (z + 1)], uz[2 * (z + 1) + 1]]
            } else {
                [cos * uz[0] - sin * uz[1], sin * uz[0] + cos * uz[1]]
            };
            centered.extend_from_slice(&[
                cx * ux[2 * z], cx * ux[2 * z + 1], cy * uy[2 * z], cy * uy[2 * z + 1],
                (uz[2 * z] + next[0]) * 0.5, (uz[2 * z + 1] + next[1]) * 0.5,
            ]);
        }
        centered
    } else {
        cartesian_mode(grid.m0, &q, Frame::Fdm)?
    };
    let (quantity, units) = if acoustic { ("displacement", "m") } else { ("delta_m", "1") };
    let vector = binary(artifacts, &dir, "vector", json!({
        "shape": [nz, 3, 2], "unit": units, "basis": "global_xyz",
        "location": "layer_center", "offset_cell": center
    }), &xyz)?;
    fields[quantity] = vector.clone();
    link(metadata, fields, &vector, nz, quantity, sample, mode);
    metadata["grid_origin_m"] = json!(grid.origin_m);
    metadata["cell_size_m"] = json!(grid.cell_m);
    metadata["periodic_z"] = json!(grid.periodic_z);
    metadata["spatial_representation"] = json!("lateral_fourier_amplitude_native_z_profile");
    metadata["bloch_phase_convention"] = json!("exp_minus_i_k_dot_delta_r");
    Ok(())
}
