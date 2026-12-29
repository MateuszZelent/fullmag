#pragma once

#include "cpu/lagrange_p2/operators.hpp"
#include "cpu/mfem/runtime/curved_tet_quadrature.hpp"

#include <algorithm>

namespace fullmag::fem::lagrange_p2::detail::quadrature {

template<int N> struct Point {
    double weight = 0.;
    std::array<double,N> value{};
    std::array<Vec,N> gradient{};
};

// Each element uses MFEM's H1 basis. Derive its permutation from the
// interpolation points, not from assumptions about its edge numbering.
template<int N>
std::vector<Point<N>> tabulate()
{
#if FULLMAG_HAS_MFEM_STACK
    constexpr int dim = N == 10 ? 3 : 2;
    constexpr int nv = dim+1;
    mfem::H1_FECollection h1(2,dim);
    const auto *fe = h1.FiniteElementForGeometry(
        dim == 3 ? mfem::Geometry::TETRAHEDRON : mfem::Geometry::TRIANGLE);
    require(fe && fe->GetDof() == N, "Missing MFEM H1 P2 element");
    std::array<int,N> perm;
    perm.fill(-1);
    for (int i = 0; i < N; ++i) {
        const auto &p = fe->GetNodes().IntPoint(i);
        const double z = dim == 3 ? p.z : 0.;
        const double bary[] = {1.-p.x-p.y-z,p.x,p.y,z};
        int edge = nv;
        for (int a = 0; a < nv; ++a) {
            if (bary[a] > .99) perm[a] = i;
            for (int b = a+1; b < nv; ++b, ++edge) {
                if (bary[a] > .49 && bary[b] > .49) perm[edge] = i;
            }
        }
    }
    for (int i : perm) require(i >= 0, "Inconsistent P2 node ordering");
    const auto &rule = dim == 3 ? curved_tet_rule<5>() : curved_tri_rule<5>();
    std::vector<Point<N>> out(rule.GetNPoints());
    mfem::Vector shape(N);
    mfem::DenseMatrix grad(N,dim);
    for (int q = 0; q < rule.GetNPoints(); ++q) {
        const auto &point = rule.IntPoint(q);
        fe->CalcShape(point,shape);
        fe->CalcDShape(point,grad);
        out[q].weight = point.weight;
        for (int i = 0; i < N; ++i) {
            out[q].value[i] = shape[perm[i]];
            for (int c = 0; c < dim; ++c) out[q].gradient[i][c] = grad(perm[i],c);
        }
    }
    return out;
#else
    throw Failure(Status::unavailable,"Lagrange P2 needs MFEM");
#endif
}

template<int N>
const std::vector<Point<N>> &rule()
{
    static const auto points = tabulate<N>();
    return points;
}

template<int N>
std::array<Vec,N> coordinates(const Input &a, const Index *nodes)
{
    std::array<Vec,N> x;
    for (int i = 0; i < N; ++i) {
        for (int c = 0; c < 3; ++c) {
            x[i][c] = 1.e9*(a.xyz_m[3ull*nodes[i]+c]-a.xyz_m[3ull*nodes[0]+c]);
        }
    }
    return x;
}

// Physical gradients use the same (possibly curved) map in every term.
template<class Accumulate>
bool integrate(const Input &a, const Index *nodes, Accumulate accumulate)
{
    const auto x = coordinates<10>(a,nodes);
    for (const auto &q : rule<10>()) {
        Vec jac[3]{};
        for (int i = 1; i < 10; ++i) {
            for (int c = 0; c < 3; ++c) jac[c] += q.gradient[i][c]*x[i];
        }
        const Vec cofactor[] = {cross(jac[1],jac[2]),cross(jac[2],jac[0]),cross(jac[0],jac[1])};
        const double det = dot(jac[0],cofactor[0]);
        if (!(det > 0.) || !std::isfinite(det)) return false;
        Vec grad[10]{};
        for (int i = 0; i < 10; ++i) {
            for (int c = 0; c < 3; ++c) grad[i] += q.gradient[i][c]*cofactor[c];
            grad[i] = (1./det)*grad[i];
        }
        if (!accumulate(q.value,grad,q.weight*det)) return false;
    }
    return true;
}

struct Element {
    bool valid = false;
    double stiffness[10][10]{}, mass[10][10]{}, weights[10]{};
    Vec coupling[10][10]{};

    void compute(const Space &s, Index t)
    {
        const bool magnetic = s.input.magnetic_cell[t];
        valid = integrate(s.input,s.input.tet10+10ull*t,[&](const auto &basis, const Vec *g, double w) {
            for (int i = 0; i < 10; ++i) {
                for (int j = 0; j <= i; ++j) stiffness[i][j] += w*dot(g[i],g[j]);
                if (!magnetic) continue;
                weights[i] += w*basis[i];
                for (int j = 0; j <= i; ++j) mass[i][j] += w*basis[i]*basis[j];
                for (int j = 0; j < 10; ++j) coupling[i][j] += (w*basis[j])*g[i];
            }
            return true;
        });
    }

    void scatter(Space &s, Index t) const
    {
        require(valid,"Nonpositive or nonfinite Jacobian in Lagrange P2");
        const auto *v = s.input.tet10+10ull*t;
        for (int i = 0; i < 10; ++i) {
            const Index r = s.potential.row[v[i]], m = s.mag.row[v[i]];
            const bool magnetic = s.input.magnetic_cell[t];
            if (magnetic) {
                s.weights[m] += weights[i];
                s.volume += weights[i];
            }
            for (int j = 0; j < 10; ++j) {
                const Index c = s.potential.row[v[j]];
                const int hi = std::max(i,j), lo = std::min(i,j);
                const double k = stiffness[hi][lo];
                if (r != none && c != none) s.stiffness[s.potential.index(r,c)] += k;
                if (!magnetic) continue;
                auto &e = s.entries[s.mag.index(m,s.mag.row[v[j]])];
                e.mass += mass[hi][lo];
                e.exchange += s.length2*k;
                e.coupling += coupling[i][j];
            }
        }
    }
};

struct Constraint {
    bool valid = false;
    double weighted_lambda[10][10]{};
    Vec gyro[10][10]{};

    void compute(const Space &s, Index t, const Field &phi, double *sample)
    {
        const auto *v = s.input.tet10+10ull*t;
        Vec m[10];
        double u[10];
        for (int i = 0; i < 10; ++i) {
            m[i] = s.state[s.mag.row[v[i]]];
            const Index p = s.potential.row[v[i]];
            u[i] = p == none ? 0. : phi[p].real();
        }
        valid = integrate(s.input,v,[&](const auto &basis, const Vec *g, double w) {
            Vec mq{}, gp{}, gm[3]{};
            for (int i = 0; i < 10; ++i) {
                mq += basis[i]*m[i];
                gp += u[i]*g[i];
                for (int c = 0; c < 3; ++c) gm[c] += m[i][c]*g[i];
            }
            const double norm2 = dot(mq,mq);
            if (!(norm2 > 1.e-24)) return false;
            const double grad2 = dot(gm[0],gm[0])+dot(gm[1],gm[1])+dot(gm[2],gm[2]);
            const double lambda = (dot(s.bias-gp,mq)-s.length2*grad2)/norm2;
            if (!std::isfinite(lambda)) return false;
            if (sample) *sample++ = lambda;
            for (int i = 0; i < 10; ++i) {
                for (int j = 0; j <= i; ++j) {
                    const double mass = w*basis[i]*basis[j];
                    weighted_lambda[i][j] += mass*lambda;
                    gyro[i][j] += mass*mq;
                }
            }
            return true;
        });
    }

    void scatter(Space &s, Index t) const
    {
        require(valid,"Lagrange P2 invalid multiplier: degenerate interpolated m or nonfinite quadrature");
        const auto *v = s.input.tet10+10ull*t;
        for (int i = 0; i < 10; ++i) {
            for (int j = 0; j < 10; ++j) {
                const int hi = std::max(i,j), lo = std::min(i,j);
                auto &e = s.entries[s.mag.index(s.mag.row[v[i]],s.mag.row[v[j]])];
                e.multiplier += weighted_lambda[hi][lo];
                e.gyro += gyro[hi][lo];
            }
        }
    }
};

// Thread-local element work, deterministic scatter. Avoid a full mesh-sized
// quadrature cache and keep cancellation callbacks on the caller's thread.
template<class Block, class Cell, class Compute>
void assemble(Space &s, Size count, Cell cell, Compute compute)
{
    rule<10>(); // Initialize MFEM tables outside any parallel region.
    constexpr int batch = 128;
    std::vector<Block> scratch(batch);
    for (Size start = 0; start < count; start += batch) {
        poll(s.input);
        const int stop = static_cast<int>(std::min<Size>(batch,count-start));
#ifdef _OPENMP
#pragma omp parallel for schedule(static) if(stop >= 32)
#endif
        for (int i = 0; i < stop; ++i) {
            scratch[i] = Block{};
            compute(scratch[i],cell(start+i),start+i);
        }
        for (int i = 0; i < stop; ++i) scratch[i].scatter(s,cell(start+i));
    }
}

inline void robin(Space &s)
{
    const auto &a = s.input;
    for (Size f = 0; f < a.exterior_faces; ++f) {
        if (f%256 == 0) poll(a);
        const auto *v = a.exterior_tri6+6*f;
        for (int i = 0; i < 6; ++i) {
            require(v[i] < a.nodes && std::find(v,v+i,v[i]) == v+i,"Invalid Robin P2 face nodes");
        }
        const auto x = coordinates<6>(a,v);
        double matrix[6][6]{};
        for (const auto &q : rule<6>()) {
            Vec dx{}, dy{};
            for (int i = 1; i < 6; ++i) {
                dx += q.gradient[i][0]*x[i];
                dy += q.gradient[i][1]*x[i];
            }
            const Vec normal = cross(dx,dy);
            const double area = std::sqrt(dot(normal,normal));
            require(area > 0. && std::isfinite(area),"Invalid P2 Robin face measure");
            const double w = q.weight*area*(1.e-9*a.robin_beta_per_m);
            for (int i = 0; i < 6; ++i) {
                for (int j = 0; j < 6; ++j) matrix[i][j] += w*q.value[i]*q.value[j];
            }
        }
        for (int i = 0; i < 6; ++i) {
            for (int j = 0; j < 6; ++j) {
                const auto &p = s.potential;
                s.stiffness[p.index(p.row[v[i]],p.row[v[j]])] += matrix[i][j];
            }
        }
    }
}

} // namespace fullmag::fem::lagrange_p2::detail::quadrature
