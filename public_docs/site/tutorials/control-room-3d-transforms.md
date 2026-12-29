---
title: Move and Rotate an Object in Control Room
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-tutorials-control-room-3d-transforms)=
# Move and Rotate an Object in Control Room

Place a rectangular box at a precise point in the 3D scene, then turn it
around its center. The unequal side lengths make the change of orientation
visible. The pivot is the point about which the box rotates.

## 1. Create a reference shape

1. In a new simulation, choose **Geometry → Box**.
2. Name the object `Reference box` and set **Region** to `Box region`.
3. Set **Extent X** to **100 nm**, **Extent Y** to **50 nm**, and **Thickness Z** to **30 nm**. Choose **Apply**.
4. Open **Objects → Reference box → Geometry** in the **Model** tree. Select **Placement**.

## 2. Translate the box

Under **Spatial placement & orientation**, enter **(60, −25, 15) nm** in **Center translation** for X, Y, and Z. Choose **Apply**. Use the viewport's axes and the saved values in **Placement** to check the new position.

```{figure} /_static/images/tutorials/control-room-3d-transforms/01-translation.png
:alt: Placement Inspector with translation fields X 60, Y minus 25, Z 15 nm
:class: fm-ui-figure
:width: 100%

After Apply, the new center is recorded in the Placement Inspector.
```

## 3. Rotate about the center

1. Under **Rotation & scale pivot**, select **Centroid**.
2. Under **Rotation (Euler XYZ)**, enter **(0°, 0°, 90°)**. Choose **Apply**.
3. In the viewport toolbar, choose **Camera → Top** and check that the long side now follows Y. Return to an angled view to inspect the box in 3D.

```{figure} /_static/images/tutorials/control-room-3d-transforms/03-rotation.png
:alt: Top view of the reference box after a 90 degree rotation about Z
:class: fm-ui-figure
:width: 100%

The box’s long side now follows Y. The Placement Inspector retains the three translation values.
```

```{figure} /_static/images/tutorials/control-room-3d-transforms/02-poses.png
:alt: Scale drawings from above showing the original box, the translated box, and the box rotated around its new center
:width: 100%

Expected XY footprints. The center stays at (60, −25) nm during the rotation. The center’s Z coordinate remains 15 nm.
```

## 4. Move directly in the viewport

Select the box object in the **Model** tree. Use **Geometry → Move** or choose **Move selected object** in Command Search. Drag an axis handle to translate along that axis. Reopen **Placement** to read the saved coordinates or enter an exact position. Use **Rotation (Euler XYZ)** for the exact turn in this example.

Use **World origin** when the turn should pivot around (0, 0, 0), or **Custom** to enter a particular point. For scripted translations and rotations, see {doc}`/python-api/geometry/transforms`.
