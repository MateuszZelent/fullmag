---
title: Spatial Parameter Fields
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-python-api-materials-spatial-parameter-fields)=
# Spatial Parameter Fields

```{versionchanged} development
Expanded from a constructor stub into the complete authoring, precedence, unit, lowering, and backend-realization contract for spatial material fields.
```

(python-api-materials-spatial-parameter-fields-problem-statement)=
## Contract

A spatial parameter field gives a material property a value at each position in a magnet or an owned region. Define it with a typed factory such as `fm.fields.linear` or `fm.fields.sampled`. The definition is stored in `ProblemIR` so the planner can reproduce the values on the selected grid or mesh. A function field stores a checked expression of position. Fullmag evaluates that expression through its field language.

A field assignment has five independent pieces of intent:

1. the owning magnetic object;
2. the optional object-region restriction;
3. the material parameter being replaced;
4. the typed field definition;
5. priority and conflict policy when assignments overlap.

The field is an override of the corresponding base material value. It is not added to the scalar
and it does not implicitly create another magnetic object, interface coupling, or exchange break.

(python-api-materials-spatial-parameter-fields-governing-equations)=
## Governing equations

For a scalar material parameter $p$, the base material supplies $p_0$. An active field assignment
$a$ supplies $p_a(\mathbf x)$. After ownership, region membership, priority, and conflict resolution,
the realized value is

```{math}
:label: eq-material-spatial-effective
p_{\mathrm{eff}}(\mathbf x)=
p_0+w_{a_*}(\mathbf x)\bigl(p_{a_*}(\mathbf x)-p_0\bigr),
\qquad 0\le w_{a_*}(\mathbf x)\le 1,
```

Here $w_{a_*}=0$ when no assignment owns the point. A sharp transition has binary weight
$w_{a_*}\in\{0,1\}$; a weighted transition blends the winning field with the base value. For
`Ms` and `Aex`, omitting `material_transition` resolves to
`mesh_relative(cells=3, scope="boundary")`, so the default boundary width is three local mesh
spacings and points on both sides of the boundary can have $0<w_{a_*}<1$.

The constant field equals $p_c$ everywhere. The linear field adds the gradient $\mathbf g$ dotted with the position $\mathbf x_f$ to the base value $p_b$. The radial field selects the inside or outside value according to the distance from centre $\mathbf c$ compared with radius $r$. The formulas follow.

```{math}
:label: eq-material-spatial-constant
p_{\mathrm{constant}}(\mathbf x)=p_c,
```

```{math}
:label: eq-material-spatial-linear
p_{\mathrm{linear}}(\mathbf x)=p_b+\mathbf g\cdot\mathbf x_f,
```

```{math}
:label: eq-material-spatial-radial
p_{\mathrm{radial}}(\mathbf x)=
\begin{cases}
p_{\mathrm{in}}, & \lVert\mathbf x_f-\mathbf c\rVert\le r,\\
p_{\mathrm{out}}, & \lVert\mathbf x_f-\mathbf c\rVert>r,
\end{cases}
```

A function field evaluates a scalar equation $F$ at position $\mathbf x_f$ using the named parameters $\boldsymbol\theta$:

```{math}
:label: eq-material-spatial-function
p_{\mathrm{function}}(\mathbf x)=F(\mathbf x_f;\boldsymbol\theta),
```

for example the damping ramp of the function-field example below. For directional material
parameters (`AnisotropyAxis` and `DmiInterfaceNormal`) on three-dimensional curved shells, FullMag
also provides geometry-resolved surface-normal fields (`fm.fields.surface_normal`) and
three-component analytic vector functions (`fm.fields.vector_function`):

```{math}
:label: eq-material-spatial-vector-function
\hat{\mathbf n}_{\mathrm{vec}}(\mathbf x)
=\frac{\mathbf F_{\mathrm{vec}}(\mathbf x_f;\boldsymbol\theta)}
{\lVert\mathbf F_{\mathrm{vec}}(\mathbf x_f;\boldsymbol\theta)\rVert},
\qquad
\lVert\mathbf F_{\mathrm{vec}}(\mathbf x_f;\boldsymbol\theta)\rVert > 10^{-8},
```

The vector function is normalized to unit length and must have norm greater than $10^{-8}$. The surface-normal factory obtains shell normals from the analytic geometry, CAD boundary representation, mesh-based harmonic reconstruction or an explicit vector field, in that order. See {doc}`../../physics/curvilinear-geometries`. In every analytic family,
$\mathbf x_f$ is evaluated in the authored `object` or `world` frame. An inline sampled field
(`fm.fields.sampled(..., values=[...])`) attaches its flat array directly to
`material_field_assets` for FDM cell or FEM node materialization across all four FP64 lanes;
external sampled asset references without inline `values` remain authoring-only and are rejected
before materialization.

(python-api-materials-spatial-parameter-fields-symbols-and-si-units)=
## Symbols and SI units

| Symbol | Meaning | SI unit |
|---|---|---:|
| $p_0$ | base material value | parameter-dependent |
| $p_{\mathrm{eff}}$ | value consumed by the realized operator | parameter-dependent |
| $p_{a_*}$ | field value from the winning assignment | parameter-dependent |
| $p_b$ | linear-field base value | parameter-dependent |
| $p_c$ | constant-field value | parameter-dependent |
| $p_{\mathrm{in}}$ | radial inside value | parameter-dependent |
| $p_{\mathrm{out}}$ | radial outside value | parameter-dependent |
| $\mathbf g$ | spatial gradient of a scalar parameter | parameter unit per metre |
| $\mathbf x_f$ | position evaluated in the declared frame | $\mathrm m$ |
| $\mathbf c$ | radial centre in the declared frame | $\mathrm m$ |
| $r$ | radial transition radius | $\mathrm m$ |
| $F$ | authored equation of a function field | parameter-dependent |
| $\mathbf F_{\mathrm{vec}}$ | authored three-component vector equation of a vector function field | $1$ |
| $\hat{\mathbf n}_{\mathrm{vec}}$ | unit-normalized direction evaluated from a vector function field | $1$ |
| $\boldsymbol\theta$ | named parameter values of a function field | SI unit of each parameter |
| $w_{a_*}$ | transition weight for the winning assignment | $1$ |
| `priority` | integer precedence input | $1$ |
| `component_count` | number of stored components per sample | $1$ |

For example, an `Ms` field has values in $\mathrm{A\,m^{-1}}$, while its linear gradient has units
$\mathrm{A\,m^{-2}}$. `Aex` values use $\mathrm{J\,m^{-1}}$ and their spatial gradients use
$\mathrm{J\,m^{-2}}$. The `unit` string records the authored value-unit metadata without checking
its dimensional consistency; the gradient unit follows from the spatial derivative and is not a
second free choice.

(python-api-materials-spatial-parameter-fields-assumptions-and-validity)=
## Assumptions and validity

- Field values must be finite. The `unit` string is preserved as non-empty metadata when supplied;
  the Python factories do not check parameter-specific dimensions or convert units. Authors must
  provide SI-valued numbers according to the parameter table, while planner/runtime validation
  remains responsible for lane-specific legality.
- `frame` is exactly `object` or `world`. Object-frame fields move with the object; world-frame
  fields remain fixed in laboratory coordinates.
- Scalar parameters use scalar fields. Directional parameters (`AnisotropyAxis`,
  `DmiInterfaceNormal`) accept a finite three-vector constant, `fm.fields.surface_normal`,
  `fm.fields.vector_function`, or a 3-component inline `fm.fields.sampled(..., values=[...])`
  asset, normalized at planning with fail-closed rejection (`degenerate_normal_field`) whenever
  $\|\mathbf n\| \le 10^{-8}$.
- `sampled` fields require a non-empty asset identity, `component_count >= 1`, an explicit location
  from `cell`, `node`, `element`, or `quadrature`, and a non-empty unit. Inline `values` arrays are
  materialized on FDM (`location="cell"`) and FEM (`location="node"`); external asset references
  without inline `values` are rejected fail-closed before materialization.
- Region membership is evaluated before conflict resolution. A region-local assignment does not
  affect points outside that region.
- Equal-precedence overlaps with `conflict_policy="error"` fail closed. They are not resolved by
  insertion order.
- Mesh cardinality, interpolation, discontinuity handling, and device support are planner/runtime
  responsibilities and remain separate from successful Python construction.
- A function field is scalar and pointwise: the planner samples it at FDM cell centres and FEM
  nodes without averaging, so the grid or mesh must resolve its shortest length scale. The
  parameter's range rules (`Ms > 0`, `Aex >= 0`, `alpha >= 0`, finite) are checked at every
  sample point by the planner, not by the Python constructor.

The planner resolves spatial `Ms`, `Aex`, and `Alpha`. Other scalar parameters
in the vocabulary below can be authored, but an active spatial assignment
to one of them fails planning. Single-grid CUDA also applies its existing
combination checks. Function-field solver runs on hardware remain unqualified.

### Supported material parameter names

The canonical authoring vocabulary is:

| Python name | ProblemIR name | Value type | Typical SI unit |
|---|---|---|---:|
| `Ms` | `ms` | scalar | $\mathrm{A\,m^{-1}}$ |
| `Aex` | `aex` | scalar | $\mathrm{J\,m^{-1}}$ |
| `Alpha` | `alpha` | scalar | $1$ |
| `Ku1`, `Ku2` | `ku1`, `ku2` | scalar | $\mathrm{J\,m^{-3}}$ |
| `AnisotropyAxis` | `anisotropy_axis` | three-vector | $1$ |
| `DmiInterfaceNormal` | `dmi_interface_normal` | three-vector | $1$ |
| `Kc1`, `Kc2`, `Kc3` | `kc1`, `kc2`, `kc3` | scalar | $\mathrm{J\,m^{-3}}$ |
| `Dind`, `Dbulk` | `dind`, `dbulk` | scalar | $\mathrm{J\,m^{-2}}$ |

Aliases such as `A`, `Aex`, `alpha`, `anisU`, and case variants are normalized before lowering.
The serialized form always uses the canonical ProblemIR name.

(python-api-materials-spatial-parameter-fields-python-api)=
## Python API

### Typed field factories and parameters

| Python | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR |
|---|---|---|---|---|---|---|---|
| `MaterialParameterField.constant.value` | `float \| tuple[float,float,float]` | required | parameter-dependent | finite scalar or finite three-vector | authored constant value | FDM/FEM CPU analytic fields; GPU lane checks apply | `material_parameter_fields[].value.value` |
| `MaterialParameterField.constant.unit` | `str \| None` | `None` | $1$ | non-empty metadata when supplied; no dimensional check | authored value unit metadata | all lanes preserve metadata; runtime does not convert | `material_parameter_fields[].value.unit` |
| `MaterialParameterField.linear.base` | `float` | required | parameter-dependent | finite scalar | affine-field base value | FDM/FEM CPU analytic fields; GPU lane checks apply | `material_parameter_fields[].value.base` |
| `MaterialParameterField.linear.gradient` | `tuple[float,float,float]` | required | parameter unit per metre | three finite components | spatial gradient | FDM/FEM CPU analytic fields; GPU lane checks apply | `material_parameter_fields[].value.gradient` |
| `MaterialParameterField.linear.frame` | `str` | `"object"` | $1$ | exactly `object` or `world` | coordinate frame for evaluation | FDM/FEM CPU analytic fields; GPU lane checks apply | `material_parameter_fields[].value.frame` |
| `MaterialParameterField.linear.unit` | `str \| None` | `None` | $1$ | non-empty metadata when supplied; no dimensional check | affine-field value unit metadata | all lanes preserve metadata; runtime does not convert | `material_parameter_fields[].value.unit` |
| `MaterialParameterField.radial.center` | `tuple[float,float,float]` | required | $\mathrm m$ | three finite coordinates | radial centre in the declared frame | FDM/FEM CPU analytic fields; GPU lane checks apply | `material_parameter_fields[].value.center` |
| `MaterialParameterField.radial.radius` | `float` | required | $\mathrm m$ | finite and positive | radial profile radius | FDM/FEM CPU analytic fields; GPU lane checks apply | `material_parameter_fields[].value.radius` |
| `MaterialParameterField.radial.inside` | `float` | required | parameter-dependent | finite scalar inside radius | inside value | FDM/FEM CPU analytic fields; GPU lane checks apply | `material_parameter_fields[].value.inside` |
| `MaterialParameterField.radial.outside` | `float` | required | parameter-dependent | finite scalar outside radius | outside value | FDM/FEM CPU analytic fields; GPU lane checks apply | `material_parameter_fields[].value.outside` |
| `MaterialParameterField.radial.frame` | `str` | `"object"` | $1$ | exactly `object` or `world` | coordinate frame for evaluation | FDM/FEM CPU analytic fields; GPU lane checks apply | `material_parameter_fields[].value.frame` |
| `MaterialParameterField.radial.unit` | `str \| None` | `None` | $1$ | non-empty metadata when supplied; no dimensional check | radial-field value unit metadata | all lanes preserve metadata; runtime does not convert | `material_parameter_fields[].value.unit` |
| `MaterialParameterField.sampled.asset_id` | `str` | required | $1$ | non-empty immutable asset identity | reference to sampled data | authoring-only; planner rejects materialization on all lanes | `material_parameter_fields[].value.asset_id` |
| `MaterialParameterField.sampled.component_count` | `int` | required | $1$ | integer >= 1 | components per sample | authoring-only; planner rejects materialization on all lanes | `material_parameter_fields[].value.component_count` |
| `MaterialParameterField.sampled.location` | `str` | required | $1$ | one of `cell`, `node`, `element`, `quadrature` | location of sampled values | authoring-only; planner rejects materialization on all lanes | `material_parameter_fields[].value.location` |
| `MaterialParameterField.sampled.unit` | `str` | required | $1$ | non-empty metadata; no dimensional check | sampled-value unit metadata | authoring-only; planner rejects materialization on all lanes | `material_parameter_fields[].value.unit` |
| `MaterialParameterField.sampled.values` | `Sequence[float] \| None` | `None` | parameter-dependent | optional finite flat values array whose length is a positive multiple of `component_count` | inline sampled values attached to `material_field_assets` during lowering | FDM/FEM CPU/GPU when supplied inline; external asset loading rejected | `material_field_assets[].values` |
| `fm.fields.function.source` | `str \| Callable` | required | parameter-dependent | string checked by the formula syntax-tree checker, never evaluated by Python; a def starts with x, y, z and returns one number; FieldFunctionError otherwise | equation of the field value | sampled by the planner on FDM/FEM CPU/GPU | `material_parameter_fields[].value.function.outputs` |
| `fm.fields.function.frame` | `str` | `"object"` | $1$ | exactly `object` or `world` | coordinate frame of x, y, z | sampled by the planner on FDM/FEM CPU/GPU | `material_parameter_fields[].value.frame` |
| `fm.fields.function.unit` | `str \| None` | `None` | $1$ | optional SI unit of the parameter, checked at assignment | function-field value unit metadata | all lanes preserve metadata; runtime does not convert | `material_parameter_fields[].value.unit` |
| `fm.fields.function.**values` | `numbers.Real` | required unless a def default exists | SI unit of each parameter | finite real, not bool; every given name must be used by a string; reserved names, frame and unit are rejected | named parameter values | sampled by the planner on FDM/FEM CPU/GPU | `material_parameter_fields[].value.function.parameters` |
| `MaterialParameterField.surface_normal.polarity` | `str` | `"outward"` | $1$ | exactly `outward` or `inward` | shell normal orientation polarity | resolved by the 4-tier normal pipeline on FDM/FEM CPU/GPU (FP64) | `material_parameter_fields[].value.polarity` |
| `MaterialParameterField.surface_normal.source` | `str` | `"auto"` | $1$ | one of `auto`, `analytic_sdf`, `cad_brep`, `mesh_harmonic` | geometry normal extraction tier | resolved by `crates/fullmag-plan/src/surface_normal.rs` on FDM/FEM CPU/GPU (FP64) | `material_parameter_fields[].value.source` |
| `MaterialParameterField.surface_normal.unit` | `str \| None` | `None` | $1$ | non-empty metadata when supplied; no dimensional check | surface-normal field unit metadata | all lanes preserve metadata; runtime does not convert | `material_parameter_fields[].value.unit` |
| `fm.fields.vector_function.source` | `Sequence[str] \| Callable` | required | $1$ | 3-tuple of `field_expr.v1` strings or callable returning 3 numeric expressions; non-singular norm $> 10^{-8}$ | 3-component analytic direction field `(fx, fy, fz)` | evaluated and normalized by planner on FDM/FEM CPU/GPU (FP64) | `material_parameter_fields[].value.function.outputs` |
| `fm.fields.vector_function.frame` | `str` | `"object"` | $1$ | exactly `object` or `world` | coordinate frame of x, y, z | evaluated and normalized by planner on FDM/FEM CPU/GPU (FP64) | `material_parameter_fields[].value.frame` |
| `fm.fields.vector_function.unit` | `str \| None` | `None` | $1$ | non-empty metadata when supplied | vector-function unit metadata | all lanes preserve metadata; runtime does not convert | `material_parameter_fields[].value.unit` |
| `fm.fields.vector_function.**values` | `numbers.Real` | required unless a def default exists | SI unit of each parameter | finite real, not bool; reserved names, frame and unit rejected | named parameter values for vector expressions | evaluated by planner on FDM/FEM CPU/GPU (FP64) | `material_parameter_fields[].value.function.parameters` |

The public convenience namespace `fm.fields` exposes the same typed factories (`fm.fields.constant`,
`fm.fields.linear`, `fm.fields.radial`, `fm.fields.sampled`, `fm.fields.surface_normal`,
`fm.fields.function`, and `fm.fields.vector_function`). The serialized payload is identical;
the factory spelling is not a second physical model. `fm.fields.function` and
`fm.fields.vector_function` have no `MaterialParameterField` spelling. `film.alpha = <field>`,
`film.anisU = <vector_field>`, and `film.dmi_interface_normal = <vector_field>` assign a field to
the whole object; another field replaces it, and a later constant changes only the base value.

### Assignment controls

| Control | Meaning |
|---|---|
| `parameter` | normalized material parameter name |
| `region` | optional object-owned region limiting support |
| `assignment_id` | stable identity used by round-trip and provenance |
| `priority` | integer precedence input for overlapping assignments |
| `conflict_policy="error"` | reject ambiguous overlap |
| `conflict_policy="higher_priority_wins"` | select the unique highest priority |
| `conflict_policy="min_mesh_size_wins"` | mesh-policy-oriented resolution where supported |

### Complete region-owned gradient example

```python
# %% Build a stage-first FEM study with one region-scoped Ms field
import fullmag as fm

study = fm.study("region_owned_gradient_ms")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.universe(
    mode="auto",
    size=(300e-9, 180e-9, 120e-9),
    center=(0.0, 0.0, 0.0),
    padding=(0.0, 0.0, 0.0),
)
study.universe.mesh(minimum_element_size=5e-9, maximum_element_size=80e-9)

track = study.geometry(
    fm.Box(size=(200e-9, 80e-9, 5e-9), name="permalloy_track"),
    name="permalloy_track",
)
track.Ms = 800e3
track.Aex = 13e-12
track.alpha = 0.02
track.m = fm.texture.uniform(1.0, 0.0, 0.0)

gradient_window = track.add_region(
    "gradient_window",
    fm.Box(size=(120e-9, 50e-9, 5e-9)),
    priority=10,
)
track.set_material_field(
    "Ms",
    fm.MaterialParameterField.linear(
        base=760e3,
        gradient=(0.0, 1.5e11, 0.0),
        frame="object",
        unit="A/m",
    ),
    region=gradient_window,
    assignment_id="permalloy_track_gradient_window_ms",
    priority=10,
    conflict_policy="error",
)

study.exchange()
study.stages.add_run(stage_id="inspect_material_field", until=1.0e-15)
```

This field changes `Ms` only inside `gradient_window`. The rest of `permalloy_track` retains the
base value `800e3 A/m`. Because the region belongs to the same object, ordinary exchange remains an
intra-object interaction; no inter-object coupling is created.

### Function field example: a damping ramp

Use an equation string with named parameters for a fixed field profile. `fm.fields.function` also
can read a named function from a Python source file. In a notebook or a dynamically
executed snippet, use the string form when Python cannot retrieve the function's source.
Both forms produce the same `ProblemIR` apart from `FunctionIR.name`.

```python
# %% FDM strip whose damping rises over the last 600 nm (equation string)
import fullmag as fm

study = fm.study("alpha_ramp")
study.engine("fdm")
study.device("cpu", precision="double")
study.mode("strict")
study.cell(10e-9, 10e-9, 5e-9)

film = study.geometry(fm.Box(size=(4e-6, 200e-9, 5e-9)), name="film")
film.Ms = 800e3
film.Aex = 13e-12
film.alpha = 0.01
film.m = fm.texture.uniform(1.0, 0.0, 0.0)

film.alpha = fm.fields.function(
    "a0 + a_max*max(0.0, (x - x_edge)/L)**3",
    a0=0.01, a_max=0.5, x_edge=1.4e-6, L=600e-9,
)

# %% Interactions and one run stage
study.exchange()
study.demag()
study.stages.add_run(stage_id="ringdown", until=1e-12)
```

The strip spans $x_f\in[-2,2]\,\mu\mathrm m$ in its object frame: $\alpha=0.01$ up to
$x_f=1.4\,\mu\mathrm m$, $\alpha=0.0725$ at $x_f=1.7\,\mu\mathrm m$ and $\alpha=0.51$ at the
end.

### Curvilinear surface-normal and vector-function example

On curved 3D shells, attach `fm.fields.surface_normal(...)` or `fm.fields.vector_function(...)` to
`anisU` and `dmi_interface_normal` (see {doc}`../../physics/curvilinear-geometries` for the full
physical formulation and FDM/FEM discretization):

```python
# %% Hollow cylindrical nanotube with surface_normal PMA and analytic vector_function iDMI
import fullmag as fm

nm = 1.0e-9
study = fm.study("nanotube_curvilinear_fields")
study.engine("fdm")
study.device("cpu", precision="double")
study.mode("strict")
study.fdm(
    default_cell=(2 * nm, 2 * nm, 2 * nm),
    boundary_correction="volume",
    boundary_phi_floor=0.05,
)

tube = study.geometry(
    fm.Difference(
        fm.Cylinder(radius=27 * nm, height=80 * nm, name="outer"),
        fm.Cylinder(radius=23 * nm, height=80 * nm, name="inner"),
        name="nanotube",
    ),
    name="nanotube",
)
tube.Ms = 800e3
tube.Aex = 13e-12
tube.alpha = 0.02
tube.Ku1 = 4.0e5
tube.anisU = fm.fields.surface_normal(polarity="outward", source="analytic_sdf")
tube.Dind = 1.5e-3
tube.dmi_interface_normal = fm.fields.vector_function(("x", "y", "0"), frame="object", unit="1")
tube.m = fm.texture.uniform(0.0, 0.0, 1.0)

study.exchange()
study.stages.add_relax(stage_id="relax_tube", algorithm="projected_gradient_bb", max_steps=100)
```

(python-api-materials-spatial-parameter-fields-problem-ir)=
## ProblemIR

The field remains typed in `material_parameter_fields`; it is not flattened to mesh arrays before
planning. The regional `Ms` example lowers to the following assignment:

```json
{
  "assignment_id": "permalloy_track_gradient_window_ms",
  "owner_object": "permalloy_track",
  "region_id": "permalloy_track:gradient_window",
  "parameter": "ms",
  "value": {
    "kind": "linear",
    "base": 760000.0,
    "gradient": [0.0, 150000000000.0, 0.0],
    "frame": "object",
    "unit": "A/m"
  },
  "priority": 10,
  "conflict_policy": "error"
}
```

The string-form damping ramp above lowers to:

```json
{
  "assignment_id": "film:object:alpha",
  "owner_object": "film",
  "parameter": "alpha",
  "value": {
    "kind": "function",
    "function": {
      "expression_version": "field_expr.v1",
      "parameters": [
        {"name": "a0", "value": 0.01},
        {"name": "a_max", "value": 0.5},
        {"name": "x_edge", "value": 1.4e-06},
        {"name": "L", "value": 6e-07}
      ],
      "outputs": ["a0 + a_max*max(0.0, (x - x_edge)/L)**3"]
    },
    "frame": "object"
  },
  "priority": 0,
  "conflict_policy": "error"
}
```

The `def` form adds `"name": "alpha"` to `function` (and `locals` when the body assigns names);
that name is how the exporter knows to write the field back as a `def`.

Requested field identity, frame, region, units, and conflict policy remain visible after
serialization. The resolved mesh-aligned array belongs to execution provenance, not requested
intent.

(python-api-materials-spatial-parameter-fields-round-trip-and-failure-semantics)=
## Round-trip and failure semantics

**Requested intent** preserves the factory kind, authored values, coordinate frame, asset identity,
object/region ownership, priority, conflict policy, and assignment ID. A function field also keeps
its authored form: an equation string is exported as a string and a `def` as the same `def`. **Resolved execution** adds
the concrete mesh location, interpolation/projection rule, normalized field storage, precision,
device placement, and any emitted materialization statistics/provenance. No materialization digest
is currently part of `MaterialParameterAssignmentIR` or the resolved field asset contract.

**Validation errors** reject non-finite data, invalid frames, non-positive radii, unknown parameter
names, invalid sampled locations, empty asset identities, malformed component counts, and unresolved
references. For a function field they also reject an equation outside the formula language, a
missing or unused parameter value, and a vector parameter; a sampled value outside the parameter's
range is a planner error naming the assignment and the point. Asset existence and sampled-value loading are not performed by the current factories.
**Unsupported combinations** fail capability checks explicitly; FullMag does not
silently replace a sampled field by a scalar, move a world-frame field into object coordinates, or
fall back from GPU to CPU in strict mode.

Changing geometry, region membership, mesh topology, sampled asset content, or field definition
invalidates the corresponding resolved field provenance. Reusing an old materialized array after
such a change is not a legal round-trip.

(python-api-materials-spatial-parameter-fields-discrete-realization)=
## Discrete realization

| Solver | Device | Realization contract | Qualification boundary |
|---|---|---|---|
| FDM | CPU | evaluate constant, linear, radial, and function fields at cell centres under object/region masks; sampled fields are authoring-only | cell-centre frame transform, overlap policy, cardinality, and stencil use must be tested |
| FDM | GPU | single-grid CUDA consumes the cellwise `Ms`, `Aex`, and `Alpha` arrays resolved by the planner, function fields included; multilayer CUDA rejects them before upload | no device qualification of spatial fields on CUDA yet; the combinations blocked by the physics note stay blocked |
| FEM | CPU | evaluate analytic fields on the selected FEM representation; sampled fields are authoring-only | interpolation, projection, discontinuities, mass/quadrature ownership, and mesh convergence are explicit |
| FEM | GPU | consume only a resolved FEM field representation that the selected GPU planner/runtime accepts; sampled fields are authoring-only | residency, precision, projection, and reduction parity require executed-device evidence |

A field being representable in Python and ProblemIR is not proof that every parameter, location,
interpolation, or device combination is executable. The planner's capability decision is
authoritative for the requested slice.

### Interfaces and discontinuities

A sharp jump in `Ms`, `Aex`, anisotropy, or DMI is physically and numerically meaningful only with
the consuming interaction's interface contract. In particular:

- exchange uses interface/link or weak-flux treatment rather than pointwise averaging chosen by the
  field API;
- DMI boundary/interface terms remain owned by the DMI formulation;
- a region override does not automatically introduce RKKY or other spacer coupling;
- mesh-relative transitions for `Ms` and `Aex` are explicit authoring policy, rather than an implicit
  smoothing pass.

(python-api-materials-spatial-parameter-fields-implementation-mapping)=
## Implementation mapping

- `MaterialParameterField` owns constant, linear, radial, and sampled field payloads.
- `fullmag.model.field_function.function` (`fm.fields.function`) builds function-field payloads
  from an equation string or a `def`; `compile_field_function` evaluates a stored one in Python.
- `MaterialParameterFieldIR::compile_function` checks a function field in `ProblemIR`;
  `evaluate_parameter_field` samples it in the planner.
- `MaterialParameterAssignment` owns object/region scope, canonical parameter name, identity,
  priority, and conflict policy.
- `ObjectRegion` owns local overrides and optional material-transition intent.
- The `Ferromagnet` `material_parameter_fields` collection carries assignments through canonical
  problem lowering.
- FDM/FEM planners and runners own mesh-specific materialization and capability decisions.
- `crates/fullmag-plan/src/material.rs` owns analytic evaluation, transition weighting, and the
  fail-closed sampled-field boundary.
- `crates/fullmag-plan/src/material_transition.rs` resolves the default `Ms`/`Aex` transition.

(python-api-materials-spatial-parameter-fields-validation)=
## Validation

The minimum validation suite is:

1. analytic value checks for constant, linear, and radial factories in object and world frames;
2. exact normalization of parameter aliases to canonical ProblemIR names;
3. region support tests at inside, outside, and boundary points;
4. deterministic overlap tests for every conflict policy and equal-priority failure;
5. sampled asset identity, component-count, location, and mesh-cardinality checks (materialization
   remains unsupported until the asset-loading path exists);
6. scalar-versus-vector compatibility tests;
7. round-trip preservation of IDs, units, frames, priorities, and region references;
8. FDM/FEM refinement tests that separate field interpolation error from operator error;
9. CPU/GPU comparison of materialized arrays before comparing solver trajectories;
10. stale-provenance rejection after geometry, mesh, region, or asset revision changes;
11. function fields: both authored forms, the Python reference against the stored equation, planner
    sampling on FDM cells and FEM nodes against hand-computed values, and the round trip of the
    authored form.

Construction and serialization tests validate authoring. Scientific qualification additionally
requires interaction-specific observables, convergence, and device evidence.

(python-api-materials-spatial-parameter-fields-limitations)=
## Limitations

- Arbitrary Python callables are intentionally not serializable field definitions. A `def` given to
  `fm.fields.function` or `fm.fields.vector_function` is accepted only when it is transpiled to
  `field_expr.v1` expressions.
- The current analytic family covers `constant`, `linear`, `radial`, scalar `function`,
  geometry-resolved `surface_normal`, and 3-component `vector_function` fields; `fm.init.from_function`
  for arbitrary initial-magnetization callbacks remains separate.
- On `FDM GPU`, spatially varying curvilinear material fields (`anisotropy_axis_field`,
  `dmi_vector_field`, `ku1_field`) require `precision="double"` (`FP64`) and fail closed in `FP32`
  (`spatial_material_requires_fp64`).
- Sampled-field interpolation is not globally interchangeable between cell, node, element, and
  quadrature locations.
- Object-region v1 supports a bounded set of canonical shapes and realization policies.
- Conflict resolution cannot repair physically inconsistent overlapping material definitions.
- A smooth authored parameter field does not guarantee that the mesh resolves its shortest spatial
  scale; convergence remains the user's and validator's responsibility.

(python-api-materials-spatial-parameter-fields-scientific-bibliography)=
## Scientific bibliography

- W. F. Brown Jr., *Micromagnetics*, Wiley, 1963.
- A. Hubert and R. Schäfer, *Magnetic Domains*, Springer, 1998.
- O. C. Zienkiewicz, R. L. Taylor, and J. Z. Zhu, *The Finite Element Method: Its Basis and
  Fundamentals*, 7th ed., Butterworth-Heinemann, 2013.

## Control Room support

Status: Scalar magnetic constants (per-object and per-region) are `partial`; analytical `MaterialParameterField` laws and elastic/magnetoelastic parameters remain Python-only.

| Python/API surface | Control Room path | Status | Transaction |
|---|---|---|---|
| Parameters documented on this page | `Model Explorer -> Objects -> <object> -> Material` / `Regions` | `partial` | Apply scalar material or region draft (`ObjectMaterialSpec`, `RegionMagneticParametersSpec`); dependent physics and mesh resources become stale |
| Parameters without a named UI field | `Model Explorer -> Objects -> <object> -> Material` | `Python-only` | Authored in Python |

Scalar material constants and curvilinear vector normal fields (`Uniform`, `Surface normal`,
`Vector fn`, `Sampled` for `anisotropy_axis` and `dmi_interface_normal`) are editable in
`ObjectMaterialSpec`, `ObjectPhysicsSpec`, and `RegionMagneticParametersSpec`; scalar analytical
spatial laws (`linear`, `radial`) remain Python-only. A region's scalar function field is shown
read-only (equation, locals, parameter values) in `RegionMagneticParametersSpec` and kept
unchanged when other fields are edited.
See {doc}`/frontend/inspectors/objects-and-materials` and [Control Room capability register](/frontend/capability-register) for the UI support matrix.
Frontend source owner: `apps/control-room/src/modules/inspector/inspectors/objects/material/ObjectMaterialSpec.tsx` (`ObjectMaterialSpec`) and `apps/control-room/src/modules/inspector/inspectors/objects/regions/RegionMagneticParametersSpec.tsx` (`RegionMagneticParametersSpec`).

```{image} /_static/images/ui/inspector-material-and-regions.png
:alt: Control Room Object Regions inspector showing Pinning Annulus and Skyrmion Core regions on obj_yig_film for region-owned parameter overrides
:width: 92%
```

(python-api-materials-spatial-parameter-fields-source-code-index)=
## Source-code index

| Claim | Path | Stable symbol | Responsibility | Evidence |
|---|---|---|---|---|
| typed field factories | [`packages/fullmag-py/src/fullmag/model/structure.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/structure.py#L199) | [`class MaterialParameterField`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/structure.py#L199) | constant, linear, radial, and sampled payloads | constructor and round-trip tests |
| scoped assignment | [`packages/fullmag-py/src/fullmag/model/structure.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/structure.py#L650) | [`class MaterialParameterAssignment`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/structure.py#L650) | object/region ownership and conflict metadata | region-field tests |
| region overrides | [`packages/fullmag-py/src/fullmag/model/structure.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/structure.py#L386) | [`class ObjectRegion`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/structure.py#L386) | local material and transition policy | region transition tests |
| canonical object owner | [`packages/fullmag-py/src/fullmag/model/structure.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/structure.py#L825) | [`class Ferromagnet`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/structure.py#L825) | `material_parameter_fields` collection in the magnetic object graph | problem-lowering tests |
| Rust field evaluator | `crates/fullmag-plan/src/material.rs` | `resolve_spatial_parameter` | spatial parameter resolution across cells and nodes | planner tests |
| Rust region transitions | `crates/fullmag-plan/src/material_transition.rs` | `resolved_region_transition` | boundary smoothing and transition resolution | planner tests |
| runnable example | `examples/region_owned_gradient_ms.py` | module-level stage-first study | region-owned FEM gradient scenario | documentation example validation |
| function field factory | `packages/fullmag-py/src/fullmag/model/field_function.py` | `function` | string and def forms of `fm.fields.function` | `tests/test_material_field_function.py` |
| vector function factory | `packages/fullmag-py/src/fullmag/model/field_function.py` | `vector_function` | 3-component `field_expr.v1` vector-field constructor | `tests/test_curvilinear_fields.py` |
| surface normal factory | `packages/fullmag-py/src/fullmag/fields.py` | `surface_normal` | geometry-resolved `surface_normal` factory (`polarity`, `source`) | `tests/test_curvilinear_fields.py` |
| four-tier normal pipeline | `crates/fullmag-plan/src/surface_normal.rs` | `resolve_surface_normal_points` | `analytic_sdf`, `cad_brep`, `mesh_harmonic`, and explicit vector field evaluation | planner curvilinear tests |
| function field IR check | `crates/fullmag-ir/src/model.rs` | `compile_field_function` | version, values, name, field-kind equations | `crates/fullmag-ir/tests/material_field_function.rs` |
| function field sampling | `crates/fullmag-plan/src/material.rs` | `evaluate_parameter_field` | per-point value in the declared frame | planner material tests |
| CUDA material-field gate | `crates/fullmag-plan/src/validate.rs` | `validate_region_owned_planning` | single-grid CUDA accepts cellwise fields, multilayer CUDA rejects | planner capability tests |
