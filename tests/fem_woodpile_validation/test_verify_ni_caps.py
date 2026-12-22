"""Small deterministic tests. No CAD, Gmsh, Fullmag service or solver."""
import copy
import math
import struct
import unittest
import numpy as np
import verify_ni_caps as audit


class CapAuditTest(unittest.TestCase):
    def test_sites_and_signs(self):
        sites = list(audit.sites())
        self.assertEqual(len(sites), 56)
        self.assertEqual(len({s.key for s in sites}), 56)
        self.assertEqual(len({(s.layer, s.rod) for s in sites}), 28)
        self.assertEqual(sites[0].key, '0-Y-0--1')
        self.assertAlmostEqual(sites[0].z, -750*math.sqrt(2)-175)
        self.assertEqual(sites[-1].key, '7-X-2-1')
        self.assertEqual(sites[-1].transverse, 1000)
        poles = np.array([s.point(2140) for s in sites])
        self.assertEqual(audit.assign(poles).tolist(), list(range(56)))
        with self.assertRaisesRegex(ValueError, 'unassigned'):
            audit.assign(np.array([[2140., 0., 10000.]]))

    def test_geometric_masks_are_fixed_and_the_middle_is_not_a_layer_count(self):
        s = list(audit.sites())[1]
        # The axial middle third is [2135,2145] at the pole. Along the
        # vertical semi-axis it is [360,370] above the rod centre.
        points = np.array([s.point(x) for x in (1700,1750,1800,1890,1900,2000,2128,2140,2152)]
                          + [s.point(2000, dz=365), s.point(2000, dz=374)])
        zones = audit.zones(points, s)
        ids = lambda key: np.flatnonzero(zones[key]).tolist()
        self.assertEqual(ids('background'), [0,1,2])
        self.assertEqual(ids('section'), [4,5,6,7,8,9,10])
        self.assertEqual(ids('core'), [5,6,7,8,9,10])
        self.assertEqual(ids('mid_shell'), [7,9])
        self.assertFalse((zones['core'] & zones['background']).any())
        self.assertFalse((zones['core'] & zones['transition']).any())
        self.assertFalse(audit.zones(points, list(audit.sites())[0])['section'].any())

    def test_actual_edges_orientation_and_skins(self):
        nodes = np.array([[0.,0.,0.],[3.,0.,0.],[0.,4.,0.],[0.,0.,1.],[1.,1.,.1]])
        cells = np.array([[0,1,2,3]])
        h, vol, quality = audit.metrics(nodes, cells)
        self.assertAlmostEqual(h[0], 5.)
        self.assertAlmostEqual(vol[0], 2.)
        self.assertTrue(0 < quality[0] <= 1.)
        with self.assertRaisesRegex(ValueError, 'orientation'):
            audit.metrics(nodes, cells[:,[0,2,1,3]])
        tri = audit.boundary(cells, len(nodes))
        self.assertEqual(len(tri), 4)
        with self.assertRaisesRegex(ValueError, 'non-manifold'):
            audit.boundary(np.repeat(cells, 3, axis=0), len(nodes))
        tags = np.array([-1,-1,1,1,0,-1])
        b = audit.depth_counts(np.array([[0,1,2,3],[0,1,2,4],[0,1,5,4]]), tags)
        self.assertEqual(b['tet4_bridging'], 2)
        self.assertEqual(b['tet4_with_interior_node'], 2)
        self.assertEqual(b['interior_vertices_used'], 1)

    def test_two_skin_connectivity_and_nonconforming_air(self):
        a = np.array([[2125.,0.,0.],[2124.,1.,0.],[2124.,0.,1.],[2124.,0.,0.]])
        nodes = np.vstack([a,a+[30.,0.,0.],[[2140.,0.,0.]]])
        tris = audit.boundary(np.array([[0,1,2,3],[4,5,6,7]]), len(nodes))
        tags = audit.skin_tags(nodes, tris)
        self.assertEqual(tags.tolist(), [-1]*4+[1]*4+[0])
        audit.check_interface(tris,tris[::-1,::-1],len(nodes))
        with self.assertRaisesRegex(ValueError, 'Ni/air'):
            audit.check_interface(tris,tris[1:],len(nodes))

    def test_one_missing_or_unrefined_end_cannot_hide_in_an_average(self):
        def row(h=80.,background=80.):
            def metric(v): return dict(count=10, median_nm=v,p95_nm=v*1.2)
            return {k: metric(background if k=='background' else h)
                    for k in audit.COMPARE}
        base = {s.key:row() for s in audit.sites()}
        fine = {s.key:row(35.) for s in audit.sites()}
        self.assertTrue(audit.compare(base, fine)['size_and_locality_pass'])
        bad = copy.deepcopy(fine)
        bad['7-X-2--1']['core']=row()['core']
        bad['0-Y-0-1']['background']=row(35.)['core']
        out=audit.compare(base, bad)
        self.assertFalse(out['size_and_locality_pass'])
        self.assertEqual(set(out['failed_ends']),{'7-X-2--1','0-Y-0-1'})
        bad['7-X-2--1']['core']['count']=0
        with self.assertRaisesRegex(ValueError,'sample'):
            audit.compare(base,bad)
        del bad['7-X-2--1']
        with self.assertRaisesRegex(ValueError, '56'):
            audit.compare(base,bad)

    def test_catalog_rejects_reversed_ends_and_swapped_skins(self):
        minus,plus = list(audit.sites())[:2]
        points = np.array([minus.point(2000, u=125),minus.point(2000, u=-125),
                           minus.point(2000,dz=350),minus.point(2000,dz=-350),
                           minus.point(2125)])
        audit.check_cap_patch(points,minus,'inner')
        for site,side in ((plus,'inner'),(minus,'outer')):
            with self.assertRaisesRegex(ValueError, 'CAD surface'):
                audit.check_cap_patch(points,site,side)

    def test_infers_every_pair_and_refuses_ambiguous_stale_or_duplicate_ends(self):
        import json
        from pathlib import Path
        from tempfile import TemporaryDirectory
        entities, points = [], []
        pairs = {}
        for site in audit.sites():
            pair = {}
            for side,r,h in (("inner",125.,350.), ("outer",155.,380.)):
                key = site.key + "-" + side
                pair[side] = key
                entities.append(dict(id=key, offset=len(points), count=5, ambiguous=False,
                                     level="boundary", object_ids=["woodpile-ni"]))
                points.extend([site.point(2000, u=r), site.point(2000, u=-r),
                               site.point(2000,dz=h), site.point(2000,dz=-h),
                               site.point(2000+r)])
            pairs[site.key] = pair

        with TemporaryDirectory() as tmp:
            def saved(rows):
                table = json.dumps(dict(entities=rows)).encode()
                path = Path(tmp)/"caps.fmce"
                path.write_bytes(b"FMCE" + struct.pack("<I", len(table)) + table +
                                 (np.array(points)*1e-9).astype("<f8").tobytes())
                return path
            known = audit.cap_catalog(saved(entities))
            self.assertEqual(known["surfaces"], pairs)
            for rows in (entities[:-1], entities + [entities[0]],
                         [dict(entities[0], ambiguous=True), *entities[1:]],
                         [dict(entities[0], id=entities[1]["id"]), *entities[1:]],
                         [dict(entities[0], offset=-1), *entities[1:]],
                         [dict(entities[0], object_ids=["other"]), *entities[1:]]):
                with self.assertRaises(ValueError):
                    audit.cap_catalog(saved(rows))
            known["surfaces"][next(iter(pairs))]["inner"] = "foreign"
            with self.assertRaises(ValueError):
                audit.cap_catalog(saved(entities), known)

    def test_receipt_binds_each_measured_hit_to_the_resolved_cad_entity(self):
        import json
        from pathlib import Path
        from tempfile import TemporaryDirectory
        from unittest.mock import patch

        catalog = {s.key: dict(inner=s.key+"i", outer=s.key+"o") for s in audit.sites()}
        def hit(key, edge):
            return dict(rule_id="ni-crossing-2-3" if edge else "ni-56-caps", hit_id=key,
                        status="applied", owner_object_id="woodpile-ni", coverage=dict(complete=True),
                        measurement=dict(status="measured", air_count=1, magnetic_count=1, invalid_count=0),
                        params=dict(SizeMin=12e-9 if edge else 30e-9, Transition=120e-9 if edge else 100e-9),
                        resolved_target=dict(kind="cad", level="edge" if edge else "boundary",
                            entity_id=key, intersection=edge, scope="both", thickness=20e-9,
                            transition_by_side=dict(material=136e-9, air=576e-9) if edge
                            else dict(material=100e-9, air=450e-9)))
        rows = [hit(str(i), True) for i in range(4)]
        rows += [hit(key, False) for pair in catalog.values() for key in pair.values()]
        meta = dict(sha256="mesh", manifest=dict(generation_id="1", topology_counts=dict(element_count=2),
                    mesh_parts=[dict(role="magnetic_object", object_id="woodpile-ni", element_start=0, element_count=1)]),
                    fields=dict(mesh_generation_id="1", realized_size_fields=dict(fields=rows)))
        with TemporaryDirectory() as name:
            path = Path(name)/"mesh.fmmt"
            def check():
                path.with_suffix(".json").write_text(json.dumps(meta))
                return audit.receipt(path, "mesh", [0, 0], np.array([1, 0]), catalog, True)
            self.assertEqual(check()["cap_hits"], 112)
            for target, change in ((rows[0]["resolved_target"], dict(level="domain")),
                                   (rows[1]["resolved_target"], dict(intersection=False)),
                                   (rows[2]["params"], dict(SizeMin=80e-9)),
                                   (rows[4]["resolved_target"], dict(entity_id=rows[5]["hit_id"])),
                                   (rows[5]["coverage"], dict(complete=False))):
                with self.subTest(change=change), patch.dict(target, change), self.assertRaises(ValueError):
                    check()

    def test_reader_recovers_both_markers_and_refuses_trailing_bytes(self):
        buf = bytearray(b'FMMT\x02\x01\0\0'+struct.pack('<10I',5,2,1,8,3,2,0,64,0,0))
        buf.extend(bytes(64-len(buf)))
        for block,dtype in [([0]*15,'<f8'),([1,1],'<u4'),([0,4,8],'<u4'),
                            ([0,1,2,3,0,2,1,4],'<u4'),([1],'<u4'),([2],'<u4'),
                            ([0,3],'<u4'),([0,1,2],'<u4'),([1,0],'<u4')]:
            buf.extend(bytes((-len(buf))%8))
            buf.extend(np.asarray(block,dtype=dtype).tobytes())
        _,cells,markers=audit.decode(buf)
        self.assertEqual(cells.tolist(),[[0,1,2,3],[0,2,1,4]])
        self.assertEqual(markers.tolist(),[1,0])
        with self.assertRaisesRegex(ValueError,'length'):
            audit.decode(buf+b'garbage')

    def test_fmmt_header_and_indices_are_validated(self):
        with self.assertRaisesRegex(ValueError, 'FMMT'):
            audit.decode(b'wrong format')
        with self.assertRaisesRegex(ValueError, 'index'):
            audit.validate(np.zeros((4,3)), np.array([[0,1,2,4]]), np.array([1]))


if __name__ == '__main__':
    unittest.main()
