#include "fft_plan_v1.hpp"

#include <algorithm>
#include <atomic>
#include <cmath>
#include <complex>
#include <cstddef>
#include <cstdint>
#include <limits>
#include <stdexcept>
#include <vector>

namespace fullmag::fdm::cpu::oersted::v1::detail {
namespace {

constexpr double pi = 3.141592653589793238462643383279502884;

// Precomputed trigonometric constants for radix-3, radix-5, and radix-7 butterflies.
constexpr double kSin2Pi3 = 0.866025403784438646763723170752936183; // sqrt(3)/2

constexpr double kCos2Pi5 = 0.309016994374947424102293417182819059;  // (sqrt(5)-1)/4
constexpr double kCos4Pi5 = -0.809016994374947424102293417182819059; // -(sqrt(5)+1)/4
constexpr double kSin2Pi5 = 0.951056516295153572116439333379382143;
constexpr double kSin4Pi5 = 0.587785252292473129168705954639072769;

constexpr double kCos2Pi7 = 0.623489801858733530525004884004239810;
constexpr double kCos4Pi7 = -0.222520933956314404288902564496794759;
constexpr double kCos6Pi7 = -0.900968867902419126236102319507445051;
constexpr double kSin2Pi7 = 0.781831482468029808708444526674057750;
constexpr double kSin4Pi7 = 0.974927912181823607018131682993931217;
constexpr double kSin6Pi7 = 0.433883739117558120475768332848358755;

Complex unit_phasor(double angle) {
    return {std::cos(angle), std::sin(angle)};
}

std::size_t next_smooth_235(std::size_t min_value) {
    if (min_value <= 1U) {
        return 1U;
    }
    const std::size_t max_val = std::numeric_limits<std::size_t>::max();
    std::size_t upper = 1U;
    while (upper < min_value) {
        if (upper > max_val / 2U) {
            throw std::overflow_error("FFT Bluestein convolution size overflow");
        }
        upper *= 2U;
    }
    std::size_t best = upper;
    for (std::size_t p5 = 1U; p5 <= best;) {
        for (std::size_t p35 = p5; p35 <= best;) {
            std::size_t candidate = p35;
            while (candidate < min_value) {
                if (candidate > max_val / 2U) {
                    candidate = max_val;
                    break;
                }
                candidate *= 2U;
            }
            if (candidate >= min_value && candidate < best) {
                best = candidate;
            }
            if (p35 > best / 3U) {
                break;
            }
            p35 *= 3U;
        }
        if (p5 > best / 5U) {
            break;
        }
        p5 *= 5U;
    }
    return best;
}

bool factor_smooth_radices(std::size_t n, std::vector<std::size_t> &radices) {
    radices.clear();
    std::size_t rem = n;
    while (rem % 4U == 0U) {
        radices.push_back(4U);
        rem /= 4U;
    }
    if (rem % 2U == 0U) {
        radices.push_back(2U);
        rem /= 2U;
    }
    while (rem % 3U == 0U) {
        radices.push_back(3U);
        rem /= 3U;
    }
    while (rem % 5U == 0U) {
        radices.push_back(5U);
        rem /= 5U;
    }
    while (rem % 7U == 0U) {
        radices.push_back(7U);
        rem /= 7U;
    }
    return rem == 1U;
}

inline Complex mul_neg_i(const Complex &z) noexcept {
    return {z.imag(), -z.real()};
}

} // namespace

Fft1dPlan::Fft1dPlan(std::size_t size) : size_(size) {
    if (size_ == 0U) {
        throw std::invalid_argument("FFT axis length must be positive");
    }
    if (size_ == 1U) {
        use_stockham_ = true;
        scratch_size_ = 1U;
        return;
    }

    std::vector<std::size_t> radices;
    if (factor_smooth_radices(size_, radices)) {
        use_stockham_ = true;
        scratch_size_ = size_;
        stages_.reserve(radices.size());
        std::size_t low_stride = 1U;
        for (std::size_t r : radices) {
            Stage stage;
            stage.radix = r;
            stage.low_stride = low_stride;
            stage.high_count = size_ / (r * low_stride);
            const std::size_t stage_len = r * low_stride;
            if (low_stride > 1U) {
                stage.twiddles.resize(low_stride * (r - 1U));
                const double base_angle =
                    -2.0 * pi / static_cast<double>(stage_len);
                for (std::size_t l = 0; l < low_stride; ++l) {
                    for (std::size_t t = 1; t < r; ++t) {
                        stage.twiddles[l * (r - 1U) + (t - 1U)] =
                            unit_phasor(base_angle * static_cast<double>(l * t));
                    }
                }
            }
            stages_.push_back(std::move(stage));
            low_stride = stage_len;
        }
        return;
    }

    // Bluestein fallback for sizes with prime factors > 7, using a 2/3/5-smooth
    // convolution length >= 2*N - 1 (avoiding full power-of-2 blowup).
    use_stockham_ = false;
    convolution_size_ = next_smooth_235(2U * size_ - 1U);
    convolution_plan_ = std::make_unique<Fft1dPlan>(convolution_size_);
    scratch_size_ = convolution_size_ + convolution_plan_->scratch_size();
    chirp_.resize(size_);
    convolution_kernel_spectrum_.assign(convolution_size_, Complex{});
    const std::uint64_t modulus = static_cast<std::uint64_t>(2U * size_);
    for (std::size_t index = 0; index < size_; ++index) {
        const std::uint64_t value = static_cast<std::uint64_t>(index);
        const std::uint64_t square_mod = (value * value) % modulus;
        const double angle = pi * static_cast<double>(square_mod) /
                             static_cast<double>(size_);
        chirp_[index] = unit_phasor(-angle);
        const Complex kernel = unit_phasor(angle);
        convolution_kernel_spectrum_[index] = kernel;
        if (index != 0U) {
            convolution_kernel_spectrum_[convolution_size_ - index] = kernel;
        }
    }
    std::vector<Complex> init_scratch(convolution_plan_->scratch_size());
    convolution_plan_->transform(convolution_kernel_spectrum_.data(), init_scratch, false);
}

void Fft1dPlan::stockham_forward(Complex *data, Complex *scratch) const {
    if (size_ <= 1U) {
        return;
    }
    Complex *in = data;
    Complex *out = scratch;

    for (const Stage &stage : stages_) {
        const std::size_t r = stage.radix;
        const std::size_t L = stage.low_stride;
        const std::size_t Rp = stage.high_count;
        const std::size_t in_stride = Rp * L;
        const std::size_t out_block = r * L;
        const Complex *tw = stage.twiddles.data();
        const bool has_tw = (L > 1U);

        for (std::size_t q = 0; q < Rp; ++q) {
            const Complex *in_q = in + q * L;
            Complex *out_q = out + q * out_block;
            if (r == 2U) {
                for (std::size_t l = 0; l < L; ++l) {
                    const Complex b0 = in_q[l];
                    const Complex b1 = has_tw ? (in_q[in_stride + l] * tw[l])
                                              : in_q[in_stride + l];
                    out_q[l] = b0 + b1;
                    out_q[L + l] = b0 - b1;
                }
            } else if (r == 4U) {
                for (std::size_t l = 0; l < L; ++l) {
                    const Complex b0 = in_q[l];
                    Complex b1 = in_q[in_stride + l];
                    Complex b2 = in_q[2U * in_stride + l];
                    Complex b3 = in_q[3U * in_stride + l];
                    if (has_tw) {
                        const Complex *twl = tw + l * 3U;
                        b1 *= twl[0];
                        b2 *= twl[1];
                        b3 *= twl[2];
                    }
                    const Complex a0 = b0 + b2;
                    const Complex a1 = b0 - b2;
                    const Complex a2 = b1 + b3;
                    const Complex a3 = mul_neg_i(b1 - b3);
                    out_q[l] = a0 + a2;
                    out_q[L + l] = a1 + a3;
                    out_q[2U * L + l] = a0 - a2;
                    out_q[3U * L + l] = a1 - a3;
                }
            } else if (r == 3U) {
                for (std::size_t l = 0; l < L; ++l) {
                    const Complex b0 = in_q[l];
                    Complex b1 = in_q[in_stride + l];
                    Complex b2 = in_q[2U * in_stride + l];
                    if (has_tw) {
                        const Complex *twl = tw + l * 2U;
                        b1 *= twl[0];
                        b2 *= twl[1];
                    }
                    const Complex t1 = b1 + b2;
                    const Complex t2 = b1 - b2;
                    const Complex m0 = b0 - 0.5 * t1;
                    const Complex m1 = kSin2Pi3 * mul_neg_i(t2);
                    out_q[l] = b0 + t1;
                    out_q[L + l] = m0 + m1;
                    out_q[2U * L + l] = m0 - m1;
                }
            } else if (r == 5U) {
                for (std::size_t l = 0; l < L; ++l) {
                    const Complex b0 = in_q[l];
                    Complex b1 = in_q[in_stride + l];
                    Complex b2 = in_q[2U * in_stride + l];
                    Complex b3 = in_q[3U * in_stride + l];
                    Complex b4 = in_q[4U * in_stride + l];
                    if (has_tw) {
                        const Complex *twl = tw + l * 4U;
                        b1 *= twl[0];
                        b2 *= twl[1];
                        b3 *= twl[2];
                        b4 *= twl[3];
                    }
                    const Complex t1 = b1 + b4;
                    const Complex t2 = b2 + b3;
                    const Complex t3 = b1 - b4;
                    const Complex t4 = b2 - b3;
                    const Complex m1 = b0 + kCos2Pi5 * t1 + kCos4Pi5 * t2;
                    const Complex m2 = b0 + kCos4Pi5 * t1 + kCos2Pi5 * t2;
                    const Complex p1 = mul_neg_i(kSin2Pi5 * t3 + kSin4Pi5 * t4);
                    const Complex p2 = mul_neg_i(kSin4Pi5 * t3 - kSin2Pi5 * t4);
                    out_q[l] = b0 + t1 + t2;
                    out_q[L + l] = m1 + p1;
                    out_q[2U * L + l] = m2 + p2;
                    out_q[3U * L + l] = m2 - p2;
                    out_q[4U * L + l] = m1 - p1;
                }
            } else { // r == 7
                for (std::size_t l = 0; l < L; ++l) {
                    const Complex b0 = in_q[l];
                    Complex b1 = in_q[in_stride + l];
                    Complex b2 = in_q[2U * in_stride + l];
                    Complex b3 = in_q[3U * in_stride + l];
                    Complex b4 = in_q[4U * in_stride + l];
                    Complex b5 = in_q[5U * in_stride + l];
                    Complex b6 = in_q[6U * in_stride + l];
                    if (has_tw) {
                        const Complex *twl = tw + l * 6U;
                        b1 *= twl[0];
                        b2 *= twl[1];
                        b3 *= twl[2];
                        b4 *= twl[3];
                        b5 *= twl[4];
                        b6 *= twl[5];
                    }
                    const Complex t1 = b1 + b6;
                    const Complex t2 = b2 + b5;
                    const Complex t3 = b3 + b4;
                    const Complex d1 = b1 - b6;
                    const Complex d2 = b2 - b5;
                    const Complex d3 = b3 - b4;
                    const Complex m1 = b0 + kCos2Pi7 * t1 + kCos4Pi7 * t2 + kCos6Pi7 * t3;
                    const Complex m2 = b0 + kCos4Pi7 * t1 + kCos6Pi7 * t2 + kCos2Pi7 * t3;
                    const Complex m3 = b0 + kCos6Pi7 * t1 + kCos2Pi7 * t2 + kCos4Pi7 * t3;
                    const Complex p1 = mul_neg_i(kSin2Pi7 * d1 + kSin4Pi7 * d2 + kSin6Pi7 * d3);
                    const Complex p2 = mul_neg_i(kSin4Pi7 * d1 - kSin6Pi7 * d2 - kSin2Pi7 * d3);
                    const Complex p3 = mul_neg_i(kSin6Pi7 * d1 - kSin2Pi7 * d2 + kSin4Pi7 * d3);
                    out_q[l] = b0 + t1 + t2 + t3;
                    out_q[L + l] = m1 + p1;
                    out_q[2U * L + l] = m2 + p2;
                    out_q[3U * L + l] = m3 + p3;
                    out_q[4U * L + l] = m3 - p3;
                    out_q[5U * L + l] = m2 - p2;
                    out_q[6U * L + l] = m1 - p1;
                }
            }
        }
        std::swap(in, out);
    }

    if (in != data) {
        std::copy(in, in + size_, data);
    }
}

void Fft1dPlan::bluestein_forward(Complex *data, Complex *scratch) const {
    Complex *conv = scratch;
    Complex *sub_scratch = scratch + convolution_size_;
    std::fill(conv, conv + convolution_size_, Complex{});
    for (std::size_t index = 0; index < size_; ++index) {
        conv[index] = data[index] * chirp_[index];
    }
    convolution_plan_->forward(conv, sub_scratch);
    for (std::size_t index = 0; index < convolution_size_; ++index) {
        conv[index] *= convolution_kernel_spectrum_[index];
    }
    for (std::size_t index = 0; index < convolution_size_; ++index) {
        conv[index] = std::conj(conv[index]);
    }
    convolution_plan_->forward(conv, sub_scratch);
    const double inverse_convolution_size = 1.0 / static_cast<double>(convolution_size_);
    for (std::size_t index = 0; index < size_; ++index) {
        data[index] = std::conj(conv[index]) * inverse_convolution_size * chirp_[index];
    }
}

void Fft1dPlan::forward(Complex *data, Complex *scratch) const {
    if (use_stockham_) {
        stockham_forward(data, scratch);
    } else {
        bluestein_forward(data, scratch);
    }
}

void Fft1dPlan::transform(Complex *data,
                          std::vector<Complex> &scratch,
                          bool inverse) const {
    if (data == nullptr) {
        throw std::invalid_argument("FFT data pointer must be non-null");
    }
    if (size_ <= 1U) {
        return;
    }
    if (scratch.size() < scratch_size_) {
        scratch.resize(scratch_size_);
    }
    if (!inverse) {
        forward(data, scratch.data());
        return;
    }
    for (std::size_t index = 0; index < size_; ++index) {
        data[index] = std::conj(data[index]);
    }
    forward(data, scratch.data());
    for (std::size_t index = 0; index < size_; ++index) {
        data[index] = std::conj(data[index]);
    }
}

Fft3dPlan::Fft3dPlan(std::size_t nx, std::size_t ny, std::size_t nz)
    : nx_(nx), ny_(ny), nz_(nz), half_x_(nx / 2U), reduced_x_(nx / 2U + 1U),
      x_half_plan_(nx >= 2U && (nx % 2U == 0U) ? (nx / 2U) : 1U),
      y_plan_(ny), z_plan_(nz) {
    if (nx_ < 2U || (nx_ % 2U) != 0U) {
        throw std::invalid_argument("3-D R2C FFT requires even positive nx >= 2");
    }
    r2c_twiddles_.resize(half_x_);
    const double base_angle = -2.0 * pi / static_cast<double>(nx_);
    for (std::size_t k = 0; k < half_x_; ++k) {
        r2c_twiddles_[k] = unit_phasor(base_angle * static_cast<double>(k));
    }
}

void Fft3dPlan::forward_r2c(const double *real_in,
                            std::size_t real_stride_y,
                            std::size_t real_stride_z,
                            std::size_t active_nx,
                            std::size_t active_ny,
                            std::size_t active_nz,
                            Complex *reduced_out) const {
    if (real_in == nullptr || reduced_out == nullptr ||
        active_nx > nx_ || active_ny > ny_ || active_nz > nz_) {
        throw std::invalid_argument("3-D R2C FFT arguments out of range");
    }

    // Stage 1: 1-D R2C along X for active (z, y) rows only.
#ifdef _OPENMP
#pragma omp parallel
#endif
    {
        std::vector<Complex> half(half_x_);
        std::vector<Complex> scratch(x_half_plan_.scratch_size());
#ifdef _OPENMP
#pragma omp for collapse(2) schedule(static)
#endif
        for (std::size_t z = 0; z < active_nz; ++z) {
            for (std::size_t y = 0; y < active_ny; ++y) {
                const double *row = real_in + z * real_stride_z + y * real_stride_y;
                for (std::size_t m = 0; m < half_x_; ++m) {
                    const std::size_t i0 = 2U * m;
                    const std::size_t i1 = i0 + 1U;
                    const double r0 = (i0 < active_nx) ? row[i0] : 0.0;
                    const double r1 = (i1 < active_nx) ? row[i1] : 0.0;
                    half[m] = Complex(r0, r1);
                }
                x_half_plan_.transform(half.data(), scratch, false);
                Complex *out = reduced_out + reduced_index(0, y, z);
                out[0] = Complex(half[0].real() + half[0].imag(), 0.0);
                out[half_x_] = Complex(half[0].real() - half[0].imag(), 0.0);
                for (std::size_t k = 1U; k < half_x_; ++k) {
                    const Complex a = half[k];
                    const Complex b = std::conj(half[half_x_ - k]);
                    const Complex even = 0.5 * (a + b);
                    const Complex diff = a - b;
                    const Complex odd(0.5 * diff.imag(), -0.5 * diff.real());
                    out[k] = even + r2c_twiddles_[k] * odd;
                }
            }
        }
    }

    // Stage 2: 1-D C2C along Y for active z slices only (x in [0, reduced_x_)).
#ifdef _OPENMP
#pragma omp parallel
#endif
    {
        std::vector<Complex> line(ny_);
        std::vector<Complex> scratch(y_plan_.scratch_size());
#ifdef _OPENMP
#pragma omp for collapse(2) schedule(static)
#endif
        for (std::size_t z = 0; z < active_nz; ++z) {
            for (std::size_t x = 0; x < reduced_x_; ++x) {
                for (std::size_t y = 0; y < active_ny; ++y) {
                    line[y] = reduced_out[reduced_index(x, y, z)];
                }
                for (std::size_t y = active_ny; y < ny_; ++y) {
                    line[y] = Complex{};
                }
                y_plan_.transform(line.data(), scratch, false);
                for (std::size_t y = 0; y < ny_; ++y) {
                    reduced_out[reduced_index(x, y, z)] = line[y];
                }
            }
        }
    }

    // Stage 3: 1-D C2C along Z for all (y, x) pencils.
#ifdef _OPENMP
#pragma omp parallel
#endif
    {
        std::vector<Complex> line(nz_);
        std::vector<Complex> scratch(z_plan_.scratch_size());
#ifdef _OPENMP
#pragma omp for collapse(2) schedule(static)
#endif
        for (std::size_t y = 0; y < ny_; ++y) {
            for (std::size_t x = 0; x < reduced_x_; ++x) {
                for (std::size_t z = 0; z < active_nz; ++z) {
                    line[z] = reduced_out[reduced_index(x, y, z)];
                }
                for (std::size_t z = active_nz; z < nz_; ++z) {
                    line[z] = Complex{};
                }
                z_plan_.transform(line.data(), scratch, false);
                for (std::size_t z = 0; z < nz_; ++z) {
                    reduced_out[reduced_index(x, y, z)] = line[z];
                }
            }
        }
    }
}

void Fft3dPlan::inverse_c2r(Complex *reduced_inout,
                            std::size_t active_nx,
                            std::size_t active_ny,
                            std::size_t active_nz,
                            double normalization,
                            double *real_out,
                            std::size_t real_stride_y,
                            std::size_t real_stride_z) const {
    if (reduced_inout == nullptr || real_out == nullptr ||
        active_nx > nx_ || active_ny > ny_ || active_nz > nz_) {
        throw std::invalid_argument("3-D C2R IFFT arguments out of range");
    }

    // Stage 1: 1-D C2C inverse along Z; only z < active_nz is retained.
#ifdef _OPENMP
#pragma omp parallel
#endif
    {
        std::vector<Complex> line(nz_);
        std::vector<Complex> scratch(z_plan_.scratch_size());
#ifdef _OPENMP
#pragma omp for collapse(2) schedule(static)
#endif
        for (std::size_t y = 0; y < ny_; ++y) {
            for (std::size_t x = 0; x < reduced_x_; ++x) {
                for (std::size_t z = 0; z < nz_; ++z) {
                    line[z] = reduced_inout[reduced_index(x, y, z)];
                }
                z_plan_.transform(line.data(), scratch, true);
                for (std::size_t z = 0; z < active_nz; ++z) {
                    reduced_inout[reduced_index(x, y, z)] = line[z];
                }
            }
        }
    }

    // Stage 2: 1-D C2C inverse along Y for z < active_nz only; only y < active_ny retained.
#ifdef _OPENMP
#pragma omp parallel
#endif
    {
        std::vector<Complex> line(ny_);
        std::vector<Complex> scratch(y_plan_.scratch_size());
#ifdef _OPENMP
#pragma omp for collapse(2) schedule(static)
#endif
        for (std::size_t z = 0; z < active_nz; ++z) {
            for (std::size_t x = 0; x < reduced_x_; ++x) {
                for (std::size_t y = 0; y < ny_; ++y) {
                    line[y] = reduced_inout[reduced_index(x, y, z)];
                }
                y_plan_.transform(line.data(), scratch, true);
                for (std::size_t y = 0; y < active_ny; ++y) {
                    reduced_inout[reduced_index(x, y, z)] = line[y];
                }
            }
        }
    }

    // Stage 3: 1-D C2R inverse along X for active (z, y) rows only.
    std::atomic<bool> numerical_error{false};
    constexpr double kImagBudgetFactor = 4096.0 * std::numeric_limits<double>::epsilon();

#ifdef _OPENMP
#pragma omp parallel
#endif
    {
        std::vector<Complex> half(half_x_);
        std::vector<Complex> scratch(x_half_plan_.scratch_size());
#ifdef _OPENMP
#pragma omp for collapse(2) schedule(static)
#endif
        for (std::size_t z = 0; z < active_nz; ++z) {
            for (std::size_t y = 0; y < active_ny; ++y) {
                const Complex *row = reduced_inout + reduced_index(0, y, z);
                const Complex dc = row[0] * normalization;
                const Complex nyq = row[half_x_] * normalization;
                const double dc_budget =
                    kImagBudgetFactor * std::max(1.0, std::abs(dc.real()));
                const double nyq_budget =
                    kImagBudgetFactor * std::max(1.0, std::abs(nyq.real()));
                if (!std::isfinite(dc.real()) || !std::isfinite(dc.imag()) ||
                    !std::isfinite(nyq.real()) || !std::isfinite(nyq.imag()) ||
                    std::abs(dc.imag()) > dc_budget ||
                    std::abs(nyq.imag()) > nyq_budget) {
                    numerical_error.store(true, std::memory_order_relaxed);
                    continue;
                }
                half[0] = Complex(row[0].real() + row[half_x_].real(),
                                  row[0].real() - row[half_x_].real());
                for (std::size_t k = 1U; k < half_x_; ++k) {
                    const Complex a = row[k];
                    const Complex b = std::conj(row[half_x_ - k]);
                    const Complex even2 = a + b;
                    const Complex diff = a - b;
                    const Complex odd2 = std::conj(r2c_twiddles_[k]) * diff;
                    // 2 * Z[k] = even2 + i * odd2
                    half[k] = Complex(even2.real() - odd2.imag(),
                                      even2.imag() + odd2.real());
                }
                x_half_plan_.transform(half.data(), scratch, true);
                double *out = real_out + z * real_stride_z + y * real_stride_y;
                for (std::size_t x = 0; x < active_nx; ++x) {
                    const Complex &pair = half[x >> 1U];
                    const double val =
                        (((x & 1U) == 0U) ? pair.real() : pair.imag()) * normalization;
                    if (!std::isfinite(val)) {
                        numerical_error.store(true, std::memory_order_relaxed);
                    }
                    out[x] = val;
                }
            }
        }
    }

    if (numerical_error.load(std::memory_order_relaxed)) {
        throw std::runtime_error("inverse Oersted FFT is non-finite or non-real");
    }
}

} // namespace fullmag::fdm::cpu::oersted::v1::detail
