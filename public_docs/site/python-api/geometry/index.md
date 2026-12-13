---
title: Geometry
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-python-api-geometry-root)=
# Geometry

Start with a {doc}`primitive <primitives>` or {doc}`import a surface <imported-geometry>`.
Position it with a {doc}`transform <transforms>`. To cut a hole, subtract
one shape from another using {doc}`boolean-operations`.

Use {doc}`regions` to give part of an object a different material, mesh
or initial magnetization. Set the surrounding domain separately in
{doc}`universe-and-domain`. The same geometry can be sampled on an FDM
grid or meshed for FEM.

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
