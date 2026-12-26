"""CPU contract tests for the standalone CUDA probe. No solver admission."""
from contextlib import ExitStack
from dataclasses import replace
import math
import unittest
from unittest.mock import Mock, patch

from tools.multigpu_exchange import fft
from tools.multigpu_exchange.__main__ import probe
from tools.multigpu_exchange.cuda import Cuda, Exchange
from tools.multigpu_exchange.operator_plan import (
    A, MU0, MS, check_result, film, p1_pair, partition, reference, states, validate_blocks,
)


def apply_on_host(blocks, m):
    """Emulate exactly the planned copies and CSR, without accessing remote columns."""
    shards = [list(m[3*b.start:3*(b.start + b.rows)]) + [math.nan] * (3 * len(b.ghosts))
              for b in blocks]
    output = []
    for local, b in zip(shards, blocks):
        for t in b.transfers:
            local[3*t.destination:3*(t.destination + t.count)] = (
                shards[t.owner][3*t.source:3*(t.source + t.count)])
        for row in range(b.rows):
            for k in range(3):
                output.append(sum(b.values[p] * local[3*b.columns[p] + k]
                                  for p in range(b.offsets[row], b.offsets[row + 1])))
    return output


class ExchangeContract(unittest.TestCase):
    def test_interleaved_halo_and_csr_match_pair_sum(self):
        for problem in (film(), film(1, 4), film(8, 5), p1_pair()):
            for parts in (1, 2, 4):
                blocks = partition(problem, parts)
                validate_blocks(blocks)
                self.assertEqual(sum(b.rows for b in blocks), len(problem.volumes))
                for name, m in states(problem):
                    with self.subTest(problem=problem.name, parts=parts, state=name):
                        check_result(problem, m, apply_on_host(blocks, m))

    def test_fdm_interfaces_are_coalesced_and_not_double_counted(self):
        blocks = partition(film(), 4)
        self.assertEqual([b.rows for b in blocks], [51, 51, 51, 34])
        self.assertEqual([len(b.transfers) for b in blocks], [1, 2, 2, 1])
        self.assertTrue(all(t.count == 17 for b in blocks for t in b.transfers))
        self.assertEqual(sum(len(b.ghosts) for b in blocks), 6 * 17)

    def test_p1_shared_face(self):
        p = p1_pair()
        self.assertAlmostEqual(sum(p.volumes) / (6e-9)**3, 1/3)
        # Flip the apex. Only one element contributes a nonzero gradient.
        m = (1.0, 0.0, 0.0) * 4 + (-1.0, 0.0, 0.0)
        field = apply_on_host(partition(p, 4), m)
        stats = check_result(p, m, field)
        self.assertAlmostEqual(stats["energy_J"] / (A * 6e-9), 4/6)
        self.assertAlmostEqual(field[12] * MU0 * MS * (6e-9)**2 / A, 16.0)
        self.assertAlmostEqual(field[0] * MU0 * MS * (6e-9)**2 / A, -8.0)

    def test_energy_directional_derivative_across_cut(self):
        for p in (film(), p1_pair()):
            m = dict(states(p))["texture"]
            blocks = partition(p, 4)
            h = apply_on_host(blocks, m)
            i = blocks[1].start
            k = 3 * i
            step = 1e-4
            def perturbed(delta):
                shifted = list(m)
                shifted[k] += delta
                return reference(p, tuple(shifted))[1]
            derivative = (perturbed(step) - perturbed(-step)) / (2 * step)
            self.assertTrue(math.isclose(derivative, -MU0 * MS * p.volumes[i] * h[k],
                                         rel_tol=1e-7, abs_tol=1e-30))

    def test_corrupt_plan_fails_before_device_access(self):
        blocks = partition(film(), 4)
        first = blocks[0]
        transfer = first.transfers[0]
        for bad in (replace(first, transfers=()), replace(first, start=1),
                    replace(first, offsets=(0, 1)),
                    replace(first, transfers=(replace(transfer, owner=3),)),
                    replace(first, transfers=(replace(transfer, source=-1),)),
                    replace(first, transfers=(replace(transfer, destination=0),))):
            with self.assertRaises(ValueError):
                validate_blocks((bad,) + blocks[1:])

    def test_reject_invalid_geometry_or_budget(self):
        for p, parts in ((film(3, 3), 4), (film(), 3), (film(), True),
                         (replace(p1_pair(), edges=((0, 6, 2.0),)), 1),
                         (replace(p1_pair(), volumes=(math.nan,) * 5), 1)):
            with self.assertRaises(ValueError):
                partition(p, parts)
        with self.assertRaisesRegex(ValueError, "requires --gpus 1"):
            probe(4, 4)

    def test_invalid_result_never_passes(self):
        p = film()
        m = dict(states(p))["uniform"]
        for field in ([], [math.nan] * len(m), [1e-4] * len(m)):
            with self.assertRaises(ValueError):
                check_result(p, m, field)

    def test_missing_peer_link_is_fatal_before_any_enable(self):
        cuda = Mock()
        def access(ptr, dst, src):
            ptr._obj.value = int((dst, src) != (1, 0))
        cuda.can_peer.side_effect = access
        with ExitStack() as stack, self.assertRaisesRegex(RuntimeError, "peer access"):
            Cuda.require_links(cuda, stack, {(0, 1), (1, 0)})
        cuda.enable.assert_not_called()

    def test_multi_device_launch_uses_owner_offsets_and_recipient_stream(self):
        blocks = partition(film(2, 5), 4)
        exchange = object.__new__(Exchange)
        exchange.cuda, exchange.sparse = Mock(), Mock()
        exchange.shards = []
        for i, block in enumerate(blocks):
            shard = Mock(block=block, device=i, stream=100+i, args=(), scratch=None)
            shard.x.value = 1000 * (i+1)
            exchange.shards.append(shard)
        exchange.launch()
        copies = [c.args for c in exchange.cuda.peer_copy.call_args_list]
        # Part 0 owns 4 rows, part 1 owns 2. Transfer a pair of xyz vectors.
        self.assertIn((1096, 0, 2000, 1, 48, 100), copies)
        self.assertIn((2048, 1, 1048, 0, 48, 101), copies)
        self.assertEqual(len(copies), 6)
        exchange.cuda.copy_async.assert_not_called()
        self.assertEqual(exchange.sparse.spmm.call_count, 4)

    def test_fft_ratios_use_measured_baseline_at_same_size(self):
        times = iter((12, 8, 5, 40, 25, 30))
        def trial(cuda, lib, count, n):
            return {"gpus": count, "fft_side": n, "median_ms": next(times)}
        with patch.object(fft, "Cuda"), patch.object(fft.C, "CDLL") as library, \
                patch.object(fft, "_one_size", side_effect=trial):
            library.return_value.cufftGetVersion.return_value = 0
            rows = fft.benchmark(4, [256, 512])["measurements"]
        self.assertEqual([r["gpus"] for r in rows], [1, 2, 4] * 2)
        self.assertEqual(rows[2]["speedup_vs_one"], 12/5)
        self.assertEqual(rows[5]["speedup_vs_one"], 40/30)
        self.assertEqual(rows[5]["gpu_time_vs_one"], 3.0)


if __name__ == "__main__":
    unittest.main()
