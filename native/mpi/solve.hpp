#pragma once

#include <mpi.h>
#include <array>
#include <cstdint>
#include <string>
#include <vector>

namespace fullmag::mpi::solve {
struct Input {
    std::array<int, 3> cells;
    std::array<double, 3> spacing;
    int steps;
    double dt, ms, exchange, alpha, gamma0;
    std::array<double, 3> m0, field;
    bool demag;
    // v1 is the uniform Cartesian box. v2 loads spatial data from model.bin.
    bool spatial = false, adaptive = false;
    double atol = 0, rtol = 0, dt_min = 0, dt_max = 0;
    double safety = 0, growth_limit = 0, shrink_limit = 0;
    std::uint64_t vertices = 0, tets = 0;
};

struct Sample {
    double time, exchange, zeeman, demag, max_torque, max_unit_error;
    std::array<double, 3> mean;
};

struct Point {
    std::uint64_t id;
    std::array<double, 3> m;
};

struct Output {
    std::vector<Sample> samples;
    std::vector<Point> points;
    double seconds;
};

bool solve_fem(MPI_Comm comm, const Input& input, Output& out, std::string& error);
bool solve_fdm(MPI_Comm comm, const Input& input, Output& out, std::string& error);
}  // namespace fullmag::mpi::solve
