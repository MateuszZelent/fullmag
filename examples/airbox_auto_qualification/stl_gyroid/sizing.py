"""Sample a continuous, locally graded size request on Gmsh's regular grid (nm)."""
import json
import numpy as np


def field_for_chords(gmsh, path, digest, expanded=False, side=64.):
    samples = json.loads(path.with_suffix(".expanded.json" if expanded else ".probes.json").read_text())
    if samples["sha256"] != digest or samples["unit_m"] != 1.0:
        raise ValueError("Probe locations belong to a different surface.")
    # All distances here are in nm. The box and trial constants are explicit.
    axis = np.arange(-32., 33.)
    x, y, z = np.ix_(axis, axis, axis)
    size = np.full((len(axis),)*3, 8.)
    used = 0
    for row in samples["chords"]:
        if row["resolution"] != "candidate":
            continue
        start, end = np.array([row["start_m"], row["end_m"]])*1e9
        delta = end-start
        a, b, c = x-start[0], y-start[1], z-start[2]
        s = np.clip((a*delta[0]+b*delta[1]+c*delta[2])/np.dot(delta, delta), 0., 1.)
        distance = np.sqrt((a-s*delta[0])**2+(b-s*delta[1])**2+(c-s*delta[2])**2)
        target = row["target_m"]*1e9
        core = min(1., 0.70*target)
        request = 0.70*target + 0.32*np.maximum(0., distance-core)
        np.minimum(size, request, out=size)
        used += 1
    if not used or not np.all(np.isfinite(size) & (size > 0)):
        raise ValueError("No usable size field.")
    field_path = path.with_suffix(".expanded.dat" if expanded else ".sizes.dat")
    if side > 64.:
        # Extend the 64 nm pilot field into the added air at bounded growth.
        halo = int((side-64.)/2)
        a = np.maximum(np.abs(np.arange(-side/2,side/2+1))-32., 0.)
        u,v,w = np.ix_(a,a,a)
        distance = np.sqrt(u*u+v*v+w*w)
        size = np.minimum(8., np.pad(size, halo, mode="edge")+0.32*distance)
        field_path = field_path.with_suffix(".selected.dat")
    with field_path.open("wb") as stream:
        np.array([-side/2]*3 + [1.]*3, dtype="=f8").tofile(stream)
        np.array(size.shape, dtype="=i4").tofile(stream)
        size.astype("=f8", copy=False).tofile(stream)
    field = gmsh.model.mesh.field
    tag = field.add("Structured")
    field.setNumber(tag, "TextFormat", 0)
    field.setString(tag, "FileName", str(field_path.resolve()))
    field.setAsBackgroundMesh(tag)
    print("Requests", used, "range (nm)", size.min(), size.max(), flush=True)
