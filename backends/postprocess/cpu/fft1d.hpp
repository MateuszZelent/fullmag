#pragma once

#include <algorithm>
#include <cmath>
#include <complex>
#include <cstddef>
#include <memory>
#include <stdexcept>
#include <vector>

#if defined(FULLMAG_POSTPROCESS_HAS_MKL_DFTI) && FULLMAG_POSTPROCESS_HAS_MKL_DFTI
#include <mkl_dfti.h>
#endif

namespace fullmag::postprocess::cpu {

using Complex = std::complex<double>;
constexpr double kPi = 3.141592653589793238462643383279502884;

// Thread-safe arbitrary-length 1D complex FFT (oneMKL DFTI when compiled with MKL,
// otherwise Stockham radix-2/3/4/5 + Bluestein chirp-Z with caller-owned scratch).
class Fft1dPlan {
  public:
    explicit Fft1dPlan(std::size_t n) : n_(n) {
        if (n == 0) {
            throw std::invalid_argument("FFT length must be > 0");
        }
        if (n == 1) {
            scratch_size_ = 1;
            use_stockham_ = true;
            return;
        }
#if defined(FULLMAG_POSTPROCESS_HAS_MKL_DFTI) && FULLMAG_POSTPROCESS_HAS_MKL_DFTI
        if (init_mkl(n)) {
            use_mkl_ = true;
            scratch_size_ = n;
            return;
        }
#endif
        if (try_build_stockham(n)) {
            use_stockham_ = true;
            scratch_size_ = n;
        } else {
            build_bluestein(n);
        }
    }

    ~Fft1dPlan() {
#if defined(FULLMAG_POSTPROCESS_HAS_MKL_DFTI) && FULLMAG_POSTPROCESS_HAS_MKL_DFTI
        if (mkl_desc_ != nullptr) {
            DftiFreeDescriptor(&mkl_desc_);
        }
#endif
    }

    Fft1dPlan(const Fft1dPlan &) = delete;
    Fft1dPlan &operator=(const Fft1dPlan &) = delete;

    std::size_t size() const noexcept { return n_; }
    std::size_t scratch_size() const noexcept { return scratch_size_; }
    bool uses_mkl() const noexcept { return use_mkl_; }

    // Unnormalized forward (exp(-2pi i k n / N)) or inverse (exp(+2pi i k n / N)) FFT.
    void transform(Complex *data, std::vector<Complex> &scratch, bool inverse) const {
        if (n_ <= 1) return;
#if defined(FULLMAG_POSTPROCESS_HAS_MKL_DFTI) && FULLMAG_POSTPROCESS_HAS_MKL_DFTI
        if (use_mkl_) {
            MKL_LONG st = inverse
                ? DftiComputeBackward(mkl_desc_, reinterpret_cast<MKL_Complex16 *>(data))
                : DftiComputeForward(mkl_desc_, reinterpret_cast<MKL_Complex16 *>(data));
            if (st != 0) {
                throw std::runtime_error("oneMKL DFTI transform failed");
            }
            return;
        }
#endif
        if (scratch.size() < scratch_size_) {
            scratch.resize(scratch_size_);
        }
        if (inverse) {
            for (std::size_t i = 0; i < n_; ++i) {
                data[i] = std::conj(data[i]);
            }
        }
        if (use_stockham_) {
            stockham_forward(data, scratch.data());
        } else {
            bluestein_forward(data, scratch.data());
        }
        if (inverse) {
            for (std::size_t i = 0; i < n_; ++i) {
                data[i] = std::conj(data[i]);
            }
        }
    }

  private:
    struct Stage {
        std::size_t radix = 0;
        std::size_t low = 0;
        std::size_t high = 0;
        std::vector<Complex> twiddles;
    };

#if defined(FULLMAG_POSTPROCESS_HAS_MKL_DFTI) && FULLMAG_POSTPROCESS_HAS_MKL_DFTI
    bool init_mkl(std::size_t n) {
        MKL_LONG st = DftiCreateDescriptor(&mkl_desc_, DFTI_DOUBLE, DFTI_COMPLEX, 1, static_cast<MKL_LONG>(n));
        if (st != 0) {
            mkl_desc_ = nullptr;
            return false;
        }
        DftiSetValue(mkl_desc_, DFTI_NUMBER_OF_USER_THREADS, 1);
        DftiSetValue(mkl_desc_, DFTI_THREAD_LIMIT, 1);
        DftiSetValue(mkl_desc_, DFTI_PLACEMENT, DFTI_INPLACE);
        DftiSetValue(mkl_desc_, DFTI_FORWARD_SCALE, 1.0);
        DftiSetValue(mkl_desc_, DFTI_BACKWARD_SCALE, 1.0);
        if (DftiCommitDescriptor(mkl_desc_) != 0) {
            DftiFreeDescriptor(&mkl_desc_);
            mkl_desc_ = nullptr;
            return false;
        }
        return true;
    }
    DFTI_DESCRIPTOR_HANDLE mkl_desc_ = nullptr;
#endif

    bool try_build_stockham(std::size_t n) {
        std::vector<std::size_t> radices;
        std::size_t rem = n;
        for (std::size_t r : {4u, 2u, 3u, 5u}) {
            while (rem % r == 0) {
                radices.push_back(r);
                rem /= r;
            }
        }
        if (rem != 1) return false;
        stages_.clear();
        std::size_t low = 1;
        for (std::size_t r : radices) {
            std::size_t high = n / (r * low);
            Stage st;
            st.radix = r;
            st.low = low;
            st.high = high;
            st.twiddles.resize(low * (r - 1));
            for (std::size_t l = 0; l < low; ++l) {
                for (std::size_t t = 1; t < r; ++t) {
                    double angle = -2.0 * kPi * static_cast<double>(l * t) / static_cast<double>(r * low);
                    st.twiddles[l * (r - 1) + (t - 1)] = Complex(std::cos(angle), std::sin(angle));
                }
            }
            stages_.push_back(std::move(st));
            low *= r;
        }
        return true;
    }

    static std::size_t mul_mod_u64(std::size_t a, std::size_t b, std::size_t mod) {
        std::size_t res = 0;
        a %= mod;
        b %= mod;
        while (b > 0) {
            if (b & 1u) {
                res = (res >= mod - a) ? (res - (mod - a)) : (res + a);
            }
            a = (a >= mod - a) ? (a - (mod - a)) : (a + a);
            b >>= 1u;
        }
        return res;
    }

    void build_bluestein(std::size_t n) {
        std::size_t m = 1;
        while (m < 2 * n - 1) m <<= 1;
        conv_size_ = m;
        conv_plan_ = std::make_unique<Fft1dPlan>(m);
        chirp_.resize(n);
        for (std::size_t k = 0; k < n; ++k) {
            // Avoid overflow in k*k via portable modular multiplication mod 2*n
            std::size_t kk = mul_mod_u64(k, k, 2 * n);
            double angle = -kPi * static_cast<double>(kk) / static_cast<double>(n);
            chirp_[k] = Complex(std::cos(angle), std::sin(angle));
        }
        conv_kernel_.assign(m, Complex(0.0, 0.0));
        conv_kernel_[0] = std::conj(chirp_[0]);
        for (std::size_t k = 1; k < n; ++k) {
            Complex v = std::conj(chirp_[k]);
            conv_kernel_[k] = v;
            conv_kernel_[m - k] = v;
        }
        std::vector<Complex> tmp(conv_plan_->scratch_size());
        conv_plan_->transform(conv_kernel_.data(), tmp, false);
        scratch_size_ = 2 * m;
    }

    void stockham_forward(Complex *data, Complex *scratch) const {
        Complex *src = data;
        Complex *dst = scratch;
        for (const Stage &st : stages_) {
            const std::size_t r = st.radix;
            const std::size_t L = st.low;
            const std::size_t H = st.high;
            const Complex *tw = st.twiddles.data();
            if (r == 2) {
                for (std::size_t h = 0; h < H; ++h) {
                    const std::size_t in0 = h * L;
                    const std::size_t in1 = (h + H) * L;
                    const std::size_t out_base = h * 2 * L;
                    for (std::size_t l = 0; l < L; ++l) {
                        Complex a = src[in0 + l];
                        Complex b = src[in1 + l] * tw[l];
                        dst[out_base + l] = a + b;
                        dst[out_base + L + l] = a - b;
                    }
                }
            } else if (r == 4) {
                for (std::size_t h = 0; h < H; ++h) {
                    const std::size_t in0 = h * L;
                    const std::size_t in1 = (h + H) * L;
                    const std::size_t in2 = (h + 2 * H) * L;
                    const std::size_t in3 = (h + 3 * H) * L;
                    const std::size_t out_base = h * 4 * L;
                    for (std::size_t l = 0; l < L; ++l) {
                        Complex x0 = src[in0 + l];
                        Complex x1 = src[in1 + l] * tw[l * 3 + 0];
                        Complex x2 = src[in2 + l] * tw[l * 3 + 1];
                        Complex x3 = src[in3 + l] * tw[l * 3 + 2];
                        Complex t0 = x0 + x2;
                        Complex t1 = x0 - x2;
                        Complex t2 = x1 + x3;
                        Complex t3 = x1 - x3;
                        Complex minus_i_t3(t3.imag(), -t3.real());
                        dst[out_base + 0 * L + l] = t0 + t2;
                        dst[out_base + 1 * L + l] = t1 + minus_i_t3;
                        dst[out_base + 2 * L + l] = t0 - t2;
                        dst[out_base + 3 * L + l] = t1 - minus_i_t3;
                    }
                }
            } else if (r == 3) {
                constexpr double c1 = -0.5;
                constexpr double s1 = -0.86602540378443864676372317075294;
                for (std::size_t h = 0; h < H; ++h) {
                    const std::size_t in0 = h * L;
                    const std::size_t in1 = (h + H) * L;
                    const std::size_t in2 = (h + 2 * H) * L;
                    const std::size_t out_base = h * 3 * L;
                    for (std::size_t l = 0; l < L; ++l) {
                        Complex x0 = src[in0 + l];
                        Complex x1 = src[in1 + l] * tw[l * 2 + 0];
                        Complex x2 = src[in2 + l] * tw[l * 2 + 1];
                        Complex t1 = x1 + x2;
                        Complex t2 = x1 - x2;
                        Complex m1 = x0 + Complex(c1 * t1.real(), c1 * t1.imag());
                        Complex m2(-s1 * t2.imag(), s1 * t2.real());
                        dst[out_base + 0 * L + l] = x0 + t1;
                        dst[out_base + 1 * L + l] = m1 + m2;
                        dst[out_base + 2 * L + l] = m1 - m2;
                    }
                }
            } else { // r == 5
                constexpr double c1 = 0.30901699437494742410229341718282;   // cos(2pi/5)
                constexpr double s1 = -0.95105651629515357211643933337938;  // -sin(2pi/5)
                constexpr double c2 = -0.80901699437494742410229341718282;  // cos(4pi/5)
                constexpr double s2 = -0.58778525229247312916870595463907;  // -sin(4pi/5)
                for (std::size_t h = 0; h < H; ++h) {
                    const std::size_t in0 = h * L;
                    const std::size_t in1 = (h + H) * L;
                    const std::size_t in2 = (h + 2 * H) * L;
                    const std::size_t in3 = (h + 3 * H) * L;
                    const std::size_t in4 = (h + 4 * H) * L;
                    const std::size_t out_base = h * 5 * L;
                    for (std::size_t l = 0; l < L; ++l) {
                        Complex x0 = src[in0 + l];
                        Complex x1 = src[in1 + l] * tw[l * 4 + 0];
                        Complex x2 = src[in2 + l] * tw[l * 4 + 1];
                        Complex x3 = src[in3 + l] * tw[l * 4 + 2];
                        Complex x4 = src[in4 + l] * tw[l * 4 + 3];
                        Complex a1 = x1 + x4;
                        Complex a2 = x2 + x3;
                        Complex b1 = x1 - x4;
                        Complex b2 = x2 - x3;
                        Complex m1 = x0 + c1 * a1 + c2 * a2;
                        Complex m2 = x0 + c2 * a1 + c1 * a2;
                        Complex n1 = Complex(-(s1 * b1.imag() + s2 * b2.imag()), s1 * b1.real() + s2 * b2.real());
                        Complex n2 = Complex(-(s2 * b1.imag() - s1 * b2.imag()), s2 * b1.real() - s1 * b2.real());
                        dst[out_base + 0 * L + l] = x0 + a1 + a2;
                        dst[out_base + 1 * L + l] = m1 + n1;
                        dst[out_base + 2 * L + l] = m2 + n2;
                        dst[out_base + 3 * L + l] = m2 - n2;
                        dst[out_base + 4 * L + l] = m1 - n1;
                    }
                }
            }
            std::swap(src, dst);
        }
        if (src != data) {
            std::copy(src, src + n_, data);
        }
    }

    void bluestein_forward(Complex *data, Complex *scratch) const {
        const std::size_t m = conv_size_;
        Complex *a = scratch;
        Complex *sub_scratch = scratch + m;
        for (std::size_t k = 0; k < n_; ++k) {
            a[k] = data[k] * chirp_[k];
        }
        for (std::size_t k = n_; k < m; ++k) {
            a[k] = Complex(0.0, 0.0);
        }
        std::vector<Complex> tmp(sub_scratch, sub_scratch + m);
        conv_plan_->transform(a, tmp, false);
        for (std::size_t k = 0; k < m; ++k) {
            a[k] *= conv_kernel_[k];
        }
        conv_plan_->transform(a, tmp, true);
        const double inv_m = 1.0 / static_cast<double>(m);
        for (std::size_t k = 0; k < n_; ++k) {
            data[k] = a[k] * (inv_m * chirp_[k]);
        }
    }

    std::size_t n_ = 0;
    std::size_t scratch_size_ = 0;
    bool use_mkl_ = false;
    bool use_stockham_ = false;
    std::vector<Stage> stages_;
    std::size_t conv_size_ = 0;
    std::unique_ptr<Fft1dPlan> conv_plan_;
    std::vector<Complex> chirp_;
    std::vector<Complex> conv_kernel_;
};

} // namespace fullmag::postprocess::cpu
