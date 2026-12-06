#include "gpu/cuda/mechanics/rigid_body_projector.hpp"
#include "gpu/cuda/mechanics/cudss_elastic_solver.hpp"
#include "gpu/cuda/transfer/transfer_audit.hpp"

#include <algorithm>
#include <cmath>
#include <limits>
#include <numeric>
#include <utility>

namespace fullmag::fem {
// At most six rigid coordinates per disconnected component. The bases on the GPU
// remain component-local when many particles are present.
struct RigidBodyMetric { double gram[36]{}; int anchors[6]{}; };
struct RigidBodySpectrum {
    double form[36], modes[36], euclidean[36], absolute_form_bound;
    unsigned long long max_action_bits;
    int nullity;
};

namespace {
constexpr int threads = 256;

bool checked(cudaError_t status, std::string &error) {
    if (status == cudaSuccess) return true;
    error = std::string("FEM rigid-body projection: ") + cudaGetErrorString(status);
    return false;
}

template <typename T> bool upload(const std::vector<T> &src, T **dst, std::string &error) {
    const size_t bytes = src.size() * sizeof(T);
    return checked(cudaMalloc(dst, bytes), error) &&
           checked(cudaMemcpy(*dst, src.data(), bytes, cudaMemcpyHostToDevice), error);
}

__global__ void products(const RigidBodyBlock *blocks, const RigidBodyTile *tiles, const int *dofs,
                         const double *basis, const double *v, int modes, bool load_norm, double *dots) {
    __shared__ double sums[threads];
    const auto t = tiles[blockIdx.x];
    const auto b = blocks[t.block];
    const int local = t.first_local_dof + threadIdx.x;
    const double vi = local < b.dof_count ? v[dofs[b.first_dof + local]] : 0.0;
    for (int k = 0; k < b.mode_count + int(load_norm); ++k) {
        const bool norm = k == b.mode_count;
        const size_t off = b.basis_offset + size_t(k) * b.dof_count;
        sums[threadIdx.x] = norm ? vi * vi : (local < b.dof_count ? vi * basis[off + local] : 0.0);
        __syncthreads();
        for (int step = threads / 2; step; step /= 2) {
            if (threadIdx.x < step) sums[threadIdx.x] += sums[threadIdx.x + step];
            __syncthreads();
        }
        if (threadIdx.x == 0) atomicAdd(dots + (norm ? modes + t.block : b.first_mode + k), sums[0]);
        __syncthreads();
    }
}

__global__ void subtract(const RigidBodyBlock *blocks, const RigidBodyTile *tiles, const int *dofs,
                         const double *basis, const double *dots, double *v) {
    const auto t = tiles[blockIdx.x];
    const auto b = blocks[t.block];
    const int local = t.first_local_dof + threadIdx.x;
    if (local >= b.dof_count) return;
    double correction = 0.0;
    for (int k = 0; k < b.mode_count; ++k)
        correction += dots[b.first_mode + k] * basis[b.basis_offset + size_t(k) * b.dof_count + local];
    v[dofs[b.first_dof + local]] -= correction;
}

__global__ void check_components(const RigidBodyBlock *blocks, int count, int modes,
                                 const double *dots, int *failed) {
    const int s = blockIdx.x * blockDim.x + threadIdx.x;
    if (s >= count) return;
    const auto b = blocks[s];
    double projection = 0.0;
    for (int k = 0; k < b.mode_count; ++k) projection = hypot(projection, dots[b.first_mode + k]);
    const double norm = sqrt(dots[modes + s]);
    if (!isfinite(norm) || !isfinite(projection) || projection > 1e-11 * norm)
        atomicMax(failed, b.component_id);
}
__device__ double warp_sum(double x) {
    for (int delta = 16; delta; delta /= 2) x += __shfl_down_sync(0xffffffffu, x, delta);
    return x;
}

// Compute the action on each admissible geometric rigid mode and its quadratic
// form. Essential equations carry reactions and are excluded from this restriction.
__global__ void restrict_curvature(const RigidBodyBlock *blocks, const RigidBodyTile *tiles,
    const int *dofs, const int *local_dof, const int *offsets, const int *columns,
    const double *krot, const uint8_t *essential, const double *r, double *action, double *action_bound, RigidBodySpectrum *spectra)
{
    const auto t = tiles[blockIdx.x];
    const auto b = blocks[t.block];
    const int j = t.first_local_dof + threadIdx.x, n = b.dof_count, d = b.mode_count;
    double kr[6]{}, phi[6]{}, row_bound = 0.0, max_phi = 0.0;
    if (j < n) {
        const int row = dofs[b.first_dof + j];
        const double *basis = r + b.basis_offset;
        for (int k = 0; k < d; ++k) {
            phi[k] = basis[size_t(k)*n+j];
            max_phi = fmax(max_phi, fabs(phi[k]));
        }
        if (krot && !essential[row]) {
            for (int p = offsets[row]; p < offsets[row+1]; ++p) {
                const int col = local_dof[columns[p]];
                if (col < 0) continue;
                double largest = 0.0;
                for (int k = 0; k < d; ++k) {
                    const double v = basis[size_t(k)*n+col];
                    kr[k] += krot[p]*v;
                    largest = fmax(largest, fabs(v));
                }
                row_bound += fabs(krot[p])*largest;
            }
        }
        action_bound[row] = row_bound;
        for (int k = 0; k < d; ++k) action[b.basis_offset+size_t(k)*n+j] = kr[k];
    }
    auto &spec = spectra[t.block];
    const double bound = warp_sum(max_phi*row_bound);
    double max_action = row_bound;
    for (int delta = 16; delta; delta /= 2) max_action = fmax(max_action, __shfl_down_sync(0xffffffffu, max_action, delta));
    if ((threadIdx.x & 31) == 0) {
        atomicAdd(&spec.absolute_form_bound, bound);
        // Nonnegative IEEE doubles order monotonically as unsigned integers.
        atomicMax(&spec.max_action_bits, static_cast<unsigned long long>(__double_as_longlong(max_action)));
    }
    for (int i = 0; i < d; ++i) for (int k = i; k < d; ++k) {
        const double value = warp_sum(0.5*(phi[i]*kr[k] + phi[k]*kr[i]));
        if ((threadIdx.x & 31) == 0) atomicAdd(&spec.form[6*i+k], value);
    }
}

__device__ double metric_dot(const double *x, const double *y, const double *gram, int n) {
    double value = 0.0;
    for (int i=0; i<n; ++i) for (int j=0; j<n; ++j) value += x[i]*gram[6*i+j]*y[j];
    return value;
}

// Jacobi on dimension <=6. The rotations mix translations and rotations when
// the roller constraints require it. All matrices here use row-major storage.
__global__ void classify_curvature(const RigidBodyBlock *blocks, int count,
    const RigidBodyMetric *metrics, RigidBodySpectrum *spectra, int *failed)
{
    const int c = blockIdx.x * blockDim.x + threadIdx.x;
    if (c >= count) return;
    auto &spec = spectra[c];
    const auto &b = blocks[c];
    const int n = b.mode_count;
    double a[6][6]{}, v[6][6]{}, scale = 0.0;
    for (int i=0; i<n; ++i) {
        v[i][i] = 1.0;
        for (int j=i; j<n; ++j) {
            a[i][j] = a[j][i] = spec.form[6*i+j];
            scale = fmax(scale, fabs(a[i][j]));
            if (!isfinite(a[i][j])) { atomicMax(failed, 3*b.component_id+2); return; }
        }
    }
    if (!isfinite(spec.absolute_form_bound)) { atomicMax(failed, 3*b.component_id+2); return; }
    const double roundoff = 128.0 * 2.2204460492503131e-16 * spec.absolute_form_bound;
    if (scale > roundoff) {
        for (int sweep=0; sweep<32; ++sweep) {
            bool changed = false;
            for (int p=0; p<n; ++p) for (int q=p+1; q<n; ++q) {
                const double apq = a[p][q];
                if (fabs(apq) <= 5e-16*scale) continue;
                changed = true;
                const double tau = 0.5*(a[q][q]-a[p][p])/apq;
                const double t = copysign(1.0, tau)/(fabs(tau)+hypot(1.0, tau));
                const double co = 1.0/hypot(1.0,t), si = t*co;
                a[p][p] -= t*apq; a[q][q] += t*apq;
                a[p][q] = a[q][p] = 0.0;
                for (int i=0; i<n; ++i) {
                    if (i != p && i != q) {
                        const double x=a[i][p], y=a[i][q];
                        a[i][p]=a[p][i]=co*x-si*y; a[i][q]=a[q][i]=si*x+co*y;
                    }
                    const double x=v[i][p], y=v[i][q];
                    v[i][p]=co*x-si*y; v[i][q]=si*x+co*y;
                }
            }
            if (!changed) break;
        }
    }
    for (int k=0; k<n; ++k) {
        if (a[k][k] < -roundoff) { atomicMax(failed, 3*b.component_id); return; }
        if (a[k][k] > roundoff) continue;
        const int z = spec.nullity++;
        double *q = spec.euclidean + 6*z;
        for (int i=0; i<n; ++i) spec.modes[6*z+i] = q[i] = v[i][k];
        for (int pass=0; pass<2; ++pass) for (int j=0; j<z; ++j) {
            const double *prev = spec.euclidean+6*j;
            const double dot = metric_dot(q, prev, metrics[c].gram, n);
            for (int i=0; i<n; ++i) q[i] -= dot*prev[i];
        }
        const double length = sqrt(metric_dot(q,q,metrics[c].gram,n));
        if (!(length > 0.0) || !isfinite(length)) { atomicMax(failed, 3*b.component_id+2); return; }
        for (int i=0; i<n; ++i) q[i] /= length;
    }
}

__global__ void refresh_vectors(const RigidBodyBlock *blocks, const RigidBodyTile *tiles,
    const int *dofs, const RigidBodySpectrum *spectra, const double *r0, const double *mr0,
    const double *action, const double *action_bound, double *r, double *mr, double *euclidean, int *failed)
{
    const auto t = tiles[blockIdx.x];
    const auto b = blocks[t.block];
    const int i = t.first_local_dof + threadIdx.x;
    if (i >= b.dof_count) return;
    const auto &spec = spectra[t.block];
    const int n = b.dof_count, row = dofs[b.first_dof+i];
    const size_t start = b.basis_offset;
    for (int z=0; z<b.mode_count; ++z) {
        double x=0.0, mx=0.0, q=0.0, residual=0.0, coeff_norm=0.0;
        for (int k=0; k<b.mode_count; ++k) {
            const size_t off = start+size_t(k)*n+i;
            const double w = spec.modes[6*z+k];
            x += w*r0[off]; mx += w*mr0[off]; q += spec.euclidean[6*z+k]*r0[off];
            residual += w*action[off];
            coeff_norm += fabs(w);
        }
        const size_t dest = start+size_t(z)*n+i;
        r[dest]=x; mr[dest]=mx; euclidean[dest]=q;
        // A zero of the restricted form is a physical null mode only when its
        // full stiffness action vanishes on the unconstrained rows as well.
        const double component_roundoff = 128.0 * 2.2204460492503131e-16 *
            __longlong_as_double(static_cast<long long>(spec.max_action_bits));
        const double tolerance = coeff_norm * (1e-10 * action_bound[row] + component_roundoff);
        if (z < spec.nullity && (!isfinite(residual) || !isfinite(tolerance) || fabs(residual) > tolerance))
            atomicMax(failed, 3*b.component_id+1);
    }
}

__global__ void select_kernel_pins(const RigidBodyBlock *blocks, int count,
    const RigidBodyMetric *metrics, const RigidBodySpectrum *spectra,
    const int *ids, const double *q, uint8_t *pins, int *failed)
{
    const int c=blockIdx.x*blockDim.x+threadIdx.x;
    if (c>=count) return;
    const auto b=blocks[c];
    const int d=b.mode_count, z=spectra[c].nullity;
    double rows[6][6]{};
    for (int a=0; a<d; ++a) for (int k=0; k<z; ++k) {
        rows[a][k]=q[b.basis_offset+size_t(k)*b.dof_count+metrics[c].anchors[a]];
    }
    for (int step=0; step<z; ++step) {
        int best=0;
        double norm=0.0;
        for (int a=0; a<d; ++a) {
            double length=0.0;
            for (int k=0; k<z; ++k) length=hypot(length,rows[a][k]);
            if (length>norm) { norm=length; best=a; }
        }
        if (!(norm>0.0) || !isfinite(norm)) { atomicMax(failed, 3*b.component_id+2); return; }
        pins[ids[b.first_dof+metrics[c].anchors[best]]]=1;
        double pivot[6]{};
        for (int k=0; k<z; ++k) { pivot[k]=rows[best][k]/norm; rows[best][k]=0.0; }
        for (int a=0; a<d; ++a) {
            double dot=0.0;
            for (int k=0; k<z; ++k) dot+=rows[a][k]*pivot[k];
            for (int k=0; k<z; ++k) rows[a][k]-=dot*pivot[k];
        }
    }
}

} // namespace

bool HostRigidBodyBasis::from_dense(int n, const int *offsets, const int *neighbors,
    const std::vector<double> &dense_r, const std::vector<double> &dense_mr, int modes, std::string &error) {
    *this = {};
    if (!modes) return true;
    if (modes < 0 || n <= 0 || dense_r.size() != size_t(n) * modes || dense_mr.size() != dense_r.size()) {
        error = "FEM rigid-body basis dimensions do not match the operator";
        return false;
    }
    // The full structural CSR precedes Dirichlet elimination. Three interleaved components
    // of a displacement node belong to the same body, including in an exactly diagonal material.
    std::vector<int> component(n, -1), queue;
    std::vector<std::vector<int>> members;
    for (int start = 0; start < n; ++start) {
        if (component[start] >= 0) continue;
        const int c = int(members.size());
        queue.assign(1, start);
        component[start] = c;
        auto visit = [&](int v) {
            if (component[v] < 0) { component[v] = c; queue.push_back(v); }
        };
        for (size_t j = 0; j < queue.size(); ++j) {
            const int i = queue[j];
            if (n % 3 == 0)
                for (int axis = 0; axis < 3; ++axis) visit(3 * (i / 3) + axis);
            for (int p = offsets[i]; p < offsets[i + 1]; ++p) visit(neighbors[p]);
        }
        members.push_back(queue);
    }
    std::vector<std::vector<int>> columns(members.size());
    for (int k = 0; k < modes; ++k) {
        const double *col = dense_r.data() + size_t(k) * n;
        int owner = -1;
        for (int i = 0; i < n; ++i) if (col[i] != 0.0) {
            if (owner >= 0 && owner != component[i]) {
                error = "FEM rigid-body mode spans disconnected components";
                return false;
            }
            owner = component[i];
        }
        if (owner < 0) { error = "FEM rigid-body basis has an empty column"; return false; }
        columns[owner].push_back(k);
    }
    for (size_t c = 0; c < columns.size(); ++c) {
        if (columns[c].empty()) continue;
        if (columns[c].size() > 6) { error = "More than six rigid coordinates on one component"; return false; }
        const auto &ids = members[c];
        blocks.push_back({int(dofs.size()), int(ids.size()), num_modes, int(columns[c].size()), int(c), r.size()});
        dofs.insert(dofs.end(), ids.begin(), ids.end());
        num_modes += int(columns[c].size());
        for (int k : columns[c]) for (int i : ids) {
            r.push_back(dense_r[size_t(k)*n+i]);
            mr.push_back(dense_mr[size_t(k)*n+i]);
        }
    }
    return true;
}

bool HostRigidBodyBasis::coarse_columns(int nc, const std::vector<int> &fine_to_coarse,
    std::vector<double> &packed, std::string &error) const {
    int slots = 0;
    for (const auto &b : blocks) slots = std::max(slots, b.mode_count);
    packed.resize(size_t(nc)*slots);
    if (!slots) return true;
    auto prototype = [nc](int k, int row) {
        if (row%3 != k%3) return 0.0;
        return k<3 ? 1.0 : double(row/3+1)/double(nc/3+1);
    };
    // Fully fixed components have no rigid block. These six columns are independent
    // on their vertex rows (three axes, with constant and spatially varying values).
    for (int k=0; k<slots; ++k) for (int i=0; i<nc; ++i) packed[size_t(k)*nc+i] = prototype(k,i);
    for (const auto &b : blocks) {
        std::vector<std::pair<int,int>> restriction;
        for (int i=0; i<b.dof_count; ++i) {
            const int fine = dofs[b.first_dof+i];
            const int coarse = fine_to_coarse.empty() ? fine : fine_to_coarse[fine];
            if (coarse >= 0) restriction.emplace_back(i,coarse);
        }
        // Physical columns retain their signs and the existing peak normalization.
        for (int k=0; k<b.mode_count; ++k) {
            const double *col = r.data()+b.basis_offset+size_t(k)*b.dof_count;
            double peak = 0.0;
            for (const auto &p : restriction) peak = std::max(peak,std::abs(col[p.first]));
            if (!(peak>0.0) || !std::isfinite(peak)) {
                error = "Rigid motion vanished on restriction to the mechanical coarse space";
                return false;
            }
            for (const auto &p : restriction) packed[size_t(k)*nc+p.second] = col[p.first]/peak;
        }
        if (b.mode_count == slots) continue;

        // A prototype can coincide with a surviving motion, e.g. Tz on a roller-supported body.
        // Pivot on the residual after projection onto physical and previously chosen columns.
        std::vector<std::vector<double>> orthogonal;
        auto remove_span = [&](std::vector<double> &v) {
            for (int pass=0; pass<2; ++pass) for (const auto &q : orthogonal) {
                const double dot = std::inner_product(v.begin(),v.end(),q.begin(),0.0);
                for (size_t j=0; j<v.size(); ++j) v[j] -= dot*q[j];
            }
            return std::sqrt(std::inner_product(v.begin(),v.end(),v.begin(),0.0));
        };
        const double tol = 128.0*std::numeric_limits<double>::epsilon()*std::sqrt(double(restriction.size()));
        for (int k=0; k<slots; ++k) {
            std::vector<double> pivot(restriction.size());
            double norm = 0.0;
            if (k < b.mode_count) {
                for (size_t j=0; j<restriction.size(); ++j) pivot[j]=packed[size_t(k)*nc+restriction[j].second];
                norm = remove_span(pivot);
            } else {
                for (int candidate=0; candidate<6; ++candidate) {
                    std::vector<double> v(restriction.size());
                    for (size_t j=0; j<v.size(); ++j) v[j]=prototype(candidate,restriction[j].second);
                    const double length = remove_span(v);
                    if (length>norm) { norm=length; pivot.swap(v); }
                }
            }
            if (!(norm>tol) || !std::isfinite(norm)) {
                error = "Cannot complete independent mechanical interpolation columns on a coarse component";
                return false;
            }
            if (k >= b.mode_count) {
                double peak=0.0;
                for (double v : pivot) peak=std::max(peak,std::abs(v));
                for (size_t j=0; j<pivot.size(); ++j) packed[size_t(k)*nc+restriction[j].second]=pivot[j]/peak;
            }
            for (double &v : pivot) v/=norm;
            orthogonal.push_back(std::move(pivot));
        }
    }
    return true;
}

bool RigidBodyProjector::initialize(const HostUnionCsrData &csr, const std::vector<double> &r,
    const std::vector<double> &mr, int modes, std::string &error) {
    HostRigidBodyBasis basis;
    return basis.from_dense(csr.n_dofs, csr.offsets.data(), csr.columns.data(), r, mr, modes, error) &&
           initialize(csr, basis, error);
}

bool RigidBodyProjector::initialize(const HostUnionCsrData &csr, const HostRigidBodyBasis &basis, std::string &error) {
    release();
    const int modes = basis.num_modes;
    if (!modes) return true;
    const int n = csr.n_dofs;
    const auto &blocks = basis.blocks;
    const auto &indices = basis.dofs;
    const auto &compact_r = basis.r;
    const auto &compact_mr = basis.mr;
    mode_count_ = modes;
    std::vector<RigidBodyTile> tiles;
    std::vector<double> orthogonal(compact_r);
    for (int c = 0; c < int(blocks.size()); ++c) {
        const auto &b = blocks[c];
        for (int i = 0; i < b.dof_count; i += threads) tiles.push_back({c, i});
        for (int k = 0; k < b.mode_count; ++k) {
            double *q = orthogonal.data() + b.basis_offset + size_t(k)*b.dof_count;
            for (int pass = 0; pass < 2; ++pass) for (int j = 0; j < k; ++j) {
                const double *prev = orthogonal.data() + b.basis_offset + size_t(j)*b.dof_count;
                double d = 0.0;
                for (int i = 0; i < b.dof_count; ++i) d += prev[i]*q[i];
                for (int i = 0; i < b.dof_count; ++i) q[i] -= d*prev[i];
            }
            double length = 0.0;
            for (int i = 0; i < b.dof_count; ++i) length = std::hypot(length, q[i]);
            if (!(length > 0.0) || !std::isfinite(length)) { error = "FEM rigid-body basis has a dependent column"; return false; }
            for (int i = 0; i < b.dof_count; ++i) q[i] /= length;
        }
    }
    if (!csr.Krot_val.empty()) {
        n_dofs_ = n;
        std::vector<int> local(n, -1);
        std::vector<RigidBodyMetric> metrics(blocks.size());
        for (size_t c=0; c<blocks.size(); ++c) {
            const auto &b=blocks[c];
            const int d=b.mode_count, rows=b.dof_count;
            if (d>6) { error="FEM rigid component has more than six coordinates"; return false; }
            auto &met=metrics[c];
            std::vector<double> candidates(size_t(rows)*d);
            for (int i=0; i<rows; ++i) {
                local[indices[b.first_dof+i]]=i;
                for (int k=0; k<d; ++k) {
                    const double x=compact_r[b.basis_offset+size_t(k)*rows+i];
                    candidates[size_t(i)*d+k]=orthogonal[b.basis_offset+size_t(k)*rows+i];
                    for (int j=0; j<d; ++j)
                        met.gram[6*k+j]+=x*compact_r[b.basis_offset+size_t(j)*rows+i];
                }
            }
            // Independent geometric anchor rows span every subsequently selected kernel.
            for (int k=0; k<d; ++k) {
                double norm=0.0;
                int best=0;
                for (int i=0; i<rows; ++i) {
                    double length=0.0;
                    for (int j=0; j<d; ++j) length=std::hypot(length,candidates[size_t(i)*d+j]);
                    if (length>norm) { norm=length; best=i; }
                }
                if (!(norm>0.0)) { error="FEM rigid geometric anchors are dependent"; return false; }
                met.anchors[k]=best;
                double pivot[6]{};
                for (int j=0; j<d; ++j) {
                    pivot[j]=candidates[size_t(best)*d+j]/norm;
                    candidates[size_t(best)*d+j]=0.0;
                }
                for (int i=0; i<rows; ++i) {
                    double dot=0.0;
                    for (int j=0; j<d; ++j) dot+=candidates[size_t(i)*d+j]*pivot[j];
                    for (int j=0; j<d; ++j) candidates[size_t(i)*d+j]-=dot*pivot[j];
                }
            }
        }
        if (!upload(local,&local_dof_,error) || !upload(metrics,&metric_,error) ||
            !upload(compact_r,&geometric_r_,error) || !upload(compact_mr,&geometric_mr_,error) ||
            !checked(cudaMalloc(&action_,compact_r.size()*sizeof(double)),error) ||
            !checked(cudaMalloc(&action_bound_,size_t(n)*sizeof(double)),error) ||
            !checked(cudaMalloc(&spectrum_,blocks.size()*sizeof(RigidBodySpectrum)),error)) return false;
    }
    block_count_ = int(blocks.size());
    tile_count_ = int(tiles.size());
    return upload(blocks, &blocks_, error) && upload(tiles, &tiles_, error) && upload(indices, &dofs_, error) &&
           upload(compact_r, &r_, error) && upload(compact_mr, &mr_, error) && upload(orthogonal, &euclidean_, error) &&
           checked(cudaMalloc(&dots_, (size_t(modes) + blocks.size()) * sizeof(double)), error) &&
           checked(cudaMalloc(&failed_, sizeof(int)), error);
}

void RigidBodyProjector::release() noexcept {
    auto free_buffer = [](auto *&ptr) { if (ptr) { cudaFree(ptr); ptr = nullptr; } };
    free_buffer(blocks_); free_buffer(tiles_); free_buffer(dofs_); free_buffer(r_);
    free_buffer(mr_); free_buffer(euclidean_); free_buffer(dots_); free_buffer(failed_);
    free_buffer(local_dof_); free_buffer(metric_); free_buffer(spectrum_);
    free_buffer(geometric_r_); free_buffer(geometric_mr_); free_buffer(action_); free_buffer(action_bound_);
    n_dofs_=0;
    mode_count_ = block_count_ = tile_count_ = 0;
}

bool RigidBodyProjector::refresh_rotational_kernel(const int *offsets, const int *columns,
    const double *krot, const uint8_t *essential, uint8_t *pins, cudaStream_t stream,
    TransferAudit *audit, std::string &error)
{
    if (!spectrum_) return true;
    if (!checked(cudaMemsetAsync(spectrum_,0,size_t(block_count_)*sizeof(RigidBodySpectrum),stream),error) ||
        !checked(cudaMemsetAsync(failed_,0xff,sizeof(int),stream),error)) return false;
    restrict_curvature<<<tile_count_,threads,0,stream>>>(blocks_,tiles_,dofs_,local_dof_,offsets,columns,
        krot,essential,geometric_r_,action_,action_bound_,spectrum_);
    const int blocks=(block_count_+threads-1)/threads;
    classify_curvature<<<blocks,threads,0,stream>>>(blocks_,block_count_,metric_,spectrum_,failed_);
    refresh_vectors<<<tile_count_,threads,0,stream>>>(blocks_,tiles_,dofs_,spectrum_,geometric_r_,geometric_mr_,
        action_,action_bound_,r_,mr_,euclidean_,failed_);
    if (pins) {
        if (!checked(cudaMemcpyAsync(pins,essential,size_t(n_dofs_)*sizeof(uint8_t),cudaMemcpyDeviceToDevice,stream),error)) return false;
        select_kernel_pins<<<blocks,threads,0,stream>>>(blocks_,block_count_,metric_,spectrum_,dofs_,euclidean_,pins,failed_);
    }
    int failed=-1;
    if (!checked(cudaGetLastError(),error) ||
        !checked(cudaMemcpyAsync(&failed,failed_,sizeof(int),cudaMemcpyDeviceToHost,stream),error) ||
        !checked(cudaStreamSynchronize(stream),error)) return false;
    if (audit) record_device_control_scalar_to_host(*audit,sizeof(int));
    if (failed<0) return true;
    const char *reason = (failed%3 == 0) ? "negative rotational curvature" :
        (failed%3 == 1) ? "zero rigid curvature with nonzero stiffness action" : "unresolved rigid spectrum or gauge";
    error = std::string("quasistatic static Hessian: ")+reason+" on component "+std::to_string(failed/3);
    return false;
}

bool RigidBodyProjector::reduce(const double *basis, const double *vector, bool norm,
                                cudaStream_t stream, std::string &error) const {
    if (!checked(cudaMemsetAsync(dots_, 0, (size_t(mode_count_) + (norm ? block_count_ : 0)) * sizeof(double), stream), error)) return false;
    products<<<tile_count_,threads,0,stream>>>(blocks_, tiles_, dofs_, basis, vector, mode_count_, norm, dots_);
    return checked(cudaGetLastError(), error);
}

bool RigidBodyProjector::project(double *v, bool transpose, cudaStream_t stream, std::string &error) const {
    if (!mode_count_) return true;
    if (!reduce(transpose ? r_ : mr_, v, false, stream, error)) return false;
    subtract<<<tile_count_,threads,0,stream>>>(blocks_, tiles_, dofs_, transpose ? mr_ : r_, dots_, v);
    return checked(cudaGetLastError(), error);
}

bool RigidBodyProjector::check_load(const double *load, cudaStream_t stream, TransferAudit *audit, std::string &error) const {
    if (!mode_count_) return true;
    if (!reduce(euclidean_, load, true, stream, error) ||
        !checked(cudaMemsetAsync(failed_, 0xff, sizeof(int), stream), error)) return false;
    check_components<<<(block_count_+threads-1)/threads,threads,0,stream>>>(blocks_, block_count_, mode_count_, dots_, failed_);
    int failed = -1;
    if (!checked(cudaGetLastError(), error) ||
        !checked(cudaMemcpyAsync(&failed, failed_, sizeof(int), cudaMemcpyDeviceToHost, stream), error) ||
        !checked(cudaStreamSynchronize(stream), error)) return false;
    if (audit) record_device_control_scalar_to_host(*audit, sizeof(int));
    if (failed < 0) return true;
    error = "quasistatic_fredholm_compatibility_failed: unbalanced force/torque on component " + std::to_string(failed);
    return false;
}
} // namespace fullmag::fem
