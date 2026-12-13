#include "gpu/cuda/frequency_domain/nonlinear/floquet_hill_internal.cuh"
#include "gpu/cuda/frequency_domain/nonlinear/workspace.cuh"

#include <cuda_runtime.h>

namespace fullmag::fem::nonlinear::gpu {
namespace {

struct Vec3 { double x, y, z; };
struct ComplexVec3 { Complex64 x, y, z; };

__device__ inline Vec3 load_vec(const double *data, std::size_t index)
{ return {data[3u * index], data[3u * index + 1u], data[3u * index + 2u]}; }
__device__ inline Vec3 cross(Vec3 a, Vec3 b)
{ return {a.y*b.z-a.z*b.y, a.z*b.x-a.x*b.z, a.x*b.y-a.y*b.x}; }
__device__ inline Complex64 add(Complex64 a, Complex64 b)
{ return {a.real+b.real, a.imag+b.imag}; }
__device__ inline Complex64 sub(Complex64 a, Complex64 b)
{ return {a.real-b.real, a.imag-b.imag}; }
__device__ inline Complex64 scale(double a, Complex64 b)
{ return {a*b.real, a*b.imag}; }
__device__ inline ComplexVec3 add(ComplexVec3 a, ComplexVec3 b)
{ return {add(a.x,b.x), add(a.y,b.y), add(a.z,b.z)}; }
__device__ inline ComplexVec3 scale(double a, ComplexVec3 b)
{ return {scale(a,b.x), scale(a,b.y), scale(a,b.z)}; }
__device__ inline ComplexVec3 cross(ComplexVec3 a, Vec3 b)
{
    return {sub(scale(b.z,a.y),scale(b.y,a.z)),
            sub(scale(b.x,a.z),scale(b.z,a.x)),
            sub(scale(b.y,a.x),scale(b.x,a.y))};
}
__device__ inline ComplexVec3 cross(Vec3 a, ComplexVec3 b)
{
    return {sub(scale(a.y,b.z),scale(a.z,b.y)),
            sub(scale(a.z,b.x),scale(a.x,b.z)),
            sub(scale(a.x,b.y),scale(a.y,b.x))};
}
__device__ inline Complex64 dot(Vec3 a, ComplexVec3 b)
{ return add(add(scale(a.x,b.x),scale(a.y,b.y)),scale(a.z,b.z)); }

__global__ void periodic_cell_tangent_directions_kernel(
    unsigned long long *counter, const double *e1_data, const double *e2_data,
    std::size_t phases, std::size_t spins, std::size_t first_direction,
    std::size_t directions, Complex64 *dm)
{
    mark_kernel(counter);
    const std::size_t index = static_cast<std::size_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    const std::size_t count = phases * directions * spins * 3u;
    if (index >= count) return;
    const std::size_t component = index % 3u;
    const std::size_t spin = (index / 3u) % spins;
    const std::size_t direction = (index / (3u * spins)) % directions;
    const std::size_t phase = index / (3u * spins * directions);
    const std::size_t global_direction = first_direction + direction;
    if (spin != global_direction / 2u) {
        dm[index] = {0.0, 0.0};
        return;
    }
    const std::size_t frame_index = phase * spins + spin;
    const double *basis = ((global_direction & 1u) == 0u ? e1_data : e2_data) +
        3u * frame_index;
    dm[index] = {basis[component], 0.0};
}

__global__ void assemble_periodic_cell_generator_chunk_kernel(
    unsigned long long *counter, const double *magnetization, const double *field,
    const Complex64 *delta_m, const Complex64 *delta_h,
    const double *e1_data, const double *e2_data, const double *alpha,
    std::size_t phases, std::size_t spins, std::size_t dof,
    std::size_t first_direction, std::size_t directions, double gamma,
    Complex64 *generators)
{
    mark_kernel(counter);
    const std::size_t index = static_cast<std::size_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    const std::size_t count = phases * dof * directions;
    if (index >= count) return;
    const std::size_t local_direction = index % directions;
    const std::size_t row = (index / directions) % dof;
    const std::size_t phase = index / (directions * dof);
    const std::size_t global_direction = first_direction + local_direction;
    const std::size_t spin = row / 2u;
    const std::size_t sample = phase * spins + spin;
    const std::size_t jvp_sample = (phase * directions + local_direction) * spins + spin;
    const Vec3 m = load_vec(magnetization, sample);
    const Vec3 h = load_vec(field, sample);
    const ComplexVec3 dm{delta_m[3u*jvp_sample], delta_m[3u*jvp_sample+1u],
                         delta_m[3u*jvp_sample+2u]};
    const ComplexVec3 dh{delta_h[3u*jvp_sample], delta_h[3u*jvp_sample+1u],
                         delta_h[3u*jvp_sample+2u]};
    const Vec3 mxh = cross(m,h);
    const ComplexVec3 delta_precession = add(cross(dm,h),cross(m,dh));
    const ComplexVec3 delta_damping = add(cross(dm,mxh),cross(m,delta_precession));
    const double a = alpha[spin];
    const ComplexVec3 delta_f = scale(-gamma/(1.0+a*a),
        add(delta_precession,scale(a,delta_damping)));
    const Vec3 basis = (row & 1u) ? load_vec(e2_data,sample) : load_vec(e1_data,sample);
    generators[(phase*dof+row)*dof+global_direction] = dot(basis,delta_f);
}

__global__ void apply_periodic_cell_tangent_connection_kernel(
    unsigned long long *counter, const double *connection,
    std::size_t phases, std::size_t spins, std::size_t dof,
    Complex64 *generators)
{
    mark_kernel(counter);
    const std::size_t index = static_cast<std::size_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (index >= phases*spins) return;
    const std::size_t phase=index/spins, spin=index%spins, first=2u*spin;
    Complex64 *matrix=generators+phase*dof*dof;
    const double value=connection[index];
    matrix[first*dof+first+1u].real-=value;
    matrix[(first+1u)*dof+first].real+=value;
}

__global__ void build_periodic_cell_hill_matrix_kernel(
    unsigned long long *counter, const Complex64 *generators,
    const double *phase_rad, std::size_t phases, std::size_t dof,
    std::size_t harmonics, double omega, Complex64 *matrix)
{
    mark_kernel(counter);
    const std::size_t dimension=dof*(2u*harmonics+1u);
    const std::size_t index=static_cast<std::size_t>(blockIdx.x)*blockDim.x+threadIdx.x;
    if(index>=dimension*dimension)return;
    const std::size_t row=index%dimension,column=index/dimension;
    const long long rh=static_cast<long long>(row/dof)-static_cast<long long>(harmonics);
    const long long ch=static_cast<long long>(column/dof)-static_cast<long long>(harmonics);
    const long long kh=rh-ch;
    const std::size_t gi=(row%dof)*dof+(column%dof);
    const Complex64 anchor=generators[gi];
    double real=0.0,imag=0.0;
    for(std::size_t p=1;p<phases;++p){
        const Complex64 g=sub(generators[p*dof*dof+gi],anchor);
        const double angle=static_cast<double>(kh)*phase_rad[p];
        const double c=cos(angle),s=sin(angle);
        real=fma(g.real,c,fma(g.imag,s,real));
        imag=fma(g.imag,c,fma(-g.real,s,imag));
    }
    real/=static_cast<double>(phases); imag/=static_cast<double>(phases);
    if(kh==0){real+=anchor.real;imag+=anchor.imag;}
    if(row==column)imag-=static_cast<double>(rh)*omega;
    matrix[index]={real,imag};
}

} // namespace

void launch_periodic_cell_tangent_directions(Workspace &ws,const double *e1,const double *e2,
    std::size_t phases,std::size_t spins,std::size_t first,std::size_t directions,Complex64 *dm)
{
    const std::size_t n=phases*directions*spins*3u;
    periodic_cell_tangent_directions_kernel<<<static_cast<unsigned>((n+255u)/256u),256u,0u,ws.stream()>>>(
        ws.counter(),e1,e2,phases,spins,first,directions,dm);
    ws.launched("periodic_cell_tangent_directions_kernel");
}
void launch_periodic_cell_generator_chunk(Workspace &ws,const double *m,const double *h,
    const Complex64 *dm,const Complex64 *dh,const double *e1,const double *e2,const double *alpha,
    std::size_t phases,std::size_t spins,std::size_t dof,std::size_t first,std::size_t directions,
    double gamma,Complex64 *generators)
{
    const std::size_t n=phases*dof*directions;
    assemble_periodic_cell_generator_chunk_kernel<<<static_cast<unsigned>((n+255u)/256u),256u,0u,ws.stream()>>>(
        ws.counter(),m,h,dm,dh,e1,e2,alpha,phases,spins,dof,first,directions,gamma,generators);
    ws.launched("assemble_periodic_cell_generator_chunk_kernel");
}
void launch_periodic_cell_tangent_connection(Workspace &ws,const double *connection,
    std::size_t phases,std::size_t spins,std::size_t dof,Complex64 *generators)
{
    const std::size_t n=phases*spins;
    apply_periodic_cell_tangent_connection_kernel<<<static_cast<unsigned>((n+255u)/256u),256u,0u,ws.stream()>>>(
        ws.counter(),connection,phases,spins,dof,generators);
    ws.launched("GPU periodic-cell covariant tangent generator");
}
void launch_periodic_cell_hill_matrix(Workspace &ws,const Complex64 *generators,
    const double *phase_rad,std::size_t phases,std::size_t dof,std::size_t harmonics,
    double omega,Complex64 *matrix)
{
    const std::size_t dimension=dof*(2u*harmonics+1u),n=dimension*dimension;
    build_periodic_cell_hill_matrix_kernel<<<static_cast<unsigned>((n+255u)/256u),256u,0u,ws.stream()>>>(
        ws.counter(),generators,phase_rad,phases,dof,harmonics,omega,matrix);
    ws.launched("build_periodic_cell_hill_matrix_kernel");
}

} // namespace fullmag::fem::nonlinear::gpu
