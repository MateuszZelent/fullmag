#include "cpu/frequency_domain/operators/bernstein_tangent_transfer.hpp"
#include "cpu/frequency_domain/operators/bernstein_exchange_rows.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <complex>
#include <cstdio>
#include <cstdlib>
#include <limits>
#include <vector>

namespace {

namespace fd = fullmag::fem::frequency_domain;
using Transfer = fd::BernsteinTangentTransfer;
using Status = fd::FrequencyDomainStatus;
using Pair = std::array<std::uint32_t, 2>;
using Complex = std::complex<double>;

void check(bool condition, const char *detail)
{
    if (!condition) {
        std::fprintf(stderr, "FAIL: %s\n", detail);
        std::exit(EXIT_FAILURE);
    }
}

using Vec = std::vector<double>;

Complex entry(const Vec &v, std::size_t i)
{
    return {v[i], v[v.size()/2+i]};
}

Complex pairing(const Vec &q, const Vec &r, const Vec *w, bool rotate)
{
    Complex z{};
    for (std::size_t i = 0; i < q.size()/4; ++i) {
        const auto x = entry(r, 2*i);
        const auto y = entry(r, 2*i+1);
        z += (w ? (*w)[i] : 1.) *
             (std::conj(entry(q, 2*i)) * (rotate ? -y : x) +
              std::conj(entry(q, 2*i+1)) * (rotate ? x : y));
    }
    return z;
}

void tangent_contract()
{
    // One tetrahedron, deliberately permuted edge ordinals. Vary both m
    // and the independent in-plane gauge. No common Cartesian tangent axis.
    std::vector<Pair> edges{{1,3}, {0,2}, {0,3}, {2,3}, {0,1}, {1,2}};
    std::vector<fd::TangentFrameNode> frames(10);
    Vec volumes(10), moments(10), q(16), r(40);
    for (std::size_t i = 0; i < frames.size(); ++i) {
        auto &f = frames[i];
        const double a = .37*i, b = .51*i, c = .23*i;
        const double u[] = {std::cos(a)*std::cos(b), std::cos(a)*std::sin(b), -std::sin(a)};
        const double v[] = {-std::sin(b), std::cos(b), 0.};
        f.m[0] = std::sin(a)*std::cos(b);
        f.m[1] = std::sin(a)*std::sin(b);
        f.m[2] = std::cos(a);
        for (int j = 0; j < 3; ++j) {
            f.e1[j] = std::cos(c)*u[j] + std::sin(c)*v[j];
            f.e2[j] = std::cos(c)*v[j] - std::sin(c)*u[j];
        }
        volumes[i] = (1.+.2*i)*1.e-26;
        moments[i] = volumes[i]*(4.e5+1.e5*i);
    }
    for (std::size_t i = 0; i < q.size(); ++i) q[i] = std::sin(.87*i+.25);
    for (std::size_t i = 0; i < r.size(); ++i) r[i] = std::cos(.42*i+.43);
    Transfer transfer;
    char error[128]{};
    check(transfer.prepare(edges, frames, volumes, moments, error) == Status::ok, error);
    Vec p(40), weak(16), field(16), native(16);
    check(transfer.prolong(q.data(), q.size(), p.data(), p.size(), error) == Status::ok, error);
    for (std::size_t i = 0; i < frames.size(); ++i) {
        std::array<Complex,3> cart{};
        const auto id = static_cast<std::uint32_t>(i);
        const Pair ends = i < 4 ? Pair{id,id} : edges[i-4];
        for (auto v : ends) {
            for (int j = 0; j < 3; ++j) {
                cart[j] += .5*(frames[v].e1[j]*entry(q, 2*v) + frames[v].e2[j]*entry(q, 2*v+1));
            }
        }
        const auto &f = frames[i];
        Complex normal{};
        for (int j = 0; j < 3; ++j) normal += f.m[j]*cart[j];
        for (int j = 0; j < 3; ++j) {
            const Complex lifted = f.e1[j]*entry(p, 2*i) + f.e2[j]*entry(p, 2*i+1);
            check(std::abs(lifted - (cart[j]-normal*f.m[j])) < 2.e-14,
                  "Cartesian interpolation and tangent projection");
        }
    }

    using Kind = Transfer::Restriction;
    auto restrict_to = [&](Kind kind, Vec &out) {
        check(transfer.restrict_residual(kind, r.data(), r.size(), out.data(), out.size(), error)
              == Status::ok, error);
    };
    restrict_to(Kind::weak, weak);
    restrict_to(Kind::field, field);
    restrict_to(Kind::native_rf, native);
    const auto &coarse = transfer.coarse();
    const auto &wc = coarse.moment_am2;
    check(std::abs(pairing(p,r,nullptr,false)-pairing(q,weak,nullptr,false)) < 2.e-13,
          "weak functionals use the unweighted transpose");
    check(std::abs(pairing(p,r,&moments,false)-pairing(q,field,&wc,false)) < 2.e-33,
          "strong fields use the moment adjoint");
    // Compare every DOF of T1 R r with P* T2 r. Undo the precession
    // before applying the weak transfer and keep the SI row weights.
    const double mu0 = 4.e-7 * std::acos(-1.);
    const double gamma_h = 193.6e9 * mu0;
    auto to_weak = [&](const Vec &in, const Vec &weights) {
        Vec out(in.size(), 0.);
        for (std::size_t k = 0; k < weights.size(); ++k) {
            for (std::size_t offset : {std::size_t{0}, in.size()/2}) {
                const auto i = offset + 2*k;
                const auto factor = mu0 * weights[k] / gamma_h;
                out[i] = -factor*in[i+1];
                out[i+1] = factor*in[i];
            }
        }
        return out;
    };
    const auto weak_fine = to_weak(r, moments);
    const auto weak_coarse = to_weak(native, wc);
    Vec direct(weak_coarse.size(), 0.);
    check(transfer.restrict_residual(Kind::weak, weak_fine.data(), weak_fine.size(),
                                    direct.data(), direct.size(), error) == Status::ok, error);
    double discrepancy = 0., norm = 0.;
    for (std::size_t i = 0; i < direct.size(); ++i) {
        const double delta = weak_coarse[i] - direct[i];
        discrepancy += delta*delta;
        norm += direct[i]*direct[i];
    }
    check(norm > 0. && std::sqrt(discrepancy/norm) < 1.e-12,
          "strong LLG residual and weak moment transfer disagree");
    const auto left = pairing(p,r,&moments,true);
    check(std::abs(left - pairing(q,native,&wc,true)) < 2.e-33, "native LLG duality");
    check(std::abs(left - pairing(q,field,&wc,true)) > 1.e-22, "gyro rotation cannot be dropped");
    check(std::abs(pairing(p,r,&volumes,true)-pairing(q,native,&coarse.volume_m3,true)) > 1.e-29,
          "Ms contrast distinguishes moment and volume weights");
    check(transfer.prolong(q.data(), q.size()-1, p.data(), p.size(), error) != Status::ok,
          "short input");
    check(transfer.restrict_residual(Kind::native_rf, r.data(), r.size(), q.data(), q.size()-1, error)
          != Status::ok, "short output");
    Vec alias(p.size()+1);
    check(transfer.prolong(alias.data(), q.size(), alias.data()+1, p.size(), error) != Status::ok,
          "overlap");
    r[14] = std::numeric_limits<double>::quiet_NaN();
    check(transfer.restrict_residual(Kind::native_rf, r.data(), r.size(), q.data(), q.size(), error)
          != Status::ok, "nonfinite residual");
    const auto invalid = [&](const char *detail) {
        check(transfer.prepare(edges, frames, volumes, moments, error) != Status::ok &&
              transfer.coarse().moment_am2.empty() && error[0] != '\0', detail);
    };
    edges[0] = {0,2};
    invalid("aliased edge");
    edges[0] = {1,4};
    invalid("missing active endpoint");
    edges[0] = {1,3};
    for (double &v : frames[5].e2) v = -v;
    invalid("left-handed frame");
    for (double &v : frames[5].e2) v = -v;
    moments[4] = 0.;
    invalid("zero magnetic moment");
}

#if FULLMAG_HAS_MFEM_STACK
int accept_rows(void *data, std::uint64_t n, const double *, const std::int32_t *,
                const std::int32_t *, const double *, std::uint64_t)
{
    ++*static_cast<int *>(data);
    return n == 10 || n == 14 ? 0 : -1;
}

void curved_rows_contract(bool include_lower)
{
    // F/h=(x+.8xy,y,z) on both sides. det DF/h^3=1+.8y.
    constexpr double h = 12.e-9, h3 = h*h*h;
    const double points[] = {0,0,0, h,0,0, 0,h,0, 0,0,h, 0,0,-h};
    const std::uint32_t types[] = {FULLMAG_FEM_CELL_TET4, FULLMAG_FEM_CELL_TET4};
    const std::uint32_t offsets[] = {0,4,8}, vertices[] = {0,1,2,3, 0,2,1,4};
    const std::uint64_t ordinals[] = {0,1};
    const std::uint32_t markers[] = {3,include_lower ? 4u : 0u}, facets[] = {0};
    const std::uint32_t edges[] = {0,1, 0,2, 0,3, 0,4, 1,2, 1,3, 1,4, 2,3, 2,4};
    const double mid[] = {
        .5*h,0,0, 0,.5*h,0, 0,0,.5*h, 0,0,-.5*h,
        .7*h,.5*h,0, .5*h,0,.5*h, .5*h,0,-.5*h, 0,.5*h,.5*h, 0,.5*h,-.5*h};
    fullmag_fem_mesh_desc mesh{};
    mesh.abi_version = FULLMAG_FEM_MESH_DESC_ABI_VERSION;
    mesh.struct_size = sizeof(mesh);
    mesh.nodes_xyz = points;
    mesh.nodes_xyz_len = 15u;
    mesh.cell_types = types;
    mesh.cell_markers = markers;
    mesh.cell_global_ordinals = ordinals;
    mesh.cell_types_len = mesh.cell_markers_len = mesh.cell_global_ordinals_len = 2u;
    mesh.cell_offsets = offsets;
    mesh.cell_offsets_len = 3u;
    mesh.cell_nodes = vertices;
    mesh.cell_nodes_len = 8u;
    mesh.facet_offsets = facets;
    mesh.facet_offsets_len = 1u;
    mesh.geometry_edges = edges;
    mesh.geometry_edges_len = 18u;
    mesh.geometry_points_m = mid;
    mesh.geometry_points_m_len = 27u;

    // Independent oracle from the public, unfiltered MFEM map, including air.
    std::uint32_t dofs[12]{};
    std::uint64_t n = 0;
    char error[128]{};
    check(fullmag_fem_compute_p2_tet4_edge_dofs(&mesh,dofs,12,&n,error,sizeof(error)) == 0 &&
          n == 14, error);
    const Vec ms{4.e5,include_lower ? 8.e5 : 0.}, exchange{8.e-12,include_lower ? 6.e-12 : 0.};
    Vec v2(n), w2(n), v1(5), w1(5);
    const Pair pairs[] = {{0,1},{0,2},{0,3},{1,2},{1,3},{2,3}};
    for (int e = 0; e < (include_lower ? 2 : 1); ++e) {
        const auto *cell = vertices+4*e;
        for (int i = 0; i < 4; ++i) {
            const auto v = cell[i];
            const double a = h3*(1.+.8*(1.+(v==2))/5.)/24.;
            const double b = h3*(1.+.8*(1.+2.*(v==2))/6.)/60.;
            v1[v] += a;
            w1[v] += a*ms[e];
            v2[v] += b;
            w2[v] += b*ms[e];
        }
        for (int i = 0; i < 6; ++i) {
            const auto k = dofs[6*e+i];
            check(k >= 5 && k < n, "edge ordinal");
            const double b = h3*(1.+.8*(1.+(cell[pairs[i][0]]==2)+(cell[pairs[i][1]]==2))/6.)/60.;
            v2[k] += b;
            w2[k] += b*ms[e];
        }
    }
    std::vector<std::uint64_t> active;
    for (std::uint64_t i = 0; i < n; ++i) if (v2[i] > 0.) active.push_back(i);
    std::vector<fd::TangentFrameNode> frames(active.size());
    Transfer transfer;
    int calls = 0;
    auto assemble = [&]() {
        return fullmag::fem::assemble_bernstein_transfer_rf_rows(
            mesh, exchange, ms, active, n, frames, transfer, accept_rows, &calls, error, sizeof(error));
    };
    check(assemble() == 0 && calls == 1, error);
    const auto &p1 = transfer.coarse();
    const auto &p2 = transfer.fine();
    check(p1.volume_m3.size() == (include_lower ? 5u : 4u) && p2.volume_m3.size() == active.size(),
          "active compact spaces");
    for (std::size_t i = 0; i < active.size(); ++i) {
        const auto j = active[i];
        check(std::abs(p2.volume_m3[i]/v2[j]-1.) < 2.e-12 &&
              std::abs(p2.moment_am2[i]/w2[j]-1.) < 2.e-12, "P2 moments");
        if (j < 5) {
            check(std::abs(p1.volume_m3[i]/v1[j]-1.) < 2.e-12 &&
                  std::abs(p1.moment_am2[i]/w1[j]-1.) < 2.e-12, "P1 moments");
        }
    }
    frames.pop_back();
    check(assemble() != 0 && calls == 1 && transfer.fine().volume_m3.empty(),
          "invalid transfer setup does not publish rows or stale weights");
}
#endif

} // namespace

int main()
{
    tangent_contract();
#if FULLMAG_HAS_MFEM_STACK
    curved_rows_contract(false);
    curved_rows_contract(true);
    std::puts("PASS: fem_bernstein_tangent_transfer_contract");
#endif
    return EXIT_SUCCESS;
}
