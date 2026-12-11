#include "fullmag_fem.h"

#include <array>
#include <cstring>
#include <iostream>

int main()
{
    std::array<char, 4096> output{};
    const int status = fullmag_fem_magnon_polaron_probe_v1(
        "dispersive_nep_synthetic", output.data(), output.size());
    if (status != FULLMAG_FEM_OK) {
        std::cerr << output.data() << '\n';
        if (std::strstr(output.data(), "requires oneMKL PARDISO") != nullptr) return 77;
        return 1;
    }
    if (std::strstr(output.data(), "\"ok\":true") == nullptr ||
        std::strstr(output.data(), "\"max_schur_backward_error\":") == nullptr) {
        std::cerr << "unexpected dispersive NEP probe output: " << output.data() << '\n';
        return 1;
    }
    std::cout << output.data() << '\n';

    output.fill('\0');
    const int bloch_status = fullmag_fem_magnon_polaron_probe_v1(
        "dispersive_nep_bloch_synthetic", output.data(), output.size());
    if (bloch_status != FULLMAG_FEM_OK) {
        std::cerr << output.data() << '\n';
        if (std::strstr(output.data(), "requires oneMKL PARDISO") != nullptr) return 77;
        return 1;
    }
    if (std::strstr(output.data(), "\"ok\":true") == nullptr ||
        std::strstr(output.data(), "\"bloch_k_rad_per_m\":[") == nullptr ||
        std::strstr(output.data(), "\"complex_coupling_imag\":") == nullptr ||
        std::strstr(output.data(), "\"retained_count\":2") == nullptr ||
        std::strstr(output.data(), "\"max_schur_backward_error\":") == nullptr) {
        std::cerr << "unexpected Bloch dispersive NEP probe output: " << output.data() << '\n';
        return 1;
    }
    std::cout << output.data() << '\n';

    output.fill('\0');
    const int quotient_status = fullmag_fem_magnon_polaron_probe_v1(
        "dispersive_nep_periodic_quotient", output.data(), output.size());
    if (quotient_status != FULLMAG_FEM_OK) {
        std::cerr << output.data() << '\n';
        return 1;
    }
    if (std::strstr(output.data(), "\"ok\":true") == nullptr ||
        std::strstr(output.data(), "\"rejected_unlisted_bbox_join\":true") == nullptr ||
        std::strstr(output.data(), "\"accepted_matching_parent_p1_quotients\":true") == nullptr) {
        std::cerr << "unexpected NEP periodic quotient probe output: " << output.data() << '\n';
        return 1;
    }
    std::cout << output.data() << '\n';
    return 0;
}
