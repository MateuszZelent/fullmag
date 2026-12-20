---
title: Control Room
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-frontend-control-room-root)=
# Control Room

Build the model in **Model**, choose what to compute in **Study**, then
inspect the output in **Results**. The Inspector shows settings for the
item you select. Use **Apply** to save a draft to the scene. Building
the mesh and running the study are separate steps.

```{image} /_static/images/ui/control-room-workspace-overview.png
:alt: FullMag Control Room v2 dark Catppuccin Mocha workspace layout
:align: center
:width: 100%
```

## Sessions and appearance

Open **Home** to see your other sessions. A simulation keeps running
when you switch tabs. If several FullMag instances are open, check the
host and port before editing a study or connecting from Python.

The **Mocha** and **Latte** themes change the workspace colours.

```{image} /_static/images/ui/control-room-light-latte-overview.png
:alt: FullMag Control Room v2 light Catppuccin Latte workspace layout
:align: center
:width: 100%
```

```{image} /_static/images/ui/multi-instance-session-tabs.png
:alt: Multi-instance session tab strip showing Home, local session, and host port tabs
:align: center
:width: 100%
```

## Where to find a command

| Task | Where to look |
|---|---|
| Find an action by name | Press `Ctrl+Shift+P`. |
| Edit geometry or assign a material | Select the object in **Model** and use its Inspector. |
| Check a mesh or a run | Look in **Jobs** and **Diagnostics**. Read **Problems** and **Logs** if a step fails. |
| Watch a running study | Open **Telemetry** or **Operations** in the footer. |
| Compare spectra and fields | Open a result or start **Analyze Studio** from **Home**. |
| Continue in Python | Choose **File → Save canonical copy as…** to export an editable script. |

```{image} /_static/images/ui/status-bar-footer.png
:alt: Control Room Status Bar and Footer Dock with Telemetry, Operations/Mesh Jobs, Problems, and Logs
:align: center
:width: 100%
```

```{toctree}
:maxdepth: 1

start-screen
ribbon-and-explorer
```
