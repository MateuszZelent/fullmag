# Fullmag desktop

<!-- edition -->

Extract the entire archive and keep the folders together. The window uses the
local API, web files, Python interpreter and solver in this directory.

- **Windows x64** — Open `bin\fullmag-ui.exe`. Microsoft Edge WebView2 Runtime
  is required.
- **Linux x86_64** — Run `./bin/fullmag-ui` from the extracted directory.
  On Ubuntu 22.04, install the GTK 3 and WebKitGTK 4.1 runtime packages
  (`libgtk-3-0` and `libwebkit2gtk-4.1-0`) if they are missing. Gmsh also
  needs `libglu1-mesa` on this system.

Both editions include the **FDM CPU reference solver** in double precision and
a private Python interpreter for local studies. The CUDA edition adds FDM GPU
and experimental native FEM CPU and GPU solvers. It includes Gmsh, the
Python meshing dependencies and CUDA runtime libraries. GPU execution requires
a compatible NVIDIA driver and a GPU with compute capability 8.0 or later.
Run `bin/fullmag runtime doctor` to check the engines on this computer.
On Windows use `bin\fullmag.exe runtime doctor`.

The desktop FEM build uses serial MFEM and hypre, with cuDSS for supported
GPU solves. **FEM GPU models with a demagnetizing field require a separate
build with MPI and GPU-enabled hypre.** Fullmag rejects these requests in
this edition. FDM GPU uses its own FFT solver for the demagnetizing field.
MPI, parallel hypre, libCEED, oneMKL and SLEPc are unavailable.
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

## Try the CUDA edition

Copy the whole `examples` directory to a writable location. Open
`fdm_gpu_field_visualization_10_steps.py` in the desktop app and choose
**Compute** to run a short GPU simulation.

For FEM, keep `assets` beside `fem_zhang_li_skew_tetra_runtime.py`. The
example uses a small tetrahedral mesh and runs ten steps without a demag
field. Choose CPU or GPU explicitly. For a command-line run, use
`--headless --backend fem --device gpu` with the path to the script.
Use a fresh copy or a separate output directory for each run.
