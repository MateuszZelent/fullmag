---
title: Refine a Woodpile crossing
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-frontend-meshing-woodpile)=
# Refine a Woodpile crossing

Two layers of three perpendicular rods give nine crossings. Use one
crossing to test a smaller element size before applying it to every
crossing. The example uses solid rods with an elliptical cross-section
and rounded ends.

## Create the geometry

In an FEM study, choose **Geometry → Woodpile**. The geometry requires
OpenCASCADE support. Choose **Solid 3 × 3** and check the draft.

| Parameter | Value |
|---|---|
| Layers, rods per layer | 2, 3 |
| Total length, in-plane pitch | 300 nm, 90 nm |
| Horizontal radius, half-height | 30 nm, 10 nm |
| Axis spacing, penetration | 18 nm, 2 nm |
| Shell thickness, lateral stagger | 0 nm, 0 nm |

**Penetration** is twice the half-height minus the axis spacing. Editing
it moves the layers by changing their spacing. At 2 nm penetration,
the outer profiles overlap over a square about 26.15 nm wide at the
midplane, with an area of 684 nm² per crossing. These are geometric
reference values. For a shell they describe only the outer envelopes.

Choose **Union** for a continuous body. **Partition** keeps internal
divisions and assigns the common volume to the first rod in layer and
rod order. **Separate** requires a gap. These choices do not assign
materials or magnetic coupling. Save the geometry and assign material
and physics separately.

## Test one crossing

1. On the saved object, choose **Open local mesh rules** or open
   **Mesh → Refinement & Fields**. In the 3D viewport choose **Layers**
   0 / 1 and **Crossing** `L0:R1/L1:R1`. Layer and rod numbers start at
   zero. This is the central crossing.
2. Select **Refine one** or click its marker. Name the rule *Center*.
   Check **Geometry state** is **Overlap**, choose **Zone → Core** and
   try **Max size** 2 nm with **Transition** 6 nm. Adjust the background
   and minimum size if necessary.
3. Choose **Apply**. Under **Policy & Strategy**, choose **Build Domain
   from Selection**. The build covers all participating objects and air.
4. Open **Mesh → Realized Size Fields**. Find the crossing ID under
   **Local measurements**. Check coverage, element counts and the
   distribution of longest edges. Return to the rule and
   {doc}`pin a section <quality-and-reports>` through the crossing.
5. Keep the same rule, geometry and zone. Try a smaller maximum size
   and rebuild. Compare the section and local measurements before
   deciding whether to extend the rule. The example sizes are trial
   values. Verify convergence of the physical quantity you need.

**Core** places a sphere at the crossing. **Rim** follows the border of
the nominal square overlap at the midplane, with an adjustable band
thickness. **Air** restricts the crossing neighbourhood to the airbox.
Check the air count if you want to resolve a gap. A core selection
can include both magnetic material and air.

## Expand to more crossings

Choose **Refine layer pair** or Shift-click a marker to add a **Layer
pairs** rule. Set **First layer** to 0 for layers 0 and 1, or leave
it blank to include every adjacent pair. Disable the first test rule
if you want to measure the effect of this new rule alone.

With the layer rule selected, choose a crossing and use **Exclude** or
**Include**. Alt-clicking its marker toggles that exception. Under
**Crossing exceptions**, enter an ID and choose **Override size** to
give that crossing a different maximum. **Reset** returns it to the
layer rule. Excluding one crossing from the 3 × 3 pair leaves eight
selected. A separate rule can still refine the excluded location.

The viewport shows the current layer pair. Above 64 rods per layer,
**Preview row** limits the displayed markers to one row. The layer rule
still covers the whole pair. Use the crossing list to disambiguate
markers that overlap on screen. Check **Expected targets** for the full
rule and verify coverage after building.

## Compare different penetrations

Open **Penetration series** in the Woodpile geometry editor. Enter up
to 100 space-separated depths in nm, for example `-1 0 0.5 1 2 4`.
For the solid example, compare these three rows.

| Depth | Contact | Overlaps / adjacent rod pairs | Next action |
|---|---|---|---|
| −1 nm | Gap | 0 / 9 | Check the air between rods. |
| 0 nm | Tangent | 0 / 9 | Choose a gap or positive penetration. A point contact is singular and cannot be built. |
| 2 nm | Overlap | 9 / 9 | Compare the neck with the nominal midplane area. |

Expand **Rule hits** to see how many crossings each saved, enabled
crossing or layer rule selects. **Rebind** means the contact state has
changed. **Missing target** means an ID or exception falls outside the
selection. Click a valid depth to edit the geometry draft. This changes
the vertical period as well as penetration. The table previews geometry
and saved rules without running a mesh build or solve.

For hollow rods, **Inner contact** tracks the cores separately. A 350 nm
half-height with a 30 nm wall gives a core tangency at 640 nm axis spacing.
At 650 nm the outer shapes still overlap, while the two cores have separated.
Choose **Rebind contact** to accept the current geometry for this rule.

After a change from overlap to gap or back, review **Geometry state**,
**Zone** and the crossing IDs on each affected rule. Reassign or disable
the rule before rebuilding. Confirm the geometry and build each case
separately. Check mesh convergence at each depth so that a change in
resolution does not obscure the effect of changing the geometry.

## Inspect a hollow structure

**Shell · 2 layers**, **Shell · 4 layers** and **Shell · 8 layers** use
three rods per layer and a 30 nm wall. The eight-layer example has
24 rods and 63 adjacent crossings. The presets are finite reconstructions.
Check the dimensions and material against your sample. The viewport
previews the outer envelope. Inspect a section of the built volume
to verify the hollow interior.

Choose **Shell wall** and set **Elements through thickness** to request
a size based on wall thickness divided by this count. The smaller of
that size and **Max size** applies. Use a line probe to check the actual
number of cells crossed. An unstructured mesh can produce different
counts along different lines. **End caps** selects both ends of each
rod on a chosen layer or on all layers when the layer is blank.

Check both surfaces at the rounded ends. In an eight-layer reconstruction
with a 60 nm background and a 30 nm target at all 63 crossings, every
sampled thickness was within 3 nm of nominal. The inner surface still
missed its intended position by up to 3.019 nm. Adding a 30 nm **End
caps** rule on all layers reduced that error to 1.07 nm across the same
216 probes. Compare the air and body counts before keeping both rules.
In this example a global 30 nm mesh needed fewer total nodes.

The editor accepts up to 2,500 rods. Large structures can reach memory
or meshing limits well before that count. Keep the pitch larger than
the horizontal diameter, keep crossings clear of the end caps and
avoid tangency of either the outer surfaces or the inner cores.
For more than two layers, axis spacing must exceed the half-height
to prevent overlap of nonadjacent layers.

## Source-code index

| Repository path | Stable symbol | Responsibility |
|---|---|---|
| `apps/control-room/src/modules/inspector/inspectors/objects/geometry/WoodpileFields.tsx` | `WoodpileFields` | Geometry inputs, presets and series |
| `apps/control-room/src/shared/domain/geometry/woodpile.ts` | `woodpileMetrics` | Contact geometry and nominal dimensions |
| `apps/control-room/src/shared/domain/mesh/woodpileSeries.ts` | `woodpilePenetrationSeries` | Preview of saved rule selections |
| `apps/control-room/src/modules/viewport-3d/layers/LocalMeshLayer.tsx` | `LocalMeshToolbar` | Crossing selection and exclusions |
