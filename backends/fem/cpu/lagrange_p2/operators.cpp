#include "cpu/lagrange_p2/operators.hpp"
#include "cpu/lagrange_p2/quadrature.hpp"

#include <algorithm>
#include <numeric>

namespace fullmag::fem::lagrange_p2::detail {

Size Graph::index(Index i, Index j) const
{
    const auto end = column.begin()+offset[i+1];
    const auto pos = std::lower_bound(column.begin()+offset[i],end,j);
    require(pos != end && *pos == j,"Inconsistent P2 cell or face connectivity");
    return static_cast<Size>(pos-column.begin());
}

namespace {

void assign_nodes(Graph &g, const std::vector<std::uint8_t> &used)
{
    g.row.assign(used.size(),none);
    g.node.reserve(std::count(used.begin(),used.end(),1));
    for (Index i = 0; i < used.size(); ++i) {
        if (used[i]) {
            g.row[i] = static_cast<Index>(g.node.size());
            g.node.push_back(i);
        }
    }
}

// Construct scalar CSR by node-to-cell incidence. Count first so that
// capacity never temporarily doubles for a full model.
void pattern(Graph &g, const Input &a, bool magnetic, Size &used)
{
    const Size rows = g.node.size();
    std::vector<Size> incidence(rows+1);
    auto visit = [&](auto accept) {
        for (Index t = 0; t < a.cells; ++t) {
            if ((t & 4095u) == 0) poll(a);
            if (magnetic && !a.magnetic_cell[t]) continue;
            const auto *v = a.tet10+10ull*t;
            for (int i = 0; i < 10; ++i) {
                const auto row = g.row[v[i]];
                if (row != none) accept(row,t);
            }
        }
    };
    visit([&](Index i,Index) { ++incidence[i+1]; });
    std::partial_sum(incidence.begin(),incidence.end(),incidence.begin());
    std::vector<Index> cells(incidence.back());
    auto cursor = incidence;
    visit([&](Index i,Index t) { cells[cursor[i]++] = t; });
    g.offset.resize(rows+1);
    std::vector<Index> marks(rows), neighbors;
    for (int pass = 0; pass < 2; ++pass) {
        std::fill(marks.begin(),marks.end(),none);
        for (Index i = 0; i < rows; ++i) {
            if ((i & 4095u) == 0) poll(a);
            neighbors.clear();
            for (Size h = incidence[i]; h < incidence[i+1]; ++h) {
                const auto *v = a.tet10+10ull*cells[h];
                for (int l = 0; l < 10; ++l) {
                    const auto j = g.row[v[l]];
                    if (j != none && marks[j] != i) {
                        marks[j] = i;
                        neighbors.push_back(j);
                    }
                }
            }
            if (pass == 0) {
                g.offset[i+1] = g.offset[i]+neighbors.size();
            } else {
                std::sort(neighbors.begin(),neighbors.end());
                std::copy(neighbors.begin(),neighbors.end(),g.column.begin()+g.offset[i]);
            }
        }
        if (pass == 0) {
            const Size width = sizeof(Index)+(magnetic ? sizeof(MagneticEntry) : sizeof(double));
            require(g.offset.back() <= (a.budget_bytes-used)/width,"P2 sparse operators exceed memory budget");
            used += width*g.offset.back();
            g.column.resize(g.offset.back());
        }
    }
}

void number(Space &s)
{
    const Input &a = s.input;
    std::vector<std::uint8_t> active(a.nodes), free(a.nodes);
    for (Index t = 0; t < a.cells; ++t) {
        if ((t & 4095u) == 0) poll(a);
        require(a.magnetic_cell[t] < 2,"Invalid P2 material mask");
        if (a.magnetic_cell[t]) s.ni_cells.push_back(t);
        const auto *v = a.tet10+10ull*t;
        for (int i = 0; i < 10; ++i) {
            require(v[i] < a.nodes && std::find(v,v+i,v[i]) == v+i,"Invalid P2 Tet10 connectivity");
            free[v[i]] = 1;
            if (a.magnetic_cell[t]) active[v[i]] = 1;
        }
    }
    for (Index i = 0; i < a.nodes; ++i) {
        require(free[i],"Unreferenced P2 node");
        if (a.dirichlet) {
            require(a.dirichlet[i] < 2,"Invalid P2 Dirichlet mask");
            free[i] = !a.dirichlet[i];
        }
        Vec m;
        for (int j = 0; j < 3; ++j) {
            const Size d = 3ull*i+j;
            require(std::isfinite(a.xyz_m[d]) && std::isfinite(a.m[d]),"Nonfinite P2 coordinates or state");
            m[j] = a.m[d];
        }
        if (!active[i]) {
            require(m == Vec{},"P2 air node must have zero magnetization");
        } else {
            require(std::abs(dot(m,m)-1.) <= 1.e-12,"Lagrange P2 requires unit m at every magnetic node");
            s.state.push_back(m);
        }
    }
    assign_nodes(s.mag,active);
    assign_nodes(s.potential,free);
    s.k = static_cast<Index>(s.mag.node.size());
    s.p = static_cast<Index>(s.potential.node.size());
    require(s.k && s.p && (!a.dirichlet || s.p < a.nodes),"Empty P2 space or Dirichlet boundary");
    s.n = 2*s.k+s.p;
}

template<class Emit>
void emit_row(const Space &s, bool poisson, double omega, Index row, Emit emit)
{
    const Graph &m = s.mag, &p = s.potential;
    const Index start = poisson ? 0 : 2*s.k;
    if (row < start) {
        const Index i = row%s.k;
        const Vec &left = s.frame[i][row/s.k];
        for (Index b = 0; b < 2; ++b) {
            for (Size h = m.offset[i]; h < m.offset[i+1]; ++h) {
                const Index j = m.column[h];
                const auto &e = s.entries[h];
                const Vec &right = s.frame[j][b];
                const double overlap = dot(left,right);
                // left . (m x right) = m . (right x left), exp(+i omega t).
                const double dyn = dot(e.gyro,cross(right,left))+s.input.alpha*e.mass*overlap;
                emit(b*s.k+j,Complex((e.exchange+e.multiplier)*overlap,omega*dyn));
            }
        }
        for (Size h = m.offset[i]; h < m.offset[i+1]; ++h) {
            const Index j = p.row[m.node[m.column[h]]];
            if (j != none) emit(start+j,dot(left,s.entries[s.entries[h].transpose].coupling));
        }
    } else {
        const Index i = row-start;
        const Index r = m.row[p.node[i]];
        if (!poisson && r != none) {
            for (Index b = 0; b < 2; ++b) {
                for (Size h = m.offset[r]; h < m.offset[r+1]; ++h) {
                    const Index j = m.column[h];
                    emit(b*s.k+j,dot(s.entries[h].coupling,s.frame[j][b]));
                }
            }
        }
        for (Size h = p.offset[i]; h < p.offset[i+1]; ++h) {
            emit(start+p.column[h],poisson ? s.stiffness[h] : -s.stiffness[h]);
        }
    }
}

} // namespace

Space::Space(const Input &a) : input(a)
{
    poll(a);
    require(a.nodes && a.nodes <= none/3 && a.cells && a.cells < none &&
            a.xyz_m && a.m && a.tet10 && a.magnetic_cell,"Missing or oversized P2 mesh or state");
    const bool robin = a.robin_beta_per_m > 0. && std::isfinite(a.robin_beta_per_m)
        && a.exterior_tri6 && a.exterior_faces > 0 && a.exterior_faces <= 4*a.cells;
    require(a.dirichlet ? a.robin_beta_per_m == 0. && a.exterior_faces == 0 : robin,
            "Specify only one P2 exterior condition: Dirichlet mask or positive Robin with faces");
    require(a.ms > 0. && a.exchange > 0. && std::isfinite(a.ms) && std::isfinite(a.exchange)
            && finite(a.bias_t) && finite(a.drive_t),"Invalid Lagrange P2 material or field");
    bias = (1./(mu0*a.ms))*a.bias_t;
    drive = (1./(mu0*a.ms))*a.drive_t;
    length2 = 2.e18*a.exchange/(mu0*a.ms*a.ms);
    require(finite(bias) && finite(drive) && length2 > 0. && std::isfinite(length2),
            "Invalid reduced P2 parameters");
    // Reserve scalar maps, incidence lists, basis tables, element batches,
    // fields, projected CG vectors and all outer-refinement buffers.
    fixed = (2ull<<20)+1024*a.nodes+64*a.cells;
    require(fixed <= a.budget_bytes,"Insufficient Lagrange P2 workspace");
    number(*this);
    pattern(mag,a,true,fixed);
    pattern(potential,a,false,fixed);
    stiffness.resize(potential.column.size());
    entries.resize(mag.column.size());
    weights.resize(k);
    diagonal.resize(k);
    frame.resize(k);
    nnz = 4*entries.size()+stiffness.size();
    for (Index i = 0; i < k; ++i) {
        if (potential.row[mag.node[i]] != none) nnz += 4*(mag.offset[i+1]-mag.offset[i]);
        for (Size h = mag.offset[i]; h < mag.offset[i+1]; ++h) {
            entries[h].transpose = mag.index(mag.column[h],i);
        }
    }
    quadrature::assemble<quadrature::Element>(*this,a.cells,[](Size i) { return static_cast<Index>(i); },
        [&](auto &block, Index cell, Size) { block.compute(*this,cell); });
    if (robin) quadrature::robin(*this);
    require(volume > 0. && std::isfinite(volume),"Invalid magnetic P2 volume");
    for (Index i = 0; i < k; ++i) {
        diagonal[i] = entries[mag.index(i,i)].mass;
        require(diagonal[i] > 0. && std::isfinite(diagonal[i]),"Invalid diagonal of consistent P2 mass");
    }
    project();
}

void Space::project()
{
    for (Index i = 0; i < k; ++i) {
        const Vec &m = state[i];
        int axis = 0;
        for (int c = 1; c < 3; ++c) {
            if (std::abs(m[c]) < std::abs(m[axis])) axis = c;
        }
        Vec t = (-m[axis])*m;
        t[axis] += 1.;
        frame[i][0] = (1./std::sqrt(dot(t,t)))*t;
        frame[i][1] = cross(m,frame[i][0]);
    }
}

Field Space::poisson_rhs() const
{
    Field b(p);
    for (Index i = 0; i < k; ++i) {
        const Index j = potential.row[mag.node[i]];
        if (j == none) continue;
        double value = 0.;
        for (Size h = mag.offset[i]; h < mag.offset[i+1]; ++h) {
            value += dot(entries[h].coupling,state[mag.column[h]]);
        }
        b[j] = value;
    }
    return b;
}

void Space::update(const Field &phi, std::vector<double> *samples)
{
    require(phi.size() == p,"Invalid P2 potential dimension");
    for (auto &entry : entries) {
        entry.multiplier = 0.;
        entry.gyro = {};
    }
    const Size points = quadrature::rule<10>().size();
    if (samples) samples->resize(points*ni_cells.size());
    quadrature::assemble<quadrature::Constraint>(*this,ni_cells.size(),[&](Size i) { return ni_cells[i]; },
        [&](auto &block, Index t, Size h) {
            block.compute(*this,t,phi,samples ? samples->data()+points*h : nullptr);
        });
}

std::vector<double> Space::residual(const Field &phi, Output &report) const
{
    std::vector<double> r(2*k);
    const double scale = 1.e-27*mu0*input.ms*input.ms;
    double w2 = 0., demag = 0., exchange = 0.;
    Vec mean{};
    for (Index i = 0; i < p; ++i) {
        double product = 0.;
        for (Size h = potential.offset[i]; h < potential.offset[i+1]; ++h) {
            product += stiffness[h]*phi[potential.column[h]].real();
        }
        demag += phi[i].real()*product;
    }
    for (Index i = 0; i < k; ++i) {
        if ((i & 4095u) == 0) poll(input);
        Vec g = (-weights[i])*bias;
        mean += weights[i]*state[i];
        w2 += weights[i]*weights[i];
        for (Size h = mag.offset[i]; h < mag.offset[i+1]; ++h) {
            const Index j = mag.column[h];
            const Index q = potential.row[mag.node[j]];
            const auto &e = entries[h];
            g += (e.exchange+e.multiplier)*state[j];
            if (q != none) g += phi[q].real()*entries[e.transpose].coupling;
            // Difference form uses the exchange row sum of zero. It avoids
            // cancellation for an almost uniform equilibrium.
            const Vec delta = state[i]-state[j];
            exchange -= .5*e.exchange*dot(delta,delta);
        }
        r[i] = dot(frame[i][0],g);
        r[i+k] = dot(frame[i][1],g);
    }
    report.mean_m = (1./volume)*mean;
    report.volume_m3 = 1.e-27*volume;
    report.energy_exchange_j = scale*.5*exchange;
    report.energy_demag_j = scale*.5*demag;
    report.energy_zeeman_j = -scale*dot(mean,bias);
    const double r2 = std::inner_product(r.begin(),r.end(),r.begin(),0.);
    const double h2 = dot(bias,bias);
    report.static_residual = std::sqrt(r2/(w2*(h2 > 0. ? h2 : 1.)));
    require(std::isfinite(report.static_residual) && std::isfinite(report.energy_exchange_j) &&
            std::isfinite(report.energy_demag_j) && std::isfinite(report.energy_zeeman_j) &&
            finite(report.mean_m),"Nonfinite Lagrange P2 equilibrium observables");
    return r;
}

void Space::mass(const std::vector<double> &x, std::vector<double> &y) const
{
#ifdef _OPENMP
#pragma omp parallel for schedule(static) if(k > 1024)
#endif
    for (Index i = 0; i < k; ++i) {
        Vec v{};
        for (Size h = mag.offset[i]; h < mag.offset[i+1]; ++h) {
            const Index j = mag.column[h];
            v += (entries[h].mass*x[j])*frame[j][0];
            v += (entries[h].mass*x[k+j])*frame[j][1];
        }
        y[i] = dot(frame[i][0],v);
        y[k+i] = dot(frame[i][1],v);
    }
}

Size Space::csr_bytes(bool poisson) const
{
    const Size nonzeros = poisson ? stiffness.size() : nnz;
    return (sizeof(Complex)+sizeof(Index))*nonzeros + sizeof(Size)*(1ull+(poisson ? p : n));
}

Matrix Space::matrix(bool poisson, double omega) const
{
    Matrix a;
    const Index rows = poisson ? p : n;
    const Size nonzeros = poisson ? stiffness.size() : nnz;
    a.offsets.reserve(1ull+rows);
    a.columns.reserve(nonzeros);
    a.values.reserve(nonzeros);
    a.offsets.push_back(0);
    for (Index i = 0; i < rows; ++i) {
        if ((i & 4095u) == 0) poll(input);
        emit_row(*this,poisson,omega,i,[&](Index j,Complex entry) {
            a.columns.push_back(j);
            a.values.push_back(entry);
        });
        a.offsets.push_back(a.columns.size());
    }
    require(a.values.size() == nonzeros,"Internal P2 mixed CSR size mismatch");
    return a;
}

void Space::apply(bool poisson, double omega, const Field &x, Field &y) const
{
    const Index rows = poisson ? p : n;
    require(&x != &y && x.size() == rows && y.size() == rows,"Invalid P2 mixed vectors");
    poll(input);
#ifdef _OPENMP
#pragma omp parallel for schedule(static) if(rows > 1024)
#endif
    for (Index i = 0; i < rows; ++i) {
        Complex value{};
        emit_row(*this,poisson,omega,i,[&](Index j,Complex entry) { value += entry*x[j]; });
        y[i] = value;
    }
}

} // namespace fullmag::fem::lagrange_p2::detail
