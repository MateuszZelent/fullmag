---
title: Interactive Live Python & REPL
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-getting-started-interactive-python)=
# Interactive Live Python & REPL

Use an ordinary Python process or Jupyter notebook to edit a running
session and read back fields. For repeatable multi-stage studies such as
{doc}`eigensolve <../tutorials/eigensolve>`, use a script with `fm.study(...)`.

## Connect to a session

Follow {doc}`installation`, then open a fresh Python shell. Use an empty
workspace for this example. `fm.connect()` reuses the current session by
default and creates one if needed. A new model can replace the existing
scene, so save your work first.

Use the frontend URL printed by the launcher. If you omit the URL, the
client reads `FULLMAG_URL` and otherwise tries `http://127.0.0.1:3197`.

```pycon
>>> import fullmag as fm
>>> session = fm.connect("http://127.0.0.1:3197")
>>> fm.engine("fdm")
>>> fm.device("cpu", precision="double")
>>> fm.cell(5e-9, 5e-9, 10e-9)
>>> fm.solver(fix_dt=1e-13)
>>> film = fm.geometry(fm.Box(size=(200e-9, 100e-9, 10e-9), name="film"), name="film")
>>> film.Ms = 800e3
>>> film.Aex = 13e-12
>>> film.alpha = 0.5
>>> film.m = fm.texture.uniform(1, 1, 0)
```

Look for your session in **Home → Active simulations**. The client sends
a heartbeat every ten seconds. `fm.disconnect()` ends the connection and
leaves the session available on the server.

## Change several values together

Ordinary edits update the session immediately. Group changes in
`fm.transaction()` to send them as one revision.

```pycon
>>> with fm.transaction():
...     film.alpha = 0.02
...     fm.b_ext(0.05, 0.0, 0.0)
>>> rev = fm.sync()
>>> canonical_py = fm.export_script()
```

If someone edits the scene in Control Room at the same time, you may get
`StaleRevisionError`. Review their changes and use `fm.sync(reconcile=True)`
to update your local model before editing again. `fm.export_script()`
returns the current model as Python source.

## Relax the film and reverse the field

The next command uses the previous magnetization when the grid is unchanged.
After relaxation, reverse the applied field. Advance in 10 ps intervals
until the average $m_x$ becomes negative or the run reaches 1 ns.

```pycon
>>> res1 = fm.relax(dt=1e-13, tolT=1e-4, max_steps=1_000)
>>> res1.status
'completed'
>>> fm.b_ext(-0.04, 0.01, 0.0)
>>> last = fm.run_until(
...     lambda step: step.mx < 0.0,
...     chunk_time=10e-12,
...     max_time=1.0e-9,
... )
```

Inspect `res1.status` and the stop reason before continuing. Use
`fm.run(duration)` for a fixed duration in seconds. To adjust the field as
you go, edit it between commands. Some servers reject pause or skip while
a command is running.

## Read the field and the scalar table

For a full FDM grid, the array axes are $z$, $y$, $x$, then the vector
component. In this example the first plane contains the whole film.
`grid[0, :, :, 0]` selects its $x$ component.

```pycon
>>> field_vec = fm.field("m")
>>> if field_vec is not None:
...     m = field_vec.to_numpy()
...     grid = field_vec.as_grid()
...     mx = grid[0, :, :, 0]
>>> fm.disconnect()
```

When the server publishes a scalar table, use
`fm.table("default", columns=("t", "mx")).column("t")` before disconnecting.
Some runs publish fields alone. In that case `run_until` can still test
`step.mx` using the mean of the magnetization samples.

`to_numpy()` gives one row per point. Use it for FEM fields as well.
`as_grid()` requires a complete regular grid. See
{doc}`../python-api/runtime/live-session` for field queries, events and
optional pandas conversion.

## Run a field sweep

`fm.sweep` resets the model before each point, so the callback must build
the film each time. It receives the named parameters from the sweep. Use a
dedicated empty workspace for each URL.

```pycon
>>> def evaluate_field(b_y):
...     fm.engine("fdm")
...     fm.device("cpu")
...     fm.cell(5e-9, 5e-9, 10e-9)
...     fm.solver(fix_dt=1e-13)
...     film = fm.geometry(fm.Box(200e-9, 100e-9, 10e-9), name="film")
...     film.Ms, film.Aex, film.alpha = 800e3, 13e-12, 0.5
...     film.m = fm.texture.uniform(1, 0, 0)
...     fm.b_ext(0.0, b_y, 0.0)
...     fm.relax(dt=1e-13, tolT=1e-4, max_steps=1_000)
...     return fm.m.average()
>>>
>>> results = fm.sweep(
...     evaluate_field,
...     groups=["http://127.0.0.1:3197"],
...     b_y=[0.01, 0.02, 0.03, 0.04],
... )
```

Read `result.value` for each entry in `results`. Add another running
group URL to distribute the work. The
[live examples](https://github.com/MateuszZelent/fullmag/tree/master/examples/live)
include a full sweep and a Jupyter monitor.

## Save a batch study

For a fixed 1 ns run after relaxation, put both stages in a study.
Save the following script as `film_run.py` and run it with
`just fullmag-dev-container film_run.py "$PWD"`.

```python
# %% Film
import fullmag as fm

nm = 1.0e-9
study = fm.study("interactive_python_counterpart")
study.engine("fdm")
study.device("cpu", precision="double")
study.mode("strict")
study.cell(5 * nm, 5 * nm, 10 * nm)
study.solver(fix_dt=1e-13)

film = study.geometry(
    fm.Box(size=(200 * nm, 100 * nm, 10 * nm), name="film"),
    name="film",
)
film.Ms = 800.0e3
film.Aex = 13.0e-12
film.alpha = 0.02
film.m = fm.texture.uniform(1, 1, 0)

study.exchange()
study.demag()
study.b_ext(0.05, 0.0, 0.0)

study.stages.add_relax(
    stage_id="relax",
    algorithm="llg_overdamped",
    dt=1e-13,
    tolT=1e-4,
    max_steps=1_000,
)
study.b_ext(-0.04, 0.01, 0.0)
study.tableautosave(
    50e-12,
    quantities=["step", "t", "mx", "my", "mz", "E_total"],
)
study.stages.add_run(
    stage_id="dynamics",
    until=1.0e-9,
)
```

## Source-code index

- `packages/fullmag-py/src/fullmag/live/__init__.py` — `connect`, `disconnect`, `sync`,
  `transaction`, `paused`, `pause`, `resume`, `stop`, `skip`, `field`, `table`, `on`,
  `run_until`, `sweep`, `export_script`: public live client entry points.
- `packages/fullmag-py/src/fullmag/live/_session.py` — `LiveSession`: HTTP/WebSocket runtime
  bridge, 10 s presence heartbeat (`sessions.heartbeat`), chunked predicate execution, and script
  export.
- `packages/fullmag-py/src/fullmag/world.py` — `run_while`: top-level conditional chunked execution
  helper (`fm.run_while(...)`) shared by live and eager workflows.
- `packages/fullmag-py/src/fullmag/live/sweep.py` — `sweep`, `SweepResult`: parallel multi-group
  execution across independent DEV group URLs.
- `packages/fullmag-py/src/fullmag/live/jupyter.py` — `monitor`, `ScalarMonitor`: live Jupyter
  scalar monitor.
- `packages/fullmag-py/src/fullmag/client/fmvp.py` — `FieldVector`: binary field decoding with
  `.to_numpy()`, `.as_grid()`, and `.as_complex()`.
- `packages/fullmag-py/src/fullmag/client/fmtb.py` — `TableRows`: binary table decoding with
  `.to_numpy()`, `.column()`, and `.to_pandas()`.
