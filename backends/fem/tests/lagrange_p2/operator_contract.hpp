#pragma once

// Included by lagrange_p2_contract.cpp. Independent Cartesian test integrals:
// explicit Lagrange polynomials, a pivoted inverse and direct evaluation of
// the weak form on a prescribed complex perturbation. No MFEM shape functions,
// production quadrature tables, assembled exchange or coupling blocks here.
namespace oracle {
using Index = std::uint32_t;
using C = std::complex<double>;
using V = std::array<double,3>;
using Z = std::array<C,3>;
constexpr double pi = 3.14159265358979323846;
constexpr double roots[] = {.046910077030668004, .23076534494715845, .5,
                            .76923465505284155, .953089922969332};
constexpr double weights[] = {.11846344252809454, .23931433524968323, .28444444444444444,
                              .23931433524968323, .11846344252809454};

struct Error {
    double difference = 0., norm = 0.;
    void add(C approximate, C reference)
    {
        difference += std::norm(approximate-reference);
        norm += std::norm(reference);
    }
    void verify(const char *sample, const char *name) const
    {
        const double ratio = std::sqrt(difference/norm);
        std::printf("Lagrange P2 %s %s relative_L2=%.12g\n",sample,name,ratio);
        check(norm > 0. && ratio <= 1.e-10,name);
    }
};

struct Shape {
    double n[10]{};
    V d[10]{};

    Shape(double r, double s, double t)
    {
        const double l[] = {1.-r-s-t,r,s,t};
        const V dl[] = {{-1.,-1.,-1.},{1.,0.,0.},{0.,1.,0.},{0.,0.,1.}};
        int k = 4;
        for (int i = 0; i < 4; ++i) {
            n[i] = l[i]*(2.*l[i]-1.);
            for (int c = 0; c < 3; ++c) d[i][c] = (4.*l[i]-1.)*dl[i][c];
            for (int j = i+1; j < 4; ++j, ++k) {
                n[k] = 4.*l[i]*l[j];
                for (int c = 0; c < 3; ++c) d[k][c] = 4.*(l[i]*dl[j][c]+l[j]*dl[i][c]);
            }
        }
    }

    double physical(const p2::Input &a, const Index *v)
    {
        double j[3][6]{};
        for (int c = 0; c < 3; ++c) {
            j[c][3+c] = 1.;
            for (int k = 0; k < 3; ++k) {
                for (int i = 0; i < 10; ++i) j[c][k] += 1.e9*a.xyz_m[3*v[i]+c]*d[i][k];
            }
        }
        double det = 1.;
        for (int k = 0; k < 3; ++k) {
            int best = k;
            for (int i = k+1; i < 3; ++i) if (std::abs(j[i][k]) > std::abs(j[best][k])) best = i;
            if (best != k) {
                det = -det;
                std::swap(j[best],j[k]);
            }
            const double pivot = j[k][k];
            det *= pivot;
            for (double &x : j[k]) x /= pivot;
            for (int i = 0; i < 3; ++i) {
                if (i == k) continue;
                const double factor = j[i][k];
                for (int m = 0; m < 6; ++m) j[i][m] -= factor*j[k][m];
            }
        }
        check(det > 0.,"reference element orientation");
        for (auto &row : d) {
            const V q = row;
            for (int c = 0; c < 3; ++c) {
                row[c] = q[0]*j[0][3+c]+q[1]*j[1][3+c]+q[2]*j[2][3+c];
            }
        }
        return det;
    }
};

struct Reference {
    const p2::detail::Space &s;
    const p2::Input &a;
    const double ell2;
    std::vector<C> phi, x, action;
    std::vector<double> mass, r, multipliers;
    std::vector<V> gyro;
    double frequency;

    explicit Reference(const p2::detail::Space &space)
        : s(space), a(space.input), ell2(2.e18*a.exchange/(4.e-7*pi*a.ms*a.ms)),
          phi(s.p), x(s.n), action(s.n), mass(s.k*s.k), r(2*s.k), gyro(mass.size()),
          frequency(2.*pi*14.263e9/(a.gamma_b*4.e-7*pi*a.ms))
    {
        for (Index i = 0; i < s.p; ++i) phi[i] = .2*std::cos(.4*i);
        for (Index i = 0; i < s.n; ++i) x[i] = C(std::cos(.7*i),std::sin(.9*i));
    }

    void volume_point(const Index *v, bool active, const Shape &q, double dv)
    {
        V m{}, gp{}, gm[3]{};
        Z u{}, gu[3]{}, dpsi{};
        for (int i = 0; i < 10; ++i) {
            const Index p = s.potential.row[v[i]], j = s.mag.row[v[i]];
            for (int c = 0; c < 3; ++c) {
                if (p != p2::detail::none) {
                    gp[c] += phi[p].real()*q.d[i][c];
                    dpsi[c] += x[2*s.k+p]*q.d[i][c];
                }
                if (!active) continue;
                const double value = a.m[3*v[i]+c];
                const C delta = x[j]*s.frame[j][0][c]+x[j+s.k]*s.frame[j][1][c];
                m[c] += value*q.n[i];
                u[c] += delta*q.n[i];
                for (int b = 0; b < 3; ++b) {
                    gm[c][b] += value*q.d[i][b];
                    gu[c][b] += delta*q.d[i][b];
                }
            }
        }
        for (int i = 0; i < 10; ++i) {
            const Index p = s.potential.row[v[i]];
            if (p == p2::detail::none) continue;
            for (int c = 0; c < 3; ++c) {
                action[2*s.k+p] += dv*q.d[i][c]*(u[c]-dpsi[c]);
            }
        }
        if (!active) return;
        double numerator = 0., squared = 0.;
        V h;
        for (int c = 0; c < 3; ++c) {
            h[c] = a.bias_t[c]/(4.e-7*pi*a.ms)-gp[c];
            numerator += h[c]*m[c];
            squared += m[c]*m[c];
            for (double g : gm[c]) numerator -= ell2*g*g;
        }
        const double lambda = numerator/squared;
        multipliers.push_back(lambda);
        for (int i = 0; i < 10; ++i) {
            const Index row = s.mag.row[v[i]];
            for (int j = 0; j < 10; ++j) {
                const Index h = row*s.k+s.mag.row[v[j]];
                const double w = dv*q.n[i]*q.n[j];
                mass[h] += w;
                for (int c = 0; c < 3; ++c) gyro[h][c] += w*m[c];
            }
            for (int c = 0; c < 3; ++c) {
                const int b = (c+1)%3, d = (c+2)%3;
                const auto rotation = m[b]*u[d]-m[d]*u[b];
                double g = q.n[i]*(lambda*m[c]-h[c]);
                C y = q.n[i]*(lambda*u[c]+dpsi[c]+C(0.,frequency)*(rotation+a.alpha*u[c]));
                for (int z = 0; z < 3; ++z) {
                    g += ell2*gm[c][z]*q.d[i][z];
                    y += ell2*gu[c][z]*q.d[i][z];
                }
                for (Index l = 0; l < 2; ++l) {
                    r[row+l*s.k] += dv*s.frame[row][l][c]*g;
                    action[row+l*s.k] += dv*s.frame[row][l][c]*y;
                }
            }
        }
    }

    void boundary_point(const Index *face, const Shape &q, double weight)
    {
        constexpr int tri[] = {0,1,2,4,5,7};
        C psi{};
        V dr{}, ds{};
        for (int i = 0; i < 6; ++i) {
            for (int c = 0; c < 3; ++c) {
                dr[c] += q.d[tri[i]][0]*1.e9*a.xyz_m[3*face[i]+c];
                ds[c] += q.d[tri[i]][1]*1.e9*a.xyz_m[3*face[i]+c];
            }
            psi += x[2*s.k+s.potential.row[face[i]]]*q.n[tri[i]];
        }
        double rr = 0., ss = 0., rs = 0.;
        for (int i = 0; i < 3; ++i) {
            rr += dr[i]*dr[i];
            ss += ds[i]*ds[i];
            rs += dr[i]*ds[i];
        }
        const double ds_beta = std::sqrt(rr*ss-rs*rs)*weight*a.robin_beta_per_m*1.e-9;
        for (int i = 0; i < 6; ++i) {
            action[2*s.k+s.potential.row[face[i]]] -= ds_beta*q.n[tri[i]]*psi;
        }
    }

    void integrate()
    {
        for (Index cell = 0; cell < a.cells; ++cell) {
            const auto *v = a.tet10+10*cell;
            for (int i = 0; i < 5; ++i) {
                for (int j = 0; j < 5; ++j) {
                    const double width = (1.-roots[i])*(1.-roots[j]);
                    for (int k = 0; k < 5; ++k) {
                        Shape q(roots[i],(1.-roots[i])*roots[j],width*roots[k]);
                        const double dv = weights[i]*weights[j]*weights[k]*(1.-roots[i])*width*q.physical(a,v);
                        volume_point(v,a.magnetic_cell[cell],q,dv);
                    }
                }
            }
        }
        for (Index f = 0; f < a.exterior_faces; ++f) {
            for (int i = 0; i < 5; ++i) {
                for (int j = 0; j < 5; ++j) {
                    Shape q(roots[i],(1.-roots[i])*roots[j],0.);
                    boundary_point(a.exterior_tri6+6*f,q,weights[i]*weights[j]*(1.-roots[i]));
                }
            }
        }
    }
};

void compare(p2::Input a, const char *name)
{
    std::vector<double> state(3*a.nodes);
    for (Index t = 0; t < a.cells; ++t) {
        if (!a.magnetic_cell[t]) continue;
        for (int j = 0; j < 10; ++j) {
            const Index i = a.tet10[10*t+j];
            const double b = .14*std::cos(.83*i), c = .22*std::sin(.74*i);
            const double scale = 1./std::sqrt(1.+b*b+c*c);
            state[3*i] = scale;
            state[3*i+1] = b*scale;
            state[3*i+2] = c*scale;
        }
    }
    a.m = state.data();
    p2::detail::Space s(a);
    Reference expected(s);
    expected.integrate();
    std::vector<double> samples;
    s.update(expected.phi,&samples);
    p2::Output out;
    const auto residual = s.residual(expected.phi,out);
    std::vector<C> applied(s.n);
    s.apply(false,expected.frequency,expected.x,applied);
    const auto assembled = s.matrix(false,expected.frequency);
    Error lambda, mass, gyro, torque, action, csr;
    check(samples.size() == expected.multipliers.size(),"multiplier count");
    for (Index i = 0; i < samples.size(); ++i) lambda.add(samples[i],expected.multipliers[i]);
    for (Index i = 0; i < s.k; ++i) {
        for (auto h = s.mag.offset[i]; h < s.mag.offset[i+1]; ++h) {
            const Index q = i*s.k+s.mag.column[h];
            mass.add(s.entries[h].mass,expected.mass[q]);
            for (int c = 0; c < 3; ++c) gyro.add(s.entries[h].gyro[c],expected.gyro[q][c]);
        }
    }
    for (Index i = 0; i < 2*s.k; ++i) torque.add(residual[i],expected.r[i]);
    for (Index i = 0; i < s.n; ++i) {
        action.add(applied[i],expected.action[i]);
        C value{};
        for (auto j = assembled.offsets[i]; j < assembled.offsets[i+1]; ++j) {
            value += assembled.values[j]*expected.x[assembled.columns[j]];
        }
        csr.add(value,expected.action[i]);
    }
    lambda.verify(name,"lambda_q");
    mass.verify(name,"mass");
    gyro.verify(name,"gyroscopic_tensor");
    torque.verify(name,"equilibrium_residual");
    action.verify(name,"RF_action");
    csr.verify(name,"RF_CSR");
}

void operators()
{
    Fixture shell;
    auto a = shell.input();
    std::array<double,30> xyz{{0.,0.,0., 8.e-9,0.,0., 0.,7.e-9,0., 0.,0.,6.e-9}};
    int edge = 4;
    for (int i = 0; i < 4; ++i) {
        for (int j = i+1; j < 4; ++j, ++edge) {
            for (int c = 0; c < 3; ++c) xyz[3*edge+c] = .5*(xyz[3*i+c]+xyz[3*j+c]);
        }
    }
    constexpr Index nodes[] = {0,1,2,3,4,5,6,7,8,9};
    constexpr Index tri[] = {0,1,2,4,5,7, 0,1,3,4,6,8, 0,2,3,5,6,9, 1,2,3,7,8,9};
    const std::uint8_t ni = 1;
    a.nodes = 10;
    a.cells = 1;
    a.xyz_m = xyz.data();
    a.tet10 = nodes;
    a.magnetic_cell = &ni;
    a.dirichlet = nullptr;
    a.robin_beta_per_m = 2.e8;
    a.exterior_faces = 4;
    a.exterior_tri6 = tri;
    compare(a,"affine_tet_robin");
    xyz[13] += .35e-9;
    xyz[20] -= .16e-9;
    compare(a,"curved_tet_robin");

    // A hollow box: six magnetic walls around the central air cube.
    // The displaced interface edge is shared by the wall and the cavity.
    for (auto &bit : shell.magnetic) bit = !bit;
    shell.xyz[3*122] += .24e-9;
    compare(shell.input(),"curved_shell_dirichlet");
}
} // namespace oracle
