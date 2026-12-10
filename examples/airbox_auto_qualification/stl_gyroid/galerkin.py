"""Independent Robin correction check via tensor-product Legendre–Galerkin.

Coordinates are xi=x/a, a=L/2. The weak form is grad-grad + 2*surface mass.
Boundary loads use one centroid per original triangle, without charge deposition.
"""
from pathlib import Path
import json
import numpy as np
from numpy.polynomial.legendre import leggauss, legvander, legder, legval
from scipy.spatial.distance import cdist
from larger import ROOT, SIDES, load_case


def basis(x, degree):
    norm = np.sqrt(np.arange(degree+1)+0.5)
    values = legvander(x, degree)*norm
    derivatives = legval(x,legder(np.eye(degree+1))).T*norm
    return values, derivatives


def solution(degree, nq, loads, points):
    grid, weights = leggauss(nq)
    b, db = basis(grid, degree)
    endpoints, _ = basis(np.array([-1.,1.]),degree)
    stiffness = db.T @ (weights[:,None]*db)+2.*endpoints.T @ endpoints
    spectrum, rotate = np.linalg.eigh(stiffness)
    assert np.all(spectrum>0)
    weighted = weights[:,None]*(b @ rotate)
    edge = endpoints @ rotate
    rhs = np.zeros((degree+1,)*3)
    for axis in range(3):
        for k, sign in enumerate((-1,1)):
            points_face = np.empty((nq,nq,3))
            points_face[:,:,axis] = sign
            tangential = [i for i in range(3) if i!=axis]
            points_face[:,:,tangential[0]] = grid[:,None]
            points_face[:,:,tangential[1]] = grid[None,:]
            f = loads(points_face.reshape(-1,3),axis,sign).reshape(nq,nq)
            projected = weighted.T @ f @ weighted
            rhs += np.moveaxis(edge[k,:,None,None]*projected[None,:,:],0,axis)
    u = rhs/(spectrum[:,None,None]+spectrum[None,:,None]+spectrum[None,None,:])
    basis_pts = [basis(p,degree) for p in points.T]
    gradient = np.empty_like(points)
    for axis in range(3):
        a,b,c = [pair[int(i==axis)] @ rotate for i,pair in enumerate(basis_pts)]
        gradient[:,axis] = np.einsum("ijk,pi,pj,pk->p",u,a,b,c,optimize=True)
    return gradient


def manufactured():
    pts = np.random.default_rng(4747).uniform(-.95,.95,size=(40,3))
    def load(xyz,axis,sign):
        x,y,z = xyz.T
        grad = [np.ones(len(x)),z,y]
        return sign*grad[axis]+2.*(x+y*z)
    gradient = solution(8,12,load,pts)
    exact = np.column_stack([np.ones(len(pts)),pts[:,2],pts[:,1]])
    error = float(np.abs(gradient-exact).max())
    if error > 1.e-10:
        raise ValueError(f"Manufactured gradient error: {error}")
    return error


def reference_robin(source, half_side):
    locations = source.centers/half_side
    weights = source.q/(4.*np.pi*half_side)
    def boundary(points, axis, sign):
        # a H.n - 2 phi, evaluated directly in scaled coordinates.
        result = np.empty(len(points))
        rn = (1.-sign*locations[:,axis])*weights
        for first in range(0,len(points),12):
            region = slice(first,first+12)
            inv = 1./cdist(points[region],locations)
            result[region] = (inv*inv*inv) @ rn-2.*(inv @ weights)
        return result
    return boundary


def rms(v):
    return float(np.sqrt(np.mean((v*v).sum(axis=1))))


def main():
    control = manufactured()
    print("Manufactured maximum absolute gradient error",control,flush=True)
    source, sha, roi = load_case()
    prior = np.load(ROOT/"box-corrections.npz")
    samples = np.concatenate(list(roi.values()))
    groups = np.cumsum([len(v) for v in roi.values()])[:-1]
    report = dict(sha256=sha, manufactured_max_error=control, variants={})
    arrays = {}
    for degree, nq in [(7,10),(13,17)]:
        cases = {}
        for side in SIDES:
            half = side*0.5e-9
            harmonic = -solution(degree,nq,reference_robin(source,half),samples/half)/half
            rows = {}
            for name,field in zip(roi,np.split(harmonic,groups),strict=True):
                key = name+"_"+str(side)
                arrays[key+"_p"+str(degree)] = field
                rows[name] = dict(correction_rms_Apm=rms(field), difference_to_FV_Apm=rms(field-prior[key]))
                if degree==13:
                    rows[name]["difference_to_p7_Apm"] = rms(field-arrays[key+"_p7"])
            cases[side] = rows
            print(degree,side,"channel RMS, delta FV",rows["channel"],flush=True)
        for side in SIDES:
            for name in roi:
                key = name+"_"+str(side)+"_p"+str(degree)
                start = name+"_120_p"+str(degree)
                cases[side][name]["from_120_rms_Apm"] = rms(arrays[key]-arrays[start])
        report["variants"][degree] = cases
        np.savez_compressed(ROOT/"spectral-corrections.npz",**arrays)
        (ROOT/"galerkin.json").write_text(json.dumps(report,indent=2,allow_nan=False)+"\n")


if __name__ == "__main__":
    main()
