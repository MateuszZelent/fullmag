"""Measure existing Ni-28 Tet4 meshes. No Gmsh or solver calls.

python3 -B verify_ni_caps.py Ni-B.fmmt h30/build.fmmt --fmce Ni-28.fmce --check
Both paths are historical FMMT v2 files in metres. --caps-json also validates
the adjacent .json build receipts against the selected pairs of CAD surfaces.
--fmce reconstructs those pairs directly from the sampled CAD geometry.
The NumPy entry point is measure(nodes_m, cells, markers). Results are geometry
diagnostics, independent of the order of the magnetization approximation.
"""
from __future__ import annotations

import argparse
from dataclasses import dataclass
from hashlib import sha256
import itertools
import json
import math
from pathlib import Path
import struct
import sys

import numpy as np
from scipy.sparse import coo_matrix
from scipy.sparse.csgraph import connected_components

TET_EDGES = tuple(itertools.combinations(range(4), 2))
TET_FACES = tuple(itertools.combinations(range(4), 3))
COMPARE = ('core', 'section', 'mid_shell', 'inner_skin', 'outer_skin', 'background')
BATCH = 50000


def require(condition, message):
    if not condition:
        raise ValueError(message)


@dataclass(frozen=True)
class Site:
    layer: int
    rod: int
    sign: int
    transverse: float
    z: float

    @property
    def axis(self):
        return 1 - self.layer % 2

    @property
    def key(self):
        return f'{self.layer}-{"XY"[self.axis]}-{self.rod}-{self.sign}'

    def point(self, axial, u=0., dz=0.):
        p = [0., 0., self.z + dz]
        p[self.axis], p[1-self.axis] = self.sign*axial, self.transverse + u
        return p


def sites():
    for layer in range(8):
        count = 4 - (layer // 2) % 2
        z = (layer//2 - 1.5)*500*math.sqrt(2) + (layer % 2 - .5)*350
        for rod in range(count):
            for sign in (-1, 1):
                yield Site(layer, rod, sign, (rod - (count-1)/2)*1000, z)


def assign(points_nm):
    """Assign the outer 455 nm of each rod once, using fixed physical windows."""
    labels = np.full(len(points_nm), -1, dtype=np.int16)
    for k, site in enumerate(sites()):
        s = site.sign*points_nm[:, site.axis]
        u = points_nm[:, 1-site.axis] - site.transverse
        z = points_nm[:, 2] - site.z
        chosen = (s >= 1700) & (s <= 2155.01) & (abs(u) <= 155.01) & (abs(z) <= 380.01)
        require(not np.any(labels[chosen] >= 0), 'ambiguous rod end')
        labels[chosen] = k
    far = np.max(np.abs(points_nm[:, :2]), axis=1) >= 1700
    require(np.array_equal(labels >= 0, far), 'unassigned end or incompatible Ni-28 geometry')
    return labels


def zones(points_nm, site):
    """Input rows belong to site. Section and mid_shell are overlapping summaries."""
    s = site.sign*points_nm[:,site.axis]
    u = points_nm[:,1-site.axis]-site.transverse
    dz = points_nm[:,2]-site.z
    r2 = np.maximum(0., s-2000)**2 + u**2
    # Interpolate both CAD semi-axes. This is not a normal-distance coordinate.
    middle = ((r2/135**2 + (dz/360)**2 >= 1.) &
              (r2/145**2 + (dz/370)**2 <= 1.))
    return dict(core=s >= 2000, section=s >= 1900, mid_shell=(s >= 2000) & middle,
                transition=(s >= 1880) & (s < 2000), background=(s >= 1700) & (s <= 1800))


def validate(nodes_m, cells, markers):
    require(nodes_m.ndim == 2 and nodes_m.shape[1] == 3 and np.isfinite(nodes_m).all(),
            'invalid coordinates')
    require(cells.ndim == 2 and cells.shape[1] == 4 and len(cells) and
            np.issubdtype(cells.dtype, np.integer), 'expected Tet4 cells')
    require(cells.min() >= 0 and cells.max() < len(nodes_m), 'invalid vertex index')
    require(len(nodes_m)**3 <= np.iinfo(np.int64).max, 'mesh too large for packed face keys')
    require(markers.shape == (len(cells),) and np.issubdtype(markers.dtype, np.integer)
            and len(np.unique(markers)) == 2 and markers.min() == 0,
            'expected air and one positive Ni marker')


def decode(buf):
    require(len(buf) >= 64 and buf[:8] == b'FMMT\x02\x01\0\0', 'expected FMMT v2')
    n,t,f,nt,nf,mt,mf,pos,gt,gf = struct.unpack_from('<10I',buf,8)
    require(n and t and f and (nt,nf,mt,pos) == (4*t,3*f,t,64) and
            mf in (0,f) and gt in (0,t) and gf in (0,f), 'invalid FMMT header')

    def block(count, dtype='<u4'):
        nonlocal pos
        pos = (pos+7) & ~7
        a = np.frombuffer(buf,dtype=dtype,offset=pos,count=count)
        pos += a.nbytes
        return a

    nodes = block(3*n,'<f8').reshape(n,3)
    require((block(t) == 1).all() and (block(t+1) == np.arange(t+1)*4).all(), 'expected Tet4 CSR')
    cells = block(nt).reshape(t,4)
    require((block(f) == 1).all(), 'expected Tri3 facets')
    block(f)
    require((block(f+1) == np.arange(f+1)*3).all() and block(nf).max() < n, 'invalid Tri3 CSR')
    markers = block(mt)
    block(mf)
    for length in (gt,gf):
        if length:
            block(length,'<u8')
    require(pos == len(buf), 'unexpected FMMT length')
    validate(nodes, cells, markers)
    return nodes, cells, markers


def metrics(nodes_nm, cells):
    h, volume, quality = (np.empty(len(cells)) for _ in range(3))
    for start in range(0,len(cells),BATCH):
        sl = slice(start,start+BATCH)
        p = nodes_nm[cells[sl]]
        d = p[:,1:]-p[:,:1]
        volume[sl] = np.einsum('ij,ij->i',d[:,0],np.cross(d[:,1],d[:,2]))/6
        lengths2 = np.stack([np.sum((p[:,i]-p[:,j])**2,axis=1) for i,j in TET_EDGES])
        require((volume[sl] > 0).all(), 'invalid Tet4 orientation')
        h[sl] = np.sqrt(lengths2.max(axis=0))
        quality[sl] = 12*np.cbrt(3*volume[sl])**2/lengths2.sum(axis=0)
    require(all(np.isfinite(a).all() for a in (h,volume,quality)), 'nonfinite Tet4 metric')
    return h,volume,quality


def face_keys(tri,n):
    x,y,z = np.sort(tri,axis=1).astype(np.int64).T
    return (x*n+y)*n+z


def boundary(cells,n):
    keys = np.concatenate([face_keys(cells[:,indices],n) for indices in TET_FACES])
    values,counts = np.unique(keys,return_counts=True)
    require(counts.max() <= 2, 'non-manifold Tet4 face')
    k = values[counts == 1]
    return np.column_stack([k//(n*n),k//n%n,k%n])


def check_interface(ni,air,n):
    require(np.isin(face_keys(ni,n),face_keys(air,n)).all(), 'nonconforming Ni/air face')


def skin_tags(nodes_nm,faces):
    adjacent = faces[:,[1,2,0]].ravel()
    graph = coo_matrix((np.ones(len(adjacent),np.uint8),(faces.ravel(),adjacent)),
                       shape=(len(nodes_nm),len(nodes_nm)))
    _, labels = connected_components(graph,directed=False)
    parts = np.unique(labels[faces])
    require(len(parts) == 2, 'expected exactly two connected Ni skins')
    extent = lambda j: np.max(np.abs(nodes_nm[labels == j,:2]))
    inner,outer = sorted(parts,key=extent)
    require(2110 < extent(inner) <= 2125.01 and 2140 < extent(outer) <= 2155.01,
            'unexpected Ni-28 pole extents')
    return ((labels == outer).astype(np.int8) - (labels == inner).astype(np.int8))


def depth_counts(cells,tags):
    t = tags[cells]
    bridges = (t.min(axis=1) == -1) & (t.max(axis=1) == 1)
    return dict(tet4_bridging=int(bridges.sum()), bridging_fraction=float(bridges.mean()),
                tet4_with_interior_node=int((t == 0).any(axis=1).sum()),
                interior_vertices_used=int((tags[np.unique(cells)] == 0).sum()))


def edge_keys(items,n):
    edges = []
    for i,j in itertools.combinations(range(items.shape[1]),2):
        x,y = items[:,i].astype(np.int64),items[:,j].astype(np.int64)
        edges.append(np.minimum(x,y)*n + np.maximum(x,y))
    return np.unique(np.concatenate(edges))


def stats(lengths):
    require(len(lengths) and np.isfinite(lengths).all() and lengths.min() > 0, 'missing or invalid sample')
    med,p95 = np.percentile(lengths,[50,95])
    return dict(count=len(lengths), median_nm=float(med),p95_nm=float(p95),max_nm=float(lengths.max()))


def volume_stats(indices,h,vol,q):
    row = stats(h[indices])
    row.update(volume_um3=float(vol[indices].sum()/1.e9),q_min=float(q[indices].min()),
               q_below_01=int((q[indices]<.1).sum()))
    return row


def measure(nodes_m, cells, markers):
    """Measure indexed Tet4 arrays. Geometry must be the fixed, centred Ni-28 model."""
    nodes_m,cells,markers = map(np.asarray,(nodes_m,cells,markers))
    validate(nodes_m,cells,markers)
    p = nodes_m*1e9
    n = len(p)
    ni,air = cells[markers > 0],cells[markers == 0]
    h,vol,q = metrics(p,ni)
    ah,av,aq = metrics(p,air)
    faces = boundary(ni,n)
    check_interface(faces,boundary(air,n),n)
    tags = skin_tags(p,faces)
    centers,fc = p[ni].mean(axis=1),p[faces].mean(axis=1)
    cell_end,face_end = assign(centers),assign(fc)
    verts = np.unique(ni)
    vertex_end = assign(p[verts])
    edges = edge_keys(ni,n)
    interior = edges[~np.isin(edges,edge_keys(faces,n))]
    mid = (p[interior//n]+p[interior%n])/2
    edge_end = assign(mid)
    both = (tags[interior//n]*tags[interior%n] == -1)
    results = {}
    for i,site in enumerate(sites()):
        ci = np.flatnonzero(cell_end == i)
        local_masks = zones(centers[ci],site)
        data = {}
        for label,mask in local_masks.items():
            idx = ci[mask]
            require(len(idx),f'{site.key}: missing {label} sample')
            data[label] = volume_stats(idx,h,vol,q)
            if label in ('core','section','mid_shell'):
                data[label].update(depth_counts(ni[idx],tags))
        fi = np.flatnonzero(face_end == i)
        tri = faces[fi[zones(fc[fi],site)['core']]]
        for name,tag in (('inner_skin',-1),('outer_skin',1)):
            patch = tri[tags[tri[:,0]] == tag]
            keys = edge_keys(patch,n)
            data[name] = stats(np.linalg.norm(p[keys//n]-p[keys%n],axis=1))
            data[name]['triangles'] = len(patch)
        ids = verts[vertex_end == i]
        ie = np.flatnonzero(edge_end == i)
        for label in ('section','core','mid_shell'):
            vid = ids[zones(p[ids],site)[label]]
            eid = ie[zones(mid[ie],site)[label]]
            data[label].update(interior_vertices_in_window=int((tags[vid] == 0).sum()),
                               interior_edges_by_midpoint=int(len(eid)),
                               edges_linking_skins=int(both[eid].sum()))
        results[site.key] = data

    def central_background(centroids,sizes,volumes,qualities):
        # The crossing reaches at most 155 nm in XY. Its air ramp ends
        # at 20+576 nm. The cap air ramp ends at 20+450 nm from s=2000.
        radius = np.max(abs(centroids[:,:2]),axis=1)
        keep = (radius >= 900) & (radius <= 1350) & (abs(centroids[:,2]) <= 1650)
        return volume_stats(keep,sizes,volumes,qualities)

    return dict(ends=results,magnetic_tets=len(ni),magnetic_vertices=len(verts),
                theoretical_p2_controls=len(verts)+len(edges),interface_triangles=len(faces),
                magnetic_volume_um3=float(vol.sum()/1e9),
                far_ni=central_background(centers,h,vol,q),
                far_air=central_background(p[air].mean(axis=1),ah,av,aq))


def ratio(a,b):
    require(a['count'] > 0 and b['count'] > 0, 'missing sample')
    require(all(math.isfinite(x[k]) and x[k] > 0 for x in (a,b) for k in ('median_nm','p95_nm')),
            'invalid size sample')
    return {k:b[k+'_nm']/a[k+'_nm'] for k in ('median','p95')}


def compare(base,fine):
    expected = {s.key for s in sites()}
    require(set(base) == set(fine) == expected, 'expected the same 56 signed rod ends')
    ratios,failed = {},[]
    for key in sorted(expected):
        r = {name:ratio(base[key][name],fine[key][name]) for name in COMPARE}
        ratios[key] = r
        if any(r[k]['median'] > .8 for k in COMPARE if k != 'background') or not (
                .85 <= r['background']['median'] <= 1.15):
            failed.append(key)
    return dict(size_and_locality_pass=not failed,failed_ends=failed,ratios=ratios)


def check_cap_patch(points, site, side):
    """Check signs, semi-axes and span of the sampled CAD boundary, in nm."""
    radius, height = {'inner': (125.,350.), 'outer': (155.,380.)}[side]
    ds = site.sign*points[:,site.axis] - 2000.
    u = points[:,1-site.axis] - site.transverse
    dz = points[:,2] - site.z
    residual = (ds*ds+u*u)/radius**2 + (dz/height)**2 - 1
    require(len(points) and np.isfinite(points).all() and abs(ds.min()) < .01
            and ds.max() >= .95*radius and u.min() <= -.95*radius and u.max() >= .95*radius
            and abs(np.ptp(dz)-2*height) < 3 and abs(residual).max() < .003,
            f'{site.key}: wrong {side} CAD surface')


def cap_catalog(path, claimed=None):
    """Match both skins to fixed geometric windows without trusting the order or tags."""
    raw = path.read_bytes()
    require(raw[:4] == b'FMCE' and len(raw) >= 8, 'expected FMCE header')
    start = 8 + int.from_bytes(raw[4:8], 'little')
    require(8 < start <= len(raw) and (len(raw)-start) % 24 == 0, 'invalid CAD payload')
    table = json.loads(raw[8:start])['entities']
    points = np.frombuffer(raw, offset=start, dtype='<f8').reshape(-1, 3)
    known = list(sites())
    pairs = {site.key: {} for site in known}
    seen = set()
    for entity in table:
        if entity['level'] != 'boundary':
            continue
        i, count = entity['offset'], entity['count']
        key = entity['id']
        require(type(i) is int and type(count) is int and 0 <= i < i+count <= len(points)
                and isinstance(key, str) and key and key not in seen, 'invalid CAD boundary record')
        seen.add(key)
        patch = points[i:i+count] * 1e9
        require(np.isfinite(patch).all(), 'nonfinite CAD coordinate')
        axis = int(np.argmax(abs(patch[:, :2].mean(axis=0))))
        pole = patch[:, axis].mean()
        if abs(pole) < 1900:
            continue
        require(entity['ambiguous'] is False and entity['object_ids'] == ['woodpile-ni'],
                'unresolved CAD surface')
        u = patch[:, 1-axis]
        z = patch[:, 2]
        matches = [site for site in known if site.axis == axis and site.sign*pole > 0
                   and abs((u.min()+u.max())*.5-site.transverse) < 6
                   and abs((z.min()+z.max())*.5-site.z) < 6]
        require(len(matches) == 1, 'nonunique Ni-28 end')
        site, = matches
        side = 'outer' if np.ptp(z) > 730 else 'inner'
        require(side not in pairs[site.key], 'duplicate end surface')
        check_cap_patch(patch, site, side)
        pairs[site.key][side] = key
    require(all(set(sides) == {'inner', 'outer'} for sides in pairs.values()), 'missing Ni-28 surface')
    catalog = dict(catalog_sha256=sha256(raw).hexdigest(), surfaces=pairs)
    require(claimed is None or claimed == catalog, 'declared cap pairs differ from CAD geometry')
    return catalog


def receipt(path, fingerprint, cells, markers, catalog, refined):
    meta = json.loads(path.with_suffix('.json').read_bytes())
    m,f = meta['manifest'],meta['fields']
    require(meta['sha256'] == fingerprint and f['mesh_generation_id'] == m['generation_id'],
            'inconsistent field or mesh identity')
    count = int((markers > 0).sum())
    part, = [v for v in m['mesh_parts'] if v['role'] == 'magnetic_object']
    require(part['object_id']=='woodpile-ni' and part['element_start']==0 and part['element_count']==count
            and (markers[:count]>0).all() and m['topology_counts']['element_count']==len(cells),
            'Ni ownership mismatch')
    rows = [r for r in f['realized_size_fields']['fields'] if r.get('rule_id')]
    require(all(r['status']=='applied' and r['measurement']['status']=='measured' and
                r['coverage']['complete'] is True and r['resolved_target']['kind']=='cad' and
                r['resolved_target']['entity_id']==r['hit_id'] and
                r['resolved_target']['scope']=='both' and r['owner_object_id']=='woodpile-ni' and
                r['measurement']['air_count'] > 0 and r['measurement']['magnetic_count'] > 0
                and r['measurement']['invalid_count']==0 for r in rows), 'incomplete CAD measurement')
    arcs = [r for r in rows if r['rule_id']=='ni-crossing-2-3']
    require(all(r['resolved_target']['level']=='edge' and r['resolved_target']['intersection'] is True
                and math.isclose(r['params']['SizeMin'],12e-9)
                and math.isclose(r['params']['Transition'],120e-9)
                and math.isclose(r['resolved_target']['thickness'],20e-9)
                and math.isclose(r['resolved_target']['transition_by_side']['material'],136e-9)
                and math.isclose(r['resolved_target']['transition_by_side']['air'],576e-9) for r in arcs),
            'unexpected crossing curves or sizes')
    joints = [r['hit_id'] for r in arcs]
    caps = [r for r in rows if r['rule_id']=='ni-56-caps']
    require(len(joints)==len(set(joints))==4 and len(rows)==len(joints)+len(caps), 'unexpected joint selections')
    expected = {v[side] for v in catalog.values() for side in ('inner','outer')}
    require(set(catalog)=={s.key for s in sites()} and len(expected)==112, 'invalid 56-end CAD catalog')
    require(len(caps)==(112 if refined else 0) and
            {r['hit_id'] for r in caps}==(expected if refined else set()), 'unexpected cap selection')
    require(all(r['resolved_target']['level']=='boundary' and
                math.isclose(r['params']['SizeMin'],30e-9) and
                math.isclose(r['resolved_target']['thickness'],20e-9) and
                math.isclose(r['resolved_target']['transition_by_side']['material'],100e-9) and
                math.isclose(r['resolved_target']['transition_by_side']['air'],450e-9) for r in caps),
            'unexpected cap sizes or ramps')
    return dict(generation=m['generation_id'],joint_ids=sorted(joints),cap_hits=len(caps))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('baseline',type=Path)
    parser.add_argument('refined',type=Path)
    parser.add_argument('--caps-json',type=Path,help='check paired IDs and adjacent build receipts')
    parser.add_argument('--fmce',type=Path,help='derive both skins from CAD and optionally compare caps.json')
    parser.add_argument('--check',action='store_true',help='exit 1 for failed working size/locality criteria')
    args=parser.parse_args()
    pairs = json.loads(args.caps_json.read_bytes()) if args.caps_json else None
    if args.fmce:
        pairs = cap_catalog(args.fmce, pairs)
    catalog = pairs['surfaces'] if pairs is not None else None
    signature = pairs['catalog_sha256'] if args.fmce else None
    def one(path,refined):
        raw=path.read_bytes()
        digest=sha256(raw).hexdigest()
        nodes,cells,markers=decode(raw)
        meta = receipt(path,digest,cells,markers,catalog,refined) if catalog is not None else None
        return dict(path=str(path),sha256=digest,receipt=meta,**measure(nodes,cells,markers))
    a,b=one(args.baseline,False),one(args.refined,True)
    if catalog is not None:
        require(a['receipt']['joint_ids']==b['receipt']['joint_ids'], 'different joint selections')
    comparison=compare(a['ends'],b['ends'])
    far={k:ratio(a[k],b[k]) for k in ('far_ni','far_air')}
    ok=comparison['size_and_locality_pass'] and all(.85<=v['median']<=1.15 for v in far.values())
    result=dict(source='existing FMMT files only', verified_fmce_sha256=signature,
                baseline=a,refined=b,comparison=comparison,
                far_background_ratios=far,working_size_and_locality_pass=ok,
                interpretation='No new mesh or simulation. No qualification of through-wall resolution or P1/P2 convergence.',
                method=dict(core='Ni tetrahedron centroid beyond 2000 nm along each signed rod',
                            section='aggregate from 1900 nm, including core; sum of whole Tet4 volumes',
                            transition='1880 to 2000 nm, excluding core',
                            mid_shell='core centroids between the (135,360) and (145,370) nm semi-axis pairs',
                            surface='unique edges of Ni/air triangles with core centroid, by skin',
                            background='Ni on the same rod from 1700 to 1800 nm',
                            far='900 to 1350 nm in max(abs(x),abs(y)), abs(z) <= 1650 nm, by medium',
                            size='longest edge per Tet4, unweighted sample percentiles, lengths in nm',
                            working_gate='each end median <= 0.8 times baseline in core, section, mid-shell and both skins. All background median ratios 0.85 to 1.15.'))
    print(json.dumps(result,allow_nan=False,indent=2))
    return int(args.check and not ok)


if __name__ == '__main__':
    try:
        sys.exit(main())
    except (OSError,ValueError,TypeError,KeyError,struct.error) as error:
        print(f'Invalid input: {error}',file=sys.stderr)
        sys.exit(2)
