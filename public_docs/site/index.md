---
title: FullMag documentation
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
source_of_truth: readme.md
---

(public-docs-root)=
# FullMag

<div class="fm-home-masthead">
  <div class="fm-home-masthead__brand">
    <img src="https://raw.githubusercontent.com/MateuszZelent/fullmag/master/docs/fullmag-logo-traced-optimized.svg" alt="FullMag logo" loading="lazy" />
    <p class="fm-home-eyebrow">Finite-difference and finite-element micromagnetics</p>
  </div>
  <div class="fm-home-masthead__authors">
    <p class="fm-home-label">Authors</p>
    <p><strong>Dr Mateusz Zelent</strong><br />RPTU Kaiserslautern-Landau</p>
    <p><strong>Dr Mateusz Gołębiewski</strong><br />Adam Mickiewicz University, Poznań</p>
    <p><strong>Uladzislau Makartsou</strong><br />Adam Mickiewicz University, Poznań</p>
    <p><strong>Prof. Philipp Pirro</strong><br />RPTU Kaiserslautern-Landau</p>
  </div>
  <div class="fm-home-masthead__funding">
    <svg viewBox="0 0 54 36" role="img" aria-label="European Union flag" xmlns="http://www.w3.org/2000/svg">
      <rect width="54" height="36" rx="2" fill="#003399" />
      <defs>
        <polygon id="fm-masthead-eu-star" points="0,-1.65 0.37,-0.51 1.57,-0.51 0.60,0.20 0.97,1.33 0,0.63 -0.97,1.33 -0.60,0.20 -1.57,-0.51 -0.37,-0.51" fill="#FFCC00" />
      </defs>
      <use href="#fm-masthead-eu-star" transform="translate(27.00, 7.50)" />
      <use href="#fm-masthead-eu-star" transform="translate(32.25, 8.91)" />
      <use href="#fm-masthead-eu-star" transform="translate(36.09, 12.75)" />
      <use href="#fm-masthead-eu-star" transform="translate(37.50, 18.00)" />
      <use href="#fm-masthead-eu-star" transform="translate(36.09, 23.25)" />
      <use href="#fm-masthead-eu-star" transform="translate(32.25, 27.09)" />
      <use href="#fm-masthead-eu-star" transform="translate(27.00, 28.50)" />
      <use href="#fm-masthead-eu-star" transform="translate(21.75, 27.09)" />
      <use href="#fm-masthead-eu-star" transform="translate(17.91, 23.25)" />
      <use href="#fm-masthead-eu-star" transform="translate(16.50, 18.00)" />
      <use href="#fm-masthead-eu-star" transform="translate(17.91, 12.75)" />
      <use href="#fm-masthead-eu-star" transform="translate(21.75, 8.91)" />
    </svg>
    <div>
      <p class="fm-home-label">EU Horizon Europe · MSCA</p>
      <p>Funded by the <strong>European Union</strong> under <strong>HORIZON-MSCA-2024-PF-01</strong>, Grant Agreement No. <strong>101208951 (CNMA)</strong>.</p>
      <p><a href="acknowledgements/index.html">Acknowledgements &amp; citations →</a></p>
    </div>
  </div>
</div>

<div class="fm-home-intro">
  <h2>Simulate a magnetic film, follow its motion or find its resonances.</h2>
  <p>Build a model in Python or Control Room. Choose a regular grid for finite differences (FDM) or a mesh that follows the sample boundary for finite elements (FEM). Start with a film relaxation, then inspect the magnetization or calculate a spin-wave spectrum.</p>

  <div class="fm-home-actions">
    <a class="fm-home-action fm-home-action--primary" href="getting-started/index.html">Getting started</a>
    <a class="fm-home-action" href="tutorials/eigensolve.html">Eigenmodes and dispersion</a>
    <a class="fm-home-action" href="tutorials/index.html">Tutorials</a>
    <a class="fm-home-action" href="getting-started/interactive-python.html">Live Python (REPL)</a>
    <a class="fm-home-action" href="frontend/index.html">Control Room</a>
    <a class="fm-home-action" href="backend/index.html">Physics and solvers</a>
    <a class="fm-home-action" href="python-api/index.html">Python API</a>
    <a class="fm-home-action" href="examples/index.html">Examples</a>
    <a class="fm-home-action" href="validation/index.html">Validation</a>
    <a class="fm-home-action" href="acknowledgements/index.html">Acknowledgements &amp; EU Grant</a>
    <a class="fm-home-action" href="changelog/index.html">Changelog</a>
    <a class="fm-home-action" href="https://fullmag.mzelent.pl/">FullMag website</a>
    <a class="fm-home-action" href="https://github.com/MateuszZelent/fullmag">GitHub</a>
  </div>
</div>

```{figure} /_static/images/ui/control-room-workspace-overview.png
:alt: FullMag Control Room Workspace Overview
:class: fm-ui-figure
:width: 100%

Control Room shows the model tree, the magnetization field and the settings for the selected object.
```

```{toctree}
:hidden:
:maxdepth: 5

getting-started/index
tutorials/index
frontend/index
backend/index
python-api/index
examples/index
validation/index
acknowledgements/index
```

## Choose a starting point

| I want to… | Start here |
|---|---|
| Write a study or start the solver | {doc}`getting-started/installation` |
| Compare the same film on a grid and a mesh | {doc}`getting-started/first-fdm-simulation` and {doc}`getting-started/first-fem-simulation` |
| Change a field from a notebook | {doc}`getting-started/interactive-python` |
| Compute spin-wave modes or a nonlinear response | {doc}`tutorials/eigensolve` |
| Compare eigenfrequencies with a pulse spectrum | {doc}`tutorials/control-room-magnonic-crystal-fmr` |
| Model a film on an elastic substrate | {doc}`examples/magnetoelastic/index` |
| Check whether a model runs on my GPU | {doc}`getting-started/choosing-a-solver` and {doc}`validation/qualification-status` |

The [Python package](https://pypi.org/project/fullmag/) lets you create a study
locally. A running FullMag instance performs the calculation. Check the
{doc}`run record <architecture/provenance>` for the mesh, solver and device
used to produce a result.

## Funding & European Union grant acknowledgement

<div class="fm-eu-grant-card">
  <div class="fm-eu-grant-card__flag" aria-label="European Union emblem">
    <svg viewBox="0 0 54 36" role="img" aria-label="European Union flag: twelve golden stars on a reflex blue field" xmlns="http://www.w3.org/2000/svg">
      <rect width="54" height="36" rx="2" fill="#003399" />
      <defs>
        <polygon id="fm-home-eu-star" points="0,-1.65 0.37,-0.51 1.57,-0.51 0.60,0.20 0.97,1.33 0,0.63 -0.97,1.33 -0.60,0.20 -1.57,-0.51 -0.37,-0.51" fill="#FFCC00" />
      </defs>
      <use href="#fm-home-eu-star" transform="translate(27.00, 7.50)" />
      <use href="#fm-home-eu-star" transform="translate(32.25, 8.91)" />
      <use href="#fm-home-eu-star" transform="translate(36.09, 12.75)" />
      <use href="#fm-home-eu-star" transform="translate(37.50, 18.00)" />
      <use href="#fm-home-eu-star" transform="translate(36.09, 23.25)" />
      <use href="#fm-home-eu-star" transform="translate(32.25, 27.09)" />
      <use href="#fm-home-eu-star" transform="translate(27.00, 28.50)" />
      <use href="#fm-home-eu-star" transform="translate(21.75, 27.09)" />
      <use href="#fm-home-eu-star" transform="translate(17.91, 23.25)" />
      <use href="#fm-home-eu-star" transform="translate(16.50, 18.00)" />
      <use href="#fm-home-eu-star" transform="translate(17.91, 12.75)" />
      <use href="#fm-home-eu-star" transform="translate(21.75, 8.91)" />
    </svg>
  </div>
  <div class="fm-eu-grant-card__body">
    <p class="fm-home-eyebrow">Horizon Europe · MSCA Postdoctoral Fellowship</p>
    <p><strong>Mateusz Zelent</strong> acknowledges funding from the European Union's Horizon Europe programme under <strong>HORIZON-MSCA-2024-PF-01</strong>, Marie Skłodowska-Curie Grant Agreement No. <strong>101208951 (CNMA)</strong>.</p>
    <p class="fm-eu-grant-card__disclaimer">Funded by the European Union. Views and opinions expressed are however those of the author(s) only and do not necessarily reflect those of the European Union or the European Research Executive Agency (REA). Neither the European Union nor the granting authority can be held responsible for them.</p>
  </div>
</div>

## Software and references

See {doc}`acknowledgements/index` for the micromagnetic packages, numerical
libraries and research papers that informed FullMag.

## Citation

Cite [FullMag on Zenodo](https://doi.org/10.5281/zenodo.24697660) in every publication that
uses FullMag or a fork. Report the release or commit you used and cite the fork as well, if applicable.
See {doc}`acknowledgements/index` for the full reference and BibTeX.
