---
title: Set and Compare Magnetic Textures in Control Room
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-tutorials-control-room-magnetic-textures)=
# Set and Compare Magnetic Textures in Control Room

Use the same magnetic disk to compare a uniform initial state with a vortex. In a new **FDM simulation**, create a cylinder named `Disk` with **Radius 80 nm** and **Height / thickness 10 nm**. Assign permalloy using the material steps in {doc}`control-room-fdm-relaxation`.

## 1. Set a uniform direction

1. Open **Objects → Disk → Magnetic Texture** in the **Model** tree.
2. Select **Uniform** in the preset gallery and enter **(0, 1, 0)** under **Direction**.
3. Choose **Apply Texture**. The assigned initial magnetization points along +Y throughout the disk.

```{figure} /_static/images/tutorials/control-room-magnetic-textures/01-uniform.png
:alt: Magnetic Texture Inspector showing a uniform preset on a perforated film
:class: fm-ui-figure
:width: 100%

Control Room showing the same uniform preset on the perforated-film example.
```

## 2. Replace it with a vortex

1. In the same Inspector, select **Vortex** and set **Texture plane** to **XY**.
2. Set **Circulation** to **CCW (+1)**, **Core polarity** to **Up (+1)**, and **Core radius** to **15 nm**.
3. Choose **Apply Texture**. View the disk along Z with the orientation cube to inspect the in-plane circulation and the core.

```{figure} /_static/images/tutorials/control-room-magnetic-textures/02-vortex.png
:alt: Vortex selected in the Analytical preset gallery, displayed on a perforated film
:class: fm-ui-figure
:width: 100%

Vortex in the preset gallery on the perforated-film example.
```

```{figure} /_static/images/tutorials/control-room-magnetic-textures/03-disk-patterns.png
:alt: Top-view sketches of a disk with uniform arrows along Y and circulating arrows around an upward vortex core
:width: 100%

Expected directions on the disk seen along +Z. The dot indicates the +Z magnetization at the vortex center. The arrows illustrate the presets.
```

## 3. Use the texture in a study

The active preset supplies the initial condition for the first physical stage. Record its parameters before comparing Relax results. Start both runs from the same material, geometry, mesh, and interactions if the comparison is intended to isolate the effect of the texture.

See {doc}`/python-api/magnets-and-textures/preset-textures` for the parameter conventions and other presets.
