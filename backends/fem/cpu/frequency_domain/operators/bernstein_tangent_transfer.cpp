#include "cpu/frequency_domain/operators/bernstein_tangent_transfer.hpp"

#include "frequency_domain/checked_extent.hpp"

#include <algorithm>
#include <cmath>
#include <cstdio>
#include <exception>
#include <functional>
#include <limits>
#include <utility>

namespace fullmag::fem::frequency_domain {
namespace {

using Status = FrequencyDomainStatus;

Status fail(char error[128], const char *why, Status status = Status::validation_error) noexcept
{
    if (error) std::snprintf(error, 128, "%s", why);
    return status;
}

bool valid_frame(const TangentFrameNode &f) noexcept
{
    constexpr double eps = 1.e-8;
    const auto unit = [](const double *u) { return std::abs(dot3(u,u)-1.) <= 1.e-8; };
    if (!unit(f.m) || !unit(f.e1) || !unit(f.e2) || std::abs(dot3(f.e1,f.e2)) > eps) {
        return false;
    }
    for (int i = 0; i < 3; ++i) {
        const int j = (i+1)%3, k = (i+2)%3;
        if (std::abs(f.e1[j]*f.e2[k] - f.e1[k]*f.e2[j] - f.m[i]) > eps) return false;
    }
    return true;
}

bool positive(double x) noexcept
{
    return x > 0. && std::isfinite(x);
}

bool valid_buffers(
    std::size_t nv, std::size_t n,
    const double *coarse, std::size_t coarse_len,
    const double *fine, std::size_t fine_len) noexcept
{
    if (!nv || n <= nv || !coarse || !fine || coarse_len != 4*nv || fine_len != 4*n) {
        return false;
    }
    const std::less<const double *> before;
    return !before(coarse, fine+fine_len) || !before(fine, coarse+coarse_len);
}

Status check_result(const double *out, std::size_t count, char error[128]) noexcept
{
    if (!std::all_of(out, out+count, [](double x){ return std::isfinite(x); })) {
        return fail(error, "Nonfinite Bernstein tangent transfer result", Status::operator_error);
    }
    return Status::ok;
}

} // namespace

bool BernsteinTangentTransfer::block_budget(
    std::uint64_t rows, std::uint64_t edges,
    std::uint64_t limit, std::uint64_t &available) noexcept
{
    available = 0;
    // Bounds also make all byte counts below representable in uint64_t.
    if (rows > std::numeric_limits<int>::max() || edges < 6 ||
        edges >= rows || rows-edges < 4) return false;
    const auto vertices = rows-edges;
    const auto held = (rows+vertices)*2*sizeof(double) + edges*(sizeof(Edge)+sizeof(Endpoints));
    // The sorted duplicate-check copy dies before the map and degree array.
    const auto scratch = rows*2*sizeof(double) + vertices*sizeof(unsigned);
    if (limit < held+scratch) return false;
    available = limit-held;
    return true;
}

FrequencyDomainStatus BernsteinTangentTransfer::prepare(
    const std::vector<Endpoints> &edge_vertices,
    const std::vector<TangentFrameNode> &frames,
    const std::vector<double> &volume_m3,
    const std::vector<double> &moment_am2,
    char error[128]) noexcept
{
    if (error) error[0] = '\0';
    const std::size_t n = frames.size(), ne = edge_vertices.size();
    std::size_t bytes = 0;
    // Invalidate earlier generations even when a new setup fails.
    *this = {};
    if (n > static_cast<std::size_t>(std::numeric_limits<int>::max()) ||
        ne < 6 || n <= ne || n-ne < 4 || volume_m3.size() != n || moment_am2.size() != n ||
        checked_bytes_limited(ne, sizeof(Edge), kMaxFrequencyDomainWorkspaceBytes, bytes)
            != CheckedExtentStatus::ok ||
        checked_bytes_limited(n, 4*sizeof(double), kMaxFrequencyDomainWorkspaceBytes, bytes)
            != CheckedExtentStatus::ok) {
        return fail(error, "Bernstein tangent transfer requires complete V+E magnetic P2 data");
    }
    const std::size_t nv = n-ne;
    try {
        for (std::size_t i = 0; i < n; ++i) {
            if (!valid_frame(frames[i])) return fail(error, "Invalid oriented RF tangent frame");
            if (!positive(volume_m3[i]) || !positive(moment_am2[i]) ||
                !positive(moment_am2[i]/volume_m3[i])) {
                return fail(error, "Invalid P2 RF measure or saturation");
            }
        }
        {
            auto pairs = edge_vertices;
            std::sort(pairs.begin(), pairs.end());
            if (std::adjacent_find(pairs.begin(),pairs.end()) != pairs.end()) {
                return fail(error, "Duplicate compact P2 RF edge");
            }
        }
        BernsteinTangentTransfer next;
        next.fine_ = {volume_m3, moment_am2};
        next.coarse_.volume_m3.assign(volume_m3.begin(),volume_m3.begin()+nv);
        next.coarse_.moment_am2.assign(moment_am2.begin(),moment_am2.begin()+nv);
        next.edges_.resize(ne);
        std::vector<unsigned> degree(nv, 0);
        for (std::size_t e = 0; e < ne; ++e) {
            auto &edge = next.edges_[e];
            edge.vertices = edge_vertices[e];
            if (edge.vertices[0] >= edge.vertices[1] || edge.vertices[1] >= nv) {
                return fail(error, "Invalid compact P2 RF edge endpoints");
            }
            const auto &f = frames[nv+e];
            for (int k = 0; k < 2; ++k) {
                const auto a = edge.vertices[k];
                const auto &v = frames[a];
                ++degree[a];
                auto *b = edge.block[k];
                b[0] = .5*dot3(f.e1,v.e1);
                b[1] = .5*dot3(f.e1,v.e2);
                b[2] = .5*dot3(f.e2,v.e1);
                b[3] = .5*dot3(f.e2,v.e2);
                next.coarse_.volume_m3[a] += .5*volume_m3[nv+e];
                next.coarse_.moment_am2[a] += .5*moment_am2[nv+e];
            }
        }
        for (std::size_t a = 0; a < nv; ++a) {
            const double v = next.coarse_.volume_m3[a], w = next.coarse_.moment_am2[a];
            if (degree[a] < 3 || !positive(v) || !positive(w) || !positive(w/v)) {
                return fail(error, "Incomplete P1 tetrahedral support or invalid RF measures");
            }
        }
        *this = std::move(next);
        return Status::ok;
    } catch (const std::exception &ex) {
        return fail(error, ex.what(), Status::operator_error);
    } catch (...) {
        return fail(error, "Cannot prepare Bernstein tangent transfer", Status::operator_error);
    }
}

FrequencyDomainStatus BernsteinTangentTransfer::prolong(
    const double *coarse, std::size_t coarse_len,
    double *fine, std::size_t fine_len, char error[128]) const noexcept
{
    const auto nv = coarse_.volume_m3.size(), n = fine_.volume_m3.size();
    if (!valid_buffers(nv,n,coarse,coarse_len,fine,fine_len)) {
        return fail(error, "Invalid or overlapping RF prolongation buffers");
    }
    for (int part = 0; part < 2; ++part) {
        const double *src = coarse + part*2*nv;
        double *dst = fine + part*2*n;
        std::copy_n(src, 2*nv, dst);
        for (std::size_t e = 0; e < edges_.size(); ++e) {
            const auto &edge = edges_[e];
            double x = 0., y = 0.;
            for (int k = 0; k < 2; ++k) {
                const auto *b = edge.block[k];
                const auto *q = src + 2*edge.vertices[k];
                x += b[0]*q[0] + b[1]*q[1];
                y += b[2]*q[0] + b[3]*q[1];
            }
            dst[2*(nv+e)] = x;
            dst[2*(nv+e)+1] = y;
        }
    }
    return check_result(fine,fine_len,error);
}

FrequencyDomainStatus BernsteinTangentTransfer::restrict_residual(
    Restriction kind, const double *fine, std::size_t fine_len,
    double *coarse, std::size_t coarse_len, char error[128]) const noexcept
{
    const auto nv = coarse_.volume_m3.size(), n = fine_.volume_m3.size();
    if (!valid_buffers(nv,n,coarse,coarse_len,fine,fine_len) ||
        (kind != Restriction::weak && kind != Restriction::field &&
         kind != Restriction::native_rf)) {
        return fail(error, "Invalid RF restriction or overlapping buffers");
    }
    const bool native = kind == Restriction::native_rf;
    const auto ratio = [&](std::size_t i, std::size_t a) {
        return kind == Restriction::weak ? 1. : fine_.moment_am2[i]/coarse_.moment_am2[a];
    };
    for (int part = 0; part < 2; ++part) {
        const double *src = fine + part*2*n;
        double *dst = coarse + part*2*nv;
        // J^-1 I J = I at shared vertices.
        for (std::size_t a = 0; a < nv; ++a) {
            const double scale = ratio(a,a);
            dst[2*a] = scale*src[2*a];
            dst[2*a+1] = scale*src[2*a+1];
        }
        for (std::size_t e = 0; e < edges_.size(); ++e) {
            const auto &edge = edges_[e];
            const std::size_t i = nv+e;
            const double x = native ? -src[2*i+1] : src[2*i];
            const double y = native ? src[2*i] : src[2*i+1];
            for (int k = 0; k < 2; ++k) {
                const auto a = edge.vertices[k];
                const auto *b = edge.block[k];
                const double u = b[0]*x + b[2]*y;
                const double v = b[1]*x + b[3]*y;
                const double scale = ratio(i,a);
                dst[2*a] += scale*(native ? v : u);
                dst[2*a+1] += scale*(native ? -u : v);
            }
        }
    }
    return check_result(coarse,coarse_len,error);
}

} // namespace fullmag::fem::frequency_domain
