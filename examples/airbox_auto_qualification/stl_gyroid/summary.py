"""Collect guard failures and P2 costs, including the rejected optimization trials."""
import json
from pathlib import Path
from types import SimpleNamespace
import numpy as np
from fullmag.meshing._field_mesh_size import potential_dofs
from measure import face_codes

root = Path(__file__).resolve().parent
summary = {}
for path in sorted(root.glob("gyroid-*.npz")):
    data = np.load(path, allow_pickle=False)
    nodes, cells = data["nodes_m"], data["tets"]
    n = len(nodes)
    mesh = SimpleNamespace(n_nodes=n, cell_nodes=cells.ravel())
    triangles = cells[:,[[1,2,3],[0,3,2],[0,1,3],[0,2,1]]].reshape(-1,3)
    _, counts = np.unique(face_codes(triangles,n), return_counts=True)
    defects = int(np.sum(counts>2))
    status = dict(nodes=n, tets=len(cells), potential_p2=potential_dofs(mesh), faces_over_two_owners=defects)
    check_path = path.with_suffix(".checks.json")
    if defects:
        status["repeated_tets"] = len(cells)-len(np.unique(np.sort(cells,axis=1),axis=0))
        status["status"] = "rejected_nonmanifold"
    else:
        check = json.loads(check_path.read_text())
        assert len(cells) == check["tets"]
        status.update(status="measured_diagnostic_only", interface=check["matched_interface"],
                      mean_ratio_below_01=check["mean_ratio_below_01"], groups=check["groups"])
    summary[path.stem] = status
    print(path.stem, status["tets"], status["potential_p2"], status["status"], "invalid faces", defects)
(root/"summary.json").write_text(json.dumps(summary,indent=2)+"\n")
