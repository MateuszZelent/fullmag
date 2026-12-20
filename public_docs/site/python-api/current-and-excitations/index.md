---
title: Current and Excitations
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
last_updated: 2026-11-26
reviewed_revision: 752450f8d259ab97c76c36fe666d5474b02abe9a
---

(public-docs-python-api-current-and-excitations-root)=
# Current and Excitations

Use {doc}`prescribed-current` when the current density is known. To calculate how current flows between contacts, use {doc}`current-transport`.

For an applied field, choose the area with {doc}`regional-field-drive`
and the waveform with {doc}`rf-drive`. To model the field from a conductor,
start with a {doc}`microstrip <microstrip-antenna>` or a
{doc}`coplanar waveguide <cpw-antenna>`.

```{toctree}
:maxdepth: 1

current-transport
prescribed-current
regional-field-drive
rf-drive
microstrip-antenna
cpw-antenna
```
