#include "cpu/mfem/distributed/mesh.hpp"
#include "fullmag_mpi_consensus.hpp"

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <cstring>
#include <exception>

namespace fullmag::fem::distributed {
namespace {
// All ranks must supply identical replicated input before entering ParMesh's
// collective constructor. Hash exact IEEE bytes, topology and attributes.
struct Fingerprint {
    std::uint64_t value = 14695981039346656037ull;
    template<class T> void add(const T &v) {
        const auto *p = reinterpret_cast<const unsigned char *>(&v);
        for (std::size_t i = 0; i < sizeof(T); ++i) {
            value ^= p[i]; value *= 1099511628211ull;
        }
    }
};

std::uint64_t input_fingerprint(const mfem::Mesh &mesh, const std::vector<int> &part,
                    const std::vector<double> &a, const std::vector<double> &ms) {
    Fingerprint h;
    h.add(mesh.GetNV()); h.add(mesh.GetNE()); h.add(mesh.GetNBE());
    for (int v = 0; v < mesh.GetNV(); ++v)
        for (int d = 0; d < 3; ++d) h.add(mesh.GetVertex(v)[d]);
    mfem::Array<int> vertices;
    for (int e = 0; e < mesh.GetNE(); ++e) {
        mesh.GetElementVertices(e, vertices);
        h.add(mesh.GetAttribute(e));
        for (int j = 0; j < vertices.Size(); ++j) h.add(vertices[j]);
        h.add(part[e]); h.add(a[e]); h.add(ms[e]);
    }
    for (int b = 0; b < mesh.GetNBE(); ++b) {
        mesh.GetBdrElementVertices(b, vertices);
        h.add(mesh.GetBdrAttribute(b)); h.add(vertices.Size());
        for (int j = 0; j < vertices.Size(); ++j) h.add(vertices[j]);
    }
    return h.value;
}

bool valid_tetrahedron(const mfem::Mesh &mesh, int element) {
    mfem::Array<int> vertices;
    mesh.GetElementVertices(element, vertices);
    if (vertices.Size() != 4) return false;
    for (int j = 0; j < 4; ++j) {
        if (vertices[j] < 0 || vertices[j] >= mesh.GetNV()) return false;
        for (int k = 0; k < j; ++k) if (vertices[j] == vertices[k]) return false;
    }
    const auto *p = mesh.GetVertex(vertices[0]);
    double d[3][3];
    for (int j = 0; j < 3; ++j)
        for (int k = 0; k < 3; ++k)
            d[j][k] = mesh.GetVertex(vertices[j+1])[k] - p[k];
    const double det =
        d[0][0] * (d[1][1]*d[2][2] - d[1][2]*d[2][1]) -
        d[0][1] * (d[1][0]*d[2][2] - d[1][2]*d[2][0]) +
        d[0][2] * (d[1][0]*d[2][1] - d[1][1]*d[2][0]);
    return std::isfinite(det) && det != 0.0;
}

bool matching_input(MPI_Comm comm, std::uint64_t value) {
    std::uint64_t lo = 0, hi = 0;
    const int r1 = MPI_Allreduce(&value, &lo, 1, MPI_UINT64_T, MPI_MIN, comm);
    const int r2 = MPI_Allreduce(&value, &hi, 1, MPI_UINT64_T, MPI_MAX, comm);
    return r1 == MPI_SUCCESS && r2 == MPI_SUCCESS && lo == hi;
}
} // namespace

bool build_parallel_spaces(MPI_Comm comm, const mfem::Mesh &source,
    const std::vector<int> &partition, const std::vector<double> &stiffness,
    const std::vector<double> &saturation, ParallelSpaces &out, std::string &error) {
    if (comm == MPI_COMM_NULL) { error = "null MPI communicator"; return false; }
    int size = 0;
    const bool comm_ok = MPI_Comm_size(comm, &size) == MPI_SUCCESS && size > 0;
    bool ok = comm_ok && !out.ready() && source.Dimension() == 3 &&
        source.SpaceDimension() == 3 && source.GetNodes() == nullptr &&
        source.GetNE() >= size && partition.size() == static_cast<std::size_t>(source.GetNE()) &&
        stiffness.size() == partition.size() && saturation.size() == partition.size();
    std::uint64_t fingerprint = 0;
    // Local validation and allocations finish before any collective constructor.
    try {
        std::vector<int> counts(comm_ok ? static_cast<std::size_t>(size) : 0u, 0);
        if (ok) {
            for (int v = 0; v < source.GetNV(); ++v)
                for (int d = 0; d < 3; ++d)
                    ok = ok && std::isfinite(source.GetVertex(v)[d]);
            for (int e = 0; ok && e < source.GetNE(); ++e) {
                const auto i = static_cast<std::size_t>(e);
                if (source.GetElementBaseGeometry(e) != mfem::Geometry::TETRAHEDRON ||
                    !valid_tetrahedron(source, e) ||
                    partition[i] < 0 || partition[i] >= size ||
                    !std::isfinite(stiffness[i]) || stiffness[i] < 0 ||
                    !std::isfinite(saturation[i]) || saturation[i] < 0 ||
                    (saturation[i] == 0 && stiffness[i] != 0)) { ok = false; break; }
                ++counts[static_cast<std::size_t>(partition[i])];
            }
            ok = ok && std::all_of(counts.begin(), counts.end(), [](int n) { return n > 0; });
            if (ok) fingerprint = input_fingerprint(source, partition, stiffness, saturation);
        }
    } catch (const std::exception &) { ok = false; }
    if (!fullmag::mpi::all_ok(comm, ok)) {
        error = "invalid Tet4/P1 geometry, material or partition on at least one rank"; return false;
    }
    if (!fullmag::mpi::all_ok(comm, matching_input(comm, fingerprint))) {
        error = "replicated mesh, material or partition differs between ranks"; return false;
    }

    // Temporary positive attributes carry the original element ordinal through
    // MFEM partitioning. Restore the physical attributes on the resulting mesh.
    std::unique_ptr<mfem::Mesh> tagged;
    std::vector<int> parts;
    try {
        tagged = std::make_unique<mfem::Mesh>(source);
        for (int e = 0; e < tagged->GetNE(); ++e) tagged->SetAttribute(e, e + 1);
        tagged->SetAttributes();
        parts = partition;
    } catch (const std::exception &) { ok = false; }
    if (!fullmag::mpi::all_ok(comm, ok)) {
        error = "cannot prepare replicated mesh import on at least one rank"; return false;
    }
    auto mesh = std::make_unique<mfem::ParMesh>(comm, *tagged, parts.data());
    std::vector<int> ids;
    std::vector<double> local_a, local_ms;
    ok = true;
    try {
    for (int e = 0; e < mesh->GetNE(); ++e) {
        const int id = mesh->GetAttribute(e) - 1;
        if (id < 0 || id >= source.GetNE()) { ok = false; break; }
        ids.push_back(id);
        local_a.push_back(stiffness[static_cast<std::size_t>(id)]);
        local_ms.push_back(saturation[static_cast<std::size_t>(id)]);
        mesh->SetAttribute(e, source.GetAttribute(id));
    }
    } catch (const std::exception &) { ok = false; }
    if (!fullmag::mpi::all_ok(comm, ok)) {
        error = "MFEM partition lost original element identity"; return false;
    }
    mesh->SetAttributes();
    auto fec = std::make_unique<mfem::H1_FECollection>(1, 3);
    auto magnetic = std::make_unique<mfem::ParFiniteElementSpace>(mesh.get(), fec.get());
    auto potential = std::make_unique<mfem::ParFiniteElementSpace>(mesh.get(), fec.get());
    out.comm_ = comm;
    out.mesh_ = std::move(mesh);
    out.fec_ = std::move(fec);
    out.magnetic_space_ = std::move(magnetic);
    out.potential_space_ = std::move(potential);
    out.mesh_sequence_ = out.mesh_->GetSequence();
    out.nodes_sequence_ = out.mesh_->GetNodesSequence();
    out.magnetic_sequence_ = out.magnetic_space_->GetSequence();
    out.potential_sequence_ = out.potential_space_->GetSequence();
    out.element_ids_ = std::move(ids);
    out.stiffness_ = std::move(local_a);
    out.saturation_ = std::move(local_ms);
    error.clear();
    return true;
}
} // namespace fullmag::fem::distributed
