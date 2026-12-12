---
title: Documentation changelog
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
source_of_truth: git-history
orphan: true
---

(public-docs-documentation-changelog)=
# Documentation changelog

## Two change histories

Choose **Documentation** for the last 80 changes to the site and its checks.
Choose **GitHub / all changes** for the last 40 repository changes. Each tab
shows the date of its newest entry. **Last changes** at the top of this page
refers only to the changelog file.

```{documentation-changelog-tabs}
:documentation-limit: 80
:code-limit: 40
:show-paths:
```

<div class="fm-changelog-page-links">
  <a class="fm-changelog-page-link" href="../version-changes/index.html">Open the Sphinx version-change report</a>
</div>

## Changes to the guides

```{versionchanged} development
**December 2026.** The {doc}`FEM eigensolve tutorial <../tutorials/eigensolve>`
starts with a periodic strip. It shows how to check the modes and choose
between linear response, finite-amplitude orbits, Floquet stability and
a dispersive eigenproblem. The {doc}`qualification tables <../validation/qualification-status>`
list the available engines, devices and precision for each calculation.
```

```{versionchanged} development
**7 December 2026.** Added the 60 frozen-spin checks (PR #686), thermal noise
in magnetic tunnel junctions (PRs #681, #683 and #687), and the GPU Floquet
and Oersted field tests (PR #688). The {doc}`µMAG results <../validation/mumag-standard-problems>`
now include mesh refinement for Standard Problem 5 and the remaining
discrepancies in Standard Problem 4 (PR #689).
```

```{versionchanged} development
**6 December 2026.** Recorded the 16 tested relaxation configurations
(`FM-RELAX-017`), the limits on multilayer CUDA runs and the first FEM GPU
switching traces for Standard Problem 4. Added Valet–Fert transport,
the MgO barrier model and granular materials for magnetic tunnel junctions
(PRs #670 and #674).
```

```{versionchanged} development
**5 December 2026.** The {doc}`piezoelectric and nonlinear examples <../examples/magnetoelastic/v22-piezo-nonlinear/index>`
cover SAW–FMR, Taylor–Hood modes, compliant interfaces and finite strain.
The validation tables describe the GPU test setup (PR #660) and the cases
tested in `G12` and `G13` (PRs #661 and #662).
```

```{versionchanged} development
**3–4 December 2026.** Added {doc}`magnetoelastic examples <../examples/magnetoelastic/index>`
for elastic waves, magnon–polaron modes and driven resonators, with the
`G1`–`G11` test results (PRs #631, #636 and #652). The material guide
explains how to reuse crystal properties in Python and Control Room (PR #639).
```

```{versionchanged} development
**November 2026.** Updated the installation, Control Room and Python guides
and added CPU and GPU comparisons to the methods and validation sections.
```

```{versionadded} development
**October 2026.** Added separate histories for site changes and all repository
changes, plus a Sphinx report of additions, changes, deprecations and removals.
```
