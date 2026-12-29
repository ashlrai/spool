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

    def test_linux_disk_only_does_not_initialize_cpu_counters(self):
        out, err = io.StringIO(), io.StringIO()
        with patch.object(m.sys, "platform", "linux"), \
                patch.object(m, "Linux", side_effect=OSError("CPU setup failed")) as linux, \
                contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            self.assertEqual(m.main(["--disk-only"]), 0)
        linux.assert_not_called()
        self.assertEqual(err.getvalue(), "")
        self.assertEqual(json.loads(out.getvalue()), dict(
            disk_total_bytes=1000 * m.GIB, disk_free_bytes=500 * m.GIB,
            disk_available_bytes=500 * m.GIB, disk_pressure="normal"))

    def test_an_unknown_disk_only_reading_says_what_to_check(self):
        out, err = io.StringIO(), io.StringIO()
        with patch.object(m.sys, "platform", "linux"), \
                patch.object(m.Path, "home", return_value=Path("work")), \
                contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            self.assertEqual(m.main(["--disk-only"]), 0)
        self.assertEqual(json.loads(out.getvalue())["disk_pressure"], "unknown")
        self.assertEqual(err.getvalue(), "Compute sampling could not read the disk of the home folder. "
                                         "Check that HOME (USERPROFILE on Windows) is the full path of a "
                                         "readable folder and try again.\n")

    def test_an_unknown_disk_in_a_full_sample_says_what_to_check(self):
        out, err = io.StringIO(), io.StringIO()
        with patch.object(m.sys, "platform", "linux"), \
                patch.object(m, "Linux", return_value=Fixture()), \
                patch.object(m, "running", return_value=[]), \
                patch.object(m.time, "sleep"), \
                patch.object(m.Path, "home", return_value=Path("work")), \
                contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            self.assertEqual(m.main(), 0)
        row = json.loads(out.getvalue())
        self.assertEqual(row["disk_pressure"], "unknown")
        self.assertEqual(row["ram_total_bytes"], 8 * m.GIB)
        self.assertEqual(err.getvalue(), "Compute sampling could not read the disk of the home folder. "
                                         "Check that HOME (USERPROFILE on Windows) is the full path of a "
                                         "readable folder and try again.\n")

    def test_disk_only_reading_does_not_require_full_compute_support(self):
        for platform in ("freebsd14", "cygwin"):
            out, err = io.StringIO(), io.StringIO()
            with patch.object(m.sys, "platform", platform):
                with patch.object(m.Path, "home", return_value=Path.cwd()):
                    with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
                        self.assertEqual(m.main(["--disk-only"]), 0)
            self.assertEqual(err.getvalue(), "")
            self.assertEqual(json.loads(out.getvalue()), dict(
                disk_total_bytes=1000 * m.GIB, disk_free_bytes=500 * m.GIB,
                disk_available_bytes=500 * m.GIB, disk_pressure="normal"))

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

    def test_mac_available_checks_number_conversion_and_releases_references(self):
        def property_value(_url, _key, number, _error):
            number._obj.value = 33
            return True

        for converted, expected in ((False, None), (True, 4096)):
            def number_value(_number, _kind, output):
                output._obj.value = 4096
                return converted

            lib = Mock()
            lib.CFURLCreateFromFileSystemRepresentation.return_value = 22
            lib.CFURLCopyResourcePropertyForKey.side_effect = property_value
            lib.CFNumberGetValue.side_effect = number_value
            with patch.object(m.c, "CDLL", return_value=lib), \
                    patch.object(m.c.c_void_p, "in_dll", return_value=c.c_void_p(11)):
                self.assertEqual(m.mac_available("/Users/example"), expected)
            self.assertEqual(lib.CFRelease.call_count, 2)
            self.assertEqual(lib.CFRelease.call_args_list[0].args[0].value, 33)
            self.assertEqual(lib.CFRelease.call_args_list[1].args, (22,))

    def test_mac_available_leaves_a_missing_capacity_unknown(self):
        lib = Mock()
        lib.CFURLCreateFromFileSystemRepresentation.return_value = 22
        lib.CFURLCopyResourcePropertyForKey.return_value = False
        with patch.object(m.c, "CDLL", return_value=lib), \
                patch.object(m.c.c_void_p, "in_dll", return_value=c.c_void_p(11)):
            self.assertIsNone(m.mac_available("/Users/example"))
        lib.CFNumberGetValue.assert_not_called()
        lib.CFRelease.assert_called_once_with(22)

    def test_mac_available_releases_the_url_when_the_capacity_key_is_missing(self):
        lib = Mock()
        lib.CFURLCreateFromFileSystemRepresentation.return_value = 22
        with patch.object(m.c, "CDLL", return_value=lib), \
                patch.object(m.c.c_void_p, "in_dll", side_effect=ValueError):
            self.assertIsNone(m.optional(m.mac_available, "/Users/example"))
        lib.CFRelease.assert_called_once_with(22)

    def test_mac_available_releases_the_number_when_conversion_fails(self):
        def property_value(_url, _key, number, _error):
            number._obj.value = 33
            return True

        lib = Mock()
        lib.CFURLCreateFromFileSystemRepresentation.return_value = 22
        lib.CFURLCopyResourcePropertyForKey.side_effect = property_value
        lib.CFNumberGetValue.side_effect = OSError("conversion failed")
        with patch.object(m.c, "CDLL", return_value=lib), \
                patch.object(m.c.c_void_p, "in_dll", return_value=c.c_void_p(11)):
            self.assertIsNone(m.optional(m.mac_available, "/Users/example"))
        self.assertEqual(lib.CFRelease.call_count, 2)
        self.assertEqual(lib.CFRelease.call_args_list[0].args[0].value, 33)
        self.assertEqual(lib.CFRelease.call_args_list[1].args, (22,))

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

    @unittest.skipUnless(sys.platform == "darwin", "CoreFoundation")
    def test_the_real_reading_of_a_mac_is_at_least_what_is_free(self):
        together.outside(self, "The Mac's own answer")
        usage = self.usage(Path.home())
        room = m.mac_available(Path.home())
        self.assertTrue(usage.free - m.GIB <= room <= usage.total, (usage, room))
        self.assertIsNone(m.mac_available("/no/such/folder"))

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
        row = sample(Fixture(), programs=subprocess.TimeoutExpired("ps", 5))
        self.assertEqual(row["model_servers"], [])

    def test_model_server_names_accept_tab_separated_arguments(self):
        for command in ("vllm\tserve", "python3 -m mlx_lm.server\t--port 1"):
            with self.subTest(command=command):
                expected = m.model_servers([(m.GIB, 1, command.replace("\t", " "))])
                self.assertTrue(expected)
                self.assertEqual(m.model_servers([(m.GIB, 1, command)]), expected)
                text = f"1048576 0:01.00 {command}\n".encode()
                with patch.object(m.subprocess, "Popen", return_value=listing(text)):
                    self.assertEqual(m.model_servers(m.running()), expected)
        self.assertEqual(m.model_servers([(m.GIB, 1, "python3 vllm.py\tserve")]), [])

    def test_python_model_servers_accept_extra_argument_spacing(self):
        command = "python3  -m  vllm serve a"
        expected = [dict(name="vLLM", memory_bytes=m.GIB, cpu_ms=1000)]
        self.assertEqual(m.model_servers([(m.GIB, 1, command)]), expected)
        text = f"1048576 0:01.00 {command}\n".encode()
        with patch.object(m.subprocess, "Popen", return_value=listing(text)):
            self.assertEqual(m.model_servers(m.running()), expected)

    def test_python_model_servers_accept_interpreter_options_with_values(self):
        direct = "python3 -X utf8 -m vllm serve a"
        self.assertEqual(m.model_servers([(m.GIB, 1, direct)]),
                         [dict(name="vLLM", memory_bytes=m.GIB, cpu_ms=1000)])
        command = "python3 -W ignore -m mlx_lm.server"
        text = f"1048576 0:01.00 {command}\n".encode()
        with patch.object(m.subprocess, "Popen", return_value=listing(text)):
            self.assertEqual(m.model_servers(m.running()),
                             [dict(name="MLX LM", memory_bytes=m.GIB, cpu_ms=1000)])

    def test_python_model_servers_accept_a_module_attached_to_its_option(self):
        command = "python3 -mmlx_lm.server --port 1"
        expected = [dict(name="MLX LM", memory_bytes=m.GIB, cpu_ms=1000)]
        self.assertEqual(m.model_servers([(m.GIB, 1, command)]), expected)
        text = f"1048576 0:01.00 {command}\n".encode()
        with patch.object(m.subprocess, "Popen", return_value=listing(text)):
            self.assertEqual(m.model_servers(m.running()), expected)
        self.assertEqual(m.model_servers([(m.GIB, 1, "python3 -mpip install vllm")]), [])

    def test_model_servers_run_by_a_free_threaded_python_are_counted(self):
        command = "/usr/bin/python3.13t -m vllm serve a"
        expected = [dict(name="vLLM", memory_bytes=m.GIB, cpu_ms=1000)]
        self.assertEqual(m.model_servers([(m.GIB, 1, command)]), expected)
        text = f"1048576 0:01.00 {command}\n".encode()
        with patch.object(m.subprocess, "Popen", return_value=listing(text)):
            self.assertEqual(m.model_servers(m.running()), expected)

    def test_python_command_snippets_are_not_model_servers(self):
        for command in ("python3 -c vllm", "python3 -c ollama", "python3 -cvllm ollama"):
            with self.subTest(command=command):
                self.assertEqual(m.model_servers([(m.GIB, 1, command)]), [])
                text = f"1048576 0:01.00 {command}\n1048576 0:02.00 ollama serve\n".encode()
                with patch.object(m.subprocess, "Popen", return_value=listing(text)):
                    self.assertEqual(m.model_servers(m.running()),
                                     [dict(name="Ollama", memory_bytes=m.GIB, cpu_ms=2000)])

    def test_arguments_of_python_modules_and_snippets_are_not_model_servers(self):
        server = [dict(name="vLLM", memory_bytes=m.GIB, cpu_ms=1000)]
        for command, expected in (
            ("python3 -mpytest vllm", []), ("python3 -Impip vllm", []),
            ("python3 -uc ollama", []), ("python3 -Ic vllm", []),
            ("python3 -Ximporttime -Wonce -um vllm serve", server),
        ):
            with self.subTest(command=command):
                self.assertEqual(m.model_servers([(m.GIB, 1, command)]), expected)
                text = f"1048576 0:01.00 {command}\n".encode()
                with patch.object(m.subprocess, "Popen", return_value=listing(text)):
                    self.assertEqual(m.model_servers(m.running()), expected)

    def test_a_python_script_only_named_after_a_model_server_is_none(self):
        for command in ("python3 ollama-client.py", "python3 /src/vllm-bench.py --n 1",
                        "python3 -u llama-server.py", "python3 mlx_lm.py"):
            with self.subTest(command=command):
                self.assertEqual(m.model_servers([(m.GIB, 1, command)]), [])
                text = f"1048576 0:01.00 {command}\n".encode()
                with patch.object(m.subprocess, "Popen", return_value=listing(text)):
                    self.assertEqual(list(m.running()), [])

    def test_ollama_runner_processes_count_toward_ollama_memory(self):
        rows = [(2 * m.GIB, 1, "/tmp/ollama/ollama_llama_server --model a.gguf")]
        self.assertEqual(m.model_servers(rows),
                         [dict(name="Ollama", memory_bytes=2 * m.GIB, cpu_ms=1000)])

    def test_model_server_cpu_is_rounded_after_its_programs_are_added(self):
        rows = [(m.GIB // 10, 0.0004, "ollama serve")] * 20
        server = dict(name="Ollama", memory_bytes=20 * (m.GIB // 10), cpu_ms=8)
        self.assertEqual(m.model_servers(rows), [server])

    def test_a_repeated_model_server_command_is_checked_once_for_all_workers(self):
        text = b"1048576 0:01.00 vllm serve a\n" * 100 + b"2097152 0:02.00 ollama serve\n"
        checks = Mock(wraps=m.SERVER)
        with patch.object(m.subprocess, "Popen", return_value=listing(text)), \
                patch.object(m, "SERVER", checks):
            rows = m.model_servers(m.running())
        self.assertEqual(rows, [dict(name="Ollama", memory_bytes=2 * m.GIB, cpu_ms=2000),
                                dict(name="vLLM", memory_bytes=100 * m.GIB, cpu_ms=100_000)])
        self.assertEqual(checks.match.call_count, 4)

    def test_running_validates_only_rows_that_contain_a_model_server_name(self):
        text = b"".join(f"1024 0:01.00 worker{number}\n".encode() for number in range(24))
        text += b"1024 0:01.00 omlx-server\n"
        checks = Mock(wraps=m.SERVER_BYTES)
        with patch.object(m.subprocess, "Popen", return_value=listing(text)), \
                patch.object(m, "SERVER_BYTES", checks):
            rows = list(m.running())
        self.assertEqual(rows, [(1024**2, 1.0, "omlx-server")])
        self.assertEqual(checks.match.call_count, 1)

    def test_running_trims_only_rows_that_contain_a_model_server_name(self):
        trimmed = []

        class Line(bytes):
            def rstrip(self, *args):
                trimmed.append(bytes(self))
                return super().rstrip(*args)

        lines = [Line(f"1024 0:01.00 worker{number}\n".encode()) for number in range(12)]
        lines.append(Line(b"1024 0:01.00 omlx-server\r\n"))
        output = contextlib.nullcontext(Mock(stdout=Mock(readline=Mock(side_effect=lines + [b""])), returncode=0))
        with patch.object(m.subprocess, "Popen", return_value=output):
            rows = list(m.running())
        self.assertEqual(rows, [(1024**2, 1.0, "omlx-server")])
        self.assertEqual(trimmed, [b"1024 0:01.00 omlx-server\r\n"])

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

    def test_running_decodes_only_lines_that_can_name_a_model_server(self):
        decodes = []

        class Line(bytes):
            def __getitem__(self, key):
                part = super().__getitem__(key)
                return Line(part) if isinstance(key, slice) else part

            def decode(self, *args):
                decodes.append(self)
                return super().decode(*args)

        lines = [Line(f"1024 0:01.00 worker{number}\n".encode()) for number in range(12)]
        lines += [Line(f"1024 0:01.00 caf\u00e9{number}\n".encode()) for number in range(12)]
        lines.append(Line(b"1024 0:01.00 omlx-server\n"))
        output = contextlib.nullcontext(Mock(stdout=Mock(readline=Mock(side_effect=lines + [b""])), returncode=0))
        with patch.object(m.subprocess, "Popen", return_value=output):
            rows = list(m.running())
        self.assertEqual(len(decodes), 1)
        self.assertEqual(rows, [(1024**2, 1.0, "omlx-server")])

    def test_running_never_decodes_a_server_name_that_is_only_an_argument(self):
        decodes = []

        class Line(bytes):
            def __getitem__(self, key):
                part = super().__getitem__(key)
                return Line(part) if isinstance(key, slice) else part

            def decode(self, *args):
                decodes.append(self)
                return super().decode(*args)

        lines = [Line(f"1024 0:01.00 worker{number} --use ollama serve\n".encode())
                 for number in range(12)]
        lines.append(Line(b"1024 0:01.00 omlx-server\n"))
        output = contextlib.nullcontext(Mock(stdout=Mock(readline=Mock(side_effect=lines + [b""])), returncode=0))
        with patch.object(m.subprocess, "Popen", return_value=output):
            rows = list(m.running())
        self.assertEqual(len(decodes), 1)
        self.assertEqual(rows, [(1024**2, 1.0, "omlx-server")])

    def test_running_never_decodes_or_passes_on_model_server_arguments(self):
        decodes = []

        class Line(bytes):
            def __getitem__(self, key):
                part = super().__getitem__(key)
                return Line(part) if isinstance(key, slice) else part

            def decode(self, *args):
                decodes.append(bytes(self))
                return super().decode(*args)

        line = Line(b"1024 0:01.00 omlx-server --api-key private\n")
        output = contextlib.nullcontext(Mock(stdout=Mock(readline=Mock(side_effect=[line, b""])), returncode=0))
        with patch.object(m.subprocess, "Popen", return_value=output):
            rows = list(m.running())
        self.assertEqual(decodes, [b"omlx-server "])
        self.assertEqual(rows, [(1024**2, 1.0, "omlx-server")])

    def test_a_model_server_line_is_decoded_only_from_where_its_command_starts(self):
        decoded = []

        class Line(bytes):
            def __getitem__(self, key):
                part = super().__getitem__(key)
                return Line(part) if isinstance(key, slice) else part

            def decode(self, *args):
                decoded.append(bytes(self))
                return super().decode(*args)

        output = contextlib.nullcontext(Mock(stdout=Mock(readline=Mock(side_effect=[Line(b"1024 0:01.00 omlx-server\n"), b""])), returncode=0))
        with patch.object(m.subprocess, "Popen", return_value=output):
            self.assertEqual(list(m.running()), [(1024**2, 1.0, "omlx-server")])
        self.assertEqual(decoded, [b"omlx-server"])

    def test_programs_are_read_as_macos_and_linux_print_them(self):
        text = (b"  1024     0:01.50 /sbin/launchd\n1048576   90:12.42 omlx-server  -a b\n"
                b"  2048 1-02:03:04 ollama serve\n     0 00:00:00 \n")
        with patch.object(m.subprocess, "Popen", return_value=listing(text)):
            rows = list(m.running())
        self.assertEqual(rows, [(m.GIB, 5412.42, "omlx-server"),
                                (2 * 1024**2, 93784, "ollama")])

    def test_shortened_memory_sizes_of_large_model_servers_are_read(self):
        text = (b"1.5g 0:01 omlx-server\n"
                b"2048m 0:02 ollama serve\n"
                b"infg 0:03 vllm serve\n")
        with patch.object(m.subprocess, "Popen", return_value=listing(text)):
            self.assertEqual(list(m.running()), [(3 * m.GIB // 2, 1, "omlx-server"),
                                                 (2 * m.GIB, 2, "ollama")])

    def test_malformed_shortened_memory_sizes_are_skipped(self):
        text = (b"1e2g 0:01 omlx-server\n"
                b"1_024m 0:02 ollama serve\n"
                b"+2t 0:03 vllm serve\n"
                b"1.5g 0:04 omlx-server\n")
        with patch.object(m.subprocess, "Popen", return_value=listing(text)):
            self.assertEqual(list(m.running()), [(3 * m.GIB // 2, 4, "omlx-server")])

    def test_malformed_unsuffixed_memory_sizes_do_not_hide_valid_servers(self):
        text = (b"1_024 0:01 omlx-server\n"
                b"+1024 0:02 ollama serve\n"
                b"1048576 0:03 vllm serve\n")
        with patch.object(m.subprocess, "Popen", return_value=listing(text)):
            self.assertEqual(list(m.running()), [(m.GIB, 3, "vllm")])

    def test_malformed_program_rows_are_skipped_without_hiding_the_rest(self):
        text = (b"bad 0:01.00 omlx-server\n"
                b"-5 0:01.00 omlx-server\n"
                b"1024 -0:01.00 omlx-server\n"
                b"1024 0:nan omlx-server\n"
                b"1024 1e999:01 omlx-server\n"
                b"1024 0:01.00 omlx-server\n")
        with patch.object(m.subprocess, "Popen", return_value=listing(text)):
            self.assertEqual(list(m.running()), [(1024**2, 1.0, "omlx-server")])

    def test_running_rejects_finite_but_malformed_cpu_time(self):
        text = (b"1024 1e2:00 omlx-server\n"
                b"1024 1.5:00 omlx-server\n"
                b"1024 0:01e2 omlx-server\n"
                b"1024 0:01.00 omlx-server\n")
        with patch.object(m.subprocess, "Popen", return_value=listing(text)):
            self.assertEqual(list(m.running()), [(1024**2, 1.0, "omlx-server")])

    def test_running_rejects_out_of_range_clock_fields_without_hiding_valid_rows(self):
        text = (b"1024 0:60 omlx-server\n"
                b"1024 1:60:00 omlx-server\n"
                b"1024 1-02:03:60.50 ollama serve\n"
                b"1024 90:12.42 omlx-server\n"
                b"1024 1:59:59 ollama serve\n")
        with patch.object(m.subprocess, "Popen", return_value=listing(text)):
            self.assertEqual(list(m.running()), [(1024**2, 5412.42, "omlx-server"),
                                                 (1024**2, 7199, "ollama")])

    def test_running_rejects_cpu_times_with_the_wrong_number_of_fields(self):
        text = (b"1024 123 omlx-server\n"
                b"1024 1-02:03:04:05 omlx-server\n"
                b"1024 0:01.00 omlx-server\n")
        with patch.object(m.subprocess, "Popen", return_value=listing(text)):
            self.assertEqual(list(m.running()), [(1024**2, 1.0, "omlx-server")])

    def test_overflowing_program_cpu_time_does_not_hide_valid_servers(self):
        text = (b"1048576 0:1e308 ollama serve\n"
                b"1048576 0:01.00 omlx-server\n")
        with patch.object(m.subprocess, "Popen", return_value=listing(text)):
            self.assertEqual(m.model_servers(m.running()),
                             [dict(name="oMLX", memory_bytes=m.GIB, cpu_ms=1000)])

    def test_a_long_command_is_not_cut_before_the_name_of_its_model_server(self):
        line = ("/opt/homebrew/Cellar/python@3.12/3.12.4/Frameworks/Python.framework/Versions/3.12/"
                "Resources/Python.app/Contents/MacOS/Python -m mlx_lm.server")

        def ps(command, **_kwargs):
            # With no terminal, macOS ps cuts the line unless told twice to be wide.
            said = line if "-ww" in command else line[:60]
            return listing(f"1048576 0:01.00 {said}\n".encode())

        with patch.object(m.subprocess, "Popen", side_effect=ps):
            self.assertEqual(m.model_servers(m.running()), [dict(name="MLX LM", memory_bytes=m.GIB, cpu_ms=1000)])

    def test_a_long_list_of_programs_is_read_in_few_calls(self):
        reads = []
        rows = [b"1024 0:01.00 worker"] * 4095 + [b"1024 0:01.00 omlx-server"]
        data = io.BytesIO(b"".join(row.ljust(255) + b"\n" for row in rows))

        class Raw(io.RawIOBase):
            def readable(self):
                return True

            def readinto(self, buffer):
                part = data.read(len(buffer))
                buffer[:len(part)] = part
                if part:
                    reads.append(len(part))
                return len(part)

        def ps(_command, bufsize=4096, **_kwargs):  # The block size that a pipe reports.
            return contextlib.nullcontext(Mock(stdout=io.BufferedReader(Raw(), bufsize), returncode=0))

        with patch.object(m.subprocess, "Popen", side_effect=ps):
            self.assertEqual(list(m.running()), [(1024**2, 1.0, "omlx-server")])
        self.assertEqual(sum(reads), 1024**2)
        self.assertEqual(len(reads), 16)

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

    def test_a_huge_command_line_is_never_held_whole(self):
        child = "print('1024 0:01.00 omlx-server ' + 'x' * 4_000_000); print('1024 0:02.00 ollama serve')"
        real = subprocess.Popen

        def ps(_command, **kwargs):
            kwargs.pop("env")
            return real([sys.executable, "-I", "-S", "-c", child], **kwargs)

        tracemalloc.start()
        try:
            with patch.object(m.subprocess, "Popen", side_effect=ps):
                rows = list(m.running())
            peak = tracemalloc.get_traced_memory()[1]
        finally:
            tracemalloc.stop()
        self.assertEqual(rows, [(1024**2, 1.0, "omlx-server"), (1024**2, 2.0, "ollama")])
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
            def readline(self, _limit):
                raise OSError("input failed")

        bad = Process()
        bad.stdout = Broken()
        with patch.object(m.subprocess, "Popen", return_value=bad), \
                patch.object(m.threading, "Timer", Timer):
            with self.assertRaises(OSError):
                list(m.running())
        self.assertEqual(events, ["start", "wait", "cancel"])

    @unittest.skipUnless(hasattr(os, "fork"), "process groups")
    def test_running_stops_helpers_that_hold_the_process_list_open(self):
        child = "import os, time; os.fork(); time.sleep(10)"
        real_popen, real_timer = subprocess.Popen, m.threading.Timer

        def ps(_command, **kwargs):
            return real_popen([sys.executable, "-I", "-S", "-c", child], **kwargs)

        start = time.monotonic()
        with patch.object(m.subprocess, "Popen", side_effect=ps), \
                patch.object(m.threading, "Timer", side_effect=lambda _seconds, fn: real_timer(1, fn)):
            with self.assertRaises(subprocess.CalledProcessError):
                list(m.running())
        self.assertLess(time.monotonic() - start, 6)

    def test_failed_system_probe_does_not_accept_partial_output(self):
        command = [sys.executable, "-I", "-S", "-c", "print('partial'); raise SystemExit(1)"]
        with self.assertRaises(subprocess.CalledProcessError) as failed:
            m.ask(command)
        self.assertEqual(failed.exception.returncode, 1)
        self.assertEqual(failed.exception.stdout.strip(), b"partial")

    def test_a_system_probe_that_closes_its_output_is_still_stopped_in_time(self):
        child = "import os, time; os.close(1); time.sleep(10)"
        real = m.threading.Timer
        with patch.object(m.threading, "Timer", side_effect=lambda _seconds, fn: real(1, fn)):
            with self.assertRaises(subprocess.TimeoutExpired):
                m.ask([sys.executable, "-I", "-S", "-c", child])

    @unittest.skipUnless(hasattr(os, "fork"), "process groups")
    def test_a_system_probe_whose_child_holds_its_output_is_still_stopped_in_time(self):
        child = "import os, time; os.fork(); time.sleep(10)"
        real = m.threading.Timer
        start = time.monotonic()
        with patch.object(m.threading, "Timer", side_effect=lambda _seconds, fn: real(1, fn)):
            with self.assertRaises(subprocess.TimeoutExpired):
                m.ask([sys.executable, "-I", "-S", "-c", child])
        self.assertLess(time.monotonic() - start, 6)

    @unittest.skipUnless(hasattr(os, "fork"), "process groups")
    def test_an_oversized_system_probe_leaves_no_helper_running(self):
        child = ("import os, sys, time\n"
                 "os.open(sys.argv[1], os.O_WRONLY)\n"
                 "if os.fork():\n"
                 "    sys.stdout.buffer.write(b'x' * (4 * 1024 * 1024))\n"
                 "else:\n"
                 "    time.sleep(10)\n")
        with tempfile.TemporaryDirectory() as root:
            path = os.path.join(root, "alive")
            os.mkfifo(path)
            reader = os.open(path, os.O_RDONLY | os.O_NONBLOCK)
            try:
                with self.assertRaises(ValueError):
                    m.ask([sys.executable, "-I", "-S", "-c", child, path])
                # The pipe ends once no process of the probe holds it.
                os.set_blocking(reader, True)
                start = time.monotonic()
                self.assertEqual(os.read(reader, 1), b"")
                self.assertLess(time.monotonic() - start, 4)
            finally:
                os.close(reader)

    def test_oversized_system_probe_replies_are_not_used(self):
        child = "import sys; sys.stdout.buffer.write(b'x' * (4 * 1024 * 1024))"
        tracemalloc.start()
        try:
            self.assertIsNone(m.optional(m.ask, [sys.executable, "-I", "-S", "-c", child]))
            peak = tracemalloc.get_traced_memory()[1]
        finally:
            tracemalloc.stop()
        self.assertLess(peak, 400_000)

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

        def popen(argv, **_kwargs):
            calls.append(argv)
            return listing()

        mac = m.Mac.__new__(m.Mac)
        mac.sysctl_text = lambda _name: None
        with patch.object(m.subprocess, "Popen", side_effect=popen):
            self.assertEqual(mac.identity(), {"model": None, "processor": None})
        self.assertEqual(calls, [["system_profiler", "-detailLevel", "mini", "SPHardwareDataType"]])

    def test_mac_profile_reads_one_line_at_a_time(self):
        class Profile(str):
            def splitlines(self):
                raise AssertionError("profile copied every line")

        raw = Profile("Other: value\n" * 1000 + "Model Name: MacBook Pro\u2028Chip: Apple M5 Max\n")
        self.assertEqual(m.mac_profile(raw), {"Model Name": "MacBook Pro", "Chip": "Apple M5 Max"})

    def test_mac_profile_uses_the_final_values_of_the_lines_it_knows(self):
        raw = ("Model Name: MacBook Pro\n"
               "Processor Name: Intel Core i9\n"
               "Chip: Apple M5 Max\n"
               "Model Name: MacBook Air\n")
        self.assertEqual(m.mac_profile(raw), {
            "Model Name": "MacBook Air",
            "Chip": "Apple M5 Max",
            "Processor Name": "Intel Core i9",
        })
        said = m.mac_identity(profile=raw)
        self.assertEqual(said, {"model": "MacBook Air, M5 Max", "processor": "M5 Max"})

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

    def test_mac_identity_keeps_profile_names_when_a_fallback_probe_fails(self):
        for profile, expected in (
            ("Model Name: MacBook Pro\n", {"model": "MacBook Pro", "processor": None}),
            ("Chip: Apple M5 Max\n", {"model": "M5 Max", "processor": "M5 Max"}),
        ):
            with self.subTest(profile=profile):
                sysctl = Mock(side_effect=OSError("probe failed"))
                self.assertEqual(m.mac_identity(sysctl, profile), expected)
                sysctl.assert_called_once()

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
                ("mouse", dict(type="Battery", status="Discharging", scope="Device"), False),
                ("BAT0", dict(type="Battery", status="Charging"), False),
                ("BAT0", dict(type="Battery", status="Discharging"), True),
            ):
                (Path(root) / name).mkdir(exist_ok=True)
                for file, text in said.items():
                    (Path(root) / name / file).write_text(text + "\n")
                self.assertIs(host.on_battery(), battery, name)
        if sys.platform == "darwin":
            self.assertIn(m.Mac().on_battery(), (True, False))

    def test_a_mac_just_unplugged_reports_battery_use_before_its_estimate_is_ready(self):
        host = Fixture()
        host.on_battery = m.Mac.__new__(m.Mac).on_battery
        lib = Mock(IOPSGetTimeRemainingEstimate=Mock(return_value=-1.0))
        with patch.object(m.c, "CDLL", return_value=lib):
            self.assertIs(sample(host)["on_battery"], True)
        # A reading that fails is still unknown.
        host.readings = Fixture().readings
        with patch.object(m.c, "CDLL", side_effect=OSError):
            self.assertIsNone(sample(host)["on_battery"])

    def test_windows_without_a_system_battery_never_reports_battery_use(self):
        host = m.Windows.__new__(m.Windows)
        for line in (0, 1, 255):
            def read(status):
                status[0], status[1] = line, 128
                return 1

            host.kernel = Mock(GetSystemPowerStatus=read)
            self.assertIs(host.on_battery(), False)
        host.kernel = Mock(GetSystemPowerStatus=Mock(return_value=0))
        self.assertIsNone(host.on_battery())

    def test_linux_absent_batteries_do_not_make_power_status_unknown(self):
        host = m.Linux.__new__(m.Linux)
        with tempfile.TemporaryDirectory() as root:
            host.supplies = Path(root)
            battery = host.supplies / "BAT0"
            battery.mkdir()
            (battery / "type").write_text("Battery\n")
            (battery / "present").write_text("0\n")
            (battery / "status").write_text("Unknown\n")
            self.assertIs(host.on_battery(), False)
            (battery / "present").write_text("1\n")
            self.assertIsNone(host.on_battery())
            (battery / "status").write_text("Discharging\n")
            self.assertIs(host.on_battery(), True)

    def test_linux_missing_battery_status_stays_unknown(self):
        host = m.Linux.__new__(m.Linux)
        with tempfile.TemporaryDirectory() as root:
            host.supplies = Path(root)
            battery = host.supplies / "BAT0"
            battery.mkdir()
            (battery / "type").write_text("Battery\n")
            self.assertIsNone(host.on_battery())
            (battery / "status").write_text("Unknown\n")
            self.assertIsNone(host.on_battery())
            (battery / "status").write_text("Charging\n")
            self.assertIs(host.on_battery(), False)
            other = host.supplies / "BAT1"
            other.mkdir()
            (other / "type").write_text("Battery\n")
            self.assertIsNone(host.on_battery())
            (battery / "status").write_text("Discharging\n")
            self.assertIs(host.on_battery(), True)

    def test_linux_stops_listing_supplies_at_a_discharging_battery(self):
        visited = []

        def supplies():
            for number in range(100):
                visited.append(number)
                yield Path("BAT" + str(number))

        def read(path):
            return {"type": "Battery", "scope": "System", "status": "Discharging"}[path.name]

        host = m.Linux.__new__(m.Linux)
        host.supplies = Mock()
        host.supplies.iterdir.side_effect = supplies
        with patch.object(m.Path, "read_text", read):
            self.assertIs(host.on_battery(), True)
        self.assertEqual(visited, [0])

    def test_linux_reads_only_type_and_status_of_batteries_that_do_not_discharge(self):
        reads = []

        def read(path):
            reads.append(path.name)
            return {"type": "Battery\n", "scope": "System\n", "present": "1\n", "status": status + "\n"}[path.name]

        host = m.Linux.__new__(m.Linux)
        host.supplies = Mock()
        host.supplies.iterdir.return_value = [Path("BAT" + str(number)) for number in range(100)]
        for status in ("Charging", "Full", "Not charging"):
            with self.subTest(status=status):
                reads.clear()
                with patch.object(m.Path, "read_text", read):
                    self.assertIs(host.on_battery(), False)
                self.assertEqual(reads, ["type", "status"] * 100)

    def test_a_missing_power_supply_directory_is_not_on_battery(self):
        host = m.Linux.__new__(m.Linux)
        with tempfile.TemporaryDirectory() as root:
            host.supplies = Path(root) / "missing"
            self.assertFalse(host.on_battery())

    def test_windows_says_how_long_nobody_touched_it(self):
        host = m.Windows.__new__(m.Windows)
        host.kernel = Mock()
        user32 = Mock()
        for last, now, expected in ((20_000, 70_000, 50), (0xFFFFF000, 2_000, 6)):
            def read(info, last=last):
                info._obj.time = last
                return 1

            user32.GetLastInputInfo.side_effect = read
            host.kernel.GetTickCount.return_value = now
            with self.subTest(last=last, now=now), \
                    patch.object(m.c, "WinDLL", return_value=user32, create=True):
                self.assertEqual(host.idle(), expected)
            self.assertEqual(user32.GetLastInputInfo.call_args.args[0]._obj.cb, c.sizeof(m.LastInput))
        user32.GetLastInputInfo.side_effect = None
        user32.GetLastInputInfo.return_value = 0
        with patch.object(m.c, "WinDLL", return_value=user32, create=True):
            self.assertIsNone(m.optional(host.idle))

    def test_a_mac_says_how_long_nobody_touched_it(self):
        mac = m.Mac.__new__(m.Mac)
        with patch.object(m, "mac_idle", side_effect=OSError):
            for said, idle in ((b'  "HIDIdleTime" = 9000000000\n  "HIDIdleTime" = 61500000000\n', 9), (b"", None)):
                with patch.object(m.subprocess, "Popen", return_value=listing(said)):
                    self.assertEqual(m.optional(mac.idle), idle)
        # Linux does not tell it, and that is not zero seconds.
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
                patch.object(m.subprocess, "Popen", side_effect=AssertionError("ioreg started")):
            self.assertEqual(m.mac_idle(), 9)
        self.assertEqual(events.count("value"), 1)
        self.assertEqual(events.count(("release", 22)), 1)
        self.assertEqual(events.count(("release", 11)), 1)
        self.assertEqual(events.count(("object", 44)), 1)

    def test_mac_idle_releases_the_key_when_iokit_lookup_fails(self):
        cf = Mock()
        cf.CFStringCreateWithCString.return_value = 11
        iokit = Mock()
        iokit.IOServiceMatching.side_effect = OSError("lookup failed")
        libraries = {
            "/System/Library/Frameworks/CoreFoundation.framework/CoreFoundation": cf,
            "/System/Library/Frameworks/IOKit.framework/IOKit": iokit,
        }
        with patch.object(m.c, "CDLL", side_effect=lambda path: libraries[path]):
            self.assertIsNone(m.optional(m.mac_idle))
        cf.CFRelease.assert_called_once_with(11)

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

    def test_linux_affinity_is_used_when_the_cpu_count_is_unknown(self):
        ticks = ("cpu  60 10 20 90 20 10 5 5 55 5\n"
                 "cpu0 50 10 10 50 0 0 0 0 40 5\n"
                 "cpu1 10 0 10 40 20 10 5 5 15 0\n")
        files = {"stat": ticks, "vmstat": "pswpin 0\npswpout 0\n"}
        with patch.object(m.os, "sched_getaffinity", return_value={1}, create=True), \
                patch.object(m.os, "cpu_count", return_value=None), \
                patch.object(m.os, "sysconf", return_value=4096, create=True), \
                patch.object(m, "proc", side_effect=lambda name: files[name]):
            host = m.Linux()
            self.assertEqual(host.threads, 1)
            self.assertEqual(host.snapshot(), ((40, 60), 0, 0))

    def test_linux_cpu_accepts_leading_whitespace(self):
        raw = " cpu 1 2 3 4\n\tcpu0 2 3 4 5\n"
        for selected, expected in ((None, (6, 4)), ({0}, (9, 5))):
            self.assertEqual(m.linux_cpu(raw, selected), expected)
            self.assertEqual(m.linux_cpu(iter(raw.splitlines()), selected), expected)

    def test_linux_cpu_splits_only_the_row_of_a_selected_core(self):
        splits = []

        class Line(str):
            def split(self, *args):
                splits.append(args)
                return super().split(*args)

        raw = [Line(f"cpu{n} 1 2 3 4\n") for n in range(101)]
        self.assertEqual(m.linux_cpu(raw, {100}), (6, 4))
        self.assertEqual(splits, [(None, 9)])

    def test_linux_cpu_does_not_split_unused_counter_fields(self):
        fields = []

        class Line(str):
            def split(self, *args):
                parts = super().split(*args)
                fields.append(len(parts))
                return parts

        raw = [Line(f"cpu{n} 1 2 3 4 5 6 7 8 9 10\n") for n in range(100)]
        raw.append("cpu100 1 2 3 4 5 6 7 8 9 10\n")
        self.assertEqual(m.linux_cpu(raw, {100}), (27, 9))
        self.assertEqual(fields, [])

    def test_linux_cpu_bounds_splitting_of_trailing_counters(self):
        fields = []

        class Line(str):
            def split(self, *args):
                parts = super().split(*args)
                fields.append(len(parts))
                return [Line(part) for part in parts]

        raw = [Line("cpu 1 2 3 4 5 6 7 8 " + "9 " * 992)]
        self.assertEqual(m.linux_cpu(raw), (27, 9))
        self.assertEqual(fields, [10])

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

    def test_linux_cpu_stops_scanning_stat_after_the_cpu_section(self):
        visited = []

        def lines():
            for line in ["cpu 1 2 3 4\n", "cpu0 1 0 0 1\n", "intr 0\n"] + ["ctxt 1\n"] * 100:
                visited.append(line)
                yield line

        self.assertIsNone(m.linux_cpu(lines(), {1}))
        self.assertEqual(visited, ["cpu 1 2 3 4\n", "cpu0 1 0 0 1\n", "intr 0\n"])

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

    def test_proc_reads_the_counters_of_many_cores_in_one_call(self):
        reads = []
        data = io.BytesIO(b"".join(b"cpu%d " % n + b"1000000 " * 10 + b"\n" for n in range(256)))

        class Raw(io.RawIOBase):
            def readable(self):
                return True

            def readinto(self, buffer):
                part = data.read(len(buffer))
                buffer[:len(part)] = part
                reads.append(len(part))
                return len(part)

        def opened(_path, _mode, buffering=1024):  # The block size that /proc reports.
            return io.BufferedReader(Raw(), buffering)

        with patch.object(m.Path, "open", opened):
            self.assertEqual(m.linux_cpu(m.proc("stat"), {255}), (6_000_000, 2_000_000))
        self.assertEqual(len(reads), 1)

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
            memory = host.memory()
            self.assertEqual(memory["ram_available_bytes"], 2 * m.GIB)
            self.assertEqual(memory["swap_used_bytes"], 3 * 1024**2)
            self.assertEqual(memory["memory_pressure"], "elevated")
            self.assertEqual({call.args[0] for call in read.call_args_list}, set(files))
        self.assertEqual(m.linux_stalls("full avg10=1.00"), "critical")
        self.assertEqual(m.linux_stalls("some avg10=0.10"), "unknown")

    def test_linux_critical_stalls_survive_a_later_read_error(self):
        host = m.Linux.__new__(m.Linux)

        def stalls():
            yield "full avg10=2.50 avg60=0.00\n"
            raise OSError("later counter read failed")

        raw = "MemTotal: 100 kB\nMemAvailable: 50 kB\nSwapTotal: 0 kB\nSwapFree: 0 kB\n"
        with patch.object(m, "proc", side_effect=[raw, stalls()]):
            self.assertEqual(host.memory()["memory_pressure"], "critical")

    def test_linux_elevated_stalls_survive_a_later_read_error(self):
        host = m.Linux.__new__(m.Linux)

        def stalls():
            yield "some avg10=2.50 avg60=0.00\n"
            raise OSError("later counter read failed")

        raw = "MemTotal: 100 kB\nMemAvailable: 50 kB\nSwapTotal: 0 kB\nSwapFree: 0 kB\n"
        with patch.object(m, "proc", side_effect=[raw, stalls()]):
            self.assertEqual(host.memory()["memory_pressure"], "elevated")

    def test_linux_elevated_stalls_survive_malformed_counter_bytes(self):
        raw = b"some avg10=2.50 avg60=0.00\nfull avg10=\xff\n"
        with patch.object(m.Path, "open", return_value=io.BytesIO(raw)):
            self.assertEqual(m.linux_stalls(m.proc("pressure/memory")), "elevated")
        with patch.object(m.Path, "open", return_value=io.BytesIO(b"\xff\n")):
            self.assertIsNone(m.optional(lambda: m.linux_stalls(m.proc("pressure/memory"))))

    def test_linux_stalls_keeps_the_strongest_observed_some_average(self):
        def stalls():
            yield "some avg10=2.50\n"
            yield "some avg10=0.00\n"
            raise OSError("later counter read failed")

        self.assertEqual(m.linux_stalls("some avg10=2.50\nsome avg10=0.00\n"), "elevated")
        self.assertEqual(m.linux_stalls(stalls()), "elevated")

    def test_linux_critical_memory_skips_the_pressure_read(self):
        host = m.Linux.__new__(m.Linux)
        raw = "MemTotal: 100 kB\nMemAvailable: 1 kB\nSwapTotal: 0 kB\nSwapFree: 0 kB\n"
        with patch.object(m, "proc", return_value=raw) as read:
            for _ in range(3):
                memory = host.memory()
                self.assertEqual(memory["memory_pressure"], "critical")
                self.assertEqual(memory["ram_available_bytes"], 1024)
        self.assertEqual([call.args for call in read.call_args_list], [("meminfo",)] * 3)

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

    def test_linux_counters_do_not_split_unused_row_fields(self):
        fields = []

        class Line(str):
            def split(self, *args):
                parts = super().split(*args)
                fields.append(len(parts))
                return parts

        raw = [Line("unused 1 2 3 4 5\n") for _ in range(100)]
        raw.extend([Line("pswpin 4\n"), Line("pswpout 12\n")])
        self.assertEqual(m.linux_counters(raw, ("pswpin", "pswpout"), [], 4096),
                         [16384, 49152])
        self.assertEqual(fields, [2, 2])

    def test_linux_counters_accept_leading_whitespace(self):
        raw = " pswpin 4\n\tpswpout 12\n"
        self.assertEqual(m.linux_counters(raw, ("pswpin", "pswpout"), [], 4096), [16384, 49152])

    def test_linux_counters_do_not_copy_rows_to_check_their_names(self):
        class Line(str):
            def lstrip(self, *args):
                raise AssertionError("counter row copied")

        raw = [Line("  unused " + "1 " * 1000), Line("\tpswpin 4\n")]
        self.assertEqual(m.linux_counters(raw, ("pswpin",), [], 4096), [16384])

    def test_linux_counters_bound_splitting_of_malformed_wanted_rows(self):
        fields = []

        class Line(str):
            def split(self, *args):
                parts = super().split(*args)
                fields.append(len(parts))
                return [Line(part) for part in parts]

        for unit in ([], ["kB"]):
            with self.subTest(unit=unit):
                fields.clear()
                raw = [Line("pswpin " + "1 " * 1000)]
                self.assertEqual(m.linux_counters(raw, ("pswpin",), unit, 4096), [None])
                self.assertLessEqual(sum(fields), 5)
                raw.append("pswpin 4" + (" kB" if unit else ""))
                self.assertEqual(m.linux_counters(raw, ("pswpin",), unit, 4096), [16384])

    def test_linux_memory_keeps_counters_read_before_a_later_failure(self):
        def interrupted():
            yield "MemTotal: 10 kB\n"
            yield "MemAvailable: 6 kB\n"
            raise OSError("later counter read failed")

        expected = dict(ram_total_bytes=10240, ram_available_bytes=6144,
                        swap_total_bytes=None, swap_used_bytes=None)
        self.assertEqual(m.linux_memory(interrupted()), expected)
        raw = b"MemTotal: 10 kB\nMemAvailable: 6 kB\nSwapTotal: \xff\n"
        with patch.object(m.Path, "open", return_value=io.BytesIO(raw)):
            self.assertEqual(m.linux_memory(m.proc("meminfo")), expected)

    def test_linux_memory_skips_digits_that_cannot_be_converted(self):
        raw = ("MemTotal: ² kB\nMemTotal: 10 kB\nMemAvailable: 6 kB\n"
               "SwapTotal: 4 kB\nSwapFree: 1 kB\n")
        self.assertEqual(m.linux_memory(raw), dict(
            ram_total_bytes=10240, ram_available_bytes=6144,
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

    def test_windows_running_retries_a_full_process_buffer(self):
        def processes(ids, size, used):
            if len(ids) == 16384:
                used._obj.value = size.value
            else:
                ids[0] = 42
                used._obj.value = c.sizeof(m.UINT)
            return 1

        host = m.Windows.__new__(m.Windows)
        host.kernel = Mock()
        host.kernel.K32EnumProcesses.side_effect = processes
        host.kernel.OpenProcess.side_effect = lambda _rights, _inherit, pid: pid.value
        host.kernel.QueryFullProcessImageNameW.side_effect = (
            lambda _program, _flags, path, _length: setattr(path, "value", "ollama.exe") or 1)
        self.assertEqual(list(host.running()), [(0, 0, "ollama.exe")])
        self.assertEqual(host.kernel.K32EnumProcesses.call_count, 2)
        host.kernel.OpenProcess.assert_called_once()
        self.assertEqual(host.kernel.OpenProcess.call_args.args[2].value, 42)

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

    def test_windows_running_checks_a_repeated_program_name_once(self):
        paths = ["C:\\Windows\\System32\\svchost.exe"] * 100 + ["C:\\Ollama\\ollama.exe"] * 2

        def processes(ids, _size, used):
            ids[:len(paths)] = list(range(1, len(paths) + 1))
            used._obj.value = 4 * len(paths)
            return 1

        def query(program, _flags, path, _length):
            path.value = paths[program.value - 1]
            return 1

        host = m.Windows.__new__(m.Windows)
        host.kernel = Mock()
        host.kernel.K32EnumProcesses.side_effect = processes
        host.kernel.OpenProcess.side_effect = lambda _rights, _inherit, pid: pid.value
        host.kernel.QueryFullProcessImageNameW.side_effect = query
        checks = Mock(wraps=m.SERVER)
        with patch.object(m, "SERVER", checks):
            rows = list(host.running())
        self.assertEqual([command for _memory, _seconds, command in rows], ["ollama.exe"] * 2)
        self.assertEqual(checks.match.call_count, 2)
        self.assertEqual(host.kernel.CloseHandle.call_count, len(paths))

    def test_windows_running_takes_a_repeated_program_path_apart_once(self):
        taken = []

        class Program(str):
            def rpartition(self, separator):
                taken.append(str(self))
                return super().rpartition(separator)

        service, server = "C:\\Windows\\System32\\svchost.exe", "C:\\Ollama\\ollama.exe"
        paths = [service] * 100 + [server] * 2

        def processes(ids, _size, used):
            ids[:len(paths)] = list(range(1, len(paths) + 1))
            used._obj.value = 4 * len(paths)
            return 1

        def query(program, _flags, path, _length):
            path.value = Program(paths[program.value - 1])
            return 1

        host = m.Windows.__new__(m.Windows)
        host.kernel = Mock()
        host.kernel.K32EnumProcesses.side_effect = processes
        host.kernel.OpenProcess.side_effect = lambda _rights, _inherit, pid: pid.value
        host.kernel.QueryFullProcessImageNameW.side_effect = query
        with patch.object(m.c, "create_unicode_buffer", return_value=Mock()):
            rows = list(host.running())
        self.assertEqual([command for _memory, _seconds, command in rows], ["ollama.exe"] * 2)
        self.assertEqual(taken, [service, server])
        self.assertEqual(host.kernel.CloseHandle.call_count, len(paths))

    def test_windows_running_never_splits_program_folders_into_lists(self):
        paths = {1: "C:\\Users\\a\\.LMStudio\\bin\\node.exe", 2: "C:\\Program Files\\Vendor\\App\\worker.exe"}
        copied = []

        class Folder(str):
            def rpartition(self, separator):
                return tuple(Folder(part) for part in super().rpartition(separator))

            def lower(self):
                return Folder(super().lower())

            def split(self, *args):
                parts = super().split(*args)
                copied.extend(parts)
                return parts

        class Kernel:
            @staticmethod
            def K32EnumProcesses(ids, _size, used):
                ids[:len(paths)] = list(paths)
                used._obj.value = 4 * len(paths)
                return 1

            @staticmethod
            def OpenProcess(_rights, _inherit, pid):
                return pid.value

            @staticmethod
            def QueryFullProcessImageNameW(program, _flags, path, _length):
                path.value = Folder(paths[program.value])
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
                pass

        host = m.Windows.__new__(m.Windows)
        host.kernel = Kernel()
        with patch.object(m.c, "create_unicode_buffer", return_value=Mock()):
            self.assertEqual(m.model_servers(host.running()), [
                dict(name="LM Studio", memory_bytes=2 * m.GIB, cpu_ms=1500)])
        self.assertEqual(copied, [])

    def test_windows_running_reuses_buffers_across_processes(self):
        paths = {1: "C:\\Program Files\\Ollama\\ollama.exe"}
        paths.update({pid: f"C:\\Windows\\worker{pid}.exe" for pid in range(2, 22)})
        buffers = []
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
                return pid.value

            @staticmethod
            def QueryFullProcessImageNameW(program, _flags, path, length):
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
                pass

        host = m.Windows.__new__(m.Windows)
        host.kernel = Kernel()
        with patch.object(m.c, "create_unicode_buffer", counted_buffer):
            self.assertEqual(m.model_servers(host.running()), [
                dict(name="Ollama", memory_bytes=2 * m.GIB, cpu_ms=1500)])
        self.assertEqual(buffers, [1024])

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
        self.assertEqual(report["memory_pressure"], "normal")
        self.assertIsNone(report["commit_used_bytes"])
        self.assertEqual(report["swap_used_bytes"], 100 * 4096)
        near = m.Performance(physical=1_000_000, available=300_000, limit=900_000,
                             committed=899_999, page_size=4096)
        self.assertEqual(m.windows_memory(near, (100_000, 100))["memory_pressure"], "critical")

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
            ({"places": {"cli": {"kind": "cli", "version": "0.2.0 private-api-key"}}}, None),
            ({"places": {"cli": {"kind": "cli", "version": "0.2.0-private-api-key"}}}, None),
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

    def test_the_spool_update_record_is_not_read_through_a_symlink(self):
        record = {"places": {"cli": {"kind": "cli", "version": "0.2.0"}}}
        with tempfile.TemporaryDirectory() as home:
            folder = Path(home, ".local/share/spool/updates")
            folder.mkdir(parents=True)
            target = Path(home, "target.json")
            target.write_text(json.dumps(record))
            try:
                os.symlink(target, folder / "auto.json")
            except (NotImplementedError, OSError):
                self.skipTest("symlinks are unavailable")
            with patch.object(m.Path, "home", return_value=Path(home)):
                self.assertIsNone(m.optional(m.spool))

    def test_the_spool_update_record_is_refused_when_swapped_for_a_symlink_before_open(self):
        record = {"places": {"cli": {"kind": "cli", "version": "0.2.0"}}}
        real = os.open
        # Windows has no O_NOFOLLOW.
        for flag in (getattr(os, "O_NOFOLLOW", 0), 0):
            with tempfile.TemporaryDirectory() as home:
                folder = Path(home, ".local/share/spool/updates")
                folder.mkdir(parents=True)
                path, moved = folder / "auto.json", Path(home, "moved.json")
                path.write_text(json.dumps(record))
                try:
                    os.symlink(path, Path(home, "probe"))
                except (NotImplementedError, OSError):
                    self.skipTest("symlinks are unavailable")

                # Stands for the link itself, as Windows opens it: another file.
                link = Path(home, "link.json")
                link.write_text(json.dumps(record))
                swaps = []

                def swapped(target, mode):
                    swaps.append(target)
                    os.replace(path, moved)
                    os.symlink(moved, path)
                    try:
                        return real(target, mode)
                    finally:
                        os.replace(moved, path)

                kernel = Mock()
                kernel.CreateFileW.side_effect = lambda *args: swapped(
                    link if args[5] & 0x00200000 else path, os.O_RDONLY)
                msvcrt = Mock(open_osfhandle=lambda handle, _flags: handle)
                with patch.object(m.os, "O_NOFOLLOW", flag, create=True), \
                        patch.object(m.c, "WinDLL", return_value=kernel, create=True), \
                        patch.dict(m.sys.modules, {"msvcrt": msvcrt}), \
                        patch.object(m.Path, "home", return_value=Path(home)), \
                        patch.object(m.os, "open", side_effect=swapped):
                    self.assertIsNone(m.optional(m.spool))
                self.assertEqual(len(swaps), 1)

    def test_an_oversized_spool_update_record_is_left_out(self):
        record = {"places": {"cli": {"kind": "cli", "version": "0.2.0"}},
                  "padding": "x" * 70000}
        with tempfile.TemporaryDirectory() as home:
            folder = Path(home, ".local/share/spool/updates")
            folder.mkdir(parents=True)
            (folder / "auto.json").write_text(json.dumps(record))
            with patch.object(m.Path, "home", return_value=Path(home)):
                self.assertIsNone(m.optional(m.spool))

    def test_malformed_sibling_place_does_not_hide_the_spool_cli_version(self):
        record = {"places": {"broken": None, "partial": {}, "cli": {"kind": "cli", "version": "0.2.0"}}}
        with tempfile.TemporaryDirectory() as home:
            folder = Path(home, ".local/share/spool/updates")
            folder.mkdir(parents=True)
            (folder / "auto.json").write_text(json.dumps(record))
            with patch.object(m.Path, "home", return_value=Path(home)):
                self.assertEqual(m.optional(m.spool), {"spool": "0.2.0"})

    def test_a_malformed_cli_place_does_not_hide_a_later_spool_cli_version(self):
        record = {"places": {"old": {"kind": "cli"}, "cli": {"kind": "cli", "version": "0.2.0"}}}
        with tempfile.TemporaryDirectory() as home:
            folder = Path(home, ".local/share/spool/updates")
            folder.mkdir(parents=True)
            (folder / "auto.json").write_text(json.dumps(record))
            with patch.object(m.Path, "home", return_value=Path(home)):
                self.assertEqual(m.spool(), {"spool": "0.2.0"})

    def test_a_non_text_spool_version_never_hides_the_compute_sample(self):
        with tempfile.TemporaryDirectory() as home, contextlib.redirect_stdout(io.StringIO()) as out, \
                patch.object(m.Path, "home", return_value=Path(home)), \
                patch.object(m, "collect", return_value={"version": 1}):
            folder = Path(home, ".local/share/spool/updates")
            folder.mkdir(parents=True)
            (folder / "auto.json").write_text('{"places":{"cli":{"kind":"cli","version":NaN}}}')
            self.assertEqual(m.main(), 0)
            self.assertEqual(json.loads(out.getvalue()), {"version": 1})

    def test_an_unfinished_spool_update_record_says_how_to_replace_it(self):
        with tempfile.TemporaryDirectory() as home:
            folder = Path(home, ".local/share/spool/updates")
            folder.mkdir(parents=True)
            (folder / "auto.json").write_text('{"places":{"cli"')
            err = io.StringIO()
            with patch.object(m.Path, "home", return_value=Path(home)):
                with contextlib.redirect_stderr(err):
                    self.assertIsNone(m.optional(m.spool))
        self.assertEqual(err.getvalue(), "Compute sampling could not read the Spool update record "
                                         "because it is not valid JSON. Update or reinstall Spool "
                                         "to replace it and try again.\n")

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

    def test_open_file_exhaustion_explains_how_to_retry(self):
        for code in (errno.EMFILE, errno.ENFILE):
            out, err = io.StringIO(), io.StringIO()
            with self.subTest(code=code), \
                    patch.object(m, "collect", side_effect=OSError(code, "private machine path")), \
                    contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
                self.assertEqual(m.main(), 1)
            self.assertEqual(json.loads(out.getvalue()), {"version": 1, "error": "compute_unavailable"})
            self.assertEqual(err.getvalue(), "Compute sampling reached an open-file limit. "
                                             "Close unused programs or raise the open-file limit and try again.\n")

    def test_memory_exhaustion_explains_how_to_retry(self):
        out, err = io.StringIO(), io.StringIO()
        with patch.object(m, "collect", side_effect=MemoryError), \
                contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            self.assertEqual(m.main(), 1)
        self.assertEqual(json.loads(out.getvalue()), {"version": 1, "error": "compute_unavailable"})
        self.assertEqual(err.getvalue(), "Compute sampling ran out of memory. "
                                         "Free memory or raise the memory limit and try again.\n")

    def test_a_closed_error_stream_never_hides_the_answer_or_exit_status(self):
        class Closed:
            def write(self, _text):
                raise BrokenPipeError

            def flush(self):
                pass

            def close(self):
                pass

        out = io.StringIO()
        with patch.object(m.sys, "stderr", Closed()), \
                contextlib.redirect_stdout(out), \
                patch.object(m, "collect", side_effect=OSError("private machine path")):
            self.assertEqual(m.main(), 1)
        self.assertEqual(json.loads(out.getvalue()), {"version": 1, "error": "compute_unavailable"})
        with patch.object(m.sys, "stderr", Closed()), \
                patch.object(m.sys, "stdout", Closed()), \
                patch.object(m, "collect", return_value={"version": 1}):
            self.assertEqual(m.main(), 1)

    def test_a_missing_error_stream_never_adds_words_to_the_answer(self):
        out = io.StringIO()
        with patch.object(m.sys, "stderr", None), \
                contextlib.redirect_stdout(out), \
                patch.object(m, "collect", side_effect=OSError("private machine path")):
            self.assertEqual(m.main(), 1)
        self.assertEqual(json.loads(out.getvalue()), {"version": 1, "error": "compute_unavailable"})

    def test_an_already_closed_output_is_explained_instead_of_crashing(self):
        closed = io.StringIO()
        closed.close()
        err = io.StringIO()
        with patch.object(m.sys, "stdout", closed), \
                contextlib.redirect_stderr(err), \
                patch.object(m, "collect", return_value={"version": 1}):
            self.assertEqual(m.main(), 1)
        self.assertEqual(err.getvalue(), "Compute sampling could not write its report "
                                         "because the output is not writable. "
                                         "Choose a writable output destination and try again.\n")

    def test_a_missing_standard_output_is_explained_instead_of_crashing(self):
        err = io.StringIO()
        with patch.object(m.sys, "stdout", None), \
                contextlib.redirect_stderr(err), \
                patch.object(m, "collect", return_value={"version": 1}):
            self.assertEqual(m.main(), 1)
        self.assertEqual(err.getvalue(), "Compute sampling could not write its report "
                                         "because the output is not writable. "
                                         "Choose a writable output destination and try again.\n")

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
                                         "because the reader closed the pipe. Try again with a "
                                         "reader that stays open until the report is written.\n")

    def test_a_closed_pipe_on_windows_is_told_from_an_unwritable_output(self):
        for platform, reason in (
            ("win32", "the reader closed the pipe. Try again with a "
                      "reader that stays open until the report is written"),
            ("linux", "the output is not writable. Choose a writable output destination and try again"),
        ):
            output = Mock()
            output.flush.side_effect = OSError(errno.EINVAL, "private output path")
            err = io.StringIO()
            with self.subTest(platform=platform), \
                    patch.object(m.sys, "platform", platform), \
                    patch.object(m.sys, "stdout", output), \
                    contextlib.redirect_stderr(err), \
                    patch.object(m, "spool", return_value={}), \
                    patch.object(m, "collect", return_value={"version": 1}):
                self.assertEqual(m.main(), 1)
                self.assertEqual(err.getvalue(), "Compute sampling could not write its report "
                                                 f"because {reason}.\n")

    def test_output_io_error_explains_how_to_retry(self):
        output = Mock()
        output.write.side_effect = OSError(errno.EIO, "private output path")
        err = io.StringIO()
        with patch.object(m.sys, "stdout", output), \
                contextlib.redirect_stderr(err), \
                patch.object(m, "collect", return_value={"version": 1}):
            self.assertEqual(m.main(), 1)
        self.assertEqual(err.getvalue(), "Compute sampling could not write its report "
                                         "because the output is not writable. "
                                         "Choose a writable output destination and try again.\n")
        output.close.assert_called_once_with()

    def test_output_file_size_limit_explains_how_to_retry(self):
        output = Mock()
        output.write.side_effect = OSError(errno.EFBIG, "private output path")
        err = io.StringIO()
        with patch.object(m.sys, "stdout", output), \
                contextlib.redirect_stderr(err), \
                patch.object(m, "collect", return_value={"version": 1}):
            self.assertEqual(m.main(), 1)
        self.assertEqual(err.getvalue(), "Compute sampling could not write its report "
                                         "because the output file reached its size limit. "
                                         "Choose another output file or raise the file size limit and try again.\n")
        output.close.assert_called_once_with()

    def test_read_only_output_filesystem_explains_how_to_retry(self):
        output = Mock()
        output.write.side_effect = OSError(errno.EROFS, "private output path")
        err = io.StringIO()
        with patch.object(m.sys, "stdout", output), \
                contextlib.redirect_stderr(err), \
                patch.object(m, "collect", return_value={"version": 1}):
            self.assertEqual(m.main(), 1)
        self.assertEqual(err.getvalue(), "Compute sampling could not write its report "
                                         "because the output filesystem is read-only. "
                                         "Choose an output destination on a writable filesystem and try again.\n")
        output.close.assert_called_once_with()

    def test_denied_output_explains_how_to_retry(self):
        for code in (errno.EACCES, errno.EPERM):
            output = Mock()
            output.write.side_effect = PermissionError(code, os.strerror(code))
            err = io.StringIO()
            with patch.object(m.sys, "stdout", output), \
                    contextlib.redirect_stderr(err), \
                    patch.object(m, "collect", return_value={"version": 1}):
                self.assertEqual(m.main(), 1)
            self.assertEqual(err.getvalue(), "Compute sampling could not write its report "
                                             "because permission to write the output was denied. "
                                             "Choose a writable output destination and try again.\n")
            output.close.assert_called_once_with()

    def test_an_exhausted_output_quota_explains_how_to_retry(self):
        output = Mock()
        output.write.side_effect = OSError(122, "private output path")
        err = io.StringIO()
        with patch.object(m.errno, "EDQUOT", 122, create=True), \
                patch.object(m.sys, "stdout", output), \
                contextlib.redirect_stderr(err), \
                patch.object(m, "collect", return_value={"version": 1}):
            self.assertEqual(m.main(), 1)
        self.assertEqual(err.getvalue(), "Compute sampling could not write its report "
                                         "because the output quota is exhausted. "
                                         "Free space within your quota or choose another output destination and try again.\n")
        output.close.assert_called_once_with()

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
                                         "Free space on that device and try again.\n")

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

    def test_an_explained_collection_failure_is_not_advised_to_check_counters_again(self):
        host = Fixture()
        host.threads = 0
        out, err = io.StringIO(), io.StringIO()
        with patch.object(m.sys, "platform", "linux"), \
                patch.object(m, "Linux", return_value=host), \
                patch.object(m.time, "sleep"), \
                contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            self.assertEqual(m.main(), 1)
        self.assertEqual(json.loads(out.getvalue()), {"version": 1, "error": "compute_unavailable"})
        self.assertEqual(err.getvalue(), "Compute sampling could not read CPU thread count. "
                                         "Check that system counters are readable (such as /proc on Linux) and try again.\n")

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

    def test_sysconf_ram_fallback_computes_memory_pressure(self):
        host = Fixture()
        host.memory = lambda: dict(ram_total_bytes=None, ram_available_bytes=m.GIB,
                                   swap_total_bytes=None, swap_used_bytes=None, memory_pressure="unknown")
        with patch.object(m.os, "sysconf", side_effect=[2 * 1024 * 1024, 4096], create=True):
            row = sample(host)
        self.assertEqual(row["ram_total_bytes"], 8 * m.GIB)
        self.assertEqual(row["memory_pressure"], "elevated")
        self.assertEqual(row["pressure"], "elevated")

    def test_windows_closes_the_file_handle_when_descriptor_conversion_fails(self):
        kernel = Mock()
        kernel.CreateFileW.return_value = 12345
        msvcrt = Mock()
        msvcrt.open_osfhandle.side_effect = OSError("descriptor conversion failed")
        with patch.object(m.os, "O_NOFOLLOW", 0, create=True), \
                patch.object(m.c, "WinDLL", return_value=kernel, create=True), \
                patch.dict(m.sys.modules, {"msvcrt": msvcrt}):
            with self.assertRaises(OSError):
                m.open_unfollowed(Path("product_name"))
        kernel.CloseHandle.assert_called_once()
        self.assertEqual(kernel.CloseHandle.call_args.args[0].value, 12345)

    def test_a_linked_hardware_label_never_reads_another_file(self):
        with tempfile.TemporaryDirectory() as root:
            base = Path(root)
            target = base / "private.txt"
            target.write_text("internal-inventory-42\n")
            path = base / "product_name"
            try:
                os.symlink(target, path)
            except (NotImplementedError, OSError):
                self.skipTest("symlinks are unavailable")
            self.assertIsNone(m.read_label(path))
            path.unlink()
            path.write_text("ThinkPad T14 Gen 5\n")
            self.assertEqual(m.read_label(path), "ThinkPad T14 Gen 5")

    def test_linux_identity_skips_the_vendor_read_without_a_model(self):
        with tempfile.TemporaryDirectory() as root:
            base = Path(root)
            (base / "proc").mkdir()
            (base / "proc/cpuinfo").write_text("model name: Example CPU\n")
            with patch.object(m, "read_label", wraps=m.read_label) as read:
                said = m.linux_identity(base)
            read.assert_called_once_with(base / "sys/class/dmi/id/product_name")
        self.assertEqual(said, {"model": "Example CPU", "processor": "Example CPU"})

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
        self.assertEqual(len(closed), 2)

    def test_windows_identity_opens_each_registry_key_once(self):
        registry = Mock()
        registry.OpenKey.side_effect = [11, 22]
        registry.QueryValueEx.side_effect = [
            ("Surface Laptop 7", 1), ("Microsoft Corporation", 1), ("Snapdragon X Elite", 1),
        ]
        host = m.Windows.__new__(m.Windows)
        with patch.object(m, "winreg", registry):
            said = host.identity()
        self.assertEqual(said, {"model": "Surface Laptop 7, Snapdragon X Elite", "processor": "Snapdragon X Elite"})
        self.assertEqual(registry.OpenKey.call_count, 2)
        self.assertEqual([call.args for call in registry.QueryValueEx.call_args_list], [
            (11, "SystemProductName"), (11, "SystemManufacturer"), (22, "ProcessorNameString"),
        ])
        self.assertEqual([call.args for call in registry.CloseKey.call_args_list], [(11,), (22,)])

    def test_windows_identity_keeps_names_and_closes_other_keys_after_a_close_error(self):
        registry = Mock()
        registry.OpenKey.side_effect = [11, 22]
        registry.QueryValueEx.side_effect = [
            ("Surface Laptop 7", 1), ("Microsoft Corporation", 1), ("Snapdragon X Elite", 1),
        ]
        registry.CloseKey.side_effect = [OSError("close failed"), None]
        host = m.Windows.__new__(m.Windows)
        with patch.object(m, "winreg", registry):
            said = host.identity()
        self.assertEqual(said, {"model": "Surface Laptop 7, Snapdragon X Elite", "processor": "Snapdragon X Elite"})
        self.assertEqual([call.args for call in registry.CloseKey.call_args_list], [(11,), (22,)])

    def test_windows_identity_ignores_a_registry_list_in_the_model_field(self):
        def read(_path, name):
            return {
                "SystemProductName": ["Surface Laptop 7", "internal-inventory-42"],
                "ProcessorNameString": "Snapdragon X Elite",
            }.get(name)

        self.assertEqual(m.windows_identity(read),
                         {"model": "Snapdragon X Elite", "processor": "Snapdragon X Elite"})

    def test_host_name_bearing_hardware_labels_stay_private(self):
        for key in ("hostname", "Host Name", "host_name"):
            with self.subTest(key=key):
                private = key + "=private-machine"
                self.assertIsNone(m.label(private))
                said = m.windows_identity(lambda _path, _name: private)
                self.assertEqual(said, {"model": None, "processor": None})
                self.assertNotIn(private, json.dumps(said))

    def test_uuid_shaped_hardware_labels_stay_private(self):
        identifier = "550e8400-e29b-41d4-a716-446655440000"
        self.assertIsNone(m.label(identifier))
        said = m.windows_identity(lambda _path, _name: identifier)
        self.assertEqual(said, {"model": None, "processor": None})
        self.assertNotIn(identifier, json.dumps(said))

    def test_network_addresses_and_undashed_uuids_in_hardware_labels_stay_private(self):
        for identifier in ("00:1a:2b:3c:4d:5e", "00-1A-2B-3C-4D-5E", "Board 00:1a:2b:3c:4d:5e",
                           "550e8400e29b41d4a716446655440000"):
            with self.subTest(identifier=identifier):
                self.assertIsNone(m.label(identifier))
                said = m.windows_identity(lambda _path, _name: identifier)
                self.assertEqual(said, {"model": None, "processor": None})
        for name in ("ThinkPad T14 Gen 5", "Intel(R) Core(TM) i7-8650U CPU @ 1.90GHz"):
            self.assertEqual(m.label(name), name)
        # A version may carry the hash of its commit.
        self.assertIsNone(m.PRIVATE.search("0.2.0+" + "a1" * 20))

    def test_hardware_identifiers_next_to_underscores_stay_private(self):
        for identifier in ("Board_00:1a:2b:3c:4d:5e", "00-1A-2B-3C-4D-5E_board",
                           "Board_550e8400e29b41d4a716446655440000_inventory"):
            with self.subTest(identifier=identifier):
                self.assertIsNone(m.label(identifier))
                said = m.windows_identity(lambda _path, _name: identifier)
                self.assertEqual(said, {"model": None, "processor": None})
                self.assertNotIn(identifier, json.dumps(said))
        self.assertIsNone(m.PRIVATE.search("0.2.0+" + "a1" * 20))

    def test_email_addresses_in_hardware_labels_stay_private(self):
        for text in ("alice@example.com", "Workstation alice@example.com", "alice@office"):
            with self.subTest(text=text):
                self.assertIsNone(m.label(text))
                said = m.windows_identity(lambda _path, _name: text)
                self.assertEqual(said, {"model": None, "processor": None})
                self.assertNotIn(text, json.dumps(said))
        cpu = "Intel(R) Core(TM) i7-8650U CPU @ 1.90GHz"
        self.assertEqual(m.label(cpu), cpu)

    def test_password_bearing_hardware_labels_stay_private(self):
        secret = "password=private-value"
        self.assertIsNone(m.label(secret))
        said = m.windows_identity(lambda _path, _name: secret)
        self.assertEqual(said, {"model": None, "processor": None})
        self.assertNotIn(secret, json.dumps(said))

    def test_credential_bearing_hardware_labels_stay_private(self):
        for credential in ("api_key", "API Key", "access_token", "Access Token", "client_secret",
                           "refresh_token", "Refresh Token", "private_key", "Private Key",
                           "auth_token", "Auth Token", "session_token", "Session Token",
                           "id_token", "ID Token", "login"):
            with self.subTest(credential=credential):
                secret = credential + "=private-value"
                self.assertIsNone(m.label(secret))
                said = m.windows_identity(lambda _path, _name: secret)
                self.assertEqual(said, {"model": None, "processor": None})
                self.assertNotIn(secret, json.dumps(said))

    def test_label_rejects_many_lines_without_copying_them(self):
        copied = []

        class Text(str):
            def strip(self):
                return Text(super().strip())

            def splitlines(self):
                lines = super().splitlines()
                copied.extend(lines)
                return lines

        self.assertIsNone(m.label(Text("Model\n" * 1000 + "Other")))
        self.assertEqual(len(copied), 0)
        for separator in "\n\r\v\f\x1c\x1d\x1e\x85\u2028\u2029":
            self.assertIsNone(m.label("Model" + separator + "Other"))
            self.assertEqual(m.label("Model" + separator), "Model")

    def test_label_rejects_many_words_without_splitting_all_of_them(self):
        counts = []

        class Text(str):
            def strip(self):
                return Text(super().strip())

            def split(self, *args):
                parts = super().split(*args)
                counts.append(len(parts))
                return parts

        self.assertIsNone(m.label(Text("word " * 1000)))
        self.assertEqual(counts, [41])
        self.assertEqual(m.label("a" + " " * 200 + "b"), "a b")
        self.assertEqual(m.label(" ".join(["a"] * 40)), " ".join(["a"] * 40))
        self.assertIsNone(m.label(" ".join(["a"] * 41)))
        self.assertIsNone(m.label("a", limit=0))

    def test_label_accepts_floating_point_limits(self):
        self.assertEqual(m.label("a", limit=80.0), "a")
        self.assertEqual(m.label("ab", limit=2.5), "ab")
        self.assertIsNone(m.label("abc", limit=2.5))
        self.assertEqual(m.label("a b", limit=3.0), "a b")
        self.assertIsNone(m.label("a b", limit=2.5))

    def test_label_drops_multiline_hardware_values(self):
        self.assertEqual(m.label("MacBook Pro\n"), "MacBook Pro")
        self.assertIsNone(m.label("MacBook Pro\nsecret-value"))
        self.assertIsNone(m.mac_identity(profile="Model Name: MacBook Pro\nChip: Apple M5\n")["processor"] if False else m.label("Apple M5\rsecret-value"))

    def test_label_drops_non_printable_control_and_bidi_characters(self):
        self.assertEqual(m.label("MacBook Pro"), "MacBook Pro")
        for bad in ("MacBook\x7fPro", "MacBook\x9b31mPro", "MacBook\u202ePro"):
            self.assertIsNone(m.label(bad))

    def test_linux_stalls_does_not_split_unused_pressure_fields(self):
        fields = []

        class Line(str):
            def split(self, *args):
                parts = super().split(*args)
                fields.append(len(parts))
                return parts

        raw = [Line("some avg10=2.50 avg60=1.00 avg300=0.50 total=3000000\n"),
               Line("full avg10=0.00 avg60=0.00 avg300=0.00 total=0\n")]
        self.assertEqual(m.linux_stalls(raw), "elevated")
        self.assertEqual(fields, [3, 3])

    def test_linux_stalls_converts_only_relevant_pressure_rows(self):
        raw = "other avg10=2.50\n" * 100 + "some avg10=2.50\nfull avg10=0.00\n"
        with patch.object(m, "float", wraps=float, create=True) as converted:
            self.assertEqual(m.linux_stalls(raw), "elevated")
        self.assertEqual(converted.call_count, 2)

    def test_linux_stalls_skips_malformed_lines_and_keeps_valid_readings(self):
        raw = "some avg10=bad avg60=0.00\nfull avg10=2.50 avg60=0.00\n"
        self.assertEqual(m.linux_stalls(raw), "critical")
        self.assertEqual(m.linux_stalls("some avg10=nan\nfull avg10=bad\n"), "unknown")

    def test_linux_processor_does_not_copy_unused_field_values(self):
        copied = []

        class Line(str):
            def partition(self, separator):
                parts = super().partition(separator)
                copied.extend(len(part) for part in (parts[0], parts[2]))
                return parts

            def __getitem__(self, key):
                part = super().__getitem__(key)
                if isinstance(key, slice):
                    copied.append(len(part))
                return part

        raw = [Line("flags: " + "x " * 1000 + "\n") for _ in range(100)]
        raw.append(Line("model name: Example CPU\n"))
        self.assertEqual(m.linux_processor(raw), "Example CPU")
        self.assertEqual(sum(copied), 523)

    def test_linux_processor_accepts_carriage_return_line_separators(self):
        for ending in ("\r", "\r\n", "\n"):
            with self.subTest(ending=ending):
                raw = "processor: 0" + ending + "model name: Example CPU\rhardware: Other CPU\n"
                self.assertEqual(m.linux_processor(raw), "Example CPU")

    def test_linux_processor_streams_string_input_instead_of_splitting_all_lines(self):
        scanned = []
        real = io.StringIO

        def counted(text, **kwargs):
            for line in real(text, **kwargs):
                scanned.append(line)
                yield line

        first = ["processor\t: 0\n", "model name\t: Example CPU\n"]
        raw = "".join(first + ["processor\t: 1\n", "vendor_id\t: ExampleVendor\n"] * 100)
        with patch.object(m.io, "StringIO", counted):
            self.assertEqual(m.linux_processor(raw), "Example CPU")
        self.assertEqual(scanned, first)

    def test_linux_processor_checks_a_refused_name_once_for_all_cores(self):
        raw = "model name: unknown\n" * 100 + "hardware: Example board\n"
        with patch.object(m, "label", wraps=m.label) as checked:
            self.assertEqual(m.linux_processor(raw), "Example board")
        self.assertEqual(checked.call_count, 2)

    def test_a_bare_oem_maker_is_not_part_of_a_linux_model_name(self):
        with tempfile.TemporaryDirectory() as root:
            dmi = Path(root, "sys/class/dmi/id")
            dmi.mkdir(parents=True)
            (dmi / "product_name").write_text("PRIME B650\n")
            (dmi / "sys_vendor").write_text("O.E.M.\n")
            self.assertEqual(m.linux_identity(Path(root)), {"model": "PRIME B650", "processor": None})

    def test_a_placeholder_manufacturer_is_not_part_of_the_model_name(self):
        def read(_path, name):
            return {"SystemProductName": "PRIME B650", "SystemManufacturer": "System manufacturer"}.get(name)

        self.assertEqual(m.windows_identity(read), {"model": "PRIME B650", "processor": None})

    def test_a_firmware_placeholder_is_never_the_model_of_a_computer(self):
        for placeholder in ("Not Applicable", "Not Available"):
            with self.subTest(placeholder=placeholder):
                table = {"SystemProductName": placeholder, "ProcessorNameString": "Example CPU"}
                said = m.windows_identity(lambda _path, name: table.get(name))
                self.assertEqual(said, {"model": "Example CPU", "processor": "Example CPU"})

    def test_windows_identity_skips_the_manufacturer_read_without_a_model(self):
        reads = []

        def read(path, name):
            reads.append((path, name))
            return "Snapdragon X Elite" if name == "ProcessorNameString" else None

        said = m.windows_identity(read)
        self.assertEqual(said, {"model": "Snapdragon X Elite", "processor": "Snapdragon X Elite"})
        self.assertEqual(reads, [
            (r"HARDWARE\DESCRIPTION\System\BIOS", "SystemProductName"),
            (r"HARDWARE\DESCRIPTION\System\CentralProcessor\0", "ProcessorNameString"),
        ])
