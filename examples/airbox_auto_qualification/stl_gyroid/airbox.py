"""Estimate the boundary correction of a uniformly magnetized, finite binary STL.

Integrate panels at ROI probes. For exterior box faces, deposit the centroid
charges on an auxiliary grid with trilinear weights preserving both moments.
Check a sample of those face values by independent triangle quadrature.
"""
from itertools import product
from pathlib import Path
import json
import numpy as np
from scipy.spatial.distance import cdist
from surface import read_stl, surface_data
from fullmag.meshing._magnetostatic_reference import MagnetostaticReference
from fullmag.meshing._airbox_extent import choose_airbox, _boundary_layout

MS = 800000.
M = np.array([MS, 0., 0.])
FACTOR = 1./(4.*np.pi)


class PanelSource:
    def __init__(self, triangles, metadata):
        self.tri = triangles
        points, _, _, _, labels = surface_data(triangles)
        self.points_m = points
        vec = np.cross(triangles[:,1]-triangles[:,0], triangles[:,2]-triangles[:,0])
        area2 = np.linalg.norm(vec, axis=1)
        sign = [np.sign(c["signed_volume_m3"])*(-1)**c["depth"] for c in metadata["components"]]
        self.normal = vec * (np.asarray(sign)[labels]/area2)[:,None]
        self.sigma = self.normal @ M
        self.q = 0.5*area2*self.sigma
        self.centers = triangles.mean(axis=1)
        self.diam = np.linalg.norm(triangles-np.roll(triangles,1,axis=1),axis=2).max(axis=1)
        self.cache = {}
        self.volume = sum(abs(c["signed_volume_m3"])*(-1)**c["depth"] for c in metadata["components"])
        assert abs(self.q.sum()) < 1e-12*np.abs(self.q).sum()
        assert np.linalg.norm(self.q @ self.centers-M*self.volume) < 1e-11*MS*self.volume

    def panels(self, probes):
        key = probes.tobytes()
        if key in self.cache:
            return self.cache[key]
        result = []
        for point in probes:
            far = np.linalg.norm(self.centers-point,axis=1) >= 4.*self.diam
            phi = 0.
            field = np.zeros(3)
            for ordinary in (True, False):
                ids = np.flatnonzero(far == ordinary)
                for offset in range(0,len(ids),12000):
                    idx = ids[offset:offset+12000]
                    pts = np.broadcast_to(point,(len(idx),3))
                    sigma = np.broadcast_to(self.sigma[idx,None],(len(idx),3))
                    if ordinary:
                        _, p, h = MagnetostaticReference._integrate_far_pairs(pts,self.tri[idx],sigma)
                    else:
                        _, p, h = MagnetostaticReference._integrate_duffy_pairs(
                            pts, self.tri[idx], self.normal[idx], sigma, 12)
                    phi += p.sum()
                    field += h.sum(axis=0)
            result.append([phi,*field])
        values = FACTOR*np.asarray(result)
        self.cache[key] = (values[:,0],values[:,1:])
        return self.cache[key]


class GridReference:
    source_budget = 240000000

    def __init__(self, source, step):
        self.source = source
        self.points_m = source.points_m
        self.face_count = len(source.tri)
        self.step = step
        coord = source.centers/step
        indices = np.floor(coord).astype(int)
        fraction = coord-indices
        origin = indices.min(axis=0)
        shape = tuple(indices.max(axis=0)-origin+2)
        q = np.zeros(shape)
        for offset in product((0,1), repeat=3):
            weights = np.prod(np.where(np.array(offset),fraction,1.-fraction),axis=1)
            np.add.at(q,tuple((indices-origin+offset).T),source.q*weights)
        self.positions = (np.argwhere(q != 0.)+origin)*step
        self.weights = q[q != 0.]*FACTOR
        assert np.linalg.norm(self.weights @ self.positions-FACTOR*M*source.volume) < 1e-11*MS*source.volume

    def estimate_work(self, points, quadrature=None):
        return len(points)*len(self.weights)

    def exterior(self, points):
        if self.estimate_work(points) > self.source_budget:
            raise ValueError("Panel grid work budget exceeded")
        phi = np.empty(len(points))
        field = np.empty_like(points)
        for first in range(0,len(points),96):
            region = slice(first,first+96)
            pts = points[region]
            inv = 1./cdist(pts,self.positions)
            phi[region] = inv @ self.weights
            coefficients = (inv*inv*inv)*self.weights
            field[region] = pts*coefficients.sum(axis=1)[:,None]-coefficients @ self.positions
        return phi,field

    def sample(self, points_m, quadrature=None):
        if quadrature == 12:
            return self.source.panels(points_m)
        if quadrature != 8:
            raise ValueError("Unexpected request from the pilot estimator.")
        return self.exterior(points_m)


def relative_error(estimate, reference):
    return float(np.linalg.norm(estimate-reference)/np.linalg.norm(reference))


def estimate(path):
    tri, sha = read_stl(path, 1.)
    meta = json.loads(path.with_suffix(".topology.json").read_text())
    selected = json.loads(path.with_suffix(".probes.json").read_text())
    assert meta["sha256"] == selected["sha256"] == sha
    source = PanelSource(tri, meta)
    probes = {}
    for medium, n in [("wall",24), ("channel",32)]:
        data = [0.5*(np.array(r["start_m"])+r["end_m"]) for r in selected["chords"]
                if r["resolution"]=="candidate" and r["medium"]==medium]
        probes[medium] = np.array(data)[np.linspace(0,len(data)-1,n).astype(int)]
    low, high = source.points_m.min(axis=0), source.points_m.max(axis=0)
    report = dict(sha256=sha, M_Apm=M.tolist(), boundary="robin", roi_m={k:v.tolist() for k,v in probes.items()},
                  atol_Apm=900., rtol=.012, runs=[])
    for step in (2.e-9,1.25e-9):
        ref = GridReference(source, step)
        print("grid nm",step*1e9,"nodes",len(ref.weights),flush=True)
        result = choose_airbox(ref,(low,high),probes,boundary="robin",field_atol=900.,field_rtol=.012)
        item = dict(grid_nm=step*1e9, nodes=len(ref.weights), result=result.report)
        for row in result.report["candidates"]:
            print(row["index"],row["status"],{k:round(v["estimated_rms_Apm"]/v["tolerance_Apm"],4)
                      for k,v in row["roi_errors"].items()}, flush=True)
        if result.report["converged"]:
            row = next(r for r in result.report["candidates"] if r["selected"])
            xyz = _boundary_layout(result.bounds_m,np.array(row["fine_counts"]))[0].points_m
            pts = xyz[np.random.default_rng(9821).choice(len(xyz),48,replace=False)]
            direct = source.panels(pts)
            approx = ref.exterior(pts)
            item.update(side_nm=((result.bounds_m[1]-result.bounds_m[0])*1e9).tolist(),
                        control_points_m=pts.tolist(), relative_phi_error=relative_error(approx[0],direct[0]),
                        relative_H_error=relative_error(approx[1],direct[1]))
            print("selected length, check phi and H",item["side_nm"],item["relative_phi_error"],
                  item["relative_H_error"],flush=True)
        report["runs"].append(item)
        path.with_suffix(".boundary.json").write_text(json.dumps(report,indent=2,allow_nan=False)+"\n")


if __name__ == "__main__":
    estimate(Path(__file__).parent/"gyroid-47.stl")
