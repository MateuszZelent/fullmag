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
