#pragma once

#include <cmath>
#include <limits>

namespace fullmag::fem::relaxation {

// Knuth TwoSum in each register. Never form a gamma_N times the absolute
// high terms. Retain the low register until the final rounding and charge
// its discarded residuals to the arithmetic estimate. Requires binary64
// round-to-nearest without reassociation. The caller budgets term formation.
class CompensatedIncrement {
public:
    void add(double term)
    {
        const double r = add_and_recover(high_, term);
        const double lost = add_and_recover(low_, r);
        if (lost != 0.0) {
            discarded_ = std::nextafter(
                discarded_ + std::abs(lost), std::numeric_limits<double>::infinity());
        }
    }

    double value() const { return high_ + low_; }

    double roundoff() const
    {
        double rounded = high_;
        const double tail = std::abs(add_and_recover(rounded, low_));
        return tail == 0.0 ? discarded_ : std::nextafter(
            discarded_ + tail, std::numeric_limits<double>::infinity());
    }

private:
    static double add_and_recover(double &a, double b)
    {
        const double result = a + b;
        const double z = result - a;
        const double residue = (a - (result - z)) + (b - z);
        a = result;
        return residue;
    }

    double high_ = 0.0;
    double low_ = 0.0;
    double discarded_ = 0.0;
};

} // namespace fullmag::fem::relaxation
