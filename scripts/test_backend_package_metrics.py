"""Read-only DEV package accounting tests using tiny synthetic ELF files."""

import hashlib
import json
import os
from pathlib import Path
import struct
import sys
import tempfile
import unittest
from unittest.mock import patch
import zlib

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "docker/all-in-one"))
import backend_package_metrics as metrics


def elf(*, bits=64, endian="<", compressed="plain", extended=False, stripped=False):
    """ELF with a sparse address-space section, a note, symbols, and a line table."""
    ident = b"\x7fELF" + bytes([2 if bits == 64 else 1, 1 if endian == "<" else 2, 1]) + bytes(9)
    header = struct.Struct(endian + ("16sHHIQQQIHHHHHH" if bits == 64 else "16sHHIIIIIHHHHHH"))
    section = struct.Struct(endian + ("IIQQQQIIQQ" if bits == 64 else "IIIIIIIIII"))
    if stripped:
        return header.pack(ident, 3, 62, 1, 0, 0, 0, 0, header.size, 0, 0, 0, 0, 0)
    names = bytearray(b"\0")
    payload = bytearray(header.size)
    entries = [bytes(section.size)]
    def add(name, kind, flags, data, size=None):
        entries.append(section.pack(len(names), kind, flags, 0, len(payload),
                                    len(data) if size is None else size, 0, 0, 1, 0))
        names.extend(name.encode() + b"\0")
        payload.extend(data)
    note = struct.pack(endian + "III", 4, 4, 3) + b"GNU\0ABCD"
    add(".note.gnu.build-id", 7, 2, note)
    add(".text", 1, 6, b"x" * 100)
    add(".bss", 8, 3, b"", size=2**29)
    add(".symtab", 2, 0, b"S" * 32)
    add(".dynsym", 11, 2, b"Y" * 16)
    lines = b"l" * 4096
    if compressed == "gnu":
        add(".zdebug_line", 1, 0, b"ZLIB" + len(lines).to_bytes(8, "big") + zlib.compress(lines))
    elif compressed == "zlib":
        prefix = struct.pack(endian + ("I4xQQ" if bits == 64 else "III"), 1, len(lines), 1)
        add(".debug_line", 1, 0x800, prefix + zlib.compress(lines))
    else:
        add(".debug_line", 1, 0, lines)
    add(".shstrtab", 3, 0, bytes(names) + b".shstrtab\0")
    count = len(entries)
    if extended:
        entries[0] = section.pack(0, 0, 0, 0, 0, count, count - 1, 0, 0, 0)
    payload[:header.size] = header.pack(
        ident, 3, 62, 1, 0, 0, len(payload), 0, header.size, 0, 0, section.size,
        0 if extended else count, 0xffff if extended else count - 1,
    )
    return bytes(payload) + b"".join(entries)


def receipt(root, *paths):
    records = []
    for name in paths:
        path = root / name
        records.append(dict(path=name, size=path.stat().st_size,
                            mode="100755" if path.stat().st_mode & 0o111 else "100644",
                            sha256=hashlib.sha256(path.read_bytes()).hexdigest()))
    return dict(schema="fullmag.direct-compose.backend-build-receipt.v1", state="succeeded",
                build=dict(cargo_profile="backend-dev", cuda_architectures="86-real"),
                artifacts=records)


class PackageMetricsTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)

    def test_diagnostic_stream_hash_bounds_expansion_and_rejects_trailing_or_missing_bytes(self):
        raw = b"\x00" * (3 * metrics.MAX_AUX_BYTES + 19)
        encoded = zlib.compress(raw)
        def decode(data, expected):
            def read(offset, length):
                self.assertLessEqual(length, metrics.MAX_AUX_BYTES)
                return data[offset:offset+length]
            return metrics._decoded_sha256(read, 0, len(data), "zlib", expected)
        self.assertEqual(decode(encoded, len(raw)), hashlib.sha256(raw).hexdigest())
        for data, length in ((encoded, len(raw)-1), (encoded, len(raw)+1),
                             (encoded + b"trailing", len(raw)), (encoded[:-1], len(raw))):
            with self.assertRaises(metrics.PackageMetricsError):
                decode(data, length)

    def test_header_only_reads_separate_dwarf_symbol_alloc_and_nobits(self):
        for bits, endian, compression in ((64, "<", "plain"), (32, ">", "zlib"),
                                          (64, "<", "gnu"), (64, "<", "zlib")):
            with self.subTest(bits=bits, endian=endian, compression=compression):
                path = self.root / "_fullmag_core.so"
                path.write_bytes(elf(bits=bits, endian=endian, compressed=compression, extended=True))
                verified = receipt(self.root, path.name)
                with patch("subprocess.Popen", side_effect=AssertionError("must not execute")), \
                        patch("os.pread", wraps=os.pread) as pread:
                    report = metrics.measure_package(self.root, {"receipt": verified})
                self.assertEqual(report["schema"], "fullmag.package-metrics.v1")
                self.assertEqual(report["profile"]["cuda_architectures"], "86-real")
                info = report["files"][0]["elf"]
                self.assertEqual(info["bits"], bits)
                self.assertEqual(info["build_id"], b"ABCD".hex())
                self.assertEqual(info["dwarf_uncompressed_bytes"], 4096)
                self.assertEqual(info["nobits_bytes"], 2**29)
                self.assertEqual(info["allocated_section_bytes"], 136)
                self.assertEqual(info["symbol_table_bytes"], 32)
                self.assertEqual(info["dynamic_symbol_table_bytes"], 16)
                self.assertEqual(report["dwarf_bytes"], info["dwarf_bytes"])
                self.assertEqual(info["compression"], [] if compression == "plain" else
                                 ["gnu-zlib" if compression == "gnu" else "zlib"])
                if compression == "plain":
                    self.assertLess(sum(c.args[1] for c in pread.call_args_list), 2048)
                    self.assertEqual(info["dwarf_bytes"], 4096)
                else:
                    self.assertLess(info["dwarf_bytes"], 4096)
                json.dumps(report, allow_nan=False)

    def test_hardlink_and_byte_identical_copies_are_different_costs(self):
        (self.root / "lib").mkdir()
        names = ["lib/libfullmag_fem.so" + suffix for suffix in ("", ".0", ".0.1.0")]
        path = self.root / names[0]
        path.write_bytes(elf())
        os.link(path, self.root / names[1])
        (self.root / names[2]).write_bytes(path.read_bytes())
        report = metrics.measure_package(self.root, receipt(self.root, *names))
        self.assertEqual(report["inode_count"], 2)
        self.assertEqual(report["logical_bytes"], path.stat().st_size * 3)
        self.assertEqual(report["allocated_unique_bytes"],
                         (path.stat().st_blocks + (self.root / names[2]).stat().st_blocks) * 512)
        self.assertEqual(report["shared_link_bytes"], path.stat().st_blocks * 512)
        self.assertEqual(report["files"][0]["alias_paths"], [names[1]])
        self.assertEqual(report["files"][0]["duplicate_paths"], [names[2]])
        self.assertEqual(report["files"][2]["alias_paths"], [])
        self.assertEqual(report["dwarf_bytes"], 2 * 4096)

    def test_debug_companion_is_in_budget_and_missing_sections_are_explicit(self):
        (self.root / "app").write_bytes(elf(stripped=True))
        (self.root / "app.debug").write_bytes(elf())
        (self.root / "marker").write_text("ok")
        verified = receipt(self.root, "app", "app.debug", "marker")
        report = metrics.measure_package(self.root, verified)
        self.assertEqual(report["files"][0]["elf"]["state"], "no-sections")
        self.assertEqual(report["files"][-1]["elf"]["state"], "not-elf")
        self.assertEqual(report["diagnostic_bytes"], len(elf()))
        self.assertEqual(report["target_bytes"], 2_000_000_000)
        self.assertTrue(report["target_met"])
        # Exact boundary, using sparse files. The caller has already verified content.
        new_size = report["target_bytes"] - report["logical_bytes"] + 2
        with (self.root / "marker").open("r+b") as output:
            output.truncate(new_size)
        verified["artifacts"][-1]["size"] = new_size
        at_limit = metrics.measure_package(self.root, verified)
        self.assertFalse(at_limit["target_met"])
        self.assertLess(at_limit["allocated_unique_bytes"], at_limit["logical_bytes"])

    def test_trials_require_same_inputs_and_include_external_symbols_and_costs(self):
        path = self.root / "app"
        path.write_bytes(elf())
        verified = receipt(self.root, "app")
        baseline = metrics.measure_package(self.root, verified)
        path.write_bytes(elf(stripped=True))
        (self.root / "app.debug").write_bytes(elf())
        split = metrics.measure_package(self.root, receipt(self.root, "app", "app.debug"))
        cost = dict(cpu_ns=40, link_ns=10, hash_ns=20, validation_ns=30, startup_ns=50,
                    written_bytes=200, peak_temporary_bytes=350)
        trial = dict(metrics=baseline, strategy="baseline", inputs_sha256="b" * 64, costs=cost)
        candidate = {**trial, "strategy": "split-debug", "metrics": split,
                     "costs": dict(cost, cpu_ns=55)}
        result = metrics.compare_trials(trial, candidate)
        self.assertEqual(result["saved_logical_bytes"], -len(elf(stripped=True)))
        self.assertEqual(result["cost_deltas"]["cpu_ns"], 15)
        self.assertEqual(result["cost_deltas"]["link_ns"], 0)
        self.assertEqual(result["qualification"], "NOT VERIFIED")
        for change in (dict(inputs_sha256="a" * 64), dict(strategy="unknown"),
                       dict(costs={}), dict(costs=dict(cost, hash_ns=-1)),
                       dict(metrics=dict(split, profile={"cargo_profile": "release"}))):
            with self.subTest(change=change), self.assertRaises(metrics.PackageMetricsError):
                metrics.compare_trials(trial, {**candidate, **change})

    def test_image_includes_metrics_in_both_source_contexts(self):
        from docker_dev import RUNTIME_IMAGE_CONTEXT_FILES
        from docker_dev_up import IMAGE_HELPER_SOURCES
        name = "backend_package_metrics.py"
        relative = "docker/all-in-one/" + name
        root = Path(__file__).resolve().parents[1] / "docker/all-in-one"
        self.assertIn((name, relative), RUNTIME_IMAGE_CONTEXT_FILES)
        self.assertIn((name, relative), IMAGE_HELPER_SOURCES)
        dockerignore = (root / "Dockerfile.backend.dockerignore").read_text().splitlines()
        self.assertIn("!" + relative, dockerignore)
        self.assertIn("!" + name, dockerignore)
        self.assertIn(" /opt/fullmag/" + name, (root / "Dockerfile.backend").read_text())

    def test_rejects_bad_manifests_unsafe_files_and_elf_bounds(self):
        path = self.root / "app"
        path.write_bytes(elf())
        valid = receipt(self.root, "app")
        for change in ({"state": "failed"}, {"artifacts": []},
                       {"artifacts": valid["artifacts"] * 2},
                       {"artifacts": [dict(valid["artifacts"][0], path="../app")]},
                       {"artifacts": [dict(valid["artifacts"][0], size=2)]}):
            with self.subTest(change=change), self.assertRaises(metrics.PackageMetricsError):
                metrics.measure_package(self.root, {**valid, **change})
        for malformed in (b"\x7fELF", elf()[:-10], elf()[:50]):
            path.write_bytes(malformed)
            with self.assertRaises(metrics.PackageMetricsError):
                metrics.measure_package(self.root, receipt(self.root, "app"))
        path.write_bytes(elf())
        path.rename(self.root / "other")
        path.symlink_to("other")
        with self.assertRaises(metrics.PackageMetricsError):
            metrics.measure_package(self.root, valid)

    def test_rejects_source_alias_and_replacement_during_measurement(self):
        path = self.root / "app"
        path.write_bytes(elf())
        valid = receipt(self.root, "app")
        (self.root / "alias").symlink_to(self.root)
        with self.assertRaises(metrics.PackageMetricsError):
            metrics.measure_package(self.root / "alias", valid)
        read = os.pread
        def replace_during_read(*args):
            if not (self.root / "old").exists():
                path.rename(self.root / "old")
                path.write_bytes(elf())
            return read(*args)
        with patch("os.pread", side_effect=replace_during_read), self.assertRaises(metrics.PackageMetricsError):
            metrics.measure_package(self.root, valid)


if __name__ == "__main__":
    unittest.main()
