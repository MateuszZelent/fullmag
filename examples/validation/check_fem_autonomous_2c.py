"""Independent LLGS, P1 exchange, power and period checks for the 2C examples.

Run with a completed native CPP, graded CPP, tilted CPP, finite demag or SOT .zarr result.
The reference solves for an axial steady rotation or shoots a noncircular
orbit in a transverse bias. A separate initial-value solve checks a full turn.
"""

import argparse
import hashlib
import json
import math
from pathlib import Path

import numpy as np
from scipy.integrate import solve_ivp
from scipy.optimize import brentq, root

if __package__:
    from ._fem_autonomous_2c_gpu import require_2c_gpu_autonomous_execution
    from ._fem_execution_attestation import require_fem_execution
else:
    from _fem_autonomous_2c_gpu import require_2c_gpu_autonomous_execution
    from _fem_execution_attestation import require_fem_execution

MU0 = 4.0e-7 * math.pi
HBAR = 1.054571817e-34
CHARGE = 1.602176634e-19
MS = 8.0e5
AEX = 1.3e-11
THICKNESS = 2e-9
ALPHA = 0.018
GAMMA = 2.211e5
BIAS = 6e4
FREQ_SCALE = GAMMA * 1e5
SPIN_FACTOR = GAMMA * HBAR / (CHARGE * MU0 * MS * THICKNESS)
XI_DL = 0.18
XI_FL = 0.07


def require(test, message):
    if not test:
        raise ValueError(message)


def p1(mesh):
    xyz = np.asarray(mesh["nodes"], float)
    tetra = np.array(mesh["cells"]["nodes"]).reshape(-1, 4)
    magnetic = np.asarray(mesh["element_markers"]) == 1
    tets = tetra[magnetic]
    stiffness = np.zeros((len(xyz), len(xyz)))
    volume = np.zeros(len(xyz))
    for ids in tets:
        delta = xyz[ids[1:]] - xyz[ids[0]]
        v = abs(np.linalg.det(delta)) / 6
        g = np.linalg.solve(delta, np.eye(3)).T
        g = np.vstack([-g.sum(axis=0), g])
        stiffness[np.ix_(ids, ids)] += v * (g @ g.T)
        volume[ids] += v / 4
    active = np.flatnonzero(volume > 0.0)
    v = volume[active]
    exchange = -(2 * AEX / (MU0 * MS)) * stiffness[np.ix_(active, active)] / v[:, None]
    require(
        math.isclose(float(v.sum()), (8e-9) ** 2 * THICKNESS, rel_tol=2e-11), "wrong active volume"
    )
    require(np.max(abs(exchange.sum(axis=1))) < 1e-7, "exchange violates the constant null mode")
    return active, xyz[active, 0], v, exchange


def current_cpp(u):
    return -ALPHA * GAMMA * (BIAS + 4e4 * u) * (5 - 3 * u) / (SPIN_FACTOR * 1.6)


def sot_solution():
    u = math.cos(math.radians(40.0))
    h = BIAS - 4e4 * u
    j = -2 * ALPHA * GAMMA * h / (SPIN_FACTOR * (XI_DL - ALPHA * XI_FL))
    return u, j, GAMMA * h - 0.5 * SPIN_FACTOR * j * XI_FL


def gilbert(m, h, j, sot):
    """Solve (I-alpha [m]x) dm/dt = -gamma m x H + raw torque."""
    p = np.array([0.0, 0.0, 1.0 if sot else -1.0])
    c = np.cross(m, p)
    double = np.cross(m, c)
    if sot:
        raw = 0.5 * SPIN_FACTOR * j * (-XI_DL * double + XI_FL * c)
    else:
        raw = (SPIN_FACTOR * j * 1.6 / (5.0 - 3.0 * m[..., 2]))[..., None] * double
    total = raw - GAMMA * np.cross(m, h)

    def inverse(x):
        return (x + ALPHA * np.cross(m, x)) / (1.0 + ALPHA**2)

    return inverse(total), inverse(raw)


def field(m, exchange, hk, hx=0.0):
    if exchange.shape[1] == 3 * m.shape[-2]:
        # In the finite demag problem this is the full vector operator
        # (P1 exchange plus the P2 negative-gradient recovery).
        h = (m.reshape(*m.shape[:-2], -1) @ exchange.T).reshape(m.shape)
    else:
        h = exchange @ m
    h[..., 0] += hx
    h[..., 2] += BIAS + hk * m[..., 2]
    return h


def rotate(m0, t):
    c = np.cos(t)[..., None]
    s = np.sin(t)[..., None]
    x, y, z = m0.T
    return np.stack(
        (c * x - s * y, s * x + c * y, np.broadcast_to(z, c.shape[:-1] + z.shape)), axis=-1
    )


def rotating_reference(j, sot, hk, exchange, u_guess):
    """Fix the azimuth of spin 0 and solve the remaining 2*N equations."""
    n = len(hk)

    def state(values):
        theta = values[:n]
        phi = np.r_[0.0, values[n:-1]]
        cp, sp = np.cos(phi), np.sin(phi)
        ct, st = np.cos(theta), np.sin(theta)
        m = np.stack((st * cp, st * sp, ct), axis=-1)
        tangent = np.stack((-sp, cp, np.zeros(n)), axis=-1)
        return m, tangent, values[-1] * FREQ_SCALE

    def residual(values, full=False):
        m, azimuth, omega = state(values)
        velocity, _ = gilbert(m, field(m, exchange, hk), j, sot)
        expected = omega * np.cross([0.0, 0.0, 1.0], m)
        error = (expected - velocity) / FREQ_SCALE
        if full:
            return error
        polar = np.cross(azimuth, m)
        return np.r_[np.sum(error * polar, axis=-1), np.sum(error * azimuth, axis=-1)]

    omega0 = GAMMA * (BIAS + hk.mean() * u_guess) - (0.5 * SPIN_FACTOR * j * XI_FL if sot else 0.0)
    initial = np.r_[np.full(n, np.arccos(u_guess)), np.zeros(n - 1), omega0 / FREQ_SCALE]
    sol = root(residual, initial, method="hybr", options={"xtol": 1e-11})
    defect = float(np.max(abs(residual(sol.x, True))))
    result, _, omega = state(sol.x)
    require(
        defect < 5e-11 and omega > 0.0 and np.min(np.linalg.norm(result[:, :2], axis=1)) > 0.2,
        f"independent rotating-frame solve failed: {defect:.3e}",
    )
    return result, omega, defect


def tilted_cone(hx, j):
    """Shooting with a section at positive m_x, m_y=0 and free period."""

    def trajectory(values):
        u, w = values
        m0 = np.array([math.sqrt(1 - u * u), 0.0, u])

        def rhs(_, m):
            h = np.array((hx, 0.0, BIAS + 4e4 * m[2]))
            return gilbert(m, h, j, False)[0] / (w * FREQ_SCALE)

        return solve_ivp(
            rhs, (0.0, math.tau), m0, rtol=2e-13, atol=2e-15, dense_output=True, method="DOP853"
        )

    def seam(values):
        sol = trajectory(values)
        require(sol.success, "shooting IVP failed")
        return sol.y[1:, -1] - sol.y[1:, 0]

    guess = math.cos(math.pi / 6)
    ans = root(seam, [guess, (BIAS + 4e4 * guess) / 1e5], method="hybr", options={"xtol": 1e-11})
    residual = float(np.max(abs(seam(ans.x))))
    require(
        residual < 5.0e-12 and ans.x[1] > 0 and abs(ans.x[0]) < 0.98,
        "shooting failed at tilted CPP",
    )
    return trajectory(ans.x).sol, float(ans.x[1]) * FREQ_SCALE, residual


def shooting_reference(hx, j, start):
    """Match one initial phase, never the precession amplitude or period."""
    path, frequency, defect = tilted_cone(hx, j)

    def derivative(phase):
        m = path(phase % math.tau)
        h = np.array((hx, 0.0, BIAS + 4e4 * m[2]))
        return float((m - start) @ gilbert(m, h, j, False)[0])

    guess = math.atan2(start[1], start[0])
    phase0 = brentq(derivative, guess - 0.65, guess + 0.65, xtol=1.0e-13)

    def reference(phase):
        return path((phase0 + phase) % math.tau).T[:, None, :]

    return reference, frequency, defect


def time_closure(initial, omega, j, sot, hk, exchange, *, hx=0.0, reference=None):
    """Use time propagation independent of any rotating-frame or HB equations."""

    def ode(t, flat):
        m = flat.reshape(initial.shape)
        v, _ = gilbert(m, field(m, exchange, hk, hx), j, sot)
        return v.ravel() / omega

    # Adaptive control sees almost no exchange in a uniform state. Tiny
    # nonuniform roundoff still excites the fastest exchange mode. Bound
    # the explicit step in phase as well as the local integration error.
    fastest_exchange = float(np.max(np.abs(np.linalg.eigvals(exchange))))
    rate = GAMMA * (fastest_exchange + BIAS + np.max(np.abs(hk))) + abs(SPIN_FACTOR * j)
    phases = np.linspace(0.0, math.tau, 65)
    solution = solve_ivp(
        ode,
        (0.0, math.tau),
        initial.ravel(),
        method="DOP853",
        t_eval=phases,
        max_step=4.0 * omega / rate,
        rtol=2e-11,
        atol=2e-13,
    )
    require(solution.success, solution.message)
    expected = rotate(initial, phases) if reference is None else reference(phases)
    return float(
        np.max(
            np.linalg.norm(
                solution.y.T.reshape((len(phases),) + initial.shape) - expected,
                axis=-1,
            )
        )
    )


def phase_residual(frames, omega, j, sot, hk, exchange, v, hx=0.0):
    # Reconstruct a trigonometric interpolant from all saved Cartesian
    # components and check the full vector, including its radial component.
    n = len(frames)
    phases = math.tau * (np.arange(103) + 0.5) / 103
    freq = np.fft.fftfreq(n) * n
    coefficients = np.fft.fft(frames, axis=0).reshape(n, -1) / n
    basis = np.exp(1j * phases[:, None] * freq)
    m = (basis @ coefficients).real.reshape(len(phases), -1, 3)
    velocity = omega * (basis @ (1j * freq[:, None] * coefficients)).real.reshape(m.shape)
    h = field(m, exchange, hk, hx)
    llgs, torque = gilbert(m, h, j, sot)
    error = velocity - llgs

    def weighted(x):
        return np.sqrt(np.mean(np.sum((x * x).sum(axis=-1) * v, axis=1)))

    orbit_speed = weighted(velocity) / math.sqrt(float(v.sum()))
    require(orbit_speed > 0.0, "stationary autonomous orbit")
    local_scale = np.maximum(
        orbit_speed,
        np.maximum(np.linalg.norm(velocity, axis=-1), np.linalg.norm(llgs, axis=-1)),
    )
    defect = max(
        weighted(error) / max(weighted(velocity), weighted(llgs)),
        np.max(np.linalg.norm(error, axis=-1) / local_scale),
    )
    loss = -MU0 * MS * GAMMA * ALPHA / (1 + ALPHA**2) * weighted(np.cross(m, h)) ** 2
    pump = -MU0 * MS * np.mean(np.sum(np.sum(h * torque, axis=-1) * v, axis=1))
    imbalance = abs(loss + pump) / max(abs(loss), abs(pump))
    return float(defect), float(loss), float(pump), float(imbalance)


def finite_demag_reference(exchange, hk, j):
    """Solve the finite non-axial specimen without a native seed."""
    if __package__:
        from . import _fem_autonomous_2c_demag as reference
    else:
        import _fem_autonomous_2c_demag as reference

    def motion(m):
        return gilbert(m, field(m, exchange, hk), j, False)[0] / FREQ_SCALE

    path, ratio, error = reference.collocation(motion, len(hk))
    return reference, motion, path, ratio, error


def compare_point(
    frames, omega, j, sot, hk, exchange, v, *, gradient=False, propagate=False, hx=0.0
):
    axis = float(np.mean(frames[..., 2]))
    demag = exchange.shape == (3 * len(v), 3 * len(v))
    if sot:
        u0, j0, w0 = sot_solution()
        require(
            abs(j / j0 - 1) < 1e-12 and abs(axis - u0) < 2e-7 and abs(omega / w0 - 1) < 2e-7,
            "SOT signs or field-like frequency shift differ from the analytic cone",
        )
    elif gradient or hx or demag:
        u0 = math.cos(math.pi / 6)
        require(abs(j / current_cpp(u0) - 1) < 1e-12, "wrong CPP current")
    else:
        u0 = axis
        require(
            abs(j / current_cpp(axis) - 1) < 1e-7
            and abs(omega / (GAMMA * (BIAS + 4e4 * axis)) - 1) < 1e-7,
            "CPP frequency or current differs from the analytic branch",
        )
    # Relative phases, orbit shapes and amplitudes are part of the prediction.
    phases = math.tau * np.arange(len(frames)) / len(frames)
    reference_path = None
    if demag:
        reference, _, traj, ratio, independent_defect = finite_demag_reference(exchange, hk, j)
        reference_path = reference.align(traj, frames)
        independent = reference_path(phases)
        expected = ratio * FREQ_SCALE
    elif hx:
        reference_path, expected, independent_defect = shooting_reference(hx, j, frames[0, 0])
        independent = reference_path(phases)
        require(np.ptp(frames[:, 0, 2]) > 0.07, "tilted field must produce a noncircular orbit")
    else:
        reference, expected, independent_defect = rotating_reference(j, sot, hk, exchange, u0)
        phase0 = math.atan2(frames[0, 0, 1], frames[0, 0, 0])
        independent = rotate(reference, phase0 + phases)
    maximum_m = float(np.max(np.linalg.norm(frames - independent, axis=-1)))
    spatial = float(np.max(np.ptp(frames, axis=1)))
    require(
        (spatial > 1e-6 if gradient or demag else spatial < 1e-7),
        f"unexpected spatial profile: {spatial}",
    )
    require(
        maximum_m < 2e-6 and abs(omega / expected - 1) < 2e-6,
        "orbit fails the independent periodic solve",
    )
    defect, loss, gain, imbalance = phase_residual(frames, omega, j, sot, hk, exchange, v, hx)
    require(
        defect < 1e-8 and loss < 0 < gain and imbalance <= 1e-10,
        "full reconstructed LLGS or power check failed",
    )
    closure = 0.0
    if propagate:
        closure = time_closure(
            frames[0], omega, j, sot, hk, exchange, hx=hx, reference=reference_path
        )
        require(closure < 1e-8, f"one-period direct LLGS closure error {closure:.3g}")
    return dict(
        mz=axis,
        frequency_hz=omega / math.tau,
        j=j,
        loss_w=loss,
        gain_w=gain,
        relative_power_error=imbalance,
        full_llgs_error=defect,
        spatial_variation=spatial,
        maximum_m_error=maximum_m,
        relative_omega_error=abs(omega / expected - 1),
        reference_error=independent_defect,
        peak_to_peak_mz=float(np.ptp(frames[:, 0, 2])),
        closure_error=closure,
    )


def check_torque_support(torque, mask, markers, *, sot):
    target = torque.get("target")
    require(
        isinstance(target, dict)
        and target.get("object_id") == "free"
        and target.get("region_id") is None,
        "expected the stable ID of the whole free layer",
    )
    nodes = np.asarray(torque.get("active_node_mask"))
    require(nodes.dtype == bool and np.array_equal(nodes, mask), "wrong torque node mask")
    elements = torque.get("active_element_mask")
    if not sot or elements is not None:
        actual = np.asarray(elements)
        require(
            actual.dtype == bool and np.array_equal(actual, np.asarray(markers) == 1),
            "wrong torque element mask",
        )


def check_plan(plan, info):
    stage = info["active_stage_id"]
    require(
        stage in {"cpp_branch", "cpp_gradient", "cpp_tilted", "cpp_demag", "sot_anchor"},
        "unexpected autonomous example",
    )
    hx = 8e3 if stage == "cpp_tilted" else 0.0
    demag = stage == "cpp_demag"
    sot = stage == "sot_anchor"
    gradient = stage == "cpp_gradient"
    j0 = (
        sot_solution()[1]
        if sot
        else current_cpp(math.cos(math.pi / 6) if gradient or hx or demag else 0.25)
    )
    require(
        plan["time_stage"]["active_stage_id"] == stage
        and plan["enable_exchange"] is True
        and plan["enable_demag"] is demag
        and plan["fe_order"] == 1
        and plan["precision"] == "double"
        and plan["use_consistent_mass"] is False
        and plan["gyromagnetic_ratio"] == GAMMA
        and np.allclose(plan["external_field"], [hx, 0.0, BIAS], rtol=1e-13, atol=0.0),
        "unexpected FEM effective field or discretization",
    )
    material = plan["material"]
    require(
        material["saturation_magnetisation"] == MS
        and material["exchange_stiffness"] == AEX
        and material["damping"] == ALPHA
        and material["anisotropy_axis"] == [0.0, 0.0, 1.0],
        "wrong material",
    )
    mesh = plan["mesh"]
    ids, x, v, ex = p1(mesh)
    mask = np.zeros(len(mesh["nodes"]), bool)
    mask[ids] = True
    require(
        info["node_count"] == len(mask) and info["magnetic_node_count"] == len(ids),
        "magnetic node count disagrees with mesh",
    )
    hk = (-4.0e4 if sot else 4.0e4) * (1.0 + (0.01 if gradient else 0.0) * x / (8e-9))
    if demag:
        if __package__:
            from ._fem_autonomous_2c_demag import operators
        else:
            from _fem_autonomous_2c_demag import operators

        ex = operators(mesh, MS, AEX, ids, v, ex)
        hk = np.full(len(v), 3.86e5)
    ku = np.asarray(material["ku_field"])[ids] if gradient else material["uniaxial_anisotropy"]
    require(
        np.allclose(ku, 0.5 * MU0 * MS * hk, rtol=2e-12, atol=0.0),
        "anisotropy does not reproduce the example",
    )
    torque = plan["spin_torque_contract"]
    check_torque_support(torque, mask, mesh["element_markers"], sot=sot)
    if sot:
        require(
            torque["formula_version"] == "prescribed_sot.fullmag.v1"
            and torque["sot_sigma"] == [0.0, 0.0, 1.0]
            and torque["sot_thickness"] == THICKNESS
            and torque["sot_xi_dl"] == XI_DL
            and torque["sot_xi_fl"] == XI_FL
            and abs(torque["sot_current_density"] / j0 - 1) < 1e-12
            and torque["sot_drive"]["current_density_Apm2"] == torque["sot_current_density"],
            "SOT source differs from the signed drive",
        )
    else:
        require(
            torque["formula_version"] == "slonczewski.fullmag.v2"
            and torque["stack_normal"] == [0.0, 0.0, 1.0]
            and plan["stt_thickness"] == THICKNESS
            and plan["stt_degree"] == 0.4
            and plan["stt_lambda"] == 2.0
            and plan.get("stt_epsilon_prime", 0.0) == 0.0
            and plan["stt_spin_polarization"] == [0.0, 0.0, -1.0]
            and np.allclose(plan["current_density"], [0.0, 0.0, j0], rtol=1e-12, atol=0.0),
            "CPP source differs from the signed drive",
        )
    return mask, v, ex, hk, sot, gradient, j0, hx


def read_frames(store, info, index, record, mask):
    folder = store / "stages" / f"stage_{index:04d}_orbit"
    array = folder / "fields" / "m"
    require(record["field_array"] == array.relative_to(store).as_posix(), "wrong field path")
    meta = json.loads((folder / "manifest.json").read_bytes())
    # The GPU receipt covers the complete native call. Individual points
    # are committed while that call is still running.
    expected = info
    if info.get("resolved_device") == "gpu":
        expected = {key: value for key, value in info.items() if key != "execution"}
    attrs = json.loads((store / ".zattrs").read_bytes())
    require(
        attrs.get("schema_version") == "fullmag.stage_autosave.v1"
        and attrs.get("target") == "nonlinear_auto_oscillator"
        and "execution" not in attrs
        and attrs.get("provenance") == expected,
        "branch attributes disagree with point provenance",
    )
    require(
        "execution" not in meta
        and meta["stage_index"] == index
        and meta["complete"] is True
        and meta["stage_id"] == "orbit"
        and meta["target"] == "nonlinear_auto_oscillator"
        and meta["field_sample_count"] == 32
        and meta["provenance"] == expected,
        "point has no complete stage with matching provenance",
    )
    desc = json.loads((array / ".zarray").read_bytes())
    width = 3 * len(mask)
    require(
        desc["zarr_format"] == 2
        and desc["dtype"] == "<f8"
        and desc["shape"] == [32, width]
        and desc["chunks"] == [1, width]
        and desc["order"] == "C"
        and desc["compressor"] is None
        and desc["filters"] is None,
        "unexpected phase field layout",
    )
    frames = np.stack([np.fromfile(array / f"{i}.0", dtype="<f8") for i in range(32)])
    require(frames.shape == (32, width) and np.isfinite(frames).all(), "broken orbit chunk")
    require(
        info.get("phase_samples_digest") == "sha256_concatenated_phase_chunks_le_f64"
        and hashlib.sha256(frames.astype("<f8", copy=False).tobytes()).hexdigest()
        == record["phase_samples_sha256"],
        "phase samples disagree with the accepted point SHA-256",
    )
    m = frames.reshape(32, -1, 3)
    require(
        not np.any(m[:, ~mask])
        and np.max(np.abs(np.linalg.norm(m[:, mask], axis=-1) - 1)) <= 1e-10,
        "air or unit-spin constraint violated",
    )
    return m[:, mask]


def check_turns(records, brackets, branch):
    if not branch:
        require(brackets == [], "a single current cannot bracket a turn")
        return set()
    j = np.array([p["current_density_a_per_m2"] for p in records])
    require(math.isclose(j[1], current_cpp(0.20), rel_tol=1e-12), "wrong second current anchor")
    turn = int(np.argmin(j))
    require(
        0 < turn < len(j) - 1
        and np.all(np.diff(j[: turn + 1]) < 0.0)
        and np.all(np.diff(j[turn:]) > 0.0),
        "the branch must pass through one signed current minimum",
    )
    triple = [turn - 1, turn, turn + 1]
    require(
        brackets
        == [
            dict(
                point_indices=triple,
                current_extremum="minimum",
                current_densities_a_per_m2=j[triple].tolist(),
            )
        ],
        "incorrect current fold bracket",
    )
    return {turn}


def check_history(records, branch, *, tilted=False, demag=False):
    phase_count = 37 if demag else 25 if tilted else 9
    kinds = (
        ["first_current_anchor", "second_current_anchor"] + ["palc_corrector"] * 16
        if branch
        else ["single_fixed_current"]
    )
    scale_j = max(abs(p["current_density_a_per_m2"]) for p in records[:2])
    scale_w = max(p["angular_frequency_rad_s"] for p in records[:2])
    length = 0.0
    for i, (p, kind) in enumerate(zip(records, kinds, strict=True)):
        arc = p["accepted_arc_step"]
        omega = p["angular_frequency_rad_s"]
        j = p["current_density_a_per_m2"]
        direction = 0 if not i else int(np.sign(j - records[i - 1]["current_density_a_per_m2"]))
        length += arc
        require(
            p["index"] == i
            and p["point_kind"] == kind
            and p["accepted_palc_step"] == max(i - 1, 0)
            and p["current_direction"] == direction
            and j < 0.0
            and (arc == 0.0 if i == 0 else arc > 0.0 if i == 1 else 1e-5 <= arc <= 0.015)
            and math.isclose(p["cumulative_arclength"], length, rel_tol=2e-14)
            and p["current_scale_a_per_m2"] == scale_j
            and p["frequency_scale_rad_s"] == scale_w
            and p["attempt_count"] == p["retry_count"] + 1
            and omega > 0.0
            and math.isclose(p["frequency_hz"], omega / math.tau, rel_tol=2e-14)
            and math.isclose(p["period_s"], math.tau / omega, rel_tol=2e-14),
            "inconsistent signed current or branch order",
        )
        require(
            p["phase_samples"] == phase_count
            and p["validation_samples"] == 2 * phase_count + 1
            and p["fundamental_period_verified"] is True
            and 0 <= p["relative_llgs_residual"] <= 1e-8
            and 0 <= p["projected_residual"] <= (1e-11 if branch else 1e-10)
            and 0 <= p["maximum_relative_tangency_tau"] <= 1e-10,
            "uncertified LLGS point",
        )
        loss, gain = -p["gilbert_work_power_w"], p["current_work_power_w"]
        require(
            loss > 0
            and gain > 0
            and 0 <= p["relative_power_imbalance"] <= 1e-10
            and abs(abs(loss - gain) / max(loss, gain) - p["relative_power_imbalance"]) < 2e-14,
            "power certificate disagrees with signed work",
        )


def check_palc_metric(records, frames, volume):
    """Reconstruct the physical secants from all saved spins, starting at +z."""
    samples = np.asarray(frames)
    n = samples.shape[1]
    require(samples.shape == (len(records), n, len(volume), 3), "incomplete PALC phase data")
    # The orientation of the two tangent axes at +z cancels in scalar
    # products. The Lambert radius is sqrt(2*(1-m_z)).
    normal = 1.0 + samples[..., 2]
    require(np.min(normal) > 1e-10, "cannot reconstruct the orbit chart at the antipode")
    q = samples[..., :2] * np.sqrt(2.0 / normal)[..., None]
    phase = np.arange(n) * math.tau / n
    basis = np.stack((np.ones(n), math.sqrt(2) * np.cos(phase), math.sqrt(2) * np.sin(phase)))
    coefficients = np.einsum("mt,ptsc->pmsc", basis, q) / n
    require(
        np.max(np.abs(q - np.einsum("mt,pmsc->ptsc", basis, coefficients))) < 1e-8,
        "saved CPP cone has unsupported harmonics",
    )
    # Constant Ms in the axial fixture. The three Fourier coefficients
    # contribute equally, and the spin weights sum to one.
    w = np.sqrt(np.asarray(volume) / (3.0 * np.sum(volume)))
    scaled = (coefficients * w[None, None, :, None]).reshape(len(records), -1)
    omega = np.asarray([p["angular_frequency_rad_s"] for p in records])
    current = np.asarray([p["current_density_a_per_m2"] for p in records])
    state = np.column_stack((scaled, omega / max(omega[:2]), current / max(abs(current[:2]))))
    increments = np.diff(state, axis=0)
    distance = np.linalg.norm(increments, axis=1)
    steps = np.asarray([p["accepted_arc_step"] for p in records[1:]])
    require(np.min(distance) > 0.0 and np.min(steps) > 0.0, "degenerate PALC secant")
    # At every point the previous unit secant defines the new plane, even
    # when the current changes direction. Compare directly with accepted ds.
    projected = np.sum(increments[1:] * increments[:-1], axis=1) / distance[:-1]
    defects = np.abs(np.r_[distance[0], projected] / steps - 1.0)
    require(np.max(defects) < 1e-8, "wrong spin weights, phase or PALC secant plane")
    return float(np.max(defects))


def autonomous_store(folder, run):
    """Select the published 2C store in a standalone or multi-stage CLI run."""
    name = "nonlinear_auto_oscillator.zarr"
    stores = [
        p
        for pattern in (f"artifacts/{name}", f"stages/*/{name}")
        for p in folder.glob(pattern)
        if p.is_dir()
    ]
    listed = [
        entry["path"]
        for entry in run["outputs"]
        if entry["kind"] == "zarr_store" and entry["path"].endswith("/" + name)
    ]
    require(
        len(stores) == 1 and listed == [stores[0].relative_to(folder).as_posix()],
        "expected one published autonomous orbit store",
    )
    return stores[0]


def check_autonomous_2c(folder, *, expected_backend="fem", expected_device="cpu"):
    run = json.loads((folder / "fullmag-run.json").read_bytes())
    require(
        run["status"] == "completed" and not (folder / ".fullmag-active.lock").exists(),
        "a closed and completed FEM run is required",
    )
    store = autonomous_store(folder, run)
    manifest = json.loads((store / "auto_oscillator_manifest.json").read_bytes())
    info = manifest["provenance"]
    require(
        manifest["schema_version"] == "fullmag.autonomous_orbit.v1"
        and manifest["state"] == "completed"
        and manifest["reason"] is None
        and manifest["points"] == "points.jsonl"
        and info["regime"] == "auto_oscillator"
        and info["method"] == "hbm_s2"
        and info["resolved_backend"] == expected_backend
        and info["resolved_device"] == expected_device
        and info["resolved_precision"] == "double"
        and info["resolved_plan_descriptor"] == "resolved_fem_orbit_plan.json",
        f"expected the certified FEM {expected_device.upper()} FP64 auto-oscillator",
    )
    require_fem_execution(
        info,
        expected_backend=expected_backend,
        expected_device=expected_device,
        expected_executor="mfem_cuda_autonomous_orbit_hbm_v1" if expected_device == "gpu" else None,
        expected_linear_solver="cusolverDnDgetrf_getrs",
        expected_linear_solver_execution="cuda",
        expected_host_solver_fallback=False,
        # A converged analytic fixed point can require no Newton correction.
        minimum_linear_solve_count=0,
    )
    if expected_device == "gpu":
        require_2c_gpu_autonomous_execution(
            info, demag=info["active_stage_id"] == "cpp_demag"
        )
    phase = info["orbital_phase_rad"]
    require(
        phase["count"] == 32
        and phase["start"] == 0
        and math.isclose(phase["step"], math.tau / 32, rel_tol=1e-14),
        "the stored phases must span one physical period",
    )
    data = (store / "resolved_fem_orbit_plan.json").read_bytes()
    require(
        hashlib.sha256(data).hexdigest() == info["resolved_plan_sha256"], "wrong pinned FEM plan"
    )
    mask, v, ex, hk, sot, gradient, j0, hx = check_plan(json.loads(data), info)
    branch = info["active_stage_id"] == "cpp_branch"
    lines = (store / "points.jsonl").read_bytes().splitlines(keepends=True)
    require(
        manifest["point_count"] == len(lines) == (18 if branch else 1)
        and all(p.endswith(b"\n") for p in lines),
        "incomplete branch",
    )
    records = [json.loads(line) for line in lines]
    if expected_device == "gpu":
        require(
            all("execution" not in record for record in records),
            "2C GPU execution belongs to the completed branch manifest, not point certificates",
        )
    check_history(records, branch, tilted=bool(hx), demag=info["active_stage_id"] == "cpp_demag")
    require(abs(records[0]["current_density_a_per_m2"] / j0 - 1) < 1e-12, "wrong first current")
    for metric, field_name in (
        ("relative_llgs_residual", "relative_llgs_residual"),
        ("relative_power_imbalance", "relative_power_imbalance"),
        ("relative_tangency_tau", "maximum_relative_tangency_tau"),
    ):
        require(
            manifest[f"max_{metric}"] == max(p[field_name] for p in records),
            "manifest maximum disagrees with branch",
        )
    turns = check_turns(records, manifest["fold_brackets"], branch)
    propagate = turns | {0, len(records) - 1}
    comparisons = []
    saved_branch = []
    for i, rec in enumerate(records):
        frames = read_frames(store, info, i, rec, mask)
        if branch:
            saved_branch.append(frames)
        check = compare_point(
            frames,
            rec["angular_frequency_rad_s"],
            rec["current_density_a_per_m2"],
            sot,
            hk,
            ex,
            v,
            gradient=gradient,
            hx=hx,
            propagate=i in propagate,
        )
        require(
            abs(rec["gilbert_work_power_w"] / check["loss_w"] - 1) < 1e-9
            and abs(rec["current_work_power_w"] / check["gain_w"] - 1) < 1e-9,
            "saved powers disagree with reconstructed LLGS",
        )
        comparisons.append(check)
    result = {
        "stage": info["active_stage_id"],
        "point_count": len(records),
        "time_integrated_points": sorted(propagate),
        "highest_errors": {
            k: max(item[k] for item in comparisons)
            for k in (
                "full_llgs_error",
                "relative_power_error",
                "maximum_m_error",
                "relative_omega_error",
                "reference_error",
                "closure_error",
            )
        },
        "maximum_spatial_variation": max(item["spatial_variation"] for item in comparisons),
        "first": comparisons[0],
        "last": comparisons[-1],
    }
    if branch:
        result["maximum_relative_palc_error"] = check_palc_metric(records, saved_branch, v)
        (turn,) = turns
        mz = [item["mz"] for item in comparisons]
        require(
            np.all(np.diff(mz) < 0.0) and mz[turn - 1] > 1 / 12 > mz[turn + 1],
            "wrong analytic fold neighborhood",
        )
        require(
            abs(mz[0] - 0.25) < 1e-7 and abs(mz[1] - 0.20) < 1e-7, "wrong fixed-current solutions"
        )
        result["minimum"] = {
            "bracket": manifest["fold_brackets"][0],
            "analytic_current_a_per_m2": current_cpp(1 / 12),
            "analytic_mz": 1 / 12,
            "sampled_point": comparisons[turn],
        }
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path, help="completed FEM .zarr result directory")
    parser.add_argument("--expected-device", choices=("cpu", "gpu"), default="cpu")
    args = parser.parse_args()
    print(json.dumps(check_autonomous_2c(args.folder, expected_device=args.expected_device), indent=2, allow_nan=False))
