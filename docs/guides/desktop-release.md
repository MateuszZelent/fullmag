# Fullmag desktop

Extract the entire archive and keep the folders together. The window uses the
local API, web files, Python interpreter and solver in this directory.

- **Windows x64** — Open `bin\fullmag-ui.exe`. Microsoft Edge WebView2 Runtime
  is required.
- **Linux x86_64** — Run `./bin/fullmag-ui` from the extracted directory.
  On Ubuntu 22.04, install the GTK 3 and WebKitGTK 4.1 runtime packages
  (`libgtk-3-0` and `libwebkit2gtk-4.1-0`) if they are missing.

This build includes the **FDM CPU reference solver** in double precision.
It does not include CUDA, GPU solvers or the native FEM runtime. You can run
a local Python study with the included interpreter. Features that require
a separate managed compute service need that service to be configured.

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
