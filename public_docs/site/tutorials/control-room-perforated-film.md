---
title: Build a Perforated Film in Control Room
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-tutorials-control-room-perforated-film)=
# Build a Perforated Film in Control Room

Cut three through-holes into a 600 × 320 × 12 nm magnetic film using Boolean Subtract. The example uses an FDM workspace. See {doc}`control-room-fdm-relaxation` for workspace setup and the steps that turn a shape into a Relax study.

## 1. Create the film

1. Open a new **FDM simulation**. Choose **CPU** and **Double (f64)**.
2. Choose **Geometry → Box**. Set **New object name** to `Film` and **Region** to `Film region`.
3. Set **Extent X** to **600 nm**, **Extent Y** to **320 nm**, and **Thickness Z** to **12 nm**.

```{figure} /_static/images/tutorials/control-room-perforated-film/01-film.png
:alt: Geometry Inspector with a box measuring 600 by 320 by 12 nm
:class: fm-ui-figure
:width: 100%

The box draft shows the full volume of the film before cutting.
```

Choose **Apply** to commit the film box.

## 2. Add three cutting cylinders

Choose **Geometry → Cylinder** once for each row. Give each cylinder **Radius** **35 nm** and **Height / thickness** **24 nm**. In **Placement**, set **Center translation x** from the table. Leave Y and Z at **0 nm**. Choose **Apply** after entering each cylinder.

| Object name | Region | X translation |
| --- | --- | ---: |
| `Hole 1` | `Hole 1 region` | −120 nm |
| `Hole 2` | `Hole 2 region` | 0 nm |
| `Hole 3` | `Hole 3 region` | 120 nm |

Each cylinder is longer than the film is thick. It reaches both faces of
the centered film, so subtracting it creates a through-hole.

```{figure} /_static/images/tutorials/control-room-perforated-film/02-cutter.png
:alt: Placement Inspector setting the last cylinder center to 120 nm along X
:class: fm-ui-figure
:width: 100%

The last cutter is translated along X while its axis stays along Z.
```

## 3. Subtract the cylinders

1. In the **Model** tree, select **Film** first.
2. Add all three hole objects to the selection with **Ctrl-click** (**Cmd-click** on macOS), or use **Shift-click** on the last cutter if the four object rows are contiguous. Check that the selected rows are the film and all three cutters.
3. Choose **Boolean Subtract** in Command Search or **Geometry → Subtract A − B** in the ribbon. Expand the film's **Geometry** node to inspect the resulting Difference and its operands.

```{figure} /_static/images/tutorials/control-room-perforated-film/03-selection.png
:alt: Model tree with Film marked A and three cutting cylinders marked B1 through B3
:class: fm-ui-figure
:width: 100%

The A badge marks Film as the base. B1–B3 mark Hole 1–3 as cutters.
```

```{figure} /_static/images/tutorials/control-room-perforated-film/04-difference.png
:alt: The resulting film has three aligned circular openings in the 3D viewport
:class: fm-ui-figure
:width: 100%

The Difference leaves one film object with three through-holes.
```

For this geometry, **4 nm** spacing along X, Y, and Z gives a **150 × 80 × 3** structured grid. Follow the material, texture, and grid steps in {doc}`control-room-fdm-relaxation` to prepare the film for a study. The grid masks describe which cells belong to the perforated body.

See {doc}`/python-api/geometry/boolean-operations` for the corresponding Python operation.
