---
title: Geometry
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-python-api-geometry-root)=
# Geometry

Create a shape with a {doc}`primitive <primitives>` or {doc}`import a CAD or mesh file <imported-geometry>`. Use a {doc}`transform <transforms>` to position it. To cut a hole, subtract one shape from another with {doc}`boolean-operations`.

Use {doc}`regions` to assign a different material, mesh or initial magnetization to part of an object. Set the surrounding domain in {doc}`universe-and-domain`. The same geometry can be sampled on an FDM grid or meshed for FEM.

```{toctree}
:maxdepth: 1

primitives
transforms
boolean-operations
imported-geometry
regions
universe-and-domain
auxiliary-geometry
```
