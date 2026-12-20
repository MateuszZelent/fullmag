---
title: First FEM Relaxation in Control Room
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-tutorials-control-room-fem-relaxation)=
# First FEM Relaxation in Control Room

Create a 200 nm diameter sphere, assign Permalloy parameters, and relax its magnetization
on the CPU using a tetrahedral mesh. You need a running Control Room. See
{doc}`/getting-started/installation` if you still need to start it.

## 1. Create a simulation

1. On the Start Screen, choose **FEM simulation**.
2. Name the study **First FEM relaxation**. Select **FEM**, **CPU**, and **Double (f64)**.
3. Choose **Create simulation**. The Model tree and 3D viewport open.

```{figure} /_static/images/tutorials/control-room-fem/01-create.png
:alt: New simulation dialog with FEM, CPU, and Double (f64) selected
:class: fm-ui-figure
:width: 100%

The requested FEM backend, CPU device, and double precision.
```

## 2. Add the sphere

1. Open Command Search with **Ctrl+Shift+P** and choose **Add Sphere**.
2. In the Inspector, set **New object name** to `Sphere` and **Region** to `Sphere region`.
3. Set **Radius** to **100 nm**, then choose **Apply**. The diameter is 200 nm.

```{figure} /_static/images/tutorials/control-room-fem/02-sphere.png
:alt: Sphere draft in the Inspector with a radius of 100 nm
:class: fm-ui-figure
:width: 100%

The Inspector shows the sphere radius before the geometry is applied.
```

## 3. Assign the material

In the Model tree, open the sphere's **Material** node. Set **New material ID** to
`material:py-sphere` and **Material display name** to `Permalloy`.
Enable the switches for saturation magnetization and exchange stiffness when the fields
are hidden, then enter the following values and select **Apply**.

| Inspector field | Value |
| --- | ---: |
| Saturation magnetization, $M_s$ | 800 kA/m |
| Exchange stiffness, $A_{\mathrm{ex}}$ | 13 pJ/m |
| Gilbert damping, $\alpha$ | 0.02 |

```{figure} /_static/images/tutorials/control-room-fem/03-material.png
:alt: Material Inspector with saturation magnetization, exchange stiffness, and Gilbert damping entered
:class: fm-ui-figure
:width: 100%

The values shown are the inputs for this tutorial.
```

## 4. Set the initial magnetization

Open the sphere's **Magnetic Texture** node. Choose **Uniform**, set **Direction**
to **(0, 1, 0)**, and select **Apply Texture**. This points the initial magnetization along +Y.

```{figure} /_static/images/tutorials/control-room-fem/04-texture.png
:alt: Magnetic Texture Inspector with the Uniform preset and direction (0, 1, 0)
:class: fm-ui-figure
:width: 100%

The initial magnetization is uniform along +Y.
```

A uniform magnetization has no exchange torque on its own. Check the
other enabled interactions to understand any change during relaxation.

## 5. Add relaxation and enable exchange

1. Select **Study → Stages** in the Model tree. Use Command Search to choose **Add Relax Stage**.
2. Select the new Relax stage, set **Step limit** to **100**, and select **Apply**.
3. Under the sphere's physics nodes, open **Exchange**. Turn on **Enable Hamiltonian term**
   and select **Apply**. This example uses the exchange interaction.

```{figure} /_static/images/tutorials/control-room-fem/05-relax.png
:alt: Relax stage Inspector showing a step limit of 100
:class: fm-ui-figure
:width: 100%

Step limit is the maximum number of steps for the Relax stage.
```

## 6. Set the airbox and build the mesh

1. Select **Airbox** in the Model tree. Turn on **Author explicit exterior padding**.
   Enter **25 nm** on X, Y, and Z under **Exterior padding**, then select **Apply**.
2. Select **Mesh**. Set **Global min element size** to **1 nm** and
   **Global max element size** to **5 nm**, then select **Apply**.
3. Use Command Search to run **Build Shared-Domain Mesh**. Review the preflight
   and select **Accept & Build**.
4. Wait for **Mesh Build Complete**, then choose **Close**. If observation pauses
   during a long build, choose **Resume observation** to check the same build.

The airbox defines the exterior part of the shared FEM mesh.
See {doc}`/numerical-methods/meshing/fem/airbox/index` for the mesh and boundary choices.

```{figure} /_static/images/tutorials/control-room-fem/06-mesh.png
:alt: FEM Mesh Build Confirmation showing Shared domain, global maximum element size of 5 nm, and Accept & Build
:class: fm-ui-figure
:width: 100%

The confirmation shows the shared-domain target and the requested 5 nm maximum element size.
```

## 7. Run the study and inspect the result

Choose **Compute** in the top bar. You can also choose **Study → Compute Study**
or press **F5**. Open **Operations** in the footer and follow the run to **Completed**.
If the footer is hidden, choose **Restore Diagnostics**. Inspect the magnetization
in the viewport.

The run can finish before 100 steps when it meets the convergence criterion.
A run that reaches the step limit can complete with convergence still unmet.

```{figure} /_static/images/tutorials/control-room-fem/07-result.png
:alt: Control Room showing the completed Relax stage and the sphere magnetization
:class: fm-ui-figure
:width: 100%

The completed FEM relaxation and its magnetization preview.
```

For the script workflow and additional solver settings, see {doc}`/getting-started/first-fem-simulation`.
