"""100 ps precession parity benchmark: Fullmag FDM GPU FP32."""

from __future__ import annotations

import math
import fullmag as fm

study = fm.study("parity_fdm_gpu_fp32")
study.engine("fdm")
study.device("cuda:0", precision="single")
study.mode("strict")
study.interactive(False)
study.wait_for_solve(False)

study.universe(mode="manual", size=(128e-9, 128e-9, 4e-9), center=(0.0, 0.0, 0.0), padding=(0.0, 0.0, 0.0))
study.cell(4e-9, 4e-9, 4e-9)

body = study.geometry(fm.Box(size=(128e-9, 128e-9, 4e-9)), name="film")
body.Ms = 800_000.0
body.Aex = 13e-12
body.alpha = 0.01
body.m = fm.texture.uniform(1.0, 0.0, 0.0)

study.demag()
study.b_ext(0.0, 0.01, 0.0)
study.solver(fix_dt=1e-13, integrator="heun", gamma=175950000000.0 * 4e-7 * math.pi)
study.tableautosave(1e-12, quantities=["step", "t", "mx", "my", "mz", "e_ex", "e_demag", "e_ext", "e_total"])
study.run(100e-12)
