// Native CPU regression for the r47 Ni prism. The exact same linear Tet4 mesh
// is used for both magnetization orders. Only a confirmed torque stop qualifies.
// Fixture: FMMT v2 SHA-256 f578ffd953de488ff2701b8d6351bbfd62600002f004f62d5e8ebea9ef7d22a1.
// Text rows: V T F, V xyz triples in metres (17 digits), T (v0 v1 v2 v3 marker),
// F (v0 v1 v2 role marker). Indices and global ordinals are zero-based, in file order.
#include "fullmag_fem.h"
#include "backend_handle.hpp"
#include "cpu/mfem/runtime/mfem_context.hpp"
#include <mfem.hpp>
#include "cpu/mfem/relaxation/relaxation_math.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdint>
#include <fstream>
#include <iomanip>
#include <iostream>
#include <locale>
#include <map>
#include <memory>
#include <numeric>
#include <stdexcept>
#include <string>
#include <utility>
#include <vector>

namespace {
constexpr std::size_t nv = 453, nt = 1897, nf = 716, n2 = 3044;
constexpr std::uint64_t budget = 500;
constexpr double tol = 3.e-3, ms = 400.e3, volume = 42.e-9 * 28.e-9 * 14.e-9;
constexpr double mu0 = 4.0 * 3.14159265358979323846 * 1.e-7;
using Vec = std::array<double, 3>;
constexpr Vec direction{0.7071067811865476, 0.7071067811865475, 0.0};
// MeshIR::TET4_EDGE_VERTICES and fullmag_fem_compute_p2_tet4_edge_dofs.
constexpr int pairs[6][2] = {{0,1},{0,2},{0,3},{1,2},{1,3},{2,3}};

void require(bool ok, const std::string &message)
{
    if (!ok) throw std::runtime_error(message);
}

void checked(fullmag_fem_backend *h, int status, const char *what)
{
    if (status == FULLMAG_FEM_OK) return;
    const char *detail = fullmag_fem_backend_last_error(h);
    throw std::runtime_error(std::string(what) + " failed (" + std::to_string(status) +
                             ") " + (detail ? detail : ""));
}

Vec triple(const std::vector<double> &a, std::size_t i)
{
    return {a[3*i], a[3*i+1], a[3*i+2]};
}

double dot(Vec a, Vec b)
{
    return a[0]*b[0] + a[1]*b[1] + a[2]*b[2];
}

Vec cross(Vec a, Vec b)
{
    return {a[1]*b[2]-a[2]*b[1], a[2]*b[0]-a[0]*b[2], a[0]*b[1]-a[1]*b[0]};
}

double norm(Vec v) { return std::sqrt(dot(v, v)); }

struct Mesh {
    std::vector<double> xyz, volumes;
    std::vector<std::uint32_t> types, offsets, cells, markers, edges;
    std::vector<std::uint32_t> face_types, roles, face_offsets, faces, face_markers;
    std::vector<std::uint64_t> ordinals, face_ordinals;

    fullmag_fem_mesh_desc view() const
    {
        fullmag_fem_mesh_desc d{};
        d.abi_version = FULLMAG_FEM_MESH_DESC_ABI_VERSION;
        d.struct_size = sizeof(d);
        d.nodes_xyz = xyz.data(); d.nodes_xyz_len = xyz.size();
        d.cell_types = types.data(); d.cell_types_len = types.size();
        d.cell_offsets = offsets.data(); d.cell_offsets_len = offsets.size();
        d.cell_nodes = cells.data(); d.cell_nodes_len = cells.size();
        d.cell_global_ordinals = ordinals.data(); d.cell_global_ordinals_len = ordinals.size();
        d.cell_markers = markers.data(); d.cell_markers_len = markers.size();
        d.facet_types = face_types.data(); d.facet_types_len = face_types.size();
        d.facet_roles = roles.data(); d.facet_roles_len = roles.size();
        d.facet_offsets = face_offsets.data(); d.facet_offsets_len = face_offsets.size();
        d.facet_nodes = faces.data(); d.facet_nodes_len = faces.size();
        d.facet_global_ordinals = face_ordinals.data();
        d.facet_global_ordinals_len = face_ordinals.size();
        d.facet_markers = face_markers.data(); d.facet_markers_len = face_markers.size();
        return d;
    }

    explicit Mesh(const char *path)
    {
        std::ifstream in(path);
        in.imbue(std::locale::classic());
        std::size_t v = 0, t = 0, f = 0;
        require((in >> v >> t >> f) && v == nv && t == nt && f == nf, "invalid fixture header");
        xyz.resize(3*nv);
        for (auto &x : xyz) require((in >> x) && std::isfinite(x), "invalid SI coordinate");
        types.assign(nt, FULLMAG_FEM_CELL_TET4);
        face_types.assign(nf, FULLMAG_FEM_FACET_TRI3);
        auto vertex = [&]() {
            std::uint32_t id = 0;
            require((in >> id) && id < nv, "invalid vertex index");
            return id;
        };
        for (std::size_t i = 0; i < nt; ++i) {
            offsets.push_back(static_cast<std::uint32_t>(4*i));
            ordinals.push_back(i);
            for (int j = 0; j < 4; ++j) cells.push_back(vertex());
            std::uint32_t marker = 0;
            require((in >> marker) && marker <= 1, "invalid cell marker");
            markers.push_back(marker);
            Vec delta[3]{};
            for (int j = 0; j < 3; ++j)
                for (int k = 0; k < 3; ++k)
                    delta[j][k] = xyz[3*cells[4*i+j+1]+k] - xyz[3*cells[4*i]+k];
            const double vol = dot(delta[0], cross(delta[1], delta[2])) / 6.;
            require(std::isfinite(vol) && vol > 0., "degenerate or reversed Tet4");
            volumes.push_back(vol);
        }
        offsets.push_back(4*nt);
        for (std::size_t i = 0; i < nf; ++i) {
            face_offsets.push_back(static_cast<std::uint32_t>(3*i));
            face_ordinals.push_back(i);
            for (int j = 0; j < 3; ++j) faces.push_back(vertex());
            std::uint32_t role = 0, marker = 0;
            require((in >> role >> marker) &&
                    ((role == FULLMAG_FEM_FACET_ROLE_EXTERIOR && marker == 99u) ||
                     (role == FULLMAG_FEM_FACET_ROLE_MATERIAL_INTERFACE && marker == 10u)),
                    "wrong Robin or material-interface marker");
            roles.push_back(role);
            face_markers.push_back(marker);
        }
        face_offsets.push_back(3*nf);
        std::string tail;
        require(!(in >> tail) && in.eof() &&
                std::count(markers.begin(), markers.end(), 1u) == 353 &&
                std::count(face_markers.begin(), face_markers.end(), 99u) == 484,
                "unexpected fixture contents");
    }

    void map_edges()
    {
        const auto d = view();
        std::uint64_t n = 0;
        std::array<char, 512> message{};
        edges.resize(6*nt);
        const int rc = fullmag_fem_compute_p2_tet4_edge_dofs(
            &d, edges.data(), edges.size(), &n, message.data(), message.size());
        require(rc == 0 && n == n2, std::string("MFEM P2 edge map failed ") + message.data());
        std::map<std::pair<std::uint32_t, std::uint32_t>, std::uint32_t> ids;
        std::vector<bool> used(n2, false);
        for (std::size_t i = 0; i < nt; ++i) {
            for (int j = 0; j < 6; ++j) {
                const auto a = cells[4*i+pairs[j][0]], b = cells[4*i+pairs[j][1]];
                const auto id = edges[6*i+j];
                const auto row = ids.emplace(std::make_pair(std::min(a,b), std::max(a,b)), id);
                require(id >= nv && id < n2 && row.first->second == id && (!row.second || !used[id]),
                        "MFEM edge IDs disagree with geometric edge incidence");
                used[id] = true;
            }
        }
        require(ids.size() == n2 - nv, "incomplete P2 edge map");
    }

    std::vector<double> weights(int order) const
    {
        std::vector<double> w(order == 1 ? nv : n2, 0.);
        for (std::size_t i = 0; i < nt; ++i) {
            if (markers[i] == 0u) continue;
            // Each Bernstein coefficient integrates to V/10 on a straight Tet4.
            const double mass = volumes[i] / (order == 1 ? 4. : 10.);
            for (int j = 0; j < 4; ++j) w[cells[4*i+j]] += mass;
            if (order == 2) for (int j = 0; j < 6; ++j) w[edges[6*i+j]] += mass;
        }
        require(std::abs(std::accumulate(w.begin(), w.end(), 0.) - volume) < 1.e-12*volume &&
                std::count_if(w.begin(), w.end(), [](double x) { return x > 0.; }) ==
                    (order == 1 ? 129 : 726), "magnetic volume or active DOF count mismatch");
        return w;
    }
};

fullmag_fem_plan_desc_v5 make_plan(const Mesh &mesh, int order, const std::vector<double> &initial)
{
    // Match the native runner's create_v6 path for a single isotropic material.
    fullmag_fem_plan_desc_v5 v5{};
    v5.abi_version = FULLMAG_FEM_PLAN_DESC_V5_ABI_VERSION;
    v5.struct_size = sizeof(v5);
    v5.gpu_demag_solver_strategy = FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_AUTO;
    auto &v4 = v5.base;
    v4.abi_version = FULLMAG_FEM_PLAN_DESC_V4_ABI_VERSION;
    v4.struct_size = sizeof(v4);
    v4.poisson_boundary_marker = 99u;
    auto &v3 = v4.base;
    v3.abi_version = FULLMAG_FEM_PLAN_DESC_V3_ABI_VERSION;
    v3.struct_size = sizeof(v3);
    auto &v2 = v3.base;
    v2.abi_version = FULLMAG_FEM_PLAN_DESC_V2_ABI_VERSION;
    v2.struct_size = sizeof(v2);
    auto &p = v2.base;
    p.mesh = mesh.view();
    p.fe_order = static_cast<std::uint32_t>(order);
    p.hmax = 7.e-9;
    p.mfem_device_string = "cpu";
    p.gpu_device_index = -1;
    p.precision = FULLMAG_FEM_PRECISION_DOUBLE;
    p.material.saturation_magnetisation = ms;
    p.material.exchange_stiffness = 8.e-12;
    p.material.damping = .008;
    p.material.gyromagnetic_ratio = 243284.93509399358;
    p.initial_magnetization_xyz = initial.data();
    p.initial_magnetization_len = initial.size();
    p.enable_exchange = 1;
    p.has_external_field = 1;
    for (int j = 0; j < 3; ++j) p.external_field_am[j] = .800 * direction[j] / mu0;
    p.enable_demag = 1;
    p.demag_realization = FULLMAG_FEM_DEMAG_AIRBOX_ROBIN;
    p.air_box_factor = 110.e-9 / 14.e-9;
    p.poisson_boundary_marker = 99;
    p.robin_beta_mode = 2;
    p.robin_beta_factor = 2.;
    p.demag_solver.solver = FULLMAG_FEM_LINEAR_SOLVER_CG;
    p.demag_solver.preconditioner = FULLMAG_FEM_PRECONDITIONER_AMG;
    p.demag_solver.relative_tolerance = 1.e-12;
    p.demag_solver.max_iterations = 500;
    p.eager_initial_effective_field = 1;
    p.has_precession_enabled = p.precession_enabled = 1;
    // Runner ABI placeholders only. PG-BB does not integrate an LLG time step.
    p.integrator = FULLMAG_FEM_INTEGRATOR_HEUN;
    p.dt_seconds = 1.e-13;
    p.relax_stop.has_torque_tolerance_apm = 1;
    p.relax_stop.torque_tolerance_apm = tol;
    p.relax_stop.has_max_steps = 1;
    p.relax_stop.max_steps = budget;
    return v5;
}

void check_space(fullmag_fem_backend *h, const std::vector<double> &w)
{
    const auto &ctx = h->context;
    const auto &space = ctx.mfem_context.fes;
    const auto &mass = ctx.integration_weights.mfem_lumped_mass;
    const auto &mask = ctx.mesh.magnetic_node_mask;
    const int n = static_cast<int>(w.size());
    require(!ctx.gpu_state.device.lifecycle.allocated && ctx.mesh.n_nodes == nv &&
            space && space->GetNDofs() == n && space->GetTrueVSize() == n &&
            mass.size() == w.size() && mask.size() == w.size() && ctx.state.m_xyz.size() == 3*w.size(),
            "native CPU MFEM space or state size mismatch");
    for (std::size_t i = 0; i < w.size(); ++i) {
        require((mask[i] != 0u) == (w[i] > 0.) &&
                std::abs(mass[i] - w[i]) <= 1.e-11*w[i], "incorrect magnetic mask or mass");
    }
}

struct Result {
    std::vector<double> magnetization;
    Vec mean{};
    double total = 0.;
};

Result observe(fullmag_fem_backend *h, int order, const std::vector<double> &w,
               const fullmag_fem_step_stats &s)
{
    Result result;
    result.total = s.total_energy_joules;
    result.magnetization.resize(3*w.size());
    checked(h, fullmag_fem_backend_copy_field_f64(h, FULLMAG_FEM_OBSERVABLE_M,
                result.magnetization.data(), result.magnetization.size()), "read magnetization");
    auto field = [&](fullmag_fem_observable which) {
        std::vector<double> values(3*w.size());
        checked(h, fullmag_fem_backend_copy_linearization_field_f64(
            h, which, values.data(), values.size()), "read magnetic-domain field");
        return values;
    };
    const auto eff = field(FULLMAG_FEM_OBSERVABLE_H_EFF);
    const auto ex = field(FULLMAG_FEM_OBSERVABLE_H_EX);
    const auto demag = field(FULLMAG_FEM_OBSERVABLE_H_DEMAG);
    const auto ext = field(FULLMAG_FEM_OBSERVABLE_H_EXT);
    double max_torque = 0., max_norm_error = 0., max_change_on_edges = 0.;
    std::size_t peak = 0;
    for (std::size_t i = 0; i < w.size(); ++i) {
        const Vec m = triple(result.magnetization, i);
        if (w[i] == 0.) {
            require(m == Vec{}, "air-only coefficient acquired a spin");
            continue;
        }
        const double err = std::abs(norm(m) - 1.);
        require(err < 1.e-8, "non-unit or non-finite magnetic coefficient");
        max_norm_error = std::max(max_norm_error, err);
        const Vec he = triple(eff, i);
        const double torque = norm(cross(m, he));
        require(std::isfinite(torque), "non-finite torque");
        if (torque > max_torque) { max_torque = torque; peak = i; }
        for (int j = 0; j < 3; ++j) {
            const auto k = 3*i+j;
            require(std::abs(ext[k] - .800*direction[j]/mu0) < 1.e-7 &&
                    std::abs(he[j] - (ext[k] + ex[k] + demag[k])) < 1.e-7,
                    "Zeeman field or H_eff decomposition mismatch");
            result.mean[j] += w[i]*m[j] / volume;
            if (i >= nv) max_change_on_edges = std::max(max_change_on_edges, std::abs(m[j]-direction[j]));
        }
    }
    const double zeeman = -.800 * ms * volume * dot(result.mean, direction);
    const double energy_sum = s.exchange_energy_joules + s.demag_energy_joules + s.external_energy_joules;
    const Vec native_mean{s.mx, s.my, s.mz};
    std::cout << "NI_PRISM_R47_FINAL order=" << order << " step=" << s.step
              << " max_torque_apm=" << s.max_torque_Apm << " measured_torque_apm=" << max_torque
              << " peak_dof=" << peak << " max_norm_error=" << max_norm_error
              << " max_edge_component_change=" << max_change_on_edges
              << " mx=" << result.mean[0] << " my=" << result.mean[1] << " mz=" << result.mean[2]
              << " moment_x_Am2=" << ms*volume*result.mean[0]
              << " moment_y_Am2=" << ms*volume*result.mean[1]
              << " moment_z_Am2=" << ms*volume*result.mean[2]
              << " E_ex_J=" << s.exchange_energy_joules << " E_demag_J=" << s.demag_energy_joules
              << " E_zeeman_J=" << s.external_energy_joules << " E_total_J=" << result.total << '\n';
    require(max_torque <= tol && s.max_torque_Apm <= tol &&
            std::abs(max_torque-s.max_torque_Apm) <= 1.e-8, "unconfirmed physical torque");
    for (int j = 0; j < 3; ++j)
        require(std::abs(native_mean[j]-result.mean[j]) < 1.e-11, "volume-average mismatch");
    require(order == 1 || max_change_on_edges > 0., "magnetic P2 edges never relaxed");
    require(dot(result.mean, direction) > 0. && s.exchange_energy_joules > 0. &&
            s.demag_energy_joules > 0. && result.total < 0. &&
            std::abs(zeeman - s.external_energy_joules) < 1.e-11*ms*volume*.800 &&
            std::abs(energy_sum - result.total) < 1.e-11*ms*volume*.800,
            "physical energy decomposition mismatch");
    return result;
}

// These are independent cold replays of a fixed accepted chord. No replay
// can modify the accepted state, Krylov history or Armijo proof of the run.
using ProbeField = std::vector<double>;
using ProbePair = std::array<ProbeField, 2>;

struct PoissonChord {
    ProbePair m, observed_h;
    ProbeField mass;
    std::uint64_t step = 0;
    double bound = 0., slack = 0.;
};

ProbeField replay_demag(const Mesh &mesh, int order, const ProbeField &mass,
                        const ProbeField &m, double rtol, const char *endpoint)
{
    auto plan = make_plan(mesh, order, m);
    auto &p = plan.base.base.base.base;
    p.eager_initial_effective_field = 0;
    p.demag_solver.relative_tolerance = rtol;
    using Owner = std::unique_ptr<fullmag_fem_backend, decltype(&fullmag_fem_backend_destroy)>;
    Owner owner(fullmag_fem_backend_create_v6(&plan, nullptr), &fullmag_fem_backend_destroy);
    auto *h = owner.get();
    if (!h) {
        const auto *why = fullmag_fem_backend_last_error(nullptr);
        throw std::runtime_error(why ? why : "cold create_v6 failed");
    }
    const auto &ctx = h->context;
    const auto &poisson = ctx.poisson_demag;
    require(ctx.state.m_xyz == m && ctx.demag.solver.relative_tolerance == rtol &&
            !ctx.demag.solver.has_absolute_tolerance && !ctx.exchange.mfem.use_consistent_mass &&
            ctx.demag.realization == FULLMAG_FEM_DEMAG_AIRBOX_ROBIN &&
            ctx.demag.call_count == 0, "unexpected cold replay inputs");
    fullmag_fem_step_stats s{};
    checked(h, fullmag_fem_backend_snapshot_stats(h, &s), "cold Poisson snapshot");
    check_space(h, mass);
    require(ctx.state.m_xyz == m && ctx.demag.h_xyz.size() == m.size() &&
            s.demag_solve_count == 1 && s.demag_linear_iterations > 0 &&
            poisson.fresh_zero_guess_count_current_step == 1 &&
            s.demag_linear_residual == poisson.last_residual &&
            s.demag_linear_residual >= 0. && s.demag_linear_residual <= rtol,
            "missing cold solve, changed state or invalid true residual");

    // Positive Robin on all outer faces. The RHS needs no elimination.
    // The returned potential lives in gf_potential, not the initial guess.
    const auto *a = poisson.poisson_bc_op;
    const auto *rhs = poisson.rhs_vec;
    require(a && rhs && poisson.gf_potential && poisson.ess_tdof_list.empty() &&
            poisson.robin_effective_beta > 0. && poisson.potential_order == 2 &&
            a->Finalized() && a->Height() == static_cast<int>(n2) &&
            a->Width() == a->Height() && rhs->Size() == a->Height(),
            "expected the full quadratic Robin system");
    mfem::Vector x(a->Height());
    poisson.gf_potential->GetTrueDofs(x);
    require(x.Size() == a->Width(), "unexpected potential length");
    const auto *row = a->GetI();
    const auto *col = a->GetJ();
    const auto *val = a->GetData();
    const auto *phi = x.HostRead();
    const auto *b = rhs->HostRead();
    long double r2 = 0., b2 = 0.;
    for (int i = 0; i < a->Height(); ++i) {
        long double r = -static_cast<long double>(b[i]);
        for (int j = row[i]; j < row[i+1]; ++j)
            r = std::fma(static_cast<long double>(val[j]), static_cast<long double>(phi[col[j]]), r);
        r2 += r*r;
        b2 += static_cast<long double>(b[i])*b[i];
    }
    require(b2 > 0. && std::isfinite(b2), "invalid Poisson RHS");
    const long double rho = std::sqrt(r2/b2);
    std::cout << "NI_PRISM_R47_POISSON_SOLVE order=" << order << " endpoint=" << endpoint
              << " rtol=" << rtol << " iterations=" << s.demag_linear_iterations
              << " residual_native=" << s.demag_linear_residual << " residual_csr=" << rho
              << " residual_abs=" << std::sqrt(r2) << " rhs_norm=" << std::sqrt(b2) << std::endl;
    require(std::isfinite(rho) && rho <= rtol, "independent Robin CSR residual exceeds rtol");
    return ctx.demag.h_xyz;
}

// Finer minus coarser. Compare the field contributions to the stored-chord
// model directly, without subtracting nearly equal total energies. The
// envelope describes the observed differences only, never the unknown error.
long double compare_poisson(int order, const PoissonChord &c, const char *pair,
                            const ProbePair &coarse, const ProbePair &fine)
{
    constexpr auto c1 = fullmag::fem::relaxation::kArmijoCoefficient;
    long double delta_l = 0., delta_d = 0., spread = 0., margin_spread = 0.;
    long double delta_c = 0., correction_spread = 0.;
    for (int end = 0; end < 2; ++end) {
        require(coarse[end].size() == 3*c.mass.size() && fine[end].size() == coarse[end].size(),
                "missing endpoint field");
        long double diff2 = 0., ref2 = 0., peak2 = 0.;
        for (std::size_t i = 0; i < c.mass.size(); ++i) {
            if (c.mass[i] == 0.) continue;
            long double ds2 = 0., dh2 = 0., dot_sh = 0.;
            long double mm = 0., dot_mh = 0., radial = 0.;
            for (int j = 0; j < 3; ++j) {
                const auto k = 3*i+j;
                const long double ds = c.m[1][k] - c.m[0][k];
                const long double hf = fine[end][k], dh = hf - coarse[end][k];
                ds2 += ds*ds;
                dh2 += dh*dh;
                dot_sh += ds*dh;
                if (end == 0) {
                    const long double m = c.m[0][k];
                    mm += m*m;
                    dot_mh += m*dh;
                    radial += (m + c.m[1][k])*ds;
                }
                ref2 += c.mass[i]*hf*hf;
            }
            const long double w = static_cast<long double>(mu0)*ms*c.mass[i];
            const long double size = w*std::sqrt(ds2*dh2);
            if (end == 0) {
                delta_l -= w*dot_sh;
                // Separate sensitivity if q is frozen anew for each field
                // pair. A refinement retaining the original q has no dC.
                require(mm > 0., "invalid magnetic coefficient");
                const long double dc = .5L*w*(dot_mh/mm)*radial;
                delta_c += dc;
                correction_spread += std::abs(dc);
            }
            delta_d -= .5L*w*dot_sh;
            spread += .5L*size;
            margin_spread += (end == 0 ? std::abs(.5L-c1) : .5L)*size;
            diff2 += c.mass[i]*dh2;
            peak2 = std::max(peak2, dh2);
        }
        require(ref2 > 0. && std::isfinite(ref2) && std::isfinite(diff2), "invalid field norms");
        std::cout << "NI_PRISM_R47_POISSON_FIELD order=" << order << " pair=" << pair
                  << " endpoint=" << (end == 0 ? "m" : "t")
                  << " rms_diff_Apm=" << std::sqrt(diff2/volume)
                  << " max_diff_Apm=" << std::sqrt(peak2)
                  << " relative_lumped=" << std::sqrt(diff2/ref2) << '\n';
    }
    const long double margin = c1*delta_l - delta_d;
    require(std::isfinite(margin) && std::isfinite(spread) && std::isfinite(margin_spread) &&
            std::isfinite(correction_spread),
            "invalid work comparison");
    std::cout << "NI_PRISM_R47_POISSON_WORK order=" << order << " pair=" << pair
              << " stored_chord_dL_J=" << delta_l << " dD_demag_J=" << delta_d
              << " observed_spread_J=" << spread << " stored_chord_dmargin_J=" << margin
              << " stored_chord_margin_spread_J=" << margin_spread
              << " refrozen_dC_J=" << delta_c << " refrozen_dD_J=" << delta_d + delta_c
              << " refrozen_dL_J=" << delta_l + delta_c
              << " refrozen_dmargin_J=" << margin + (c1-1.L)*delta_c
              << " refrozen_margin_spread_J=" << margin_spread + std::abs(c1-1.L)*correction_spread << '\n';
    return spread;
}

void probe_poisson(const Mesh &mesh, int order, const PoissonChord &c)
{
    constexpr std::array<double, 3> rtol{1.e-12, 1.e-13, 1.e-14};
    require(c.step > 0 && c.m[0].size() == 3*c.mass.size() && c.m[1].size() == c.m[0].size(),
            "missing accepted chord");
    double peak = 0.;
    for (std::size_t i = 0; i < c.mass.size(); ++i) {
        if (c.mass[i] == 0.) continue;
        Vec s{};
        for (int j = 0; j < 3; ++j) s[j] = c.m[1][3*i+j] - c.m[0][3*i+j];
        peak = std::max(peak, norm(s));
    }
    require(peak > 0. && std::isfinite(peak), "zero or invalid magnetic chord");
    std::cout << "NI_PRISM_R47_POISSON_CHORD order=" << order << " step=" << c.step
              << " max_dm=" << peak << " proof_bound_J=" << c.bound
              << " proof_slack_J=" << c.slack << std::endl;
    std::array<ProbePair, 3> fields;
    std::array<bool, 3> complete{true, true, true};
    for (std::size_t k = 0; k < rtol.size(); ++k) {
        for (int end = 0; end < 2; ++end) {
            const char *endpoint = end == 0 ? "m" : "t";
            try {
                fields[k][end] = replay_demag(mesh, order, c.mass, c.m[end], rtol[k], endpoint);
            } catch (const std::exception &e) {
                std::cerr << "NI_PRISM_R47_POISSON_ERROR order=" << order << " endpoint=" << endpoint
                          << " rtol=" << rtol[k] << " " << e.what() << '\n';
                complete[k] = false;
            }
        }
    }
    // Preserve every available pair if the strictest solve is refused.
    // Missing endpoints still preclude calibration and the PASS marker.
    if (complete[0]) compare_poisson(order, c, "observed_to_0", c.observed_h, fields[0]);
    if (complete[2]) compare_poisson(order, c, "observed_to_2", c.observed_h, fields[2]);
    long double estimate = 0., reference = 0.;
    if (complete[0] && complete[1])
        estimate = compare_poisson(order, c, "0_to_1", fields[0], fields[1]);
    if (complete[0] && complete[2])
        reference = compare_poisson(order, c, "0_to_2", fields[0], fields[2]);
    if (complete[1] && complete[2]) compare_poisson(order, c, "1_to_2", fields[1], fields[2]);
    require(complete[0] && complete[1] && complete[2], "incomplete three-tolerance comparison");
    std::cout << "NI_PRISM_R47_POISSON_CALIBRATION order=" << order << " spread_02_over_01=";
    if (estimate > 0.) std::cout << reference/estimate;
    else std::cout << (reference > 0. ? "unbounded" : "indeterminate");
    std::cout << " certified_error_bound=0" << std::endl;
}

Result run(const Mesh &mesh, int order, PoissonChord *probe = nullptr)
{
    const auto w = mesh.weights(order);
    std::vector<double> initial(3*w.size(), 0.);
    for (std::size_t i = 0; i < w.size(); ++i)
        if (w[i] > 0.) std::copy(direction.begin(), direction.end(), initial.begin()+3*i);
    const auto plan = make_plan(mesh, order, initial);
    using Owner = std::unique_ptr<fullmag_fem_backend, decltype(&fullmag_fem_backend_destroy)>;
    Owner owner(fullmag_fem_backend_create_v6(&plan, nullptr), &fullmag_fem_backend_destroy);
    auto *h = owner.get();
    if (!h) {
        const auto *why = fullmag_fem_backend_last_error(nullptr);
        throw std::runtime_error(why ? why : "create_v6 failed");
    }
    check_space(h, w);
    checked(h, fullmag_fem_backend_begin_stage_v2(h, 0., 0.), "begin stage");
    fullmag_fem_step_stats s{};
    checked(h, fullmag_fem_backend_snapshot_stats(h, &s), "initial snapshot");
    const double initial_energy = s.total_energy_joules;
    std::cout << "NI_PRISM_R47_START order=" << order << " vertices=" << nv
              << " scalar_dofs=" << w.size() << " active_dofs="
              << std::count_if(w.begin(), w.end(), [](double x) { return x > 0.; })
              << " volume_m3=" << volume << " initial_torque_apm=" << s.max_torque_Apm
              << " initial_energy_J=" << initial_energy << " tol_apm=" << tol
              << " max_steps=" << budget << std::endl;
    require(s.step == 0 && std::isfinite(initial_energy) && std::isfinite(s.max_torque_Apm) &&
            s.max_torque_Apm > tol && s.demag_energy_joules > 0. &&
            std::abs(s.external_energy_joules + .800*ms*volume) < 1.e-11*ms*volume*.800,
            "r47 uniform initial state or applied field mismatch");

    fullmag_fem_stage_completion stop{};
    fullmag_fem_accepted_energy_proof_v1 last{};
    std::uint64_t proofs = 0, polls = 0;
    // Confirmation polls may re-evaluate the same accepted state. They must
    // neither fabricate a new accepted step nor reuse its consumed proof.
    while (!stop.has_reason && polls < budget + 3) {
        ++polls;
        const auto previous = h->context.state.m_xyz;
        const auto previous_demag = probe ? h->context.demag.h_xyz : ProbeField{};
        fullmag_fem_step_stats next{};
        const int rc = fullmag_fem_backend_relax_step(h, FULLMAG_FEM_RELAX_PROJECTED_GRADIENT_BB, &next);
        if (rc != FULLMAG_FEM_OK) {
            // Preserve the original native Armijo diagnostic. No additional
            // backend call may overwrite it before checked() reports the error.
            std::cout << "NI_PRISM_R47_ABORT order=" << order << " last_accepted_step=" << s.step
                      << " restored_m_exact=" << (previous == h->context.state.m_xyz)
                      << " restored_step=" << h->context.state.step_count
                      << " proofs=" << proofs << " last_torque_apm=" << s.max_torque_Apm
                      << " last_energy_J=" << s.total_energy_joules
                      << " last_delta_J=" << last.accepted_energy_delta_j
                      << " last_upper_J=" << last.accepted_energy_delta_upper_j
                      << " last_rhs_J=" << last.armijo_increment_rhs_j << std::endl;
            checked(h, rc, "PG-BB");
        }
        checked(h, fullmag_fem_backend_stage_completion(h, &stop), "read stop reason");
        fullmag_fem_accepted_energy_proof_v1 proof{};
        proof.abi_version = FULLMAG_FEM_ACCEPTED_ENERGY_PROOF_V1_ABI_VERSION;
        proof.struct_size = sizeof(proof);
        checked(h, fullmag_fem_backend_take_accepted_energy_proof_v1(h, &proof), "read Armijo proof");
        require(next.step <= budget && next.time_seconds == 0. && next.dt_seconds == 0. &&
                std::isfinite(next.total_energy_joules) && std::isfinite(next.max_torque_Apm) &&
                next.max_torque_Apm >= 0., "invalid PG-BB endpoint or physical time advance");
        if (next.step == s.step) {
            require(previous == h->context.state.m_xyz && !proof.accepted_energy_proof_available &&
                    (stop.has_reason || (next.max_torque_Apm <= tol &&
                     stop.torque_confirmation_samples_current > 0)), "invalid no-step return");
        } else {
            require(next.step == s.step + 1 && proof.accepted_energy_proof_available &&
                    std::isfinite(proof.accepted_energy_delta_j) &&
                    std::isfinite(proof.accepted_energy_roundoff_bound_j) &&
                    std::isfinite(proof.accepted_energy_delta_upper_j) &&
                    std::isfinite(proof.armijo_increment_rhs_j) &&
                    proof.accepted_energy_delta_j < 0. && proof.accepted_energy_roundoff_bound_j >= 0. &&
                    proof.accepted_energy_delta_upper_j ==
                        proof.accepted_energy_delta_j + proof.accepted_energy_roundoff_bound_j &&
                    proof.accepted_energy_delta_upper_j <= proof.armijo_increment_rhs_j &&
                    proof.armijo_increment_rhs_j <= 0., "missing or invalid accepted Armijo proof");
            last = proof;
            ++proofs;
            if (probe) {
                probe->m = {previous, h->context.state.m_xyz};
                probe->observed_h = {previous_demag, h->context.demag.h_xyz};
                probe->mass = h->context.integration_weights.mfem_lumped_mass;
                probe->step = next.step;
                probe->bound = proof.accepted_energy_roundoff_bound_j;
                probe->slack = proof.armijo_increment_rhs_j - proof.accepted_energy_delta_upper_j;
            }
        }
        s = next;
    }
    std::cout << "NI_PRISM_R47_STOP order=" << order << " reason=" << static_cast<int>(stop.reason)
              << " metric=" << stop.metric_name << " value=" << stop.metric_value
              << " threshold=" << stop.threshold << " confirmations=" << stop.torque_confirmation_samples_current
              << " required=" << stop.torque_confirmation_samples_required << " polls=" << polls
              << " step=" << s.step << " torque_apm=" << s.max_torque_Apm
              << " E_total_J=" << s.total_energy_joules << " proofs=" << proofs
              << " last_delta_J=" << last.accepted_energy_delta_j
              << " last_bound_J=" << last.accepted_energy_roundoff_bound_j
              << " last_upper_J=" << last.accepted_energy_delta_upper_j
              << " last_rhs_J=" << last.armijo_increment_rhs_j << std::endl;
    require(stop.has_reason && stop.reason == FULLMAG_FEM_STAGE_STOP_REASON_TORQUE &&
            stop.has_metric_name && std::string(stop.metric_name) == "max_torque_apm" &&
            stop.threshold == tol && stop.metric_value == s.max_torque_Apm && stop.metric_value <= tol &&
            stop.torque_confirmation_samples_required == 3 &&
            stop.torque_confirmation_samples_current == stop.torque_confirmation_samples_required &&
            proofs == s.step && proofs > 0 && s.total_energy_joules < initial_energy,
            "PG-BB did not reach confirmed torque convergence");
    return observe(h, order, w, s);
}

// Compare fields over Ni by exact integration. Degree elevation gives the P1
// edge control (ma+mb)/2. P2 edge controls are not midpoint samples.
// For |alpha|=4, integral(lambda^alpha)/V = prod(alpha_i!)/840.
double rms_difference(const Mesh &mesh, const Result &p1, const Result &p2)
{
    constexpr int factorial[5] = {1,1,2,6,24};
    int powers[10][4]{};
    for (int j = 0; j < 4; ++j) powers[j][j] = 2;
    for (int j = 0; j < 6; ++j)
        for (int endpoint : pairs[j]) powers[4+j][endpoint] = 1;
    double gram[10][10]{};
    for (int a = 0; a < 10; ++a) {
        for (int b = 0; b < 10; ++b) {
            double entry = (a < 4 ? 1. : 2.) * (b < 4 ? 1. : 2.) / 840.;
            for (int j = 0; j < 4; ++j) entry *= factorial[powers[a][j]+powers[b][j]];
            gram[a][b] = entry;
        }
    }
    double integral = 0.;
    for (std::size_t i = 0; i < nt; ++i) {
        if (mesh.markers[i] == 0u) continue;
        Vec d[10]{};
        for (int a = 0; a < 10; ++a) {
            const auto v = a < 4 ? mesh.cells[4*i+a] : mesh.edges[6*i+a-4];
            const auto left = a < 4 ? v : mesh.cells[4*i+pairs[a-4][0]];
            const auto right = a < 4 ? v : mesh.cells[4*i+pairs[a-4][1]];
            for (int k = 0; k < 3; ++k)
                d[a][k] = p2.magnetization[3*v+k] -
                    .5*(p1.magnetization[3*left+k]+p1.magnetization[3*right+k]);
        }
        for (int a = 0; a < 10; ++a)
            for (int b = 0; b < 10; ++b)
                integral += mesh.volumes[i] * gram[a][b] * dot(d[a], d[b]);
    }
    require(std::isfinite(integral) && integral >= 0., "invalid integrated P1/P2 difference");
    return std::sqrt(integral / volume);
}
} // namespace

#ifndef FULLMAG_NI_PRISM_FIXTURE
#define FULLMAG_NI_PRISM_FIXTURE "tests/ni_prism_r47.txt"
#endif

int main(int argc, char **argv)
{
    std::cout << std::setprecision(17);
    const bool probing = argc == 3 && std::string(argv[2]) == "--poisson-probe";
    const char *test = probing ? "fem_ni_prism_poisson_probe" : "fem_ni_prism_pgbb_contract";
    if (argc > 3 || (argc == 3 && !probing && std::string(argv[2]) != "1" && std::string(argv[2]) != "2")) {
        std::cerr << "usage: fem_ni_prism_pgbb_contract [fixture.txt [1|2|--poisson-probe]]\n";
        return 2;
    }
    const int only = argc == 3 && !probing ? argv[2][0]-'0' : 0;
    try {
        Mesh mesh(argc > 1 ? argv[1] : FULLMAG_NI_PRISM_FIXTURE);
        Result results[2];
        bool ok = true;
        for (int order = 1; order <= 2; ++order) {
            if (only && only != order) continue;
            try {
                if (order == 2) mesh.map_edges();
                PoissonChord chord;
                results[order-1] = run(mesh, order, probing ? &chord : nullptr);
                if (probing) probe_poisson(mesh, order, chord);
                std::cout << "NI_PRISM_R47_ORDER_PASS order=" << order << std::endl;
            } catch (const std::exception &e) {
                std::cerr << "FAIL: " << test << "_P" << order << " " << e.what() << '\n';
                ok = false;
            }
        }
        if (!ok) return 1;
        if (probing) {
            std::cout << "PASS: fem_ni_prism_poisson_probe\n";
            return 0;
        }
        if (!only) {
            const double rms = rms_difference(mesh, results[0], results[1]);
            std::cout << "NI_PRISM_R47_PAIR rms_m=" << rms
                      << " delta_E_J=" << results[1].total - results[0].total
                      << " delta_mx=" << results[1].mean[0]-results[0].mean[0]
                      << " delta_my=" << results[1].mean[1]-results[0].mean[1]
                      << " delta_mz=" << results[1].mean[2]-results[0].mean[2] << '\n';
            std::cout << "PASS: fem_ni_prism_pgbb_contract\n";
        }
        return 0;
    } catch (const std::exception &e) {
        std::cerr << "FAIL: " << test << " " << e.what() << '\n';
        return 1;
    }
}
