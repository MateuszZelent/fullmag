#include "demag_fft.hpp"
#include "newell.hpp"
#include "fullmag_mpi_consensus.hpp"

#include <fftw3-mpi.h>
#include <algorithm>
#include <array>
#include <cmath>
#include <cstdlib>
#include <limits>
#include <stdexcept>
#include <vector>

namespace fullmag::fdm::distributed {
namespace {
constexpr double mu0 = 4.0 * 3.14159265358979323846e-7;
using Complex = std::array<double, 2>;

void checked(MPI_Comm comm, int rc) {
    if (rc != MPI_SUCCESS) {
        MPI_Abort(comm, rc);
        std::abort();
    }
}
void require_all(MPI_Comm comm, bool local, const char* message) {
    if (!fullmag::mpi::all_ok(comm, local)) throw std::runtime_error(message);
}
bool product(std::size_t a, std::size_t b, std::size_t& out) {
    if (b && a > std::numeric_limits<std::size_t>::max() / b) return false;
    out = a * b;
    return true;
}
}

struct DemagOperator::Impl {
    const ExchangeOperator& cells;
    MPI_Comm comm;
    GridPartition part;
    int rank = 0, size = 0;
    std::size_t nx = 0, ny = 0, nz = 0, px = 0, py = 0, pz = 0;
    std::size_t real_stride = 0, spectrum_count = 0;
    ptrdiff_t local_y = 0, start_y = 0, allocation = 0;
    double* real = nullptr;
    fftw_complex* spectrum = nullptr;
    fftw_plan forward = nullptr, inverse = nullptr;
    std::array<std::vector<Complex>, 6> kernel;
    std::array<std::vector<Complex>, 3> source;
    std::vector<int> send_count, recv_count, send_offset, recv_offset;
    std::vector<int> send_doubles, recv_doubles, send_double_offset, recv_double_offset;
    std::vector<std::size_t> send_local, recv_fft;
    std::vector<Vec3> send_values, recv_values;

    explicit Impl(const ExchangeOperator& op) : cells(op), comm(op.communicator()), part(op.partition()) {}
    ~Impl() {
        if (inverse) fftw_destroy_plan(inverse);
        if (forward) fftw_destroy_plan(forward);
        if (spectrum) fftw_free(spectrum);
        if (real) fftw_free(real);
    }

    // FFTW stores [y,z,x] or [y,x] with padded real rows, even out of place.
    std::size_t real_index(std::size_t x, std::size_t y, std::size_t z) const {
        return ((y - static_cast<std::size_t>(start_y)) * pz + z) * real_stride + x;
    }
    void init() {
        checked(comm, MPI_Comm_rank(comm, &rank));
        checked(comm, MPI_Comm_size(comm, &size));
        nx = part.plan.shape[0]; ny = part.plan.shape[1]; nz = part.plan.shape[2];
        const auto limit = static_cast<std::size_t>(std::numeric_limits<ptrdiff_t>::max());
        bool ok = nx <= limit/2 && ny <= limit/2 && nz <= limit/2;
        if (ok) {
            px = nx*2; py = ny*2; pz = nz == 1 ? 1 : nz*2;
            std::size_t n = 0;
            ok = product(px, py, n) && product(n, pz, n) && n <= limit/2;
        }
        require_all(comm, ok, "demag padded grid exceeds FFT index limits");
        real_stride = 2*(px/2+1);
        fftw_mpi_init();
        allocation = nz == 1
            ? fftw_mpi_local_size_2d(static_cast<ptrdiff_t>(py), static_cast<ptrdiff_t>(px/2+1),
                                     comm, &local_y, &start_y)
            : fftw_mpi_local_size_3d(static_cast<ptrdiff_t>(py), static_cast<ptrdiff_t>(pz),
                                     static_cast<ptrdiff_t>(px/2+1), comm, &local_y, &start_y);
        ok = allocation >= 0 && allocation <= std::numeric_limits<ptrdiff_t>::max()/2 &&
             local_y >= 0 && start_y >= 0 && static_cast<std::size_t>(start_y) <= py &&
             static_cast<std::size_t>(local_y) <= py - static_cast<std::size_t>(start_y);
        require_all(comm, ok, "invalid FFTW slab layout");
        spectrum_count = static_cast<std::size_t>(local_y)*pz*(px/2+1);
        ok = spectrum_count <= static_cast<std::size_t>(allocation);
        if (ok) {
            real = fftw_alloc_real(static_cast<std::size_t>(std::max<ptrdiff_t>(1, 2*allocation)));
            spectrum = fftw_alloc_complex(static_cast<std::size_t>(std::max<ptrdiff_t>(1, allocation)));
            ok = real && spectrum;
        }
        try {
            for (auto& k : kernel) k.resize(spectrum_count);
            for (auto& s : source) s.resize(spectrum_count);
        } catch (const std::exception&) { ok = false; }
        require_all(comm, ok, "cannot allocate FFT workspace");
        constexpr unsigned flags = FFTW_ESTIMATE;
        if (nz == 1) {
            forward = fftw_mpi_plan_dft_r2c_2d(static_cast<ptrdiff_t>(py), static_cast<ptrdiff_t>(px),
                                               real, spectrum, comm, flags);
        } else {
            forward = fftw_mpi_plan_dft_r2c_3d(static_cast<ptrdiff_t>(py), static_cast<ptrdiff_t>(pz),
                                               static_cast<ptrdiff_t>(px), real, spectrum, comm, flags);
        }
        require_all(comm, forward != nullptr, "cannot create forward FFT plan");
        if (nz == 1) {
            inverse = fftw_mpi_plan_dft_c2r_2d(static_cast<ptrdiff_t>(py), static_cast<ptrdiff_t>(px),
                                               spectrum, real, comm, flags);
        } else {
            inverse = fftw_mpi_plan_dft_c2r_3d(static_cast<ptrdiff_t>(py), static_cast<ptrdiff_t>(pz),
                                               static_cast<ptrdiff_t>(px), spectrum, real, comm, flags);
        }
        require_all(comm, inverse != nullptr, "cannot create inverse FFT plan");
        build_mapping();
        build_kernel();
    }

    void build_mapping() {
        // Gather FFTW's actual slab intervals, including ranks with empty slabs.
        const std::int64_t slab[2] = {static_cast<std::int64_t>(start_y), static_cast<std::int64_t>(local_y)};
        std::vector<std::int64_t> slabs;
        bool ok = true;
        try {
            slabs.resize(static_cast<std::size_t>(size)*2);
            send_count.resize(size); recv_count.resize(size); send_offset.resize(size); recv_offset.resize(size);
            send_doubles.resize(size); recv_doubles.resize(size);
            send_double_offset.resize(size); recv_double_offset.resize(size);
        } catch (const std::exception&) { ok = false; }
        require_all(comm, ok, "cannot allocate FFT mapping metadata");
        checked(comm, MPI_Allgather(slab, 2, MPI_INT64_T, slabs.data(), 2, MPI_INT64_T, comm));
        auto owner = [&](std::size_t y) {
            for (int r = 0; r < size; ++r) {
                const auto a = slabs[2*r], n = slabs[2*r+1];
                if (a >= 0 && n > 0 && y >= static_cast<std::size_t>(a) &&
                    y-static_cast<std::size_t>(a) < static_cast<std::size_t>(n)) return r;
            }
            return -1;
        };
        auto y_of = [&](std::size_t g) { return (g / nx) % ny; };
        for (std::size_t i = 0; i < part.local_count(); ++i) {
            const int r = owner(y_of(part.global_id(i)));
            if (r < 0 || send_count[r] >= std::numeric_limits<int>::max()/3) { ok = false; break; }
            ++send_count[r];
        }
        require_all(comm, ok, "FFT slabs do not cover the physical grid");
        checked(comm, MPI_Alltoall(send_count.data(), 1, MPI_INT, recv_count.data(), 1, MPI_INT, comm));
        std::size_t ns = 0, nr = 0;
        for (int r = 0; r < size; ++r) {
            if (ns > static_cast<std::size_t>(std::numeric_limits<int>::max()/3) ||
                nr > static_cast<std::size_t>(std::numeric_limits<int>::max()/3) ||
                recv_count[r] < 0) { ok = false; break; }
            send_offset[r] = static_cast<int>(ns); recv_offset[r] = static_cast<int>(nr);
            ns += static_cast<std::size_t>(send_count[r]); nr += static_cast<std::size_t>(recv_count[r]);
        }
        ok = ok && ns <= static_cast<std::size_t>(std::numeric_limits<int>::max()/3) &&
                   nr <= static_cast<std::size_t>(std::numeric_limits<int>::max()/3);
        require_all(comm, ok, "FFT redistribution exceeds MPI count limits");
        std::vector<std::uint64_t> send_ids, recv_ids;
        try {
            send_local.resize(ns); recv_fft.resize(nr); send_values.resize(ns); recv_values.resize(nr);
            send_ids.resize(ns); recv_ids.resize(nr);
            auto cursor = send_offset;
            for (std::size_t i = 0; i < part.local_count(); ++i) {
                const auto g = part.global_id(i);
                const int r = owner(y_of(g));
                const auto pos = static_cast<std::size_t>(cursor[r]++);
                send_local[pos] = i; send_ids[pos] = static_cast<std::uint64_t>(g);
            }
            for (int r = 0; r < size; ++r) {
                send_doubles[r] = 3*send_count[r]; recv_doubles[r] = 3*recv_count[r];
                send_double_offset[r] = 3*send_offset[r]; recv_double_offset[r] = 3*recv_offset[r];
            }
        } catch (const std::exception&) { ok = false; }
        require_all(comm, ok, "cannot allocate FFT redistribution buffers");
        checked(comm, MPI_Alltoallv(send_ids.data(), send_count.data(), send_offset.data(), MPI_UINT64_T,
                                    recv_ids.data(), recv_count.data(), recv_offset.data(), MPI_UINT64_T, comm));
        for (std::size_t i = 0; i < nr; ++i) {
            const auto g = static_cast<std::size_t>(recv_ids[i]);
            const auto x = g % nx, y = (g / nx) % ny, z = g / (nx*ny);
            if (z >= nz || y < static_cast<std::size_t>(start_y) ||
                y-static_cast<std::size_t>(start_y) >= static_cast<std::size_t>(local_y)) {
                ok = false; continue;
            }
            recv_fft[i] = real_index(x, y, z);
        }
        require_all(comm, ok, "invalid received FFT cell mapping");
    }

    void build_kernel() {
        bool ok = true;
        // Each rank evaluates only its own padded slab. Padding at the
        // midpoint is zero, so the circular FFT realizes linear convolution.
        for (int component = 0; component < 6; ++component) {
            std::fill_n(real, static_cast<std::size_t>(std::max<ptrdiff_t>(1, 2*allocation)), 0.0);
            for (std::size_t y = static_cast<std::size_t>(start_y);
                 y < static_cast<std::size_t>(start_y + local_y); ++y)
                for (std::size_t z = 0; z < pz; ++z) for (std::size_t x = 0; x < px; ++x) {
                    auto lag = [](std::size_t i, std::size_t n, std::size_t padded, ptrdiff_t& d) {
                        if (i < n) { d = static_cast<ptrdiff_t>(i); return true; }
                        if (i > padded-n) { d = -static_cast<ptrdiff_t>(padded-i); return true; }
                        return false;
                    };
                    std::array<ptrdiff_t, 3> d{};
                    if (!lag(x,nx,px,d[0]) || !lag(y,ny,py,d[1]) || !lag(z,nz,pz,d[2])) continue;
                    const auto t = detail::newell_tensor(part.plan.spacing, d, nz != 1);
                    const int a[6] = {0,1,2,0,0,1}, b[6] = {0,1,2,1,2,2};
                    const double v = t[a[component]][b[component]];
                    ok = ok && std::isfinite(v);
                    real[real_index(x,y,z)] = v;
                }
            require_all(comm, ok, "nonfinite Newell kernel");
            fftw_execute(forward);
            for (std::size_t i = 0; i < spectrum_count; ++i) {
                kernel[component][i] = {spectrum[i][0], spectrum[i][1]};
                ok = ok && std::isfinite(spectrum[i][0]) && std::isfinite(spectrum[i][1]);
            }
            require_all(comm, ok, "nonfinite Newell spectrum");
        }
    }

    bool apply(const std::vector<Vec3>& m, std::uint64_t stage, std::vector<Vec3>& field,
               double& local_energy, DemagMetrics& metrics) {
        bool ok = m.size() == part.local_count();
        for (const auto& v : m) for (double x : v) ok = ok && std::isfinite(x);
        if (!fullmag::mpi::all_ok(comm, ok)) return false;
        std::uint64_t low = 0, high = 0;
        checked(comm, MPI_Allreduce(&stage, &low, 1, MPI_UINT64_T, MPI_MIN, comm));
        checked(comm, MPI_Allreduce(&stage, &high, 1, MPI_UINT64_T, MPI_MAX, comm));
        if (low != high) return false;
        try { field.resize(m.size()); } catch (const std::exception&) { ok = false; }
        if (!fullmag::mpi::all_ok(comm, ok)) return false;
        for (std::size_t i = 0; i < send_local.size(); ++i) {
            const auto local = send_local[i];
            const auto& mat = cells.material()[local];
            for (int c = 0; c < 3; ++c)
                send_values[i][c] = mat.active ? mat.ms*m[local][c] : 0.0;
        }
        static_assert(sizeof(Vec3) == 3*sizeof(double), "packed MPI vector required");
        checked(comm, MPI_Alltoallv(send_values.data(), send_doubles.data(), send_double_offset.data(), MPI_DOUBLE,
                                    recv_values.data(), recv_doubles.data(), recv_double_offset.data(), MPI_DOUBLE, comm));
        for (int c = 0; c < 3; ++c) {
            std::fill_n(real, static_cast<std::size_t>(std::max<ptrdiff_t>(1, 2*allocation)), 0.0);
            for (std::size_t i = 0; i < recv_fft.size(); ++i) real[recv_fft[i]] = recv_values[i][c];
            fftw_execute(forward);
            for (std::size_t i = 0; i < spectrum_count; ++i)
                source[c][i] = {spectrum[i][0], spectrum[i][1]};
        }
        const int tensor[3][3] = {{0,3,4}, {3,1,5}, {4,5,2}};
        const double norm = 1.0 / (static_cast<double>(px)*static_cast<double>(py)*static_cast<double>(pz));
        for (int c = 0; c < 3; ++c) {
            for (std::size_t i = 0; i < spectrum_count; ++i) {
                double re = 0.0, im = 0.0;
                for (int d = 0; d < 3; ++d) {
                    const auto& k = kernel[tensor[c][d]][i];
                    const auto& s = source[d][i];
                    re -= k[0]*s[0] - k[1]*s[1];
                    im -= k[0]*s[1] + k[1]*s[0];
                }
                spectrum[i][0] = re; spectrum[i][1] = im;
            }
            fftw_execute(inverse);
            for (std::size_t i = 0; i < recv_fft.size(); ++i) recv_values[i][c] = real[recv_fft[i]]*norm;
        }
        checked(comm, MPI_Alltoallv(recv_values.data(), recv_doubles.data(), recv_double_offset.data(), MPI_DOUBLE,
                                    send_values.data(), send_doubles.data(), send_double_offset.data(), MPI_DOUBLE, comm));
        const double volume = part.plan.spacing[0]*part.plan.spacing[1]*part.plan.spacing[2];
        double energy = 0.0;
        for (std::size_t i = 0; i < send_local.size(); ++i) {
            const auto local = send_local[i];
            const auto& mat = cells.material()[local];
            for (int c = 0; c < 3; ++c) {
                const double h = send_values[i][c];
                ok = ok && std::isfinite(h);
                energy -= 0.5*mu0*volume*(mat.active ? mat.ms*m[local][c] : 0.0)*h;
            }
        }
        ok = ok && std::isfinite(energy);
        if (!fullmag::mpi::all_ok(comm, ok)) return false;
        for (std::size_t i = 0; i < send_local.size(); ++i) field[send_local[i]] = send_values[i];
        local_energy = energy;
        metrics.sent_bytes = 0;
        for (int r = 0; r < size; ++r) if (r != rank)
            metrics.sent_bytes += (static_cast<std::size_t>(send_count[r]) +
                                   static_cast<std::size_t>(recv_count[r]))*sizeof(Vec3);
        return true;
    }
};

DemagOperator::DemagOperator(const ExchangeOperator& cells) {
    bool ok = true;
    try { impl_ = std::make_unique<Impl>(cells); } catch (const std::exception&) { ok = false; }
    require_all(cells.communicator(), ok, "cannot allocate demag operator");
    impl_->init();
}
DemagOperator::~DemagOperator() = default;
const ExchangeOperator& DemagOperator::cells() const { return impl_->cells; }
bool DemagOperator::apply(const std::vector<Vec3>& m, std::uint64_t stage,
                          std::vector<Vec3>& field, double& local_energy, DemagMetrics& metrics) {
    return impl_->apply(m, stage, field, local_energy, metrics);
}
} // namespace fullmag::fdm::distributed
