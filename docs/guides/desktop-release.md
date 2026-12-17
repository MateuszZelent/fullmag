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

## Using the desktop window

Fullmag opens maximized and keeps the system taskbar available. Use the three
buttons beside the tabs to minimize, restore or maximize, and close the window.
Drag the space between the tabs and buttons to move it. Double-click that space
to restore or maximize. Closing a running script window asks for confirmation.

The Home footer saves your **Telemetry** preference. This build collects no
usage data. Solver and GPU statistics remain available in either position.

## Check for updates

Select the version in the Home footer to see your installed edition. By default,
opening Home checks [GitHub Releases](https://github.com/MateuszZelent/fullmag/releases)
in the background. This sends a request to GitHub without your project, local
settings or solver results. Turn off **Check automatically** to use **Check now**
only. This setting is separate from Telemetry.

When a newer stable build matches your system and solver edition, select
**Download for Windows** or **Download for Linux**. Your browser downloads the
archive. Compare its SHA-256 with `SHA256SUMS` on the release page, then extract
it into a new directory. Finish running studies and close the old app before
opening the new one. Fullmag leaves the current installation in place.

## Run a study in the window

Copy the whole `examples` directory to a writable folder in your home directory.
Keep the `assets` folder next to the scripts. Open a script in a text editor
before running it. Only run scripts you trust.

1. Choose **Open script…** and select your copy of `fdm_cpu_relax_smoke.py`.
2. Choose **Run in new window**. Keep **As written in the script**, select
   **Build the model, then wait for COMPUTE** and **Next to the script**.
3. Choose **Review and run…**. Check the file path and confirm **Run**.
4. When the model is ready, choose **Compute**. The CPU example stops after
   four steps. Close the study window to finish the run.

For a fresh copy, results are in `fdm_cpu_relax_smoke.zarr` beside the script.
Let the solver finish before closing the window if you want to keep the
completed result.

## Check the installation from a terminal

From the extracted Fullmag directory, pass the path of a fresh copy to the
command below. Replace the example path with your own.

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

Use the same window steps with a fresh copy of the example for each run.
Leave **As written in the script** selected so the study controls the device.

| Script | What to expect |
| --- | --- |
| `fdm_gpu_field_visualization_10_steps.py` | Ten FDM steps on the GPU. |
| `fem_zhang_li_skew_tetra_runtime.py` | Ten FEM steps on the supplied mesh without a demagnetizing field. Set the `DEVICE` line in your copy to `DEVICE = "cpu"` or `DEVICE = "gpu"` before opening it. |
| `fem_relax_gpu_smoke.py` (MPI edition) | Fullmag builds a mesh and runs a short FEM relaxation with the demagnetizing field on the GPU. For CPU, change the `DEVICE` line in your copy to `DEVICE = "cpu"`. |

For a command-line FEM run, use `--headless --backend fem --device gpu` or
`--headless --backend fem --device cpu` with the path to the script.
