"""Offline aggregate counter fixtures and a native, read-only sampler smoke test."""

import contextlib
import ctypes as c
import errno
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import tracemalloc
import unittest
from unittest.mock import Mock, patch

import compute as m
import together


FIELDS = {
    "version", "platform", "observed_at", "sample_ms", "cpu_threads", "cpu_busy_bps",
    "ram_total_bytes", "ram_available_bytes", "swap_total_bytes", "swap_used_bytes",
    "swap_in_bytes_per_sec", "swap_out_bytes_per_sec", "load_1m", "compressed_bytes",
    "commit_limit_bytes", "commit_used_bytes", "memory_pressure", "pressure",
    "disk_total_bytes", "disk_free_bytes", "disk_available_bytes", "disk_pressure", "model_servers",
    "on_battery", "idle_seconds", "model", "processor",
}


class Fixture:
    platform = "linux"
    threads = 4

    def __init__(self):
        self.readings = iter([((100, 100), 1024, 2048), ((130, 170), 2048, 4096)])

    def snapshot(self):
        return next(self.readings)

    def memory(self):
        return dict(ram_total_bytes=8 * m.GIB, ram_available_bytes=4 * m.GIB, swap_total_bytes=100,
                    swap_used_bytes=50, memory_pressure="normal")


def sample(machine, seconds=0.25, programs=()):
    # This computer may run a model server itself.
    with patch.object(m.time, "monotonic", side_effect=[0, seconds]), \
            patch.object(m.time, "sleep") as sleep, \
            patch.object(m, "running", side_effect=[programs]), \
            patch.object(m.os, "getloadavg", return_value=(1.2346, 4, 5), create=True):
        result = m.sample(machine)
    sleep.assert_called_once_with(0.25)
    return result


def listing(text=b""):
    return contextlib.nullcontext(Mock(stdout=io.BytesIO(text), returncode=0))


class ComputeTests(unittest.TestCase):
    def setUp(self):
        # The disk of this computer may be full.
        self.usage = m.shutil.disk_usage
        half = self.usage("/")._replace(total=1000 * m.GIB, used=500 * m.GIB, free=500 * m.GIB)
        disk = patch.object(m.shutil, "disk_usage", return_value=half)
        disk.start()
        self.addCleanup(disk.stop)
        self.files = patch.object(m, "crowded", return_value=False)
        self.files.start()
        self.addCleanup(self.files.stop)

    def test_home_volume_readings_are_bounded_and_never_expose_paths(self):
        def signal(total, free, available=None):
            return m.disk_signal(total * m.GIB, free * m.GIB, (free if available is None else available) * m.GIB)
        self.assertEqual(signal(100, -1), "unknown")
        self.assertEqual(signal(0, 0), "unknown")
        self.assertEqual(m.disk_signal(100 * m.GIB, 10 * m.GIB, None), "unknown")
        self.assertEqual(signal(1024, 22), "normal")
        self.assertEqual(signal(1024, 9), "elevated")
        self.assertEqual(signal(1024, 4), "critical")
        self.assertEqual(signal(32, 4), "normal")
        # macOS can give room back. It counts, unless next to nothing is free
        # at this moment. What it says is never taken for more than the disk.
        self.assertEqual(signal(1024, 4, 300), "normal")
        self.assertEqual(signal(1024, 4, 9), "elevated")
        self.assertEqual(signal(1024, 0.5, 300), "critical")
        self.assertEqual(signal(1024, 4, 2000), "unknown")
        with patch.object(m.shutil, "disk_usage", side_effect=OSError("private folder")):
            row = sample(Fixture())
        self.assertEqual(row["disk_pressure"], "unknown")
        self.assertIsNone(row["disk_free_bytes"])
        self.assertNotIn("private", json.dumps(row))

    def test_disk_only_reading_does_not_sample_compute(self):
        with patch.object(m.sys, "platform", "linux"), \
                patch.object(m, "sample") as full:
            disk = m.collect(disk_only=True)
        full.assert_not_called()
        self.assertEqual(disk, dict(disk_total_bytes=1000 * m.GIB, disk_free_bytes=500 * m.GIB,
                                    disk_available_bytes=500 * m.GIB, disk_pressure="normal"))

    def test_a_disk_that_can_hold_no_more_files_is_full(self):
        self.files.stop()
        self.addCleanup(self.files.start)
        for files, left, pressure in ((6_000_000, 9_999, "critical"), (6_000_000, 10_000, "normal"),
                                      (65_536, 600, "critical"), (101, 1, "critical"), (100, 1, "normal"),
                                      (64, 0, "critical"), (64, 1, "normal"), (0, 0, "normal")):
            disk = Mock(f_files=files, f_favail=left)
            with self.subTest(files=files, left=left), patch.object(m.sys, "platform", "linux"), \
                    patch.object(m.os, "statvfs", return_value=disk, create=True):
                row = m.collect(disk_only=True)
            free = 0 if pressure == "critical" else 500 * m.GIB
            self.assertEqual(row, dict(disk_total_bytes=1000 * m.GIB, disk_free_bytes=free,
                                       disk_available_bytes=free, disk_pressure=pressure))

    def test_disk_only_explains_a_relative_home_path(self):
        hint = ("Compute sampling could not measure space on the home volume. "
                "Check that the home directory path is absolute and accessible, then try again.\n")
        for folder, pressure, message in ((Path("private"), "unknown", hint), (Path.cwd(), "normal", "")):
            out, err = io.StringIO(), io.StringIO()
            with patch.object(m.sys, "platform", "linux"), patch.object(m.Path, "home", return_value=folder), \
                    contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
                self.assertEqual(m.main(["--disk-only"]), 0)
            self.assertEqual(json.loads(out.getvalue())["disk_pressure"], pressure)
            self.assertEqual(err.getvalue(), message)

    def test_disk_only_skips_compute_setup_on_linux_and_macos(self):
        for platform, kind, room in (("linux", m.Linux, 500), ("darwin", m.Mac, 600)):
            with patch.object(m.sys, "platform", platform), \
                    patch.object(kind, "__init__", return_value=None) as init, \
                    patch.object(m, "mac_available", return_value=600 * m.GIB):
                disk = m.collect(disk_only=True)
            init.assert_not_called()
            self.assertEqual(disk["disk_available_bytes"], room * m.GIB)

    def test_windows_disk_only_skips_processor_counts(self):
        kernel = Mock()
        kernel.GetActiveProcessorCount.return_value = 0
        with patch.object(m.sys, "platform", "win32"), \
                patch.object(m.c, "WinDLL", return_value=kernel, create=True), \
                patch.object(m.os, "cpu_count", return_value=128) as count, \
                patch.object(m.Windows, "disk", return_value=m.shutil.disk_usage("/")):
            disk = m.collect(disk_only=True)
            self.assertEqual(disk["disk_free_bytes"], 500 * m.GIB)
            kernel.GetActiveProcessorCount.assert_not_called()
            count.assert_not_called()

            host = m.Windows()
            self.assertEqual(host.threads, 128)
            self.assertEqual(host.snapshot(), (None, None, None))
        kernel.GetActiveProcessorCount.assert_called_once_with(0xFFFF)
        count.assert_called_once_with()

    def test_missing_home_directory_leaves_disk_unknown_without_failing_sample(self):
        with patch.object(m.Path, "home", side_effect=RuntimeError("Can't determine home directory")):
            row = sample(Fixture())
        self.assertEqual(row["disk_pressure"], "unknown")
        self.assertIsNone(row["disk_total_bytes"])
        self.assertIsNone(row["disk_free_bytes"])
        self.assertEqual(row["pressure"], "normal")

    def test_a_relative_home_never_measures_the_current_directory(self):
        for folder in ("", "work", "../work"):
            with patch.object(m.Path, "home", return_value=Path(folder)):
                row = sample(Fixture())
            m.shutil.disk_usage.assert_not_called()
            self.assertEqual(row["disk_pressure"], "unknown")
            self.assertIsNone(row["disk_total_bytes"])
            self.assertIsNone(row["disk_free_bytes"])
            self.assertEqual(row["pressure"], "normal")

    def test_a_mac_reports_the_room_it_would_give_back(self):
        usage = m.shutil.disk_usage("/")._replace(total=1000 * m.GIB, free=40 * m.GIB)

        def read(platform, **reading):
            host = Fixture()
            host.platform = platform
            with patch.object(m.shutil, "disk_usage", return_value=usage), \
                    patch.object(m, "mac_available", **reading):
                return sample(host)["disk_available_bytes"] / m.GIB
        self.assertEqual(read("macos", return_value=300 * m.GIB), 300)
        self.assertEqual(read("macos", return_value=0), 40)
        self.assertEqual(read("macos", side_effect=OSError), 40)
        self.assertEqual(read("macos", return_value=9000 * m.GIB), 1000)
        self.assertEqual(read("linux", return_value=300 * m.GIB), 40)

    def test_mac_disk_fields_reuses_the_validated_home_directory(self):
        usage = m.shutil.disk_usage("/")._replace(total=1000 * m.GIB, free=40 * m.GIB)
        host = Fixture()
        host.platform = "macos"
        with patch.object(m.Path, "home", return_value=Path("/Users/example")) as home, \
                patch.object(m.shutil, "disk_usage", return_value=usage), \
                patch.object(m, "mac_available", return_value=300 * m.GIB) as available:
            disk = m.disk_fields(host)
        home.assert_called_once_with()
        available.assert_called_once_with(Path("/Users/example"))
        self.assertEqual(disk["disk_available_bytes"], 300 * m.GIB)

    def test_mac_disk_ignores_a_failed_number_conversion(self):
        usage = m.shutil.disk_usage("/")._replace(free=4 * m.GIB)
        lib, ref = Mock(), Mock(return_value=c.c_void_p(22))
        lib.CFURLCopyResourcePropertyForKey.return_value = True

        def convert(_number, _kind, value):
            value._obj.value = 300 * m.GIB
            return ok

        lib.CFNumberGetValue.side_effect = convert
        with patch.object(m, "core_foundation", return_value=(lib, ref)), \
                patch.object(m.shutil, "disk_usage", return_value=usage):
            for ok, room, pressure in ((False, 4, "critical"), (True, 300, "normal")):
                disk = m.disk_fields(m.Mac)
                self.assertEqual(disk["disk_available_bytes"], room * m.GIB)
                self.assertEqual(disk["disk_pressure"], pressure)

    def test_mac_available_stops_if_corefoundation_returns_no_url(self):
        class CoreFoundation:
            @staticmethod
            def CFURLCreateFromFileSystemRepresentation(*_args):
                return None

            @staticmethod
            def CFURLCopyResourcePropertyForKey(*_args):
                raise AssertionError("must not query a null url")

            @staticmethod
            def CFNumberGetValue(*_args):
                raise AssertionError("must not read a null number")

            @staticmethod
            def CFRelease(*_args):
                raise AssertionError("must not release a null url")

        with patch.object(m.c, "CDLL", return_value=CoreFoundation()):
            self.assertIsNone(m.mac_available("/Users/example"))

    def test_mac_available_releases_corefoundation_objects_on_error(self):
        released = []

        class Ref(c.c_void_p):
            @staticmethod
            def in_dll(_lib, _name):
                return 33

        class CoreFoundation:
            @staticmethod
            def CFURLCreateFromFileSystemRepresentation(*_args):
                return 11

            @staticmethod
            def CFURLCopyResourcePropertyForKey(_url, _key, number, _error):
                number._obj.value = 22
                return True

            @staticmethod
            def CFNumberGetValue(*_args):
                raise OSError("conversion failed")

            @staticmethod
            def CFRelease(reference):
                released.append(reference.value if isinstance(reference, c.c_void_p) else reference)

        with patch.object(m, "core_foundation", return_value=(CoreFoundation(), Ref)):
            with self.assertRaises(OSError):
                m.mac_available("/Users/example")
        self.assertEqual(released, [22, 11])

    @unittest.skipUnless(sys.platform == "darwin", "CoreFoundation")
    def test_the_real_reading_of_a_mac_is_at_least_what_is_free(self):
        together.outside(self, "The Mac's own answer")
        usage = self.usage(Path.home())
        room = m.mac_available(Path.home())
        self.assertTrue(usage.free - m.GIB <= room <= usage.total, (usage, room))
        self.assertEqual(m.mac_available("/no/such/folder"), 0)

    def test_native_read_only_sample_matches_closed_public_shape(self):
        raw = Path(m.__file__).read_bytes()
        env = {k: os.environ[k] for k in ("SystemRoot", "WINDIR", "PATH", "TEMP", "TMP") if k in os.environ}
        env["SPOOL_PRIVATE_FIXTURE"] = "never include my private context"
        start = int(time.time())
        with tempfile.TemporaryDirectory() as home:  # The Spool installed here would add its version.
            result = subprocess.run(
                [sys.executable, "-I", "-S", "-"], input=raw, env={**env, "HOME": home, "USERPROFILE": home},
                capture_output=True, timeout=10,
            )
        self.assertEqual(result.returncode, 0)
        self.assertFalse(result.stderr)
        self.assertLess(len(result.stdout), 2048)
        self.assertNotRegex(result.stdout.decode(), r"(?i)serial|username|user name")
        row = json.loads(result.stdout)
        self.assertEqual(set(row), FIELDS)
        self.assertEqual(row["version"], 1)
        self.assertIn(row["platform"], ("macos", "linux", "windows"))
        self.assertTrue(start <= row["observed_at"] <= int(time.time()))
        self.assertGreater(row["cpu_threads"], 0)
        self.assertGreater(row["ram_total_bytes"], 0)
        self.assertGreaterEqual(row["sample_ms"], 200)
        if row["cpu_busy_bps"] is not None:
            self.assertTrue(0 <= row["cpu_busy_bps"] <= 10000)
        for key in ["memory_pressure", "pressure"]:
            self.assertIn(row[key], ("normal", "elevated", "critical", "unknown"))
        for field in ["swap_used_bytes", "ram_available_bytes"]:
            if row[field] is not None:
                self.assertTrue(0 <= row[field] <= row[field.split("_")[0] + "_total_bytes"])
        if sys.platform == "win32":
            self.assertIsNone(row["load_1m"])
            self.assertIsNone(row["swap_in_bytes_per_sec"])
        if sys.platform == "darwin":
            self.assertIsNotNone(row["compressed_bytes"])
            self.assertIsNotNone(row["ram_available_bytes"])

    def test_sample_uses_counter_deltas_and_monotonic_elapsed_time(self):
        row = sample(Fixture())
        self.assertEqual(set(row), FIELDS)
        self.assertEqual(row["cpu_busy_bps"], 3000)
        self.assertEqual(row["sample_ms"], 250)
        self.assertEqual(row["load_1m"], 1.235)
        self.assertEqual(row["swap_in_bytes_per_sec"], 4096)
        self.assertEqual(row["swap_out_bytes_per_sec"], 8192)
        self.assertEqual(row["pressure"], "normal")

    def test_model_servers_are_told_by_name_with_what_all_their_programs_hold(self):
        def names(*commands):
            return [row["name"] for row in m.model_servers((m.GIB, 1, command) for command in commands)]
        for command, name in {
            "ollama serve": "Ollama",
            "/Applications/Ollama.app/Contents/Resources/ollama runner --model /private/a": "Ollama",
            "ollama.exe": "Ollama",
            "omlx-server": "oMLX",
            "omlx-server: idle": "oMLX",
            "/opt/bin/llama-server -m a.gguf": "llama-server",
            "/usr/bin/python3.12 -m mlx_lm.server --port 1": "MLX LM",
            "python3 -I /opt/bin/vllm serve a": "vLLM",
            "/Applications/LM Studio.app/Contents/MacOS/LM Studio --run": "LM Studio",
            "LM Studio.exe": "LM Studio",
            "/home/a/.lmstudio/bin/node server.js": "LM Studio",
        }.items():
            self.assertEqual(names(command), [name], command)
        # Files and folders that are only called so are none.
        self.assertEqual(names("vim ollama", "/src/ollama/build --all", "python3 ollama_client.py",
                               "python3 -c import vllm", "grep omlx", "myollama serve", ""), [])
        row = sample(Fixture(), programs=[
            (m.GIB, 1.5, "ollama serve --key private"), (3 * m.GIB, 2, "ollama runner"),
            (m.GIB - 1, 9, "vllm serve"), (9 * m.GIB, 9, "cc")])
        self.assertEqual(row["model_servers"], [dict(name="Ollama", memory_bytes=4 * m.GIB, cpu_ms=3500)])
        err = io.StringIO()
        with contextlib.redirect_stderr(err):
            row = sample(Fixture(), programs=subprocess.TimeoutExpired("ps", 5))
        self.assertEqual(row["model_servers"], [])
        self.assertEqual(err.getvalue(), "Compute sampling could not inspect running processes. "
                                         "Model servers are missing from the report. "
                                         "Check that the system process list is readable and try again.\n")

    def test_ollama_runner_processes_count_toward_ollama_memory(self):
        rows = [(2 * m.GIB, 1, "/tmp/ollama/ollama_llama_server --model a.gguf")]
        self.assertEqual(m.model_servers(rows),
                         [dict(name="Ollama", memory_bytes=2 * m.GIB, cpu_ms=1000)])

    def test_model_server_cpu_is_rounded_after_its_programs_are_added(self):
        rows = [(m.GIB // 10, 0.0004, "ollama serve")] * 20
        server = dict(name="Ollama", memory_bytes=20 * (m.GIB // 10), cpu_ms=8)
        self.assertEqual(m.model_servers(rows), [server])

    def test_model_servers_match_consecutive_copies_of_a_command_once(self):
        rows = [(m.GIB // 2, 0.5, "ollama.exe")] * 20
        rows += [(m.GIB, 2, "vllm.exe"), (m.GIB, 3, "worker.exe")]
        with patch.object(m, "SERVER", wraps=m.SERVER) as server:
            result = m.model_servers(rows)
        self.assertEqual(server.match.call_count, 3)
        self.assertEqual(result, [dict(name="Ollama", memory_bytes=10 * m.GIB, cpu_ms=10000),
                                  dict(name="vLLM", memory_bytes=m.GIB, cpu_ms=2000)])

    def test_running_checks_repeated_commands_once_and_keeps_each_reading(self):
        text = b"524288 00:00:01 ollama serve\n1048576 00:00:02 ollama serve\n" * 10
        text += b"1024 00:00:03 grep ollama\n" * 20
        text += b"1048576 00:00:04 vllm serve\n"
        with patch.object(m.subprocess, "Popen", return_value=listing(text)), \
                patch.object(m, "SERVER", wraps=m.SERVER) as server, \
                patch.object(m, "float", wraps=float, create=True) as number:
            rows = list(m.running())
        self.assertEqual(server.match.call_count, 3)
        self.assertEqual(number.call_count, 9)  # Three fields for each distinct server time.
        expected = [(m.GIB // 2, 1.0, "ollama serve"), (m.GIB, 2.0, "ollama serve")] * 10
        self.assertEqual(rows, expected + [(m.GIB, 4.0, "vllm serve")])

    def test_running_scans_identical_ps_rows_once_and_counts_every_process(self):
        text = b"524288 00:00:01 ollama serve\n" * 20
        text += b"1024 00:00:03 worker\n" * 20
        text += b"bad 00:00:04 ollama serve\n" * 10
        text += b"1048576 00:00:02 ollama serve\n"
        with patch.object(m.subprocess, "Popen", return_value=listing(text)), \
                patch.object(m, "SERVER_BYTES", wraps=m.SERVER_BYTES) as server:
            rows = m.model_servers(m.running())
        self.assertEqual(server.search.call_count, 4)
        self.assertEqual(rows, [dict(name="Ollama", memory_bytes=11 * m.GIB, cpu_ms=22000)])

    def test_running_parses_time_only_for_model_servers(self):
        text = "\n".join(f"1024 0:01.00 worker{number}" for number in range(12)).encode()
        text += b"\n1024 0:01.00 omlx-server\n"
        calls = []
        real = float

        def counted(value):
            calls.append(value)
            return real(value)

        with patch.object(m.subprocess, "Popen", return_value=listing(text)), \
                patch.object(m, "float", counted, create=True):
            rows = list(m.running())
        self.assertEqual(len(calls), 2)
        self.assertEqual(rows, [(1024**2, 1.0, "omlx-server")])

    def test_running_and_server_summary_match_alternating_commands_once(self):
        text = (b"524288 00:00:01 ollama serve\n"
                b"1048576 00:00:02 vllm serve\n") * 20
        with patch.object(m.subprocess, "Popen", return_value=listing(text)), \
                patch.object(m, "SERVER", wraps=m.SERVER) as server:
            rows = list(m.running())
            result = m.model_servers(rows)
        self.assertEqual(server.match.call_count, 4)
        self.assertEqual(result, [dict(name="Ollama", memory_bytes=10 * m.GIB, cpu_ms=20000),
                                  dict(name="vLLM", memory_bytes=20 * m.GIB, cpu_ms=40000)])

    def test_running_reuses_repeated_cpu_times_for_each_process(self):
        text = b"524288 00:00:01 ollama serve\n1048576 00:00:01 vllm serve\n" * 20
        text += (b"1048576 00:bad:01 ollama serve\n"
                 b"1048576 00:00:01 ollama serve\n"
                 b"1048576 00:00:02 vllm serve\n")
        with patch.object(m.subprocess, "Popen", return_value=listing(text)), \
                patch.object(m, "float", wraps=float, create=True) as number:
            rows = m.model_servers(m.running())
        self.assertEqual(number.call_count, 8)
        self.assertEqual(rows, [dict(name="Ollama", memory_bytes=11 * m.GIB, cpu_ms=21000),
                                dict(name="vLLM", memory_bytes=21 * m.GIB, cpu_ms=22000)])

    def test_running_decodes_only_lines_that_can_name_a_model_server(self):
        decodes = []

        class Line(bytes):
            def decode(self, *args):
                decodes.append(self)
                return super().decode(*args)

        lines = [Line(f"1024 0:01.00 worker{number}\n".encode()) for number in range(12)]
        lines += [Line(f"1024 0:01.00 caf\u00e9{number}\n".encode()) for number in range(12)]
        lines.append(Line(b"1024 0:01.00 omlx-server\n"))
        output = contextlib.nullcontext(Mock(stdout=iter(lines), returncode=0))
        with patch.object(m.subprocess, "Popen", return_value=output):
            rows = list(m.running())
        self.assertEqual(len(decodes), 1)
        self.assertEqual(rows, [(1024**2, 1.0, "omlx-server")])

    def test_programs_are_read_as_macos_and_linux_print_them(self):
        text = (b"  1024     0:01.50 /sbin/launchd\n1048576   90:12.42 omlx-server  -a b\n"
                b"  2048 1-02:03:04 ollama serve\n     0 00:00:00 \n")
        with patch.object(m.subprocess, "Popen", return_value=listing(text)):
            rows = list(m.running())
        self.assertEqual(rows, [(m.GIB, 5412.42, "omlx-server  -a b"),
                                (2 * 1024**2, 93784, "ollama serve")])

    def test_malformed_program_rows_are_skipped_without_hiding_the_rest(self):
        text = (b"bad 0:01.00 omlx-server\n"
                b"-5 0:01.00 omlx-server\n"
                b"1024 -0:01.00 omlx-server\n"
                b"1024 0:nan omlx-server\n"
                b"1024 1e999:01 omlx-server\n"
                b"1024 0:01.00 omlx-server\n")
        with patch.object(m.subprocess, "Popen", return_value=listing(text)):
            self.assertEqual(list(m.running()), [(1024**2, 1.0, "omlx-server")])

    def test_a_long_command_is_not_cut_before_the_name_of_its_model_server(self):
        line = ("/opt/homebrew/Cellar/python@3.12/3.12.4/Frameworks/Python.framework/Versions/3.12/"
                "Resources/Python.app/Contents/MacOS/Python -m mlx_lm.server")

        def ps(command, **_kwargs):
            # With no terminal, macOS ps cuts the line unless told twice to be wide.
            said = line if "-ww" in command else line[:60]
            return listing(f"1048576 0:01.00 {said}\n".encode())

        with patch.object(m.subprocess, "Popen", side_effect=ps):
            self.assertEqual(m.model_servers(m.running()), [dict(name="MLX LM", memory_bytes=m.GIB, cpu_ms=1000)])

    def test_the_list_of_programs_is_never_held_whole(self):
        child = "for _ in range(4000): print('1024 0:01.00 omlx-server ' + 'x' * 1000)"
        real = subprocess.Popen

        def ps(_command, **kwargs):
            kwargs.pop("env")
            return real([sys.executable, "-I", "-S", "-c", child], **kwargs)

        tracemalloc.start()
        try:
            with patch.object(m.subprocess, "Popen", side_effect=ps):
                self.assertEqual(sum(1 for _ in m.running()), 4000)
            peak = tracemalloc.get_traced_memory()[1]
        finally:
            tracemalloc.stop()
        self.assertLess(peak, 400_000)

    def test_running_keeps_the_ps_timeout_active_while_waiting_for_exit(self):
        events = []

        class Process:
            stdout = io.BytesIO(b"1024 0:01.00 omlx-server\n")
            returncode = 0

            def __enter__(self):
                return self

            def __exit__(self, *_exc):
                events.append("wait")

            def kill(self):
                pass

        class Timer:
            def __init__(self, _seconds, _fn):
                pass

            def start(self):
                events.append("start")

            def cancel(self):
                events.append("cancel")

        with patch.object(m.subprocess, "Popen", return_value=Process()), \
                patch.object(m.threading, "Timer", Timer):
            self.assertEqual(list(m.running()), [(1024**2, 1.0, "omlx-server")])
        self.assertEqual(events, ["start", "wait", "cancel"])

        events.clear()
        class Broken:
            def __iter__(self):
                raise OSError("input failed")

        bad = Process()
        bad.stdout = Broken()
        with patch.object(m.subprocess, "Popen", return_value=bad), \
                patch.object(m.threading, "Timer", Timer):
            with self.assertRaises(OSError):
                list(m.running())
        self.assertEqual(events, ["start", "wait", "cancel"])

    def test_system_probes_do_not_inherit_the_callers_environment(self):
        seen = []

        def run(argv, **kwargs):
            seen.append((argv[0], kwargs.get("env", "inherited")))
            return subprocess.CompletedProcess([], 0, b"")

        def popen(argv, **kwargs):
            run(argv, **kwargs)
            return listing()

        mac = m.Mac.__new__(m.Mac)
        with patch.object(m, "mac_idle", side_effect=OSError), \
                patch.object(m.subprocess, "run", side_effect=run), \
                patch.object(m.subprocess, "Popen", side_effect=popen):
            self.assertEqual(list(m.running()), [])
            self.assertIsNone(m.optional(mac.idle))
        clean = {"PATH": "/usr/bin:/bin:/usr/sbin:/sbin"}
        self.assertEqual(seen, [("ps", clean), ("ioreg", clean)])

    def test_the_mac_hardware_profile_is_only_the_short_overview(self):
        calls = []

        def run(argv, **_kwargs):
            calls.append(argv)
            return subprocess.CompletedProcess([], 0, b"")

        mac = m.Mac.__new__(m.Mac)
        mac.sysctl_text = lambda _name: None
        with patch.object(m.subprocess, "run", side_effect=run):
            self.assertEqual(mac.identity(), {"model": None, "processor": None})
        self.assertEqual(calls, [["system_profiler", "-detailLevel", "mini", "SPHardwareDataType"]])

    def test_a_failed_mac_profile_falls_back_to_sysctl(self):
        mac = m.Mac.__new__(m.Mac)
        mac.sysctl_text = {"hw.model": "Mac16,5"}.get
        failed = subprocess.CompletedProcess([], 1, b"Model Name: MacBook Pro\n")
        with patch.object(m.subprocess, "run", return_value=failed):
            self.assertEqual(mac.identity(), {"model": "Mac16,5", "processor": None})

    def test_mac_identity_falls_back_to_sysctl_for_invalid_utf8_in_the_chip_name(self):
        mac = m.Mac.__new__(m.Mac)
        mac.sysctl_text = {"machdep.cpu.brand_string": "Apple M5 Max"}.get
        profile = b"Model Name: MacBook Pro\nChip: Apple M5 Ma\xff\n"
        with patch.object(m, "ask", return_value=profile):
            self.assertEqual(mac.identity(), {"model": "MacBook Pro, M5 Max", "processor": "M5 Max"})

    def test_mac_identity_skips_sysctl_when_profile_names_model_and_chip(self):
        calls = []

        def sysctl(name):
            calls.append(name)
            return {"machdep.cpu.brand_string": "Apple M5 Max", "hw.model": "Mac16,5"}.get(name)

        profile = "Hardware:\n\n    Model Name: MacBook Pro\n    Chip: Apple M5 Max\n"
        said = m.mac_identity(sysctl, profile)
        self.assertEqual(said, {"model": "MacBook Pro, M5 Max", "processor": "M5 Max"})
        self.assertEqual(calls, [])

        fallback = m.mac_identity(sysctl, "")
        self.assertEqual(fallback, {"model": "Mac16,5, M5 Max", "processor": "M5 Max"})
        self.assertEqual(calls, ["machdep.cpu.brand_string", "hw.model"])

    def test_each_system_says_whether_it_runs_on_its_battery(self):
        def new(kind):
            return kind.__new__(kind)
        for left, battery in ((-2.0, False), (-1.0, True), (3600.0, True)):
            lib = Mock(IOPSGetTimeRemainingEstimate=Mock(return_value=left))
            with patch.object(m.c, "CDLL", return_value=lib):
                self.assertIs(new(m.Mac).on_battery(), battery)
        for line, battery in ((0, True), (1, False), (255, None)):
            host = new(m.Windows)
            host.kernel = Mock(GetSystemPowerStatus=lambda status: status.__setitem__(0, line) or 1)
            self.assertIs(host.on_battery(), battery)
        with tempfile.TemporaryDirectory() as root:
            host = new(m.Linux)
            host.supplies = Path(root)
            self.assertFalse(host.on_battery())
            for name, said, battery in (
                ("AC", dict(type="Mains", online="0"), False),
                ("mouse", dict(scope="Device"), False),
                ("mouse", dict(type="Battery", status="Discharging", scope="Device"), False),
                ("BAT0", {}, None),
                ("BAT0", dict(type=""), None),
                ("BAT0", dict(type="Unknown"), None),
                ("BAT0", dict(type="Battery"), None),
                ("BAT0", dict(type="Battery", status="Unknown"), None),
                ("BAT0", dict(type="Battery", status="Full"), False),
                ("BAT0", dict(type="Battery", status="Not charging"), False),
                ("BAT0", dict(type="Battery", status="Charging"), False),
                ("BAT1", dict(type="Battery"), None),
                ("BAT0", dict(type="Battery", status="Discharging"), True),
            ):
                (Path(root) / name).mkdir(exist_ok=True)
                for file, text in said.items():
                    (Path(root) / name / file).write_text(text + "\n")
                self.assertIs(host.on_battery(), battery, name)
        if sys.platform == "darwin":
            self.assertIn(m.Mac().on_battery(), (True, False))

    def test_a_mac_says_how_long_nobody_touched_it(self):
        mac = m.Mac.__new__(m.Mac)
        with patch.object(m, "mac_idle", side_effect=OSError):
            for said, idle in ((b'  "HIDIdleTime" = 9000000000\n  "HIDIdleTime" = 61500000000\n', 9), (b"", None)):
                with patch.object(m.subprocess, "run", return_value=subprocess.CompletedProcess([], 0, said)):
                    self.assertEqual(m.optional(mac.idle), idle)
        # No other system tells it, and that is not zero seconds.
        self.assertIsNone(sample(Fixture())["idle_seconds"])

    def test_mac_idle_reads_the_hid_property_without_starting_ioreg(self):
        events = []

        class CoreFoundation:
            @staticmethod
            def CFStringCreateWithCString(_allocator, text, encoding):
                if (text, encoding) != (b"HIDIdleTime", 0x08000100):
                    raise AssertionError("wrong HID property key")
                events.append("key")
                return 11

            @staticmethod
            def CFNumberGetValue(number, kind, output):
                if (number, kind) != (22, 4):
                    raise AssertionError("wrong number conversion")
                output._obj.value = 9 * 10**9
                events.append("value")
                return True

            @staticmethod
            def CFRelease(reference):
                events.append(("release", reference))

        class IOKit:
            @staticmethod
            def IOServiceMatching(name):
                if name != b"IOHIDSystem":
                    raise AssertionError("wrong HID service")
                events.append("matching")
                return 33

            @staticmethod
            def IOServiceGetMatchingService(port, matching):
                if port != 0 or matching != 33:
                    raise AssertionError("wrong HID lookup")
                events.append("service")
                return 44

            @staticmethod
            def IORegistryEntryCreateCFProperty(service, key, allocator, options):
                if (service, key, allocator, options) != (44, 11, None, 0):
                    raise AssertionError("wrong HID property read")
                events.append("property")
                return 22

            @staticmethod
            def IOObjectRelease(service):
                events.append(("object", service))

        libraries = {
            "/System/Library/Frameworks/CoreFoundation.framework/CoreFoundation": CoreFoundation(),
            "/System/Library/Frameworks/IOKit.framework/IOKit": IOKit(),
        }
        with patch.object(m.c, "CDLL", side_effect=lambda path: libraries[path]), \
                patch.object(m.subprocess, "run", side_effect=AssertionError("ioreg started")):
            self.assertEqual(m.mac_idle(), 9)
        self.assertEqual(events.count("value"), 1)
        self.assertEqual(events.count(("release", 22)), 1)
        self.assertEqual(events.count(("release", 11)), 1)
        self.assertEqual(events.count(("object", 44)), 1)

    def test_mac_idle_releases_key_if_iokit_lookup_fails(self):
        released = []

        class CoreFoundation:
            @staticmethod
            def CFStringCreateWithCString(*_args):
                return 11

            @staticmethod
            def CFNumberGetValue(*_args):
                raise AssertionError("must not convert without a service")

            @staticmethod
            def CFRelease(reference):
                released.append(reference)

        class IOKit:
            @staticmethod
            def IOServiceMatching(_name):
                return None

            @staticmethod
            def IOServiceGetMatchingService(*_args):
                raise AssertionError("must not look up a null matching dict")

            @staticmethod
            def IORegistryEntryCreateCFProperty(*_args):
                raise AssertionError("must not read without a service")

            @staticmethod
            def IOObjectRelease(*_args):
                raise AssertionError("must not release a null service")

        libraries = {
            "/System/Library/Frameworks/CoreFoundation.framework/CoreFoundation": CoreFoundation(),
            "/System/Library/Frameworks/IOKit.framework/IOKit": IOKit(),
        }
        with patch.object(m.c, "CDLL", side_effect=lambda path: libraries[path]):
            with self.assertRaises(ValueError):
                m.mac_idle()
        self.assertEqual(released, [11])

        released.clear()
        IOKit.IOServiceMatching = staticmethod(lambda _name: 33)
        IOKit.IOServiceGetMatchingService = staticmethod(lambda *_args: (_ for _ in ()).throw(OSError("lookup failed")))
        with patch.object(m.c, "CDLL", side_effect=lambda path: libraries[path]):
            with self.assertRaises(OSError):
                m.mac_idle()
        self.assertEqual(released, [11])

    def test_gaps_regressions_and_suspend_never_invent_an_idle_sample(self):
        for last in (None, (99, 150), (150, 50), (100, 100)):
            self.assertIsNone(m.busy((100, 100), last))
        self.assertEqual(m.busy((100, 100), (100, 200)), 0)
        self.assertEqual(m.busy((100, 100), (200, 100)), 10000)
        self.assertIsNone(m.rate(10, 5, 0.25))
        self.assertIsNone(m.rate(None, 5, 0.25))
        self.assertEqual(m.rate(5, 5, 0.25), 0)
        row = sample(Fixture(), 15)
        self.assertIsNone(row["cpu_busy_bps"])
        self.assertIsNone(row["swap_in_bytes_per_sec"])
        self.assertIsNone(row["swap_out_bytes_per_sec"])
        self.assertEqual(row["pressure"], "unknown")
        self.assertEqual(row["memory_pressure"], "normal")

    def test_stale_samples_only_repeat_the_snapshot_for_mac_memory(self):
        for platform, count in (("linux", 1), ("windows", 1), ("macos", 2)):
            host = Fixture()
            host.platform = platform
            with patch.object(host, "snapshot", wraps=host.snapshot) as snapshot, \
                    patch.object(m, "disk_fields", return_value={"disk_pressure": "normal"}):
                row = sample(host, 2.5)
            self.assertEqual(snapshot.call_count, count, platform)
            self.assertIsNone(row["cpu_busy_bps"])
            self.assertIsNone(row["swap_in_bytes_per_sec"])
            self.assertIsNone(row["swap_out_bytes_per_sec"])
            self.assertEqual(row["ram_available_bytes"], 4 * m.GIB)

    def test_a_late_wake_up_on_a_saturated_machine_still_reports_pressure(self):
        def read(seconds):
            host = Fixture()
            host.readings = iter([((100, 100), 1024, 2048), ((198, 102), 2048, 4096)])
            return sample(host, seconds)
        row = read(0.8)
        self.assertEqual(row["cpu_busy_bps"], 9800)
        self.assertEqual(row["swap_in_bytes_per_sec"], 1280)
        self.assertEqual(row["swap_out_bytes_per_sec"], 2560)
        self.assertEqual(row["pressure"], "elevated")
        stale = read(2.5)
        self.assertIsNone(stale["cpu_busy_bps"])
        self.assertEqual(stale["pressure"], "unknown")

    def test_a_slow_first_reading_still_leaves_time_between_the_readings(self):
        clock = [0]
        delays = iter([0.3, 0.01])

        def wait(seconds):
            clock[0] += seconds

        def snapshot():
            # One tick of work follows the first reading, then only idle time.
            wait(next(delays))
            ticks = round((clock[0] - 0.3) * 100)
            work = min(1, ticks)
            return (work, ticks - work), None, None
        host = Fixture()
        host.snapshot = snapshot
        with patch.object(m.time, "monotonic", side_effect=lambda: clock[0]), \
                patch.object(m.time, "sleep", side_effect=wait):
            row = m.sample(host)
        self.assertEqual(row["cpu_busy_bps"], 385)
        self.assertEqual(row["pressure"], "normal")

    def test_a_slow_first_reading_is_not_part_of_the_measured_time(self):
        clock = [0]
        delays = iter([2, 0])

        def wait(seconds):
            clock[0] += seconds

        host = Fixture()
        read = host.snapshot

        def snapshot():
            wait(next(delays))
            return read()
        host.snapshot = snapshot
        with patch.object(m.time, "monotonic", side_effect=lambda: clock[0]), \
                patch.object(m.time, "sleep", side_effect=wait):
            row = m.sample(host)
        self.assertEqual(row["sample_ms"], 250)
        self.assertEqual(row["swap_in_bytes_per_sec"], 4096)
        self.assertEqual(row["swap_out_bytes_per_sec"], 8192)
        self.assertEqual(row["cpu_busy_bps"], 3000)
        self.assertEqual(row["pressure"], "normal")

    def test_a_slow_second_reading_is_not_part_of_the_measured_time(self):
        clock = [0]
        delays = iter([0, 2])

        def wait(seconds):
            clock[0] += seconds

        host = Fixture()
        read = host.snapshot

        def snapshot():
            wait(next(delays))
            return read()
        host.snapshot = snapshot
        with patch.object(m.time, "monotonic", side_effect=lambda: clock[0]), \
                patch.object(m.time, "sleep", side_effect=wait):
            row = m.sample(host)
        self.assertEqual(row["sample_ms"], 250)
        self.assertEqual(row["swap_in_bytes_per_sec"], 4096)
        self.assertEqual(row["swap_out_bytes_per_sec"], 8192)
        self.assertEqual(row["cpu_busy_bps"], 3000)
        self.assertEqual(row["pressure"], "normal")

    def test_linux_guest_time_is_not_counted_twice_and_affinity_selects_only_matching_cores(self):
        ticks = ("cpu  60 10 20 90 20 10 5 5 55 5\n"
                 "cpu0 50 10 10 50 0 0 0 0 40 5\n"
                 "cpu1 10 0 10 40 20 10 5 5 15 0\n")
        self.assertEqual(m.linux_cpu(ticks), (110, 110))
        self.assertEqual(m.linux_cpu(ticks, {1}), (40, 60))
        self.assertIsNone(m.linux_cpu(ticks, {1, 2}))
        self.assertIsNone(m.linux_cpu("cpu 1 2"))
        self.assertEqual(m.linux_cpu("cpu 1 2 3 4"), (6, 4))

    def test_linux_cpu_splits_only_rows_in_the_affinity_mask(self):
        splits = []

        class Line(str):
            def split(self, *args, **kwargs):
                splits.append(self)
                return super().split(*args, **kwargs)

        lines = [Line("cpu 2016 0 0 64\n")]
        lines += [Line(f"  cpu{n}\t{n} 0 0 1\n") for n in range(64)]
        self.assertEqual(m.linux_cpu(lines, {1, 63}), (64, 2))
        self.assertEqual(len(splits), 2)

    def test_linux_cpu_does_not_scan_stat_for_an_empty_selection(self):
        visited = []

        def lines():
            for line in ["cpu 1 2 3 4\n"] + ["cpu0 1 0 0 1\n"] * 100:
                visited.append(line)
                yield line

        self.assertIsNone(m.linux_cpu(lines(), set()))
        self.assertEqual(visited, [])

    def test_linux_cpu_stops_scanning_stat_after_the_aggregate_counters(self):
        visited = []

        class Lines:
            def __iter__(self):
                for line in ("cpu 1 2 3 4", "cpu0 1 0 0 1",
                             "cpu1 1 0 0 1"):
                    visited.append(line)
                    yield line

            def splitlines(self):
                return list(iter(self))

        self.assertEqual(m.linux_cpu(Lines()), (6, 4))
        self.assertEqual(visited, ["cpu 1 2 3 4"])

    def test_proc_reads_only_the_lines_a_counter_parser_needs(self):
        read = []

        class File:
            def __init__(self):
                self.lines = iter([b"cpu 1 2 3 4\n"] + [b"cpu0 1 0 0 1\n"] * 100)

            def __enter__(self):
                return self

            def __exit__(self, *_exc):
                pass

            def read(self, _size=-1):
                lines = list(self.lines)
                read.extend(lines)
                return b"".join(lines)

            def readline(self, _size=-1):
                line = next(self.lines, b"")
                if line:
                    read.append(line)
                return line

        with patch.object(m.Path, "open", return_value=File()):
            self.assertEqual(m.linux_cpu(m.proc("stat")), (6, 4))
        self.assertEqual(read, [b"cpu 1 2 3 4\n"])

    def test_linux_uses_only_aggregate_interfaces_and_page_equivalent_io(self):
        files = {
            "stat": "cpu 10 0 0 20\ncpu0 8 0 0 9\ncpu1 2 0 0 11\n",
            "meminfo": "MemTotal: 8388608 kB\nMemFree: 2048 kB\nMemAvailable: 2097152 kB\n"
                       "SwapTotal: 4096 kB\nSwapFree: 1024 kB\n",
            "vmstat": "pswpin 4\npswpout 12\npgpgout 321\n",
            "pressure/memory": "some avg10=1.50 avg60=0.00 total=3000000\nfull avg10=0.00",
        }
        with patch.object(m.os, "sched_getaffinity", return_value={1}, create=True), \
                patch.object(m.os, "cpu_count", return_value=2), \
                patch.object(m.os, "sysconf", return_value=4096, create=True), \
                patch.object(m, "proc", side_effect=lambda name: files[name]) as read:
            host = m.Linux()
            self.assertEqual(host.threads, 1)
            self.assertEqual(host.snapshot(), ((2, 11), 16384, 49152))
            with patch.object(m.os, "cpu_count", return_value=None):
                self.assertEqual(m.Linux().snapshot()[0], (2, 11))
            memory = host.memory()
            self.assertEqual(memory["ram_available_bytes"], 2 * m.GIB)
            self.assertEqual(memory["swap_used_bytes"], 3 * 1024**2)
            self.assertEqual(memory["memory_pressure"], "elevated")
            self.assertEqual({call.args[0] for call in read.call_args_list}, set(files))
        self.assertEqual(m.linux_stalls("full avg10=1.00"), "critical")
        self.assertEqual(m.linux_stalls("some avg10=0.10"), "unknown")

    def test_linux_swap_counters_must_fit_in_64_bits_as_bytes(self):
        limit = (2**64 - 1) // 4096
        raw = f"pswpin {limit}\npswpout {limit + 1}\n"
        self.assertEqual(m.linux_counters(raw, ("pswpin", "pswpout"), [], 4096), [limit * 4096, None])

    def test_linux_swap_counters_skip_unrelated_rows_before_splitting(self):
        splits = []

        class Line(str):
            def split(self, *args, **kwargs):
                splits.append(self)
                return super().split(*args, **kwargs)

        lines = [Line(f"nr_pages_{n} 0\n") for n in range(100)]
        lines += [Line("pswpin_extra 9\n"), Line("pswpout\t12\n"), Line("  pswpin 4\n")]
        self.assertEqual(m.linux_counters(lines, ("pswpin", "pswpout"), [], 4096), [16384, 49152])
        self.assertLessEqual(len(splits), 3)

    def test_linux_snapshot_skips_vmstat_without_a_valid_page_size(self):
        files = {"stat": ["cpu 1 2 3 4\n"],
                 "vmstat": [f"nr_pages_{n} 0\n" for n in range(100)] + ["pswpin 4\n", "pswpout 12\n"]}
        read = []

        def lines(name):
            for line in files[name]:
                read.append(name)
                yield line

        host = m.Linux.__new__(m.Linux)
        host.selected = None
        with patch.object(m, "proc", side_effect=lines):
            for page in (None, 0, -1):
                host.page = page
                self.assertEqual(host.snapshot(), ((6, 4), None, None))
                self.assertEqual(read, ["stat"])
                read.clear()
            host.page = 4096
            self.assertEqual(host.snapshot(), ((6, 4), 16384, 49152))
            self.assertEqual(len(read), 103)

    def test_linux_snapshot_keeps_complete_swap_counters_at_the_proc_read_limit(self):
        host = m.Linux.__new__(m.Linux)
        host.selected, host.page = None, 4096
        # The extra byte past the limit is only the first digit of 12.
        raw = b"pswpin 4\npswpout ".ljust(1024 * 1024) + b"12\n"
        with patch.object(m.Path, "open", side_effect=[io.BytesIO(b"cpu 1 2 3 4\n"), io.BytesIO(raw)]):
            self.assertEqual(host.snapshot(), ((6, 4), 16384, None))

    def test_linux_snapshot_stops_reading_vmstat_after_both_swap_counters(self):
        visited = []

        class Lines:
            def __init__(self, text):
                self.text = text

            def __iter__(self):
                for line in io.StringIO(self.text):
                    visited.append(line.rstrip("\n"))
                    yield line

        files = {"stat": "cpu 1 2 3 4\n",
                 "vmstat": Lines("nr_free_pages 9\npswpin 4\npswpout 12\n" + "pgpgout 321\n" * 100)}
        host = m.Linux.__new__(m.Linux)
        host.selected, host.page = None, 4096
        with patch.object(m, "proc", side_effect=lambda name: files[name]):
            for _ in range(2):
                self.assertEqual(host.snapshot(), ((6, 4), 16384, 49152))
        self.assertEqual(visited, ["nr_free_pages 9", "pswpin 4", "pswpout 12"] * 2)

    def test_linux_reads_stalls_only_when_they_can_raise_memory_pressure(self):
        host = m.Linux.__new__(m.Linux)
        files = {"pressure/memory": "full avg10=1.00\n"}
        with patch.object(m, "proc", side_effect=lambda name: files[name]) as read:
            for available in (4, 5):
                files["meminfo"] = f"MemTotal: 100 kB\nMemAvailable: {available} kB\n"
                self.assertEqual(host.memory()["memory_pressure"], "critical")
        self.assertEqual([call.args[0] for call in read.call_args_list], ["meminfo", "meminfo", "pressure/memory"])

    def test_linux_memory_stops_reading_meminfo_after_the_four_values_it_needs(self):
        visited = []

        class Lines:
            def __init__(self, text):
                self.text = text

            def __iter__(self):
                for line in io.StringIO(self.text):
                    visited.append(line.rstrip("\n"))
                    yield line

        needed = ["MemTotal: 10 kB", "MemFree: 1 kB", "MemAvailable: 6 kB", "SwapTotal: 4 kB", "SwapFree: 1 kB"]
        raw = Lines("\n".join(needed + ["Slab: 3 kB"] * 100))
        for _ in range(2):
            self.assertEqual(m.linux_memory(raw), dict(ram_total_bytes=10240, ram_available_bytes=6144,
                                                       swap_total_bytes=4096, swap_used_bytes=3072))
        self.assertEqual(visited, needed * 2)

    def test_linux_counter_tables_are_not_scanned_past_the_values_needed(self):
        scanned = []
        real = io.StringIO

        def counted(text):
            for line in real(text):
                scanned.append(line)
                yield line

        needed = ["MemTotal: 10 kB\n", "MemFree: 1 kB\n", "MemAvailable: 6 kB\n",
                  "SwapTotal: 4 kB\n", "SwapFree: 1 kB\n"]
        raw = "".join(needed + ["Slab: 3 kB\n"] * 100)
        with patch.object(m.io, "StringIO", counted):
            self.assertEqual(m.linux_memory(raw)["swap_used_bytes"], 3072)
        self.assertEqual(scanned, needed)

    def test_linux_keeps_critical_memory_pressure_when_meminfo_read_fails_before_swap(self):
        host = m.Linux.__new__(m.Linux)
        with patch.object(m.Path, "open") as opened:
            opened.return_value.readline.side_effect = [b"MemTotal: 8388608 kB\n", b"MemAvailable: 0 kB\n", OSError]
            values = host.memory()
        self.assertEqual(values, dict(ram_total_bytes=8 * m.GIB, ram_available_bytes=0,
                                      swap_total_bytes=None, swap_used_bytes=None, memory_pressure="critical"))

    def test_a_bad_byte_in_meminfo_leaves_other_counters_readable(self):
        raw = b"MemTotal: 10 kB\nMemAvailable: 1\xff kB\nSwapTotal: 4 kB\nSwapFree: 1 kB\n"
        with patch.object(m.Path, "open", return_value=io.BytesIO(raw)):
            values = m.linux_memory(m.proc("meminfo"))
        self.assertEqual(values, dict(ram_total_bytes=10240, ram_available_bytes=None,
                                      swap_total_bytes=4096, swap_used_bytes=3072))

    def test_linux_missing_data_stays_unknown_and_zero_swap_is_distinct(self):
        short = m.linux_memory("MemTotal: 10 kB\nMemFree: 1 kB\nSwapFree: 0 kB")
        self.assertIsNone(short["ram_available_bytes"])
        self.assertIsNone(short["swap_total_bytes"])
        self.assertIsNone(short["swap_used_bytes"])
        no_swap = m.linux_memory("SwapTotal: 0 kB\nSwapFree: 0 kB")
        self.assertEqual(no_swap["swap_used_bytes"], 0)
        invalid = m.linux_memory("SwapTotal: 0 kB\nSwapFree: 9 kB")
        self.assertIsNone(invalid["swap_used_bytes"])

    def test_mac_vm_layout_pressure_and_speculative_pages(self):
        self.assertEqual(m.MachVM.swapins.offset, 112)
        self.assertEqual(m.MachVM.compressor.offset, 128)
        self.assertEqual(c.sizeof(m.MachVM), 160)
        vm = m.MachVM(free=100, inactive=30, speculative=50, purgeable=5, compressor=9)
        swap = m.MachSwap(total=8192, used=4096)
        for level, expected in ((1, "normal"), (2, "elevated"), (4, "critical")):
            result = m.mac_memory(32 * m.GIB, vm, 16384, swap, level)
            self.assertEqual(result["ram_available_bytes"], 130 * 16384)
            self.assertEqual(result["compressed_bytes"], 9 * 16384)
            self.assertEqual(result["swap_used_bytes"], 4096)
            self.assertEqual(result["memory_pressure"], expected)
        partial = m.mac_memory(32 * m.GIB, None, 16384, None, None)
        self.assertIsNone(partial["compressed_bytes"])
        self.assertIsNone(partial["swap_used_bytes"])
        self.assertEqual(partial["memory_pressure"], "unknown")

    def test_mac_critical_kernel_pressure_outranks_a_healthy_free_count(self):
        vm = m.MachVM(free=2_000_000, inactive=500_000)
        result = m.mac_memory(32 * m.GIB, vm, 4096, None, 8)
        self.assertEqual(result["ram_available_bytes"], 2_500_000 * 4096)
        self.assertEqual(result["memory_pressure"], "critical")
        bare = m.mac_memory(32 * m.GIB, None, 4096, None, 8)
        self.assertIsNone(bare["ram_available_bytes"])
        self.assertEqual(bare["memory_pressure"], "critical")

    def test_mac_short_vm_record_cannot_create_a_false_zero_trend(self):
        host = m.Mac.__new__(m.Mac)
        host.host = 1
        def short(_port, _flavor, _record, count):
            count._obj.value = 24
            return 0
        self.assertIsNone(host.statistics(short, 4, m.MachVM(), 38))
        self.assertIsNone(host.statistics(lambda *a: 1, 4, m.MachVM(), 38))

    def test_windows_cpu_removes_idle_from_kernel_and_ignores_partial_groups(self):
        class Kernel:
            @staticmethod
            def GetSystemTimes(idle, kernel, user):
                idle._obj.value, kernel._obj.value, user._obj.value = 200, 275, 25
                return 1
        host = m.Windows.__new__(m.Windows)
        host.kernel, host.threads = Kernel(), 24
        self.assertEqual(host.snapshot(), ((100, 200), None, None))
        host.threads = 128
        self.assertEqual(host.snapshot(), (None, None, None))

    def test_actual_windows_pagefiles_are_separate_from_commit_and_mask_filenames(self):
        class Kernel:
            @staticmethod
            def K32GetPerformanceInfo(stats, size):
                if size != c.sizeof(m.Performance):
                    raise AssertionError("wrong performance structure size")
                info = stats._obj
                info.page_size, info.physical, info.available = 4096, 12000, 8000
                info.committed, info.limit = 14000, 16000
                return 1

            @staticmethod
            def K32EnumPageFilesW(callback, context):
                for total, used in ((1000, 200), (2000, 600)):
                    entry = m.PageFile(cb=c.sizeof(m.PageFile), total=total, used=used)
                    if not callback(context, c.pointer(entry), None):
                        return 0
                return 1

        host = m.Windows.__new__(m.Windows)
        host.kernel = Kernel()
        with patch.object(c, "WINFUNCTYPE", c.CFUNCTYPE, create=True):
            row = host.memory()
            self.assertEqual(row["commit_limit_bytes"], 16000 * 4096)
            self.assertEqual(row["commit_used_bytes"], 14000 * 4096)
            self.assertEqual(row["swap_total_bytes"], 3000 * 4096)
            self.assertEqual(row["swap_used_bytes"], 800 * 4096)
            self.assertEqual(row["memory_pressure"], "elevated")
            with patch.object(host.kernel, "K32EnumPageFilesW", return_value=0):
                missing = host.memory()
            self.assertIsNone(missing["swap_used_bytes"])
            self.assertEqual(missing["commit_used_bytes"], row["commit_used_bytes"])

    def test_windows_names_the_programs_it_may_look_at_and_closes_them_again(self):
        paths = {1: None, 2: "C:\\Program Files\\Ollama\\ollama.exe",
                 3: "C:\\Users\\a\\.LMStudio\\bin\\node.exe", 4: "C:\\Windows\\explorer.exe",
                 5: "C:\\Users\\a\\.lmstudio-old\\bin\\node.exe"}
        still_open = []

        def open_process(rights, inherit, pid):
            if rights.value != 0x1000 or paths[pid.value] is None:
                return None
            still_open.append(pid.value)
            return pid.value

        class Kernel:
            OpenProcess = staticmethod(open_process)

            @staticmethod
            def K32EnumProcesses(ids, size, used):
                ids[:len(paths)] = list(paths)
                used._obj.value = 4 * len(paths)
                return 1

            @staticmethod
            def QueryFullProcessImageNameW(program, flags, path, length):
                path.value = paths[program.value]
                return 1

            @staticmethod
            def K32GetProcessMemoryInfo(program, memory, size):
                if size != c.sizeof(m.ProcessMemory):
                    raise AssertionError("wrong memory structure size")
                memory._obj.used = program.value * m.GIB
                return 1

            @staticmethod
            def GetProcessTimes(program, made, ended, kernel, user):
                kernel._obj.value, user._obj.value = 10_000_000, 5_000_000
                return 1

            @staticmethod
            def CloseHandle(program):
                still_open.remove(program.value)

        host = m.Windows.__new__(m.Windows)
        host.kernel = Kernel()
        self.assertEqual(m.model_servers(host.running()), [
            dict(name="LM Studio", memory_bytes=3 * m.GIB, cpu_ms=1500),
            dict(name="Ollama", memory_bytes=2 * m.GIB, cpu_ms=1500)])
        self.assertEqual(still_open, [])
        # A handle is as wide as a pointer. By default ctypes would cut it off.
        self.assertIs(open_process.restype, c.c_void_p)

        # Only the copy of node.exe under .lmstudio is a server.
        studio, other = paths[3], paths[5]
        paths = {1: studio, 2: studio}
        paths.update({pid: other for pid in range(3, 23)})
        with patch.object(m, "SERVER", wraps=m.SERVER) as server:
            rows = list(host.running())
        self.assertEqual(server.match.call_count, 2)
        self.assertEqual(rows, [(m.GIB, 1.5, "/.lmstudio/"), (2 * m.GIB, 1.5, "/.lmstudio/")])
        self.assertEqual(still_open, [])

    def test_windows_running_skips_memory_and_time_calls_for_other_programs(self):
        paths = {1: "C:\\Program Files\\Ollama\\ollama.exe"}
        paths.update({pid: f"C:\\Windows\\worker{pid}.exe" for pid in range(2, 22)})
        calls = {"memory": 0, "times": 0}
        still_open = []

        class Kernel:
            @staticmethod
            def K32EnumProcesses(ids, size, used):
                ids[:len(paths)] = list(paths)
                used._obj.value = 4 * len(paths)
                return 1

            @staticmethod
            def OpenProcess(_rights, _inherit, pid):
                still_open.append(pid.value)
                return pid.value

            @staticmethod
            def QueryFullProcessImageNameW(program, _flags, path, _length):
                path.value = paths[program.value]
                return 1

            @staticmethod
            def K32GetProcessMemoryInfo(_program, memory, _size):
                calls["memory"] += 1
                memory._obj.used = 2 * m.GIB
                return 1

            @staticmethod
            def GetProcessTimes(_program, _made, _ended, kernel, user):
                calls["times"] += 1
                kernel._obj.value, user._obj.value = 10_000_000, 5_000_000
                return 1

            @staticmethod
            def CloseHandle(program):
                still_open.remove(program.value)

        host = m.Windows.__new__(m.Windows)
        host.kernel = Kernel()
        self.assertEqual(m.model_servers(host.running()), [
            dict(name="Ollama", memory_bytes=2 * m.GIB, cpu_ms=1500)])
        self.assertEqual(calls, {"memory": 1, "times": 1})
        self.assertEqual(still_open, [])

        # The same executable name alternates between server and worker folders.
        paths = {}
        for pid in range(1, 41):
            folder = ".lmstudio" if pid % 2 else ".lmstudio-old"
            paths[pid] = rf"C:\jobs\{pid}\{folder}\node.exe"
        calls = {"memory": 0, "times": 0}
        with patch.object(m, "SERVER", wraps=m.SERVER) as server:
            rows = list(host.running())
        self.assertEqual(server.match.call_count, 2)
        self.assertEqual(rows, [(2 * m.GIB, 1.5, "/.lmstudio/")] * 20)
        self.assertEqual(calls, {"memory": 20, "times": 20})
        self.assertEqual(still_open, [])

    def test_windows_running_reuses_buffers_across_processes(self):
        paths = {pid: "C:\\Program Files\\Ollama\\ollama.exe" for pid in range(1, 11)}
        paths.update({pid: f"C:\\Windows\\worker{pid}.exe" for pid in range(11, 111)})
        buffers = []
        arguments, closed = [], []
        real_buffer = c.create_unicode_buffer

        def counted_buffer(size):
            buffers.append(size)
            return real_buffer(size)

        class Kernel:
            @staticmethod
            def K32EnumProcesses(ids, _size, used):
                ids[:len(paths)] = list(paths)
                used._obj.value = 4 * len(paths)
                return 1

            @staticmethod
            def OpenProcess(_rights, _inherit, pid):
                arguments.extend((_rights, pid))
                return pid.value

            @staticmethod
            def QueryFullProcessImageNameW(program, _flags, path, length):
                arguments.extend((program, _flags))
                if length._obj.value != 1024:
                    raise AssertionError("buffer length was not reset")
                path.value = paths[program.value]
                length._obj.value = len(path.value)
                return 1

            @staticmethod
            def K32GetProcessMemoryInfo(_program, memory, _size):
                memory._obj.used = 2 * m.GIB
                return 1

            @staticmethod
            def GetProcessTimes(_program, _made, _ended, kernel, user):
                kernel._obj.value, user._obj.value = 10_000_000, 5_000_000
                return 1

            @staticmethod
            def CloseHandle(_program):
                closed.append(_program.value)

        host = m.Windows.__new__(m.Windows)
        host.kernel = Kernel()
        with patch.object(m.c, "create_unicode_buffer", counted_buffer), \
                patch.object(m.c, "byref", wraps=c.byref) as byref:
            self.assertEqual(m.model_servers(host.running()), [
                dict(name="Ollama", memory_bytes=20 * m.GIB, cpu_ms=15000)])
        self.assertEqual(buffers, [1024])
        self.assertEqual(closed, list(paths))
        self.assertEqual(len(arguments), 4 * len(paths))
        self.assertEqual(len({id(arg) for arg in arguments}), 4)  # Rights, PID, handle and flags.
        self.assertEqual(byref.call_count, 7)  # List size, path length, memory and four times.

    def test_windows_running_closes_process_handle_on_early_exit_or_error(self):
        still_open = []
        fail = [False]

        class Kernel:
            @staticmethod
            def K32EnumProcesses(ids, _size, used):
                ids[0] = 1
                used._obj.value = 4
                return 1

            @staticmethod
            def OpenProcess(_rights, _inherit, pid):
                still_open.append(pid.value)
                return pid.value

            @staticmethod
            def QueryFullProcessImageNameW(_program, _flags, path, _length):
                if fail[0]:
                    raise OSError("query failed")
                path.value = "C:\\Program Files\\Ollama\\ollama.exe"
                return 1

            @staticmethod
            def K32GetProcessMemoryInfo(_program, memory, _size):
                memory._obj.used = 2 * m.GIB
                return 1

            @staticmethod
            def GetProcessTimes(_program, _made, _ended, kernel, user):
                kernel._obj.value, user._obj.value = 10_000_000, 5_000_000
                return 1

            @staticmethod
            def CloseHandle(program):
                still_open.remove(program.value)

        host = m.Windows.__new__(m.Windows)
        host.kernel = Kernel()
        gen = host.running()
        self.assertEqual(next(gen), (2 * m.GIB, 1.5, "ollama.exe"))
        gen.close()
        self.assertEqual(still_open, [])

        fail[0] = True
        with self.assertRaises(OSError):
            list(host.running())
        self.assertEqual(still_open, [])

    def test_windows_physical_fallback_never_substitutes_commit_for_swap(self):
        class Limited:
            @staticmethod
            def GlobalMemoryStatusEx(value):
                if value._obj.length != 64:
                    raise AssertionError("wrong memory status size")
                info = value._obj
                info.physical, info.available, info.unused[0] = 8 * m.GIB, 4 * m.GIB, 90 * m.GIB
                return 1
        host = m.Windows.__new__(m.Windows)
        host.kernel, host.threads = Limited(), 4
        memory = host.memory()
        self.assertEqual(memory["ram_total_bytes"], 8 * m.GIB)
        self.assertIsNone(memory["swap_total_bytes"])
        self.assertIsNone(memory["swap_used_bytes"])

    def test_windows_memory_failure_reports_missing_total_memory_on_stderr(self):
        class Broken:
            @staticmethod
            def K32GetPerformanceInfo(_stats, _size):
                return 0

            @staticmethod
            def GlobalMemoryStatusEx(_value):
                return 0

        host = m.Windows.__new__(m.Windows)
        host.kernel, host.threads = Broken(), 4
        host.snapshot = lambda: ((100, 100), None, None)
        err = io.StringIO()
        with patch.object(m.os, "sysconf", side_effect=OSError, create=True), \
                contextlib.redirect_stderr(err):
            with self.assertRaises(ValueError):
                sample(host)
        self.assertEqual(
            err.getvalue(),
            "Compute sampling could not read total memory. "
            "Check that system counters are readable (such as /proc on Linux) and try again.\n",
        )

    def test_windows_disk_counts_only_what_the_quota_of_the_user_allows(self):
        usage = m.shutil.disk_usage("/")._replace(total=10 * m.GIB, free=500 * m.GIB)

        def read(free, ok=1):
            class Kernel:
                @staticmethod
                def GetDiskFreeSpaceExW(_path, available, total, whole):
                    available._obj.value = free * m.GIB
                    total._obj.value = 10 * m.GIB
                    whole._obj.value = 6 * m.GIB
                    return ok
            windows = m.Windows.__new__(m.Windows)
            windows.kernel = Kernel()
            host = Fixture()
            host.platform, host.disk = "windows", windows.disk
            with patch.object(m.shutil, "disk_usage", return_value=usage):
                row = sample(host)
            return row["disk_free_bytes"], row["disk_pressure"]
        self.assertEqual(read(0), (0, "critical"))
        self.assertEqual(read(4), (4 * m.GIB, "normal"))
        self.assertEqual(read(4, ok=0), (None, "unknown"))

    def test_windows_disk_asks_the_volume_for_every_number_once(self):
        calls = []

        class Kernel:
            @staticmethod
            def GetDiskFreeSpaceExW(path, available, total, free):
                calls.append(path)
                available._obj.value = 3 * m.GIB
                if total is not None:
                    total._obj.value = 10 * m.GIB
                if free is not None:
                    free._obj.value = 6 * m.GIB
                return 1

        host = m.Windows.__new__(m.Windows)
        host.kernel = Kernel()
        again = Mock(return_value=self.usage("/"))
        with patch.object(m.shutil, "disk_usage", again):
            usage = host.disk("C:/")
        self.assertEqual(calls, ["C:/"])
        again.assert_not_called()
        self.assertEqual((usage.total, usage.used, usage.free), (10 * m.GIB, 4 * m.GIB, 3 * m.GIB))

    def test_windows_pagefile_sizes_are_pages_and_not_bytes(self):
        counters = m.Performance(physical=1_000_000, available=900_000, limit=2_000_000,
                                 committed=100, page_size=4096)
        report = m.windows_memory(counters, (500_000, 100))
        self.assertEqual(report["swap_total_bytes"], 500_000 * 4096)
        self.assertEqual(report["swap_used_bytes"], 100 * 4096)

    def test_dynamic_commit_limit_keeps_physical_and_pagefile_observations(self):
        counters = m.Performance(physical=1_000_000, available=300_000, limit=900_000,
                                 committed=900_001, page_size=4096)
        report = m.windows_memory(counters, (100_000, 100))
        self.assertEqual(report["memory_pressure"], "critical")
        self.assertIsNone(report["commit_used_bytes"])
        self.assertEqual(report["swap_used_bytes"], 100 * 4096)

    def test_memory_pressure_thresholds_and_cpu_saturation(self):
        self.assertEqual(m.memory_signal(8 * m.GIB, None), "unknown")
        self.assertEqual(m.memory_signal(8 * m.GIB, 0), "critical")
        self.assertEqual(m.memory_signal(8 * m.GIB, m.GIB), "elevated")
        self.assertEqual(m.memory_signal(256 * m.GIB, 20 * m.GIB), "normal")
        self.assertEqual(m.pressure("normal", 9000, 3.9, 4), "normal")
        self.assertEqual(m.pressure("normal", 9000, 4, 4), "elevated")
        self.assertEqual(m.pressure("normal", 9500, None, 4), "elevated")
        self.assertEqual(m.pressure("critical", 0, 0, 4), "critical")
        self.assertEqual(m.pressure("unknown", 0, 0, 4), "unknown")

    def test_a_computer_with_spool_says_its_version_and_any_other_record_is_left_out(self):
        for record, said in (
            ({"places": {"app": {"kind": "desktop", "version": "0.3.0"}, "cli": {"kind": "cli", "version": "0.2.0"}}}, "0.2.0"),
            ({"places": {"app": {"kind": "desktop", "version": "0.3.0"}}}, None),
            ({"places": {"broken": {"kind": "cli"}, "cli": {"kind": "cli", "version": "0.2.0"}}}, "0.2.0"),
            ({"places": {"cli": {"kind": "cli", "version": "0.2.0 private-api-key"}}}, None),
            ([], None), (None, None),
        ):
            with tempfile.TemporaryDirectory() as home, contextlib.redirect_stdout(io.StringIO()) as out, \
                    patch.object(m.Path, "home", return_value=Path(home)), patch.object(m, "collect", return_value={"version": 1}):
                if record is not None:
                    folder = Path(home, ".local/share/spool/updates")
                    folder.mkdir(parents=True)
                    (folder / "auto.json").write_text(json.dumps(record))
                self.assertEqual(m.main(), 0)
                self.assertEqual(json.loads(out.getvalue()), {"version": 1, **({"spool": said} if said else {})})

    def test_an_oversized_spool_update_record_is_left_out(self):
        record = {"places": {"cli": {"kind": "cli", "version": "0.2.0"}},
                  "padding": "x" * 70000}
        with tempfile.TemporaryDirectory() as home:
            folder = Path(home, ".local/share/spool/updates")
            folder.mkdir(parents=True)
            (folder / "auto.json").write_text(json.dumps(record))
            with patch.object(m.Path, "home", return_value=Path(home)):
                self.assertIsNone(m.optional(m.spool))

    def test_a_symlinked_spool_update_record_is_not_followed(self):
        record = {"places": {"cli": {"kind": "cli", "version": "0.2.0"}}}
        with tempfile.TemporaryDirectory() as root:
            target = Path(root, "other.json")
            target.write_text(json.dumps(record))
            folder = Path(root, "home/.local/share/spool/updates")
            folder.mkdir(parents=True)
            try:
                (folder / "auto.json").symlink_to(target)
            except OSError:
                self.skipTest("symlinks unavailable")
            with patch.object(m.Path, "home", return_value=Path(root, "home")):
                self.assertIsNone(m.optional(m.spool))

    def test_malformed_sibling_place_does_not_hide_the_spool_cli_version(self):
        record = {"places": {"broken": None, "partial": {}, "cli": {"kind": "cli", "version": "0.2.0"}}}
        with tempfile.TemporaryDirectory() as home:
            folder = Path(home, ".local/share/spool/updates")
            folder.mkdir(parents=True)
            (folder / "auto.json").write_text(json.dumps(record))
            with patch.object(m.Path, "home", return_value=Path(home)):
                self.assertEqual(m.optional(m.spool), {"spool": "0.2.0"})

    def test_a_non_text_spool_version_never_hides_the_compute_sample(self):
        with tempfile.TemporaryDirectory() as home, contextlib.redirect_stdout(io.StringIO()) as out, \
                patch.object(m.Path, "home", return_value=Path(home)), \
                patch.object(m, "collect", return_value={"version": 1}):
            folder = Path(home, ".local/share/spool/updates")
            folder.mkdir(parents=True)
            (folder / "auto.json").write_text('{"places":{"cli":{"kind":"cli","version":NaN}}}')
            self.assertEqual(m.main(), 0)
            self.assertEqual(json.loads(out.getvalue()), {"version": 1})

    def test_a_relative_home_never_reads_spool_version_from_the_current_directory(self):
        record = {"places": {"cli": {"kind": "cli", "version": "0.2.0"}}}
        previous = os.getcwd()
        with tempfile.TemporaryDirectory() as root:
            for folder in ("", "work"):
                updates = Path(root, folder, ".local/share/spool/updates")
                updates.mkdir(parents=True)
                (updates / "auto.json").write_text(json.dumps(record))
            try:
                os.chdir(root)
                for folder in ("", "work"):
                    with contextlib.redirect_stdout(io.StringIO()) as out, \
                            patch.object(m.Path, "home", return_value=Path(folder)), \
                            patch.object(m, "collect", return_value={"version": 1}):
                        self.assertEqual(m.main(), 0)
                        self.assertEqual(json.loads(out.getvalue()), {"version": 1})
            finally:
                os.chdir(previous)

    def test_unavailable_host_returns_a_fixed_error_with_no_diagnostics(self):
        out, err = io.StringIO(), io.StringIO()
        with patch.object(m, "collect", side_effect=OSError("private machine path")), \
                contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            self.assertEqual(m.main(), 1)
        self.assertEqual(json.loads(out.getvalue()), {"version": 1, "error": "compute_unavailable"})
        self.assertEqual(err.getvalue(), "Compute sampling failed. "
                                         "Check that system counters are readable and try again.\n")

    def test_missing_or_closed_stderr_preserves_the_error_report(self):
        closed = io.StringIO()
        closed.close()
        for err in (None, closed):
            with contextlib.redirect_stdout(io.StringIO()) as out, contextlib.redirect_stderr(err):
                self.assertEqual(m.main(["--diskonly"]), 1)
            self.assertEqual(json.loads(out.getvalue()), {"version": 1, "error": "compute_unavailable"})

    def test_missing_stdout_skips_sampling_and_explains_how_to_retry(self):
        for argv in ([], ["--disk-only"]):
            err = io.StringIO()
            with contextlib.redirect_stdout(None), contextlib.redirect_stderr(err), \
                    patch.object(m, "collect", return_value={}) as collect:
                self.assertEqual(m.main(argv), 1)
            collect.assert_not_called()
            self.assertEqual(err.getvalue(), "Compute sampling has no standard output. "
                                             "Redirect stdout to a writable file or pipe and try again.\n")

    def test_an_already_closed_output_is_explained_instead_of_crashing(self):
        closed = io.StringIO()
        closed.close()
        for argv in ([], ["--disk-only"]):
            err = io.StringIO()
            with patch.object(m.sys, "stdout", closed), contextlib.redirect_stderr(err), \
                    patch.object(m, "collect", return_value={"disk_pressure": "normal"}) as collect:
                self.assertEqual(m.main(argv), 1)
            collect.assert_not_called()
            self.assertEqual(err.getvalue(), "Compute sampling could not write its report "
                                             "because the output is not writable. "
                                             "Redirect stdout to a writable file or pipe and try again.\n")

    def test_detached_stdout_skips_sampling_and_explains_how_to_retry(self):
        out = io.TextIOWrapper(io.BytesIO(), encoding="utf-8")
        out.detach().close()
        for argv in ([], ["--disk-only"]):
            err = io.StringIO()
            with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err), \
                    patch.object(m, "collect") as collect:
                self.assertEqual(m.main(argv), 1)
            collect.assert_not_called()
            self.assertIn("Redirect stdout to a writable file or pipe and try again.", err.getvalue())

    def test_read_only_stdout_skips_sampling_and_explains_how_to_retry(self):
        out = Mock(closed=False)
        out.writable.return_value = False
        out.write.side_effect = io.UnsupportedOperation("not writable")
        for argv in ([], ["--disk-only"]):
            err = io.StringIO()
            with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err), \
                    patch.object(m, "collect", return_value={"disk_pressure": "normal"}) as collect:
                self.assertEqual(m.main(argv), 1)
            collect.assert_not_called()
            out.write.assert_not_called()
            self.assertIn("Redirect stdout to a writable file or pipe and try again.", err.getvalue())

    def test_output_failures_after_sampling_explain_how_to_retry(self):
        for method, error in (("write", PermissionError("private path")), ("flush", ValueError("closed file"))):
            out, err = Mock(closed=False), io.StringIO()
            out.writable.return_value = True
            getattr(out, method).side_effect = error
            with patch.object(m, "collect", return_value={"disk_pressure": "normal"}), \
                    contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
                self.assertEqual(m.main(["--disk-only"]), 1)
            self.assertEqual(err.getvalue(), "Compute sampling could not write its report "
                                             "because the output is not writable. "
                                             "Redirect stdout to a writable file or pipe and try again.\n")

    def test_a_closed_pipe_is_explained_instead_of_crashing(self):
        class Closed:
            def write(self, _text):
                raise BrokenPipeError

            def flush(self):
                pass

            def close(self):
                raise BrokenPipeError

        err = io.StringIO()
        with patch.object(m.sys, "stdout", Closed()), \
                contextlib.redirect_stderr(err), \
                patch.object(m, "collect", return_value={"version": 1}):
            self.assertEqual(m.main(), 1)
        self.assertEqual(err.getvalue(), "Compute sampling could not write its report "
                                         "because the reader closed the pipe. "
                                         "Redirect stdout to a writable file and try again.\n")

    def test_a_broken_pipe_on_flush_explains_how_to_retry(self):
        out, err = Mock(closed=False), io.StringIO()
        out.flush.side_effect = BrokenPipeError("private path")
        with patch.object(m, "collect", return_value={"disk_pressure": "normal"}), \
                contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            self.assertEqual(m.main(["--disk-only"]), 1)
        self.assertIn("Redirect stdout to a writable file and try again.", err.getvalue())
        self.assertNotIn("private", err.getvalue())

    def test_a_full_output_device_is_explained_instead_of_crashing(self):
        class Full:
            def write(self, _text):
                raise OSError(errno.ENOSPC, os.strerror(errno.ENOSPC))

            def flush(self):
                pass

            def close(self):
                pass

        err = io.StringIO()
        with patch.object(m.sys, "stdout", Full()), \
                contextlib.redirect_stderr(err), \
                patch.object(m, "collect", return_value={"version": 1}):
            self.assertEqual(m.main(), 1)
        self.assertEqual(err.getvalue(), "Compute sampling could not write its report "
                                         "because the output device is full. "
                                         "Redirect stdout to a volume with free space and try again.\n")

    def test_a_full_disk_on_flush_explains_how_to_retry(self):
        out, err = Mock(closed=False), io.StringIO()
        out.flush.side_effect = OSError(errno.ENOSPC, "private path")
        with patch.object(m, "collect", return_value={"disk_pressure": "normal"}), \
                contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            self.assertEqual(m.main(["--disk-only"]), 1)
        self.assertIn("Redirect stdout to a volume with free space and try again.", err.getvalue())
        self.assertNotIn("private", err.getvalue())

    @unittest.skipUnless(hasattr(errno, "EDQUOT"), "disk quotas")
    def test_an_exhausted_disk_quota_explains_how_to_retry(self):
        for method in ("write", "flush"):
            out, err = Mock(closed=False), io.StringIO()
            getattr(out, method).side_effect = OSError(errno.EDQUOT, "private path")
            with patch.object(m, "collect", return_value={"disk_pressure": "normal"}), \
                    contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
                self.assertEqual(m.main(["--disk-only"]), 1)
            self.assertEqual(err.getvalue(), "Compute sampling could not write its report "
                                             "because the disk quota is exhausted. "
                                             "Redirect stdout to another volume or a pipe and try again.\n")

    def test_an_unsupported_system_says_where_sampling_works(self):
        for platform in ("freebsd14", "cygwin"):
            out, err = io.StringIO(), io.StringIO()
            with patch.object(m.sys, "platform", platform), \
                    contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
                self.assertEqual(m.main(), 1)
            self.assertEqual(json.loads(out.getvalue()), {"version": 1, "error": "compute_unavailable"})
            self.assertEqual(err.getvalue(), f"Compute sampling does not support the {platform} system. "
                                             "Retrying will not help. Use a macOS, Linux or Windows computer.\n")

    def test_unknown_arguments_are_rejected_with_a_next_step(self):
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err), \
                patch.object(m, "collect", return_value={"version": 1}) as collect:
            self.assertEqual(m.main(["--diskonly"]), 1)
        collect.assert_not_called()
        self.assertEqual(json.loads(out.getvalue()), {"version": 1, "error": "compute_unavailable"})
        self.assertEqual(err.getvalue(), "Compute sampling does not understand its arguments. "
                                         "Run it with no arguments, or with --disk-only for only disk data.\n")

    def test_missing_cpu_thread_count_skips_snapshots_but_still_checks_memory(self):
        host = m.Linux.__new__(m.Linux)
        host.threads, host.selected, host.page = None, None, 4096
        files = {"stat": ["cpu 1 2 3 4\n"],
                 "vmstat": [f"nr_pages_{n} 0\n" for n in range(100)] + ["pswpin 4\n", "pswpout 12\n"],
                 "meminfo": ["MemTotal: 100 kB\n", "MemAvailable: 4 kB\n",
                             "SwapTotal: 0 kB\n", "SwapFree: 0 kB\n"]}
        read = []

        def lines(name):
            for line in files[name]:
                read.append(name)
                yield line

        with patch.object(m, "proc", side_effect=lines), patch.object(m.time, "sleep") as sleep, \
                contextlib.redirect_stderr(io.StringIO()) as err:
            with self.assertRaises(m.ReportedValueError):
                m.sample(host)
        self.assertEqual(read, ["meminfo"] * 4)
        sleep.assert_not_called()
        self.assertIn("CPU thread count", err.getvalue())
        self.assertNotIn("total memory", err.getvalue())

    def test_main_reports_a_missing_cpu_thread_count_only_once(self):
        host = Fixture()
        host.threads = 0
        out, err = io.StringIO(), io.StringIO()
        with patch.object(m, "collect", side_effect=lambda: sample(host)), \
                contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            self.assertEqual(m.main(), 1)
        self.assertEqual(json.loads(out.getvalue()), {"version": 1, "error": "compute_unavailable"})
        self.assertIn("CPU thread count", err.getvalue())
        self.assertEqual(len(err.getvalue().splitlines()), 1)

    def test_missing_cpu_or_memory_totals_explain_what_failed_on_stderr(self):
        for threads, total, expected in (
            (0, 8 * m.GIB, "CPU thread count"),
            (4, None, "total memory"),
            (0, None, "CPU thread count or total memory"),
        ):
            host = Fixture()
            host.threads = threads
            host.memory = lambda total=total: dict(
                ram_total_bytes=total, ram_available_bytes=None,
                swap_total_bytes=None, swap_used_bytes=None, memory_pressure="unknown")
            err = io.StringIO()
            with patch.object(m.os, "sysconf", side_effect=OSError, create=True), \
                    contextlib.redirect_stderr(err):
                with self.assertRaises(ValueError):
                    sample(host)
            self.assertEqual(
                err.getvalue(),
                f"Compute sampling could not read {expected}. "
                "Check that system counters are readable (such as /proc on Linux) and try again.\n",
            )

    def test_linux_uses_the_ram_fallback_when_memtotal_is_too_large(self):
        for total in (str(2**64 // 1024), "9" * 400, str(2**64), "9" * 5000):
            host = Fixture()
            host.memory = m.Linux.__new__(m.Linux).memory
            files = {"meminfo": f"MemTotal: {total} kB\nMemAvailable: 0 kB\n", "pressure/memory": ""}
            with patch.object(m, "proc", side_effect=lambda name: files[name]), \
                    patch.object(m.os, "sysconf", side_effect=[2 * 1024 * 1024, 4096], create=True):
                row = sample(host)
            self.assertEqual(row["ram_total_bytes"], 8 * m.GIB)
            self.assertEqual(row["ram_available_bytes"], 0)
            self.assertEqual(row["memory_pressure"], "critical")

    def test_linux_ram_fallback_keeps_the_stronger_pressure_signal(self):
        linux = m.Linux.__new__(m.Linux)
        for available, expected in ((0, "critical"), (4 * 1024**2, "elevated")):
            host = Fixture()
            host.memory = linux.memory
            files = {"meminfo": f"MemAvailable: {available} kB\n", "pressure/memory": "some avg10=1.50\n"}
            with patch.object(m, "proc", side_effect=lambda name: files[name]), \
                    patch.object(m.os, "sysconf", side_effect=[2 * 1024 * 1024, 4096], create=True):
                row = sample(host)
            self.assertEqual(row["memory_pressure"], expected)
            self.assertEqual(row["pressure"], expected)

    def test_sysconf_ram_fallback_computes_memory_pressure(self):
        host = Fixture()
        host.memory = lambda: dict(ram_total_bytes=None, ram_available_bytes=m.GIB,
                                   swap_total_bytes=None, swap_used_bytes=None, memory_pressure="unknown")
        with patch.object(m.os, "sysconf", side_effect=[2 * 1024 * 1024, 4096], create=True):
            row = sample(host)
        self.assertEqual(row["ram_total_bytes"], 8 * m.GIB)
        self.assertEqual(row["memory_pressure"], "elevated")
        self.assertEqual(row["pressure"], "elevated")

    def test_linux_cpuinfo_stops_at_the_first_processor_name(self):
        first = "processor\t: 0\nmodel name\t: Example CPU\n"
        raw = first + "processor\t: 1\nvendor_id\t: ExampleVendor\n" * 160
        with tempfile.TemporaryDirectory() as root:
            base = Path(root)
            (base / "proc").mkdir()
            (base / "proc/cpuinfo").write_text(raw)
            read = []
            real = m.Path.open

            class File:
                def __init__(self, path, *args, **kwargs):
                    self.file = real(path, *args, **kwargs)

                def __enter__(self):
                    return self

                def __exit__(self, *_exc):
                    self.file.close()

                def read(self, size=-1):
                    text = self.file.read(size)
                    read.extend(text.splitlines())
                    return text

                def __iter__(self):
                    return self

                def __next__(self):
                    line = self.file.readline()
                    if not line:
                        raise StopIteration
                    read.append(line)
                    return line

            def counted(path, *args, **kwargs):
                return File(path, *args, **kwargs)

            with patch.object(m.Path, "open", counted):
                said = m.linux_identity(base)
        self.assertEqual(said["processor"], "Example CPU")
        self.assertEqual(len(read), 2)

    def test_each_system_names_the_model_a_person_knows_and_never_a_serial_or_a_user(self):
        serial, user = "SERIAL-PRIVATE-99", "login-of-alex"
        mac = (
            "Hardware:\n\n"
            "    Model Name: MacBook Pro\n"
            "    Model Identifier: Mac16,5\n"
            "    Chip: Apple M5 Max\n"
            "    Serial Number (system): " + serial + "\n"
            "    Hardware UUID: 00000000-0000-0000-0000-000000000099\n"
            "    User Name: " + user + "\n"
        )
        said = m.mac_identity(lambda name: {"machdep.cpu.brand_string": "Apple M5 Max", "hw.model": "Mac16,5"}.get(name), mac)
        self.assertEqual(said, {"model": "MacBook Pro, M5 Max", "processor": "M5 Max"})
        self.assertNotIn(serial, json.dumps(said))
        self.assertNotIn(user, json.dumps(said))
        self.assertEqual(m.mac_profile(mac).keys(), {"Model Name", "Chip"})

        with tempfile.TemporaryDirectory() as root:
            base = Path(root)
            (base / "sys/class/dmi/id").mkdir(parents=True)
            (base / "proc").mkdir()
            (base / "sys/class/dmi/id/product_name").write_text("ThinkPad T14 Gen 5\n")
            (base / "sys/class/dmi/id/sys_vendor").write_text("LENOVO\n")
            (base / "sys/class/dmi/id/product_serial").write_text(serial + "\n")
            (base / "sys/class/dmi/id/product_uuid").write_text("uuid-" + serial + "\n")
            (base / "proc/cpuinfo").write_text("model name\t: AMD Ryzen 7 PRO 8840U\nSerial\t\t: " + serial + "\n")
            said = m.linux_identity(base)
            self.assertEqual(said["model"], "LENOVO ThinkPad T14 Gen 5, AMD Ryzen 7 PRO 8840U")
            self.assertEqual(said["processor"], "AMD Ryzen 7 PRO 8840U")
            self.assertNotIn(serial, json.dumps(said))

        def read(path, name):
            table = {
                ("HARDWARE\\DESCRIPTION\\System\\BIOS", "SystemProductName"): "Surface Laptop 7",
                ("HARDWARE\\DESCRIPTION\\System\\BIOS", "SystemManufacturer"): "Microsoft Corporation",
                ("HARDWARE\\DESCRIPTION\\System\\BIOS", "SystemSerialNumber"): serial,
                ("HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0", "ProcessorNameString"): "Snapdragon X Elite",
                ("HARDWARE\\DESCRIPTION\\System\\BIOS", "RegisteredOwner"): user,
            }
            if "Serial" in name or "Owner" in name or "User" in name:
                raise AssertionError("must not read " + name)
            return table.get((path, name))
        said = m.windows_identity(read)
        self.assertEqual(said, {"model": "Surface Laptop 7, Snapdragon X Elite", "processor": "Snapdragon X Elite"})
        self.assertNotIn(serial, json.dumps(said))
        self.assertNotIn(user, json.dumps(said))

        host = Fixture()
        host.identity = lambda: {"model": "MacBook Pro, M5 Max", "processor": "M5 Max", "serial": serial, "user": user}
        row = sample(host)
        self.assertEqual(row["model"], "MacBook Pro, M5 Max")
        self.assertEqual(row["processor"], "M5 Max")
        self.assertNotIn("serial", row)
        self.assertNotIn(serial, json.dumps(row))
        self.assertNotIn(user, json.dumps(row))

        unread = Fixture()
        unread.identity = lambda: {}
        row = sample(unread)
        self.assertIsNone(row["model"])
        self.assertIsNone(row["processor"])

    def test_missing_product_names_skip_vendor_reads_and_keep_the_processor(self):
        expected = {"model": "Example CPU", "processor": "Example CPU"}
        with patch.object(m, "read_label", return_value=None) as read, \
                patch.object(m.Path, "open", return_value=io.StringIO("model name: Example CPU\n")):
            self.assertEqual(m.linux_identity(), expected)
        read.assert_called_once_with(Path("/sys/class/dmi/id/product_name"))

        values = {"SystemProductName": "System Product Name", "ProcessorNameString": "Example CPU"}
        read = Mock(side_effect=lambda _path, name: values.get(name))
        self.assertEqual(m.windows_identity(read), expected)
        self.assertEqual([call.args[1] for call in read.call_args_list], ["SystemProductName", "ProcessorNameString"])

    def test_windows_identity_ignores_non_text_registry_values(self):
        values = {"SystemProductName": "Surface Laptop 7", "SystemManufacturer": b"\x00private",
                  "ProcessorNameString": ["private", "data"]}
        said = m.windows_identity(lambda _path, name: values.get(name))
        self.assertEqual(said, {"model": "Surface Laptop 7", "processor": None})

    def test_windows_identity_keeps_readable_values_when_a_registry_entry_is_missing(self):
        closed = []

        class WinReg:
            HKEY_LOCAL_MACHINE = 1

            @staticmethod
            def OpenKey(_hive, path):
                return path

            @staticmethod
            def QueryValueEx(key, name):
                if name == "SystemManufacturer":
                    raise FileNotFoundError(name)
                return {
                    "SystemProductName": ("Surface Laptop 7", 1),
                    "ProcessorNameString": ("Snapdragon X Elite", 1),
                }[name]

            @staticmethod
            def CloseKey(key):
                closed.append(key)

        host = m.Windows.__new__(m.Windows)
        with patch.object(m, "winreg", WinReg()):
            said = host.identity()
        self.assertEqual(said, {"model": "Surface Laptop 7, Snapdragon X Elite", "processor": "Snapdragon X Elite"})
        self.assertEqual(len(closed), 3)

    def test_label_drops_abbreviated_serial_numbers(self):
        for text in ("S/N: AB1234", "Model X (s/n AB1234)"):
            self.assertIsNone(m.label(text), text)
        self.assertEqual(m.label("Graphics/Network Adapter"), "Graphics/Network Adapter")

    def test_label_drops_formatted_mac_addresses(self):
        for address in ("02:AB:cd:12:34:56", "02-AB-cd-12-34-56", "02AB.cd12.3456"):
            self.assertIsNone(m.label(f"Model X ({address})"), address)
        self.assertEqual(m.label("ThinkPad T14 Gen 5"), "ThinkPad T14 Gen 5")

    def test_label_drops_uuids_without_a_key(self):
        value = "01234567-89AB-4cde-8F01-23456789abcd"
        for text in (value, f"Model X ({value})", value.replace("-", "")):
            self.assertIsNone(m.label(text), text)
        self.assertEqual(m.label("ThinkPad T14 Gen 5"), "ThinkPad T14 Gen 5")

    def test_label_drops_password_assignments(self):
        for text in ("Password: private", "Model X (PASSWD = private)", "DB_PASSWORD=private"):
            self.assertIsNone(m.label(text), text)
        self.assertEqual(m.label("Password Protected SSD"), "Password Protected SSD")

    def test_label_drops_api_key_assignments(self):
        for text in ("API Key: private", "ApiKey=private", "Model X (api-key = private)", "OPENAI_API_KEY=private"):
            self.assertIsNone(m.label(text), text)
        self.assertEqual(m.label("API Keyboard"), "API Keyboard")

    def test_label_drops_key_assignments(self):
        for text in ("Key: private", "Model X (KEY = private)", "SSH_KEY=private"):
            self.assertIsNone(m.label(text), text)
        self.assertEqual(m.label("Keyboard"), "Keyboard")

    def test_label_drops_token_assignments(self):
        for text in ("Token: private", "Model X (TOKEN = private)", "GITHUB_TOKEN=private"):
            self.assertIsNone(m.label(text), text)
        self.assertEqual(m.label("Security Token Reader"), "Security Token Reader")

    def test_label_drops_secret_assignments(self):
        for text in ("Secret: private", "Model X (SECRET = private)", "CLIENT_SECRET=private"):
            self.assertIsNone(m.label(text), text)
        self.assertEqual(m.label("Secret Lab Chair"), "Secret Lab Chair")

    def test_label_drops_email_addresses(self):
        for text in ("alex@example.org", "Model X (Alex+work@lab.example.COM)"):
            self.assertIsNone(m.label(text), text)
        self.assertEqual(m.label("Example CPU@3.20GHz"), "Example CPU@3.20GHz")

    def test_label_drops_home_directory_paths(self):
        for path in ("/home/alex", "/Users/alex", r"C:\Users\alex", "C:/users/alex"):
            self.assertIsNone(m.label(f"Model X ({path})"), path)
        self.assertEqual(m.label("Model X Home/Pro"), "Model X Home/Pro")

    def test_label_drops_explicit_user_and_owner_fields(self):
        for text in ("User: alex", "Model X (USER = alex)", "Owner=Alex", "Model X (owner : Alex)",
                     "SUDO_USER=alex", "Model X (device_owner: Alex)"):
            self.assertIsNone(m.label(text), text)
        self.assertEqual(m.label("Multi-User Workstation"), "Multi-User Workstation")

    def test_label_drops_login_and_logon_names(self):
        for text in ("login-of-alex", "Model X (Login: alex)", "Model X (Logon: alex)"):
            self.assertIsNone(m.label(text), text)
        self.assertEqual(m.label("Model X"), "Model X")

    def test_label_drops_host_names_with_or_without_a_separator(self):
        for key in ("Hostname", "Host Name", "host_name", "host-name"):
            self.assertIsNone(m.label(f"Model X ({key}: build-mac)"), key)

    def test_label_drops_host_assignments(self):
        for text in ("Host: build-mac", "Model X (HOST = build-mac)", "BUILD_HOST=build-mac"):
            self.assertIsNone(m.label(text), text)
        self.assertEqual(m.label("USB Host Controller"), "USB Host Controller")

    def test_label_drops_device_and_machine_names(self):
        for key in ("Device Name", "device_name", "MachineName", "machine-name"):
            self.assertIsNone(m.label(f"Model X ({key}: build-mac)"), key)
        self.assertEqual(m.label("Model X"), "Model X")

    def test_label_drops_asset_tags_with_or_without_a_separator(self):
        for key in ("AssetTag", "Asset Tag", "asset_tag", "asset-tag"):
            self.assertIsNone(m.label(f"Model X ({key}: IT-2048)"), key)

    def test_label_drops_service_tags_with_or_without_a_separator(self):
        for key in ("ServiceTag", "Service Tag", "service_tag", "service-tag"):
            self.assertIsNone(m.label(f"Model X ({key}: AB12CD3)"), key)
        self.assertEqual(m.label("Model X"), "Model X")

    def test_label_drops_multiline_hardware_values(self):
        self.assertEqual(m.label("MacBook Pro\n"), "MacBook Pro")
        self.assertIsNone(m.label("MacBook Pro\nsecret-value"))
        self.assertIsNone(m.mac_identity(profile="Model Name: MacBook Pro\nChip: Apple M5\n")["processor"] if False else m.label("Apple M5\rsecret-value"))

    def test_label_drops_non_printable_control_and_bidi_characters(self):
        self.assertEqual(m.label("MacBook Pro"), "MacBook Pro")
        for bad in ("MacBook\x7fPro", "MacBook\x9b31mPro", "MacBook\u202ePro"):
            self.assertIsNone(m.label(bad))

    def test_linux_stalls_skips_malformed_lines_and_keeps_valid_readings(self):
        raw = "some avg10=bad avg60=0.00\nfull avg10=2.50 avg60=0.00\n"
        self.assertEqual(m.linux_stalls(raw), "critical")
        self.assertEqual(m.linux_stalls("some avg10=nan\nfull avg10=bad\n"), "unknown")

    def test_linux_cpu_rejects_malformed_counters(self):
        for counter in ("1_0", "+1", "-0", "bad", "1\ufffd"):
            self.assertIsNone(m.linux_cpu(f"cpu 1 2 3 {counter}"), counter)

    def test_linux_cpu_counters_must_fit_in_64_bits(self):
        limit = 2**64 - 1
        self.assertEqual(m.linux_cpu(f"cpu {limit} 0 0 0"), (limit, 0))
        self.assertIsNone(m.linux_cpu(f"cpu {limit + 1} 0 0 0"))

    def test_linux_cpu_rejects_oversized_counters_before_conversion(self):
        counter = "9" * 4301
        with patch.object(m, "int", wraps=int, create=True) as number:
            self.assertIsNone(m.linux_cpu(f"cpu {counter} 0 0 0"))
        number.assert_not_called()
