def _open_zarr(path):
    if str(path).lower().endswith(".zarr.zip"):
        return zarr.open(zarr.storage.ZipStore(path, mode="r"), mode="r")
    return zarr.open(path, mode="r")


def _select_zarr_array(root, requested):
    if hasattr(root, "shape"):
        if requested not in (None, "", "array"):
            raise KeyError(requested)
        return "", root
    if requested and requested in root:
        return requested, root[requested]

    def arrays(group, prefix="", depth=0):
        if depth > 8:
            return
        for name, array in group.arrays():
            yield prefix + name, array
        for name, subgroup in group.groups():
            yield from arrays(subgroup, prefix + name + "/", depth + 1)

    candidates = sorted(arrays(root), key=lambda entry: entry[0])
    for name in ((requested,) if requested else ("m_t", "m", "magnetization", "fields/m")):
        for path, array in candidates:
            if path == name or path.endswith("/" + name):
                return path, array
    if requested or not candidates:
        raise KeyError(requested or "No trajectory arrays")
    auxiliary = ("time_s", "t", "time", "times", "coords", "x", "y", "z", "positions", "mean_m", "table")
    data = [(path, array) for path, array in candidates if path.rsplit("/", 1)[-1].lower() not in auxiliary]
    return max(reversed(data), key=lambda entry: (entry[1].ndim, entry[1].nbytes)) if data else candidates[0]


def _stage_field_is_component_major(root, array, array_name):
    order = array.attrs.get("storage_layout")
    if order:
        return order == "soa_component_major"
    stage = array_name.rpartition("/fields/")[0]
    provenance = array.attrs.get("provenance", {})
    return (provenance.get("execution_engine", "").startswith("fem")
            or provenance.get("execution_resolution", {}).get("resolved_execution", {}).get("backend") == "fem"
            or (stage in root and bool(root[stage].attrs.get("topology_fingerprint"))))


def _zarr_time_axis(root, array, array_name, path, verified_dt=None):
    names = ("time_s", "t", "times", "time")
    nt = array.shape[0]
    parent = array_name.rpartition("/")[0]
    stage, sep, quantity = array_name.rpartition("/fields/")
    field_times = array.attrs.get("time_s")
    if isinstance(field_times, list) and len(field_times) == nt:
        return np.asarray(field_times, dtype=np.float64)
    groups = (array_name, parent, stage) if sep else (array_name, parent, "")
    key = lambda group, name: group + "/" + name if group else name
    for group in groups:
        for name in names:
            candidate = root.get(key(group, name)) if hasattr(root, "get") else None
            if candidate is not None and getattr(candidate, "shape", None) == (nt,):
                return np.asarray(candidate, dtype=np.float64)

    def metadata_text(relative):
        if str(path).lower().endswith(".zip"):
            import zipfile
            with zipfile.ZipFile(path) as archive:
                files = [member for member in archive.namelist()
                         if member == relative or member.endswith("/" + relative)]
                return archive.read(files[0]).decode() if len(files) == 1 else None
        file = Path(path) / relative
        return file.read_text() if file.is_file() else None

    import csv
    index_file = array.attrs.get("sample_index_file", "samples.csv")
    if Path(index_file).name == index_file:
        for group in groups:
            text = metadata_text(key(group, index_file))
            if text:
                rows = list(csv.DictReader(text.splitlines()))
                if len(rows) == nt and rows and rows[0].get("time_s") is not None:
                    return np.asarray([row["time_s"] for row in rows], dtype=np.float64)

    for group in dict.fromkeys((stage, "")):
        text = metadata_text(key(group, "continuous/index.jsonl"))
        if not text:
            continue
        rows = [json.loads(line) for line in text.splitlines() if line.strip()]
        prefix = array_name + "/"
        indexed = [(int(row["payload_ref"][len(prefix):]), row["coordinate"]["time_s"])
                   for row in rows
                   if row.get("payload_ref", "").startswith(prefix)
                   and row["payload_ref"][len(prefix):].isdigit()
                   and row.get("coordinate", {}).get("kind") == "physical_time"]
        indexed.sort()
        if len(indexed) == nt and all(index == i for i, (index, _) in enumerate(indexed)):
            return np.asarray([time for _, time in indexed], dtype=np.float64)
        if not sep and len(rows) == nt and all("payload_ref" not in row for row in rows):
            times = [next((row[name] for name in names if name in row), float("nan")) for row in rows]
            if np.all(np.isfinite(times)):
                return np.asarray(times, dtype=np.float64)

    if sep and key(stage, "table") in root:
        table = root[key(stage, "table")]
        if len(table.shape) == 2 and table.shape[0] == nt and table.shape[1] > 0:
            columns = next((table.attrs[k] for k in ("quantities", "table_quantities_json",
                           "table_quantities", "columns") if k in table.attrs), None)
            if columns is None:
                columns = metadata_text(key(stage, "table_quantities_json"))
                if columns is None:
                    columns = metadata_text(key(stage, "table_quantities_json.json"))
            if isinstance(columns, str):
                columns = json.loads(columns)
            column = 0 if columns is None else next(
                (i for i, name in enumerate(columns)
                 if isinstance(name, str) and name.strip().lower() in names), -1)
            if 0 <= column < table.shape[1]:
                return np.asarray(table[:, column], dtype=np.float64)


    def positive_dt(value):
        return isinstance(value, (int, float)) and np.isfinite(value) and value > 0.0

    attrs = [array.attrs]
    group = parent
    while group:
        if group in root:
            attrs.append(root[group].attrs)
        group = group.rpartition("/")[0]
    attrs.append(root.attrs)
    for attributes in attrs:
        for name in ("dt_s", "dt", "time_step_s", "sampling_dt_s", "delta_t_s", "t_sampl", "t_sample"):
            dt = attributes.get(name)
            if positive_dt(dt):
                return np.arange(nt, dtype=np.float64) * dt

    if sep:
        stage_text = metadata_text(key(stage, "manifest.json"))
        run_text = metadata_text("fullmag-run.json")
        run_manifest = Path(path).parent / "fullmag-run.json"
        if run_text is None and run_manifest.is_file():
            run_text = run_manifest.read_text()
        for text in (stage_text, run_text):
            if not text:
                continue
            doc = json.loads(text)
            name = stage.rsplit("/", 1)[-1]
            policy = next((entry for entry in doc.get("stages", [])
                           if (entry.get("stage_id") or entry.get("id")) in (name, name[10:])), doc)
            autosave = policy.get("autosave") or policy.get("sampling", {}).get("stage_autosave") or {}
            field = next((f for f in autosave.get("fields", []) if f.get("quantity") == quantity), {})
            dt = (field.get("every_seconds") or field.get("interval_s") or field.get("schedule", {}).get("interval_s")
                  if "fields" in autosave else autosave.get("every_seconds") or autosave.get("interval_s"))
            if positive_dt(dt):
                return np.arange(nt, dtype=np.float64) * dt

    if not positive_dt(verified_dt):
        import warnings
        warnings.warn("No physical sampling metadata. Assuming 1 ps; frequency scale is unverified.",
                      RuntimeWarning, stacklevel=2)
        verified_dt = 1e-12
    return np.arange(nt, dtype=np.float64) * verified_dt
