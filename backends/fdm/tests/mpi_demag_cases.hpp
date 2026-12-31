// Test-only direct Newell convolution, independent of FFT and MPI layout.
namespace demag_test {
using namespace fullmag::fdm::distributed;
using Field = std::vector<Vec3>;
constexpr double mu0 = 4.0 * 3.14159265358979323846e-7;

bool close(double a, double b, double abs, double rel) {
    return std::isfinite(a) && std::isfinite(b) && std::abs(a-b) <= abs + rel*std::abs(b);
}

class Direct {
public:
    explicit Direct(GridPlan plan) : p_(plan) {
        const auto [nx,ny,nz] = p_.shape;
        sx_ = 2*nx-1; sy_ = 2*ny-1;
        tensor_.resize(sx_*sy_*(2*nz-1));
        for (size_t z = 0; z < 2*nz-1; ++z) for (size_t y = 0; y < sy_; ++y)
            for (size_t x = 0; x < sx_; ++x) {
                const std::array<std::ptrdiff_t,3> d{
                    static_cast<std::ptrdiff_t>(x)-static_cast<std::ptrdiff_t>(nx-1),
                    static_cast<std::ptrdiff_t>(y)-static_cast<std::ptrdiff_t>(ny-1),
                    static_cast<std::ptrdiff_t>(z)-static_cast<std::ptrdiff_t>(nz-1)};
                tensor_[x+sx_*(y+sy_*z)] = nz == 1
                    ? demag_oracle::film_tensor(p_.spacing,d)
                    : demag_oracle::newell_tensor(p_.spacing,d);
            }
    }
    Field field(const Field& magnetization) const {
        const auto [nx,ny,nz] = p_.shape;
        Field h(magnetization.size());
        for (size_t i = 0; i < h.size(); ++i) for (size_t j = 0; j < h.size(); ++j) {
            const auto dx = static_cast<std::ptrdiff_t>(i%nx)-static_cast<std::ptrdiff_t>(j%nx);
            const auto dy = static_cast<std::ptrdiff_t>((i/nx)%ny)-static_cast<std::ptrdiff_t>((j/nx)%ny);
            const auto dz = static_cast<std::ptrdiff_t>(i/(nx*ny))-static_cast<std::ptrdiff_t>(j/(nx*ny));
            const auto x = static_cast<size_t>(dx+static_cast<std::ptrdiff_t>(nx-1));
            const auto y = static_cast<size_t>(dy+static_cast<std::ptrdiff_t>(ny-1));
            const auto z = static_cast<size_t>(dz+static_cast<std::ptrdiff_t>(nz-1));
            const auto& n = tensor_[x+sx_*(y+sy_*z)];
            for (int c = 0; c < 3; ++c) for (int d = 0; d < 3; ++d)
                h[i][c] -= n[c][d]*magnetization[j][d];
        }
        (void)nz;
        return h;
    }
private:
    GridPlan p_;
    size_t sx_, sy_;
    std::vector<demag_oracle::Tensor> tensor_;
};

double energy(const Field& m, const Field& h, double volume) {
    double sum = 0;
    for (size_t i = 0; i < m.size(); ++i) for (int c = 0; c < 3; ++c)
        sum -= 0.5*mu0*volume*m[i][c]*h[i][c];
    return sum;
}

Field source(const Field& m, const std::vector<CellMaterial>& mat) {
    Field result(m.size());
    for (size_t i = 0; i < m.size(); ++i) for (int c = 0; c < 3; ++c)
        result[i][c] = mat[i].active ? mat[i].ms*m[i][c] : 0.0;
    return result;
}

Field serial_rhs(const GridPlan& plan, const std::vector<CellMaterial>& mat,
                 const Field& m, const LlgParameters& p, const Direct& direct) {
    auto h = reference(plan, mat, m).field;
    const auto hd = direct.field(source(m, mat));
    Field k(m.size());
    for (size_t i = 0; i < m.size(); ++i) if (mat[i].active && mat[i].ms > 0) {
        for (int c = 0; c < 3; ++c) h[i][c] += hd[i][c]+p.external[c];
        k[i] = llg_test::rhs(m[i], h[i], p);
    }
    return k;
}

Field serial_step(const GridPlan& plan, const std::vector<CellMaterial>& mat,
                  const Field& start, const LlgParameters& p, const Direct& direct, double dt) {
    std::array<Field,4> k;
    Field stage = start, out = start;
    const double factor[3] = {0.5, 0.5, 1.0};
    for (int s = 0; s < 4; ++s) {
        k[s] = serial_rhs(plan, mat, stage, p, direct);
        if (s == 3) break;
        stage = start;
        for (size_t i = 0; i < start.size(); ++i) if (mat[i].active && mat[i].ms > 0) {
            for (int c = 0; c < 3; ++c) stage[i][c] += dt*factor[s]*k[s][i][c];
            stage[i] = llg_test::project(stage[i]);
        }
    }
    for (size_t i = 0; i < start.size(); ++i) if (mat[i].active && mat[i].ms > 0) {
        for (int c = 0; c < 3; ++c)
            out[i][c] += dt/6*(k[0][i][c]+2*k[1][i][c]+2*k[2][i][c]+k[3][i][c]);
        out[i] = llg_test::project(out[i]);
    }
    return out;
}

bool far_field_contract() {
    const Vec3 spacing{1.0, 1.5, 2.0};
    bool ok = true;
    // Compare the leading dipole against the exact double-volume stencil at
    // the cutoff and on an oblique direction. Use a tensor-norm error.
    for (const std::array<std::ptrdiff_t,3> lag : {
            std::array<std::ptrdiff_t,3>{80,0,0}, {0,54,10}, {-90,20,7}}) {
        const auto approx = fullmag::fdm::distributed::detail::newell_tensor(spacing, lag);
        const auto exact = demag_oracle::newell_tensor(spacing, lag);
        double error = 0.0, reference_norm = 0.0;
        for (int i=0; i<3; ++i) for (int j=0; j<3; ++j) {
            const double d = approx[i][j]-exact[i][j];
            error += d*d; reference_norm += exact[i][j]*exact[i][j];
            const bool symmetric = std::isfinite(approx[i][j]) && approx[i][j] == approx[j][i];
            if (!symmetric) std::fprintf(stderr,
                "Newell lag=(%td,%td,%td) asymmetric [%d,%d]=%.17g [%d,%d]=%.17g\n",
                lag[0],lag[1],lag[2],i,j,approx[i][j],j,i,approx[j][i]);
            ok = ok && symmetric;
        }
        const double relative = reference_norm > 0.0 ? std::sqrt(error/reference_norm) :
            std::numeric_limits<double>::infinity();
        if (!(relative < 0.005)) std::fprintf(stderr,
            "Newell lag=(%td,%td,%td) relative_F=%.17g error2=%.17g reference2=%.17g\n",
            lag[0],lag[1],lag[2],relative,error,reference_norm);
        ok = ok && relative < 0.005;
    }
    // Independent 80-decimal Newell corner sums, rounded to binary64.
    // Order is xx, yy, zz, xy, xz, yz. The sign is N, so H = -N M.
    struct FilmCase {
        Vec3 spacing;
        std::array<std::ptrdiff_t,3> lag;
        std::array<double,6> expected;
        double tolerance;
    };
    const FilmCase film_cases[] = {
        {{1,1,.01},{1,0,0},{-0.008136759451019793,0.0010601115812442495,0.0070766478697755436,0,0,0},2e-8},
        {{1,1,.01},{2,0,0},{-0.00022606718458550126,0.00010413798870337411,0.00012192919588212715,0,0,0},2e-8},
        {{1,1,.01},{3,0,0},{-6.2324197088363924e-5,3.019792143332077e-5,3.2126275655043154e-5,0,0,0},2e-10},
        {{1,1,.01},{4,0,0},{-2.5657941234729362e-5,1.2615802670209339e-5,1.3042138564520023e-5,0,0,0},2e-11},
        {{1,1,.01},{15,0,0},{-4.7261919862664408e-7,2.3604589095964962e-7,2.3657330766699446e-7,0,0,0},2e-11},
        {{1,1,.01},{16,0,0},{-3.8932144981565681e-7,1.9446990219555017e-7,1.9485154762010664e-7,0,0,0},2e-11},
        {{1,1,.01},{12,-12,0},{-8.1621607336471045e-8,-8.1621607336471045e-8,1.6324321467294209e-7,2.4458156307328694e-7,0,0},2e-11},
        {{2,3,4},{24,16,0},{-3.0547290156756471e-6,-3.0414982482856114e-6,6.0962272639612585e-6,-9.1506275398173492e-6,0,0},2e-11},
        {{2,3,4},{80,0,0},{-9.3223894818089704e-7,4.6615132963518711e-7,4.6608761854570994e-7,0,0,0},2e-11},
        {{1,1,1},{1000,0,0},{-1.5915494309182571e-10,7.9577471545912853e-11,7.9577471545912853e-11,0,0,0},2e-11},
        {{2,3,4},{1000,1000,0},{3.1343090922926256e-12,-4.3880418910545976e-11,4.0746109818253351e-11,-5.6417711215200335e-11,0,0},2e-11}
    };
    for (const auto& test : film_cases) {
        const auto tensor = fullmag::fdm::distributed::detail::newell_tensor(test.spacing,test.lag,false);
        const double values[] = {tensor[0][0],tensor[1][1],tensor[2][2],
                                 tensor[0][1],tensor[0][2],tensor[1][2]};
        double error=0.0, norm=0.0;
        for (int i=0; i<6; ++i) {
            const double weight=i<3 ? 1.0 : 2.0;
            error += weight*(values[i]-test.expected[i])*(values[i]-test.expected[i]);
            norm += weight*test.expected[i]*test.expected[i];
        }
        const double relative=std::sqrt(error/norm);
        if (!(relative <= test.tolerance)) std::fprintf(stderr,
            "Newell film lag=(%td,%td,%td) relative_F=%.17g\n",
            test.lag[0],test.lag[1],test.lag[2],relative);
        ok = relative <= test.tolerance && ok;
        for (int axis=0; axis<3; ++axis) {
            auto reflected=test.lag;
            reflected[axis]=-reflected[axis];
            const auto mirror=fullmag::fdm::distributed::detail::newell_tensor(test.spacing,reflected,false);
            for (int i=0; i<3; ++i) for (int j=0; j<3; ++j) {
                ok = tensor[i][j] == tensor[j][i] && ok;
                const double expected = (i==axis) != (j==axis) ? -tensor[i][j] : tensor[i][j];
                ok = mirror[i][j] == expected && ok;
                if (i!=j && (test.lag[i]==0 || test.lag[j]==0))
                    ok = tensor[i][j] == 0.0 && ok;
            }
        }
    }
    const auto distant = fullmag::fdm::distributed::detail::newell_tensor(spacing, {1000000,0,0});
    const double expected = -2.0*3.0/(4.0*demag_oracle::pi*1e18);
    const double trace = distant[0][0]+distant[1][1]+distant[2][2];
    const bool far_ok = close(distant[0][0], expected, 0.0, 1e-14) &&
                        close(trace, 0.0, 1e-32, 0.0);
    if (!far_ok) std::fprintf(stderr, "Newell distant xx=%.17g expected=%.17g trace=%.17g\n",
                             distant[0][0],expected,trace);
    ok = ok && far_ok;
    return ok;
}

bool run(MPI_Comm comm, int rank, int size, const char* mode) {
    if (size < 2) return false;
    const bool film_far = std::strcmp(mode, "--demag-film-far") == 0;
    const bool film = std::strcmp(mode, "--demag-film") == 0 || film_far;
    const bool bulk = std::strcmp(mode, "--demag-3d") == 0;
    const bool remote = std::strcmp(mode, "--demag-remote") == 0;
    const bool llg = std::strcmp(mode, "--demag-llg") == 0;
    if (!film && !bulk && !remote && !llg) return false;
    const GridPlan plan = film_far ? GridPlan{{83,3,1}, {2e-9,3e-9,4e-9}} :
        film ? GridPlan{{17,13,1}, {2e-9,3e-9,4e-9}} :
        bulk ? GridPlan{{11,9,5}, {2e-9,3e-9,4e-9}} : GridPlan{{5,7,3}, {2e-9,3e-9,4e-9}};
    const auto part = build_grid_partition(plan, rank, size);
    const size_t total = plan.shape[0]*plan.shape[1]*plan.shape[2];
    const double volume = plan.spacing[0]*plan.spacing[1]*plan.spacing[2];
    std::vector<CellMaterial> global_mat(total), mat(part.local_count());
    for (size_t i = 0; i < total; ++i)
        global_mat[i] = {1.3e-11, 8e5*(1+0.05*(i%3)), i != total/3};
    for (size_t i = 0; i < mat.size(); ++i) mat[i] = global_mat[part.global_id(i)];
    ExchangeOperator cells(part, mat, comm);
    DemagOperator demag(cells);
    const Direct direct(plan);
    bool ok = true;
    const auto cube = demag_oracle::newell_tensor({1,1,1}, {0,0,0});
    for (int i = 0; i < 3; ++i) for (int j = 0; j < 3; ++j)
        ok = close(cube[i][j], i == j ? 1.0/3 : 0.0, 3e-15, 0) && ok;
    for (int direction = 0; direction < 3; ++direction) {
        Field global(total), local(part.local_count()), h;
        if (remote || film_far) global[total-1][direction] = 1.0;
        else for (size_t i = 0; i < total; ++i)
            global[i] = llg_test::project({0.7+0.01*(i%5), 0.3+0.02*(i%7),
                                          0.2+0.01*((i+direction)%3)});
        for (size_t i = 0; i < local.size(); ++i) local[i] = global[part.global_id(i)];
        double e = 0, global_e = 0;
        DemagMetrics metrics{};
        if (!demag.apply(local, static_cast<std::uint64_t>(direction), h, e, metrics)) return false;
        MPI_Allreduce(&e, &global_e, 1, MPI_DOUBLE, MPI_SUM, comm);
        const auto m = source(global, global_mat);
        const auto expected = direct.field(m);
        for (size_t i = 0; i < h.size(); ++i) for (int c = 0; c < 3; ++c)
            ok = close(h[i][c], expected[part.global_id(i)][c], 1e-7, 2e-11) && ok;
        ok = close(global_e, energy(m, expected, volume), 1e-30, 2e-11) && ok;
        if ((remote || film_far) && rank == 0)
            ok = std::hypot(h[0][0],h[0][1],h[0][2]) > 1e-5 && ok;
        // Energy derivative with respect to a source component, in A/m.
        const double eps = 1.0;
        auto plus = m, minus = m;
        plus[total-1][direction] += eps; minus[total-1][direction] -= eps;
        const double deriv = (energy(plus,direct.field(plus),volume)-
                              energy(minus,direct.field(minus),volume))/(2*eps);
        ok = close(deriv, -mu0*volume*expected[total-1][direction], 1e-29, 2e-6) && ok;
        if (size > 1) {
            ok = !demag.apply(local, rank == 0 ? 99 : 100, h, e, metrics) && ok;
        }
        if (llg) {
            LlgStepper stepper(cells, &demag);
            if (!stepper.prepare()) return false;
            const LlgParameters p{0.1, 2.211e5, {0,0,1e4}, true};
            const auto expected_step = serial_step(plan,global_mat,global,p,direct,1e-15);
            double time = 0;
            LlgMetrics observed{};
            ok = stepper.rk4(local,time,1e-15,p,observed) == StepResult::accepted && ok;
            for (size_t i = 0; i < local.size(); ++i) for (int c = 0; c < 3; ++c)
                ok = close(local[i][c],expected_step[part.global_id(i)][c],1e-11,0) && ok;
            const auto end_m = source(expected_step,global_mat);
            ok = close(observed.demag_energy,energy(end_m,direct.field(end_m),volume),1e-29,2e-11) && ok;
            ok = time == 1e-15 && ok;
        }
    }
    return fullmag::mpi::all_ok(comm, ok);
}
} // namespace demag_test
