---
title: Magnets and Textures
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-python-api-magnets-and-textures-root)=
# Magnets and Textures

Set the material and initial magnetization on the {doc}`ferromagnet`. Use `fm.texture.uniform(1, 0, 0)` for a state along $+x$. For a reproducible random texture, supply a fixed seed.

The {doc}`preset catalogue <preset-textures>` includes vortices,
skyrmions, domain walls, spirals and three-dimensional textures.
Check the centre, coordinate frame and thickness before comparing
two textures on different grids.

```{toctree}
:maxdepth: 1

ferromagnet
initial-magnetization
uniform-texture
preset-textures
mumax3-compatibility
```
