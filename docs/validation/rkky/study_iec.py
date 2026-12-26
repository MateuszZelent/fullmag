# %% Fullmag — test deklaracji i zapisu ProblemIR
import fullmag as fm

study = fm.study("iec_thin")
study.engine("fdm")
study.device("cpu", precision="double")
study.mode("strict")
study.cell(2e-9, 2e-9, 2e-9)

# %% Dwie warstwy o grubości 2 nm, przerwa 1 nm
a = study.geometry(fm.Box(20e-9, 20e-9, 2e-9).translate((0, 0, 1e-9)), name="fm1")
b = study.geometry(fm.Box(20e-9, 20e-9, 2e-9).translate((0, 0, 4e-9)), name="fm2")
for layer in (a, b):
    layer.Ms = 1e6
    layer.Aex = 1e-11
    layer.alpha = 0.1
a.m = fm.init.UniformMagnetization((0.0, 1.0, 0.0))
b.m = fm.init.UniformMagnetization((0.0, -1.0, 0.0))
study.exchange()
study.disable_demag()
study.couplings.interlayer_exchange(
    a, b, J1=-5e-4, J2=0.0, surface_selector="auto_facing", coupling_id="iec12"
)

# %% Etap i obserwacja obu warstw
study.stages.add_hysteresis_sweep(
    field_values_mT=[0.0, 125.0, 250.0, 375.0, 475.0, 500.0, 525.0, 600.0],
    initial_protocol="as_authored", branch_mode="virgin_curve",
    direction=(1.0, 0.0, 0.0), per_layer_magnetization=True,
)
