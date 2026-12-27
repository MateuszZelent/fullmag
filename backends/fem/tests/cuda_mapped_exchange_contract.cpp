// Device contract for an isolated mapped exchange + uniform Zeeman operator.
// The full mapped GPU stage remains blocked. Never pass this test on a CPU.
#include "context.hpp"
#include "core/fem_field_buffers.hpp"
#include "core/fem_material_runtime.hpp"
#include "core/fem_mesh.hpp"
#include "cpu/mfem/interactions/zeeman_uniform_field.hpp"
#include "cpu/mfem/runtime/mfem_context.hpp"
#include "fem_common.hpp"
#include "gpu/cuda/exchange/mapped_exchange.hpp"

#include <cuda_runtime.h>
#include <mfem.hpp>
#include <algorithm>
#include <array>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <string>
#include <vector>

namespace {
using namespace fullmag::fem;
constexpr double h = 12.e-9, h3 = h*h*h;
constexpr double ms1 = 4.e5, ms2 = 8.e5;
constexpr double a1 = 7.e-12, a2 = 22.e-12;

void check(bool value, const std::string &message)
{
    if (!value) {
        std::fprintf(stderr, "FAIL: %s\n", message.c_str());
        std::exit(1);
    }
}

void checked(cudaError_t status)
{
    check(status == cudaSuccess, cudaGetErrorString(status));
}

std::vector<double> read_device(const double *data, std::size_t n)
{
    check(data != nullptr, "missing CUDA output");
    std::vector<double> values(n);
    checked(cudaMemcpy(values.data(), data, n*sizeof(double), cudaMemcpyDeviceToHost));
    return values;
}

void expect(double actual, double expected, double scale, const char *label)
{
    if (!std::isfinite(actual) || std::abs(actual-expected) > 2.e-10*scale) {
        std::fprintf(stderr, "%s: %.17g expected %.17g, scale %.17g\n",
                     label, actual, expected, scale);
        std::exit(1);
    }
}

// Opposite ordering across 012. Translating disjoint copies exercises the
// last partial CUDA block without changing the exact local integrals.
void make_mesh(Context &ctx, unsigned copies, bool second_magnet)
{
    std::vector<double> points, midpoints;
    std::vector<uint32_t> edges, types, cells, markers, offsets{0};
    std::vector<uint64_t> ordinals;
    for (unsigned k = 0; k < copies; ++k) {
        const double x = 3.*k;
        const auto first = 5*k;
        for (double v : {x,0.,0., x+1.,0.,0., x,1.,0., x,0.,1., x,0.,-1.}) {
            points.push_back(h*v);
        }
        for (unsigned i : {0u,1u,2u,3u, 0u,2u,1u,4u}) cells.push_back(first+i);
        types.insert(types.end(), 2, FULLMAG_FEM_CELL_TET4);
        markers.insert(markers.end(), {3u, second_magnet ? 5u : 0u});
        ordinals.insert(ordinals.end(), {2*k,2*k+1});
        offsets.insert(offsets.end(), {8*k+4,8*k+8});
        for (unsigned i = 0; i < 4; ++i) for (unsigned j = i+1; j < 5; ++j) {
            if (i == 3 && j == 4) continue;
            edges.insert(edges.end(), {first+i,first+j});
            for (unsigned d = 0; d < 3; ++d) {
                double midpoint = .5*(points[3*(first+i)+d]+points[3*(first+j)+d]);
                if (i == 1 && j == 2 && d == 0) midpoint += .2*h;
                midpoints.push_back(midpoint);
            }
        }
    }
    const uint32_t zero = 0;
    fullmag_fem_mesh_desc mesh{};
    mesh.abi_version = FULLMAG_FEM_MESH_DESC_ABI_VERSION;
    mesh.struct_size = sizeof(mesh);
    mesh.nodes_xyz = points.data();
    mesh.nodes_xyz_len = points.size();
    mesh.cell_types = types.data();
    mesh.cell_types_len = types.size();
    mesh.cell_offsets = offsets.data();
    mesh.cell_offsets_len = offsets.size();
    mesh.cell_nodes = cells.data();
    mesh.cell_nodes_len = cells.size();
    mesh.cell_markers = markers.data();
    mesh.cell_markers_len = markers.size();
    mesh.cell_global_ordinals = ordinals.data();
    mesh.cell_global_ordinals_len = ordinals.size();
    mesh.facet_offsets = &zero;
    mesh.facet_offsets_len = 1u;
    mesh.geometry_edges = edges.data();
    mesh.geometry_edges_len = edges.size();
    mesh.geometry_points_m = midpoints.data();
    mesh.geometry_points_m_len = midpoints.size();
    std::string error;
    check(import_mesh_descriptor(mesh, ctx.mesh, error), error);
}

void exercise(unsigned p, unsigned copies, bool dg0, bool second_magnet)
{
    Context ctx;
    make_mesh(ctx, copies, second_magnet);
    ctx.base_plan.fe_order = p;
    ctx.base_plan.precision = FULLMAG_FEM_PRECISION_DOUBLE;
    ctx.mfem_device.device_string_override = "cpu"; // MFEM assembly only.
    ctx.exchange.enabled = true;
    ctx.exchange.mfem.use_consistent_mass = false;
    ctx.demag.enabled = false;
    auto &material = ctx.material_fields;
    material.material.saturation_magnetisation = dg0 ? 1.4e6 : ms1;
    material.material.exchange_stiffness = dg0 ? 3.e-12 : a1;
    material.material.damping = .5;
    material.material.gyromagnetic_ratio = 2.211e5;
    if (dg0) for (unsigned k = 0; k < copies; ++k) {
        material.Ms_element_field.insert(material.Ms_element_field.end(),
                                          {ms1, second_magnet ? ms2 : 0.});
        material.A_element_field.insert(material.A_element_field.end(),
                                         {a1, second_magnet ? a2 : 0.});
    }
    ctx.zeeman.has_external_field = true;
    ctx.zeeman.external_field_am = {2.e4, 8.e4, -3.e4};
    initialize_magnetic_masks(ctx);
    std::string error;
    check(initialize_material_runtime(ctx, error), error);
    PreparedMfemMagnetization prepared;
    if (p == 2) check(prepare_quadratic_magnetization(ctx, prepared, error), error);
    else check(compute_node_volumes(ctx, &error), error);
    const auto n = ctx.mesh.magnetization_dof_count();
    check(n == copies*(p == 2 ? 14u : 5u), "one field control per vertex and P2 edge");
    ctx.state.m_xyz.assign(3*n, 0.);
    for (unsigned i = 0; i < n; ++i) ctx.state.m_xyz[3*i] = 1.;
    initialize_uniform_zeeman_field(ctx);
    initialize_context_field_buffers(ctx);
    check(context_initialize_mfem(ctx, error, p == 2 ? &prepared : nullptr), error);

    MappedGpuExchange op;
    check(!op.apply(error), "cannot apply an empty mapped operator");
    check(op.prepare(ctx, error), error);
    check(!op.apply(error), "must upload a complete input first");
    check(op.upload_input(ctx.state.m_xyz, error), error);
    check(op.apply(error), error);
    checked(cudaStreamSynchronize(nullptr));
    check(op.field() != nullptr, "missing constant exchange field");
    for (auto *axis : {op.field()->x, op.field()->y, op.field()->z}) {
        for (auto value : read_device(axis, n)) check(value == 0., "constant field nullspace");
    }
    check(read_device(op.energies(), 2)[0] == 0., "constant exchange energy");

    const auto volumes = read_device(op.volumes(), n);
    const auto moments = read_device(op.moments(), n);
    std::vector<double> probe(3*n), h_expected(n);
    // F/h=(x*(1+.8*y),y,+/-z). For u=physical z/h the exact weak
    // exchange row follows from the reference Bernstein derivative in z.
    for (unsigned i = 0; i < n; ++i) {
        unsigned lo = i, hi = i;
        if (i >= ctx.mesh.n_nodes) {
            mfem::Array<int> ends;
            ctx.mfem_context.mesh->GetEdgeVertices(static_cast<int>(i-ctx.mesh.n_nodes), ends);
            lo = ends[0];
            hi = ends[1];
        }
        check(lo/5 == hi/5, "no cross-copy edge");
        lo %= 5;
        hi %= 5;
        const bool upper = lo != 4 && hi != 4;
        const bool lower = second_magnet && lo != 3 && hi != 3;
        const double ay = p == 1 ? (lo == 2) : (lo == 2)+(hi == 2);
        const double v = h3*(1.+.8*(1.+ay)/(p+4.))/(p == 1 ? 24. : 60.);
        const double w = (upper*ms1+lower*ms2)*v;
        expect(volumes[i], (upper+lower)*v, v, "volume row");
        expect(moments[i], w, w, "moment row");
        const int center = (lo == 0 || hi == 0);
        const double stiffness = h*(1.+.8*(1.+ay)/(p+3.))/(p == 1 ? 6. : 12.);
        const double su = stiffness*(upper*a1*((lo == 3 || hi == 3)-center)
                                   - lower*a2*((lo == 4 || hi == 4)-center));
        h_expected[i] = w ? -2.*su/(kMu0*w) : 0.;
        const double u = .5*((lo == 3)+(hi == 3)-(lo == 4)-(hi == 4));
        // A linear operator probe, not a time step or a normalized state.
        probe[3*i] = u;
        probe[3*i+1] = 2.*u;
        probe[3*i+2] = 1.-u;
    }
    check(op.upload_input(probe, error), error);
    check(!op.energies() && !op.field(), "input replacement invalidates output");
    const auto before = op.audit().counters;
    check(op.apply(error), error);
    check(op.apply(error), error);
    checked(cudaStreamSynchronize(nullptr));
    const auto after = op.audit().counters;
    check(before.h2d_bytes > 0 && before.h2d_bytes == after.h2d_bytes &&
          before.d2h_bytes == after.d2h_bytes && !after.hot_loop_h2d_bytes &&
          !after.hot_loop_d2h_bytes, "mapped apply transferred host buffers");
    const auto *field = op.field();
    check(field != nullptr, "missing mapped exchange field");
    const auto hx = read_device(field->x, n), hy = read_device(field->y, n), hz = read_device(field->z, n);
    const double scale = 2.*a2/(kMu0*ms1*h*h);
    for (unsigned i = 0; i < n; ++i) {
        const auto ref = h_expected[i];
        const double unit = moments[i] > 0. ? std::max(scale, std::abs(ref)) : 0.;
        expect(hx[i], ref, unit, "exchange x");
        expect(hy[i], 2.*ref, 2.*unit, "exchange y");
        expect(hz[i], -ref, unit, "exchange z");
    }
    const auto energies = read_device(op.energies(), 2);
    const double exchange = copies*6.*(a1+second_magnet*a2)*h/5.;
    const double external = -kMu0*copies*h3*
        (-3.e4*(ms1+second_magnet*ms2)/5. + 21.e4*(ms1-second_magnet*ms2)*(1./24.+.8/120.));
    expect(energies[0], exchange, exchange, "exchange energy");
    expect(energies[1], external, std::abs(external), "Zeeman energy");

    // Check d(E_ex + E_Z) on a path of unit control vectors, independently
    // of the polynomial operator probe and the absolute energy formulas.
    if (copies == 1 && second_magnet) {
        const auto energy = [&](double t) {
            for (unsigned i = 0; i < n; ++i) {
                const double angle = .19*(1+i%9) + t*(.57+.07*(i%7));
                probe[3*i] = std::cos(angle);
                probe[3*i+1] = std::sin(angle);
                probe[3*i+2] = 0.;
            }
            check(op.upload_input(probe, error) && op.apply(error), error);
            checked(cudaStreamSynchronize(nullptr));
            const auto e = read_device(op.energies(), 2);
            return e[0] + e[1];
        };
        const double e0 = energy(0.);
        const auto x0 = read_device(op.field()->x, n);
        const auto y0 = read_device(op.field()->y, n);
        double slope = 0., norm = std::abs(e0);
        for (unsigned i = 0; i < n; ++i) {
            const double tangent = .57+.07*(i%7);
            const double term = -kMu0*moments[i]*tangent*
                (-probe[3*i+1]*(x0[i]+2.e4) + probe[3*i]*(y0[i]+8.e4));
            slope += term;
            norm += std::abs(term);
        }
        const double step = 5.e-5;
        const double plus = energy(step);
        const double minus = energy(-step);
        check(std::isfinite(norm) && norm > 0. &&
              std::abs((plus-minus)/(2.*step)-slope) < 1.e-8*norm,
              "unit-sphere energy derivative disagrees with mapped fields");
    }

    if (dg0 && second_magnet && copies == 1) {
        // The legacy periodic upload accepts class moments. Mapped exchange
        // has no periodic assembly yet and must discard the previous weights.
        ctx.mesh.periodic_reduced_node_count = 1u;
        error.clear();
        check(!op.prepare(ctx, error) && error.find("nonperiodic") != std::string::npos &&
              !op.volumes() && !op.moments() && !op.field() && !op.energies(),
              "periodic classes must invalidate the mapped DG0 operator");
        check(!ctx.gpu_state.device.lifecycle.initialized, "rejection changed the source GPU state");
        ctx.mesh.periodic_reduced_node_count = 0u;
        error.clear();
        check(op.prepare(ctx, error), error);
        check(read_device(op.volumes(), n) == volumes && read_device(op.moments(), n) == moments,
              "preparing after periodic rejection changed the mapped DG0 weights");
        check(op.upload_input(probe, error), error);
        check(op.apply(error), error);
        checked(cudaStreamSynchronize(nullptr));
    }

    probe.pop_back();
    check(!op.upload_input(probe, error) && !op.apply(error) && !op.energies(),
          "partial input cannot reuse a previous result");
    const double midpoint = ctx.mesh.geometry_points_m[12];
    ctx.mesh.geometry_points_m[12] -= .1*h;
    check(!op.prepare(ctx, error) && error.find("stale") != std::string::npos &&
          !op.volumes() && !op.moments(), "changed map must invalidate the assembled operator");
    ctx.mesh.geometry_points_m[12] = midpoint;
    ctx.exchange.mfem.use_consistent_mass = true;
    check(!op.prepare(ctx, error), "consistent mass cannot reuse the lumped CUDA operator");
    ctx.exchange.mfem.use_consistent_mass = false;
    if (dg0) {
        ctx.material_fields.Ms_element_field[0] *= 2.;
        check(!op.prepare(ctx, error) && !op.moments(), "changed DG0 material cannot reuse W");
        ctx.material_fields.Ms_element_field[0] *= .5;
    }
    ctx.integration_weights.mfem_lumped_mass.pop_back();
    check(!op.prepare(ctx, error) && !op.volumes(), "missing volume cannot use flat weights");
    check(!ctx.gpu_state.device.lifecycle.initialized, "source execution state was mutated");
    context_destroy_mfem(ctx);
    std::printf("CUDA mapped exchange: P%u %u controls, DG0=%d, second magnet=%d\n",
                p, n, dg0, second_magnet);
}
} // namespace

int main()
{
    int device = -1;
    checked(cudaGetDevice(&device));
    cudaDeviceProp info{};
    checked(cudaGetDeviceProperties(&info, device));
    std::printf("CUDA device %d: %s (sm_%d%d)\n", device, info.name, info.major, info.minor);
    for (unsigned p : {1u, 2u}) {
        exercise(p, 1, false, false);
        exercise(p, 1, true, false);
        exercise(p, 1, true, true);
    }
    exercise(2, 20, true, true);
    int final_device = -1;
    checked(cudaGetDevice(&final_device));
    check(final_device == device, "mapped exchange changed CUDA device");
    std::string uuid;
    constexpr char hex[] = "0123456789abcdef";
    for (auto byte : info.uuid.bytes) {
        const auto value = static_cast<unsigned char>(byte);
        uuid += hex[value >> 4];
        uuid += hex[value & 15];
    }
    check(uuid.size() == 32 && uuid.find_first_not_of('0') != std::string::npos, "missing CUDA UUID");
    std::printf("FULLMAG_MAPPED_CUDA_V1 %d %s %d%d-real\n",
                device, uuid.c_str(), info.major, info.minor);
    std::puts("PASS: mapped CUDA volumes, moments, exchange field, exchange and uniform Zeeman energies");
    return 0;
}
