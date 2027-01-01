"""Read allocated blocks, including stopped groups, without starting a service."""
import json
import os
from pathlib import Path
import re
import subprocess

from docker_engine_inventory import podman_graph_capacity
from podman_admission import metadata_volume


def inventory(binding, graph):
    def read(*args):
        return subprocess.check_output(binding.native_argv(*args), text=True, timeout=60)

    names = sorted(read('volume', 'ls', '-q').splitlines())
    if not names or not all(re.fullmatch('[a-zA-Z0-9][a-zA-Z0-9_.-]*', n) for n in names):
        raise ValueError('invalid volume list')
    rows = json.loads(read('volume', 'inspect', *names))
    roots = {}
    for row in rows:
        path = graph / 'volumes' / row['Name'] / '_data'
        if (row['Driver'] != 'local' or row.get('Options') or row['Mountpoint'] != str(path)
                or path.resolve(strict=True) != path or path.is_mount()):
            raise ValueError('external or ambiguous volume')
        roots[str(path)] = row['CreatedAt']
    if sorted(Path(p).parent.name for p in roots) != names:
        raise ValueError('incomplete volume inventory')
    return roots


def allocations(roots, raw):
    result = {}
    for item in raw.split(b'\0'):
        if not item:
            continue
        amount, path = item.split(b'\t', 1)
        path = os.fsdecode(path)
        if path in roots:
            result[Path(path).parent.name] = int(amount)
    if len(result) != len(roots):
        raise ValueError('incomplete allocation measurement')
    return result


def measure(binding):
    _, store, _, graph = metadata_volume(binding, 'disk-watch', create=False)
    if store != binding.store_sha256:
        raise ValueError('wrong primary graph')
    before = podman_graph_capacity(binding)
    roots = inventory(binding, graph)
    # One du invocation deduplicates hardlinked files. No directory symlink traversal.
    raw = subprocess.check_output(['podman', 'unshare', 'du', '-x', '-B1', '--null',
                                   '--max-depth=3', '--', *roots], timeout=480)
    sizes = allocations(roots, raw)
    qa = {}
    for item in raw.split(b'\0'):
        if item.endswith(b'/private/backend/verification'):
            amount, path = item.split(b'\t', 1)
            root = Path(os.fsdecode(path)).parents[2]
            if str(root) in roots:
                qa[root.parent.name] = int(amount)
    changed = inventory(binding, graph) != roots
    after = podman_graph_capacity(binding)
    binding.recheck()
    return dict(quality='partial' if changed else 'stable', volume_list_changed=changed,
                packages=[], volume_bytes=sizes, verification_bytes=qa, total_bytes=sum(sizes.values()),
                graph_available_bytes=before['available_bytes'], graph_after_bytes=after['available_bytes'],
                graph_available_inodes=after['available_inodes'])
