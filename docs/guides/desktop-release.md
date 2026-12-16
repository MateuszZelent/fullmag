# Fullmag desktop

<!-- edition -->

Extract the entire archive and keep the folders together. The window uses the
local API, web files, Python interpreter and solver in this directory.

- **Windows x64** — Install Microsoft Edge WebView2 Runtime if needed.
  If the archive contains `prerequisites\MSMpiSetup.exe`, it also requires
  Microsoft MPI, even for CPU work. Run the included Microsoft installer
  first if MPI is missing. Then open `bin\fullmag-ui.exe`.
- **Linux x86_64** — Run `./bin/fullmag-ui` from the extracted directory.
  On Ubuntu 22.04, install the GTK 3 and WebKitGTK 4.1 runtime packages
  (`libgtk-3-0` and `libwebkit2gtk-4.1-0`) if they are missing. Gmsh also
  needs `libglu1-mesa` on this system.

All editions include the **FDM CPU reference solver** in double precision and
a private Python interpreter for local studies. The CUDA editions add FDM GPU
and experimental native FEM CPU and GPU solvers. They include Gmsh, the
Python meshing dependencies and CUDA runtime libraries. GPU execution requires
a compatible NVIDIA driver and a GPU with compute capability 8.0 or later.
Run `bin/fullmag runtime doctor` to check the engines on this computer.
On Windows use `bin\fullmag.exe runtime doctor`.

**FEM GPU models with a demagnetizing field require the MPI edition.**
It uses GPU-enabled hypre. Linux includes MPICH. On Windows, follow the
Microsoft MPI setup step above. The CUDA edition with serial MFEM rejects
these models on GPU. Both CUDA editions include cuDSS and use the FDM FFT
solver for the FDM demagnetizing field.

These packages omit libCEED, oneMKL and SLEPc.
The Windows build runs the native C++ loops without OpenMP. Features that use
a managed compute service require a separate service configuration.

## Check the installation

Copy `examples/fdm_cpu_relax_smoke.py` to an empty folder in your home directory.
You can inspect the file in a text editor. Only run scripts you trust.

From the extracted Fullmag directory, pass the path of the copy to the command
below. Replace the example path with your own.

Windows PowerShell

```powershell
.\bin\fullmag.exe "$HOME\FullmagTest\fdm_cpu_relax_smoke.py" --headless --backend fdm --device cpu
```

Linux

```sh
./bin/fullmag "$HOME/FullmagTest/fdm_cpu_relax_smoke.py" --headless --backend fdm --device cpu
```

The example runs four steps. The result is a directory named
`fdm_cpu_relax_smoke.zarr` beside your copy of the script.

## Try a CUDA edition

Copy the whole `examples` directory to a writable location. Open
`fdm_gpu_field_visualization_10_steps.py` in the desktop app and choose
**Compute** to run a short GPU simulation.

For FEM, keep `assets` beside `fem_zhang_li_skew_tetra_runtime.py`. The
example uses a small tetrahedral mesh and runs ten steps without a demag
field. Choose CPU or GPU explicitly. For a command-line run, use
`--headless --backend fem --device gpu` with the path to the script.
The MPI edition also includes `fem_relax_gpu_smoke.py`, which builds a mesh
and runs a short FEM relaxation with the demagnetizing field enabled.
Use a fresh copy or a separate output directory for each run.
