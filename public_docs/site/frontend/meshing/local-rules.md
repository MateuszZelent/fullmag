---
title: Local FEM size rules
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-frontend-meshing-local-rules)=
# Local FEM size rules

If a coarse mesh rounds off a narrow neck, start with a small zone around
the neck. Keep the surrounding mesh at its existing size so you can check
the cost and effect of that one change. For rods in adjacent layers, see
{doc}`the Woodpile example <woodpile>`.

## Add a rule

1. Select the object's **Mesh** node. Open **Refinement & Fields → Local
   size rules** and choose **Add rule**. Give the rule a name that will
   still make sense in a build report, such as *Inner bend*.
2. Choose a **Target**. For a manual zone, set **Coordinates** before
   entering its dimensions. **Object** moves and rotates with the object.
   **World** keeps the zone fixed in the scene. The switch changes the
   interpretation of the coordinates, so check the preview after switching.
3. Enter **Max size** and **Transition** in nm. For example, try a 2 nm
   target within a sphere of radius 8 nm and a 6 nm transition to a
   coarser background. Set the applicable minimum element size at or below
   the target. A zero transition requests an abrupt change.
4. Check **Expected targets** and the preview. Choose **Apply** to save
   the object policy. Editing an inherited policy creates a custom one.
   {doc}`Build the shared domain <build-lifecycle>` and inspect
   {doc}`Realized Size Fields <quality-and-reports>`.

Selecting an entry reopens that rule. Its switch disables it while
preserving its parameters. **Duplicate rule** gives the copy a new ID.
**Delete rule**, **Undo rule edit** and **Redo rule edit** operate on the
draft. **Revert** discards all unsaved changes in this panel.

## Choose a target

| Target | When to use it | What to specify |
|---|---|---|
| **Box**, **Sphere**, **Cylinder** | A known volume around a notch, pore or group of defects | Center and full box dimensions, or radius and, for a cylinder, axis and height |
| **Point** | An isolated tip or a defect located in the viewport | Center and the radius of the neighbourhood |
| **Edge** | A strip along a straight segment | Start, end and radius around the segment |
| **CAD selection** | A body, face, curve or vertex from the current CAD geometry | Entity level, selection, size limits and transition |
| **Surface patch** | A small part of a face | Center, normal, radius and optional thickness |
| **Object** | A different target throughout one body | The object that owns the rule |
| **Region** | A saved portion of one object | An enabled box, sphere or cylinder region on the owner |
| **Object pair** | A shared interface or one close approach | Second object and, for a local contact or gap, an anchor |
| **Crossing**, **Layer pairs** | One Woodpile crossing or a repeated pattern | Crossing ID or first layer, contact state, zone and exceptions |
| **End caps**, **Shell wall** | Woodpile ends or a thin shell | Optional layer and radius for the ends, or wall thickness and desired resolution |

A manual patch or edge uses the coordinates you supply. Check it after
editing the underlying shape. A spatial zone may include both a magnet
and nearby air. Choose **Object**, **Region** or an air-specific crossing
when the domain matters.

**Convert manual boxes** appears when the policy contains compatible
manual Box fields. It converts the eligible boxes together and preserves
the other fields. A box that also prescribes an outside size may need
to stay in its original form. Review the draft before applying it.

## Work in the 3D viewport

Keep **Local size rules** open. The preview shows the selected rule and,
where available, its transition. The following gestures work away from
Woodpile crossing markers. Picking uses visible surfaces of the object
whose policy is open. Other objects, the Airbox, the transform handles
and hidden parts are ignored. Rebuild stale mesh parts before picking
on them. If two objects overlap, first choose the intended owner in the tree.

| Gesture | Result |
|---|---|
| Shift-click a surface | Create a **Point** at the nearest surface hit in world coordinates. |
| Shift-Alt-click | Use the farthest surface hit along the same viewing ray. Check the point from another angle. |
| Drag the center of an enabled zone | Move the zone in the plane parallel to the screen. Release to update the draft, or press Escape while dragging to cancel. |
| Hold Ctrl and hover over the surface | Inspect the local upper bounds that the preview can resolve. **Requires build** lists rules the preview cannot evaluate there. |

Use the numeric fields for exact positions. The smallest applicable size
wins where rules overlap. The overlap warning covers matching targets and
boxes or spheres in the same frame. Other intersections can appear during
the build. The cursor readout describes requested sizes. The
{doc}`measurement table <quality-and-reports>` shows the resulting edges.

## Refine CAD entities

Choose **Mesh → Edge** to show CAD curves across the scene in the 3D
viewport. Use the Inspector to select one or more curves, check the
selected count and preview the refinement zone before applying. For a
bore or fillet, choose **Manual** and pick the relevant curves. For a
joint after a Boolean operation, use **Intersection Edges** and exclude
arcs outside the joint you want to resolve. The searchable list also
includes obscured curves.

**All Edges** and **Object Edges** include joins between distinct CAD
faces, even where the faces meet tangentially. Use **Manual** to pick a
parameter seam on a single periodic face.

Choose **Boundary** for a whole face, **Vertex** for a CAD corner and
**Domain** for a solid volume. Changing level clears your manual lists.
Use **Min size**, **Max size**, **Thickness** and **Transition** to
control the local spacing. With **Both**, the rule covers material and
adjacent air along a shared interface. Check applied, skipped and
measured entities in {doc}`Realized Size Fields <quality-and-reports>`
after the build. See {doc}`the Woodpile joint procedure <woodpile>` for
a measured example.

## Refine interfaces and gaps

For an **Object pair**, select **Second object**. An unanchored pair
targets the shared faces. If two objects approach each other in several
places, enable **Limit to one neighborhood**. Set **Center** and
**Radius** around one contact or gap and enter a **Thickness** that
reaches the intended surfaces. Check the result in a cross-section. Gap detection
uses connected tetrahedra with centroids close to both surfaces. If the
patch splits, disappears or includes multiple contacts, reposition or
resize the anchor and rebuild.

For repeated boundaries, open **Material interfaces** when at least two
materials are assigned to magnetic objects. Choose **Second material**,
set **Interface max size** and review **Included objects**. The button
shows how many interface rules it will add. Exclude objects to stay within
4,096 candidate pairs. The build skips pairs without shared faces.
The list captures current whole-object assignments. Repeat the selection
after material changes. Use separate regions for internal grains.

## Start from a computed field

With a current four-node tetrahedral (Tet4) mesh, display the full
magnetization vector field `m` for the object. If several magnetic parts
are listed, choose **Magnetic part**. Select **Refine largest m angle**
or stop an ongoing search with **Cancel angle scan**.

The scan checks neighbouring magnetization directions on tetrahedron
edges. It proposes a static world-space point at the midpoint of the
edge with the largest angle. Review the radius and size before **Apply**.
The rule records the source generation and field revision. It stays at
that position after a new solve. Run the scan again to follow a moving
feature. A large angle alone does not establish a discretization error.

Sampled fields, analysis overlays and incomplete or mismatched mesh and
vector data cannot supply this suggestion. The scan visits all tetrahedra
in the selected part and can take time on large models.

## Estimate the cost

Where a volume is available, **Volume estimate** gives the ratio $V/h^3$ for the selected volume $V$ and target size $h$.
Halving the target size at fixed volume multiplies this estimate by
eight. The estimate omits clipping, transitions and overlap. Actual
tetrahedron counts and memory use depend on the built mesh. Start with
one small selection, then compare element counts before expanding it.

## Source-code index

| Repository path | Stable symbol | Responsibility |
|---|---|---|
| `apps/control-room/src/modules/inspector/panels/mesh-details/LocalRuleEditor.tsx` | `LocalRuleEditor` | Selection, draft edits and conversion |
| `apps/control-room/src/modules/inspector/panels/mesh-details/MaterialPairPicker.tsx` | `MaterialPairPicker` | Material pair selection |
| `apps/control-room/src/modules/viewport-3d/layers/LocalMeshLayer.tsx` | `LocalMeshToolbar` | Viewport controls |
| `apps/control-room/src/modules/viewport-3d/model/localMagnetizationAngle.ts` | `suggestMagnetizationAngle` | Static suggestion from a current field |
| `packages/fullmag-py/src/fullmag/meshing/_local_rules.py` | `install_local_zone` | Spatial size fields |
