import contextlib
import io
import json
import re
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import harness

SOURCE = Path(harness.__file__).read_text()


def run_main(argv):
    out = io.StringIO()
    err = io.StringIO()
    with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
        code = harness.main(argv)
    return code, out.getvalue(), err.getvalue()


class GateRegistryTest(unittest.TestCase):
    def test_suites_name_only_registered_gates_once(self):
        for suite in (harness.SUITE, harness.LINUX_SUITE):
            self.assertEqual(len(suite), len(set(suite)))
            self.assertEqual([name for name in suite if name not in harness.GATES], [])

    def test_meta_gate_is_in_both_suites(self):
        self.assertIn("meta", harness.SUITE)
        self.assertIn("meta", harness.LINUX_SUITE)

    def test_linux_shards_run_every_linux_gate_exactly_once(self):
        sharded = [name for gates in harness.LINUX_SHARDS.values() for name in gates]
        self.assertEqual(sorted(sharded), sorted(name for name in harness.LINUX_SUITE if name != "fixtures"))
        for gates in harness.LINUX_SHARDS.values():
            self.assertTrue(gates)

    def test_gates_are_callables_taking_results_and_arguments(self):
        for name, handler in harness.GATES.items():
            self.assertTrue(callable(handler), name)
            self.assertEqual(handler.__code__.co_argcount, 2, name)

    def test_unit_gate_includes_fast_fake_tool_checks(self):
        common = {
            "unit: scripts/test_perfstat.py",
            "unit: scripts/test_ctrs_engine.py",
            "unit: tests/test_harness.py",
            "unit: tests/test_build_deps.py",
            "unit: tests/test_bundle.py",
            "unit: tests/test_linux_container.py",
            "unit: tests/test_install_layout.py",
            "unit: tests/test_fixture_capabilities.py",
        }
        for platform, expected in (
            ("darwin", common),
            ("linux", common | {"unit: tests/test_linux_audit.py"}),
        ):
            with self.subTest(platform=platform), patch.object(harness.sys, "platform", platform), \
                    patch.object(harness, "run_script_gate") as run:
                harness.gate_unit(harness.Results(), [])
                commands = {call.args[1]: call.args[2] for call in run.call_args_list}
                self.assertEqual(set(commands), expected)
                self.assertEqual(len(run.call_args_list), len(expected))
                self.assertEqual(commands["unit: tests/test_build_deps.py"][-2:],
                                 ["-k", "MacosBuildDepsTest"])
                self.assertEqual(commands["unit: scripts/test_perfstat.py"][8:], [
                    "-k", "ComparePairedTests", "-k", "MetricFloorTests", "-k", "CpuSecondsTests",
                    "-k", "ResultWritingTests", "-k", "RangeStatsTests", "-k", "ProcessCpuTests",
                ])
                for name in ("unit: tests/test_install_layout.py", "unit: tests/test_fixture_capabilities.py"):
                    self.assertNotIn("-k", commands[name])

    def test_every_fixture_the_gates_name_is_in_the_manifest(self):
        manifest = json.loads(harness.MANIFEST_PATH.read_text())["fixtures"]
        named = set(re.findall(r'fixture_entry\("([^"]+)"\)', SOURCE))
        self.assertTrue(named)
        self.assertEqual(sorted(named - set(manifest)), [])



class MetaGateTest(unittest.TestCase):
    def test_work_directory_is_ignored_in_primary_and_linked_worktrees(self):
        harness.TMP.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=harness.TMP) as scratch:
            primary = Path(scratch) / "primary"
            linked = Path(scratch) / "linked"
            primary.mkdir()

            def git(*args):
                subprocess.run(["git", "-C", str(primary), "-c", "user.name=test",
                                "-c", "user.email=test@example.com",
                                "-c", "commit.gpgsign=false", *args],
                               check=True, capture_output=True, text=True)

            git("init", "-b", "main")
            git("commit", "--allow-empty", "-m", "base")
            git("worktree", "add", "--detach", str(linked))
            exclude = primary / ".git/info/exclude"
            exclude.write_text(".work/\n")

            def work_is_ignored(root):
                results = harness.Results()
                with patch.object(harness, "ROOT", root), contextlib.redirect_stdout(io.StringIO()):
                    harness.gate_meta(results, [])
                return dict((name, ok) for name, ok, _ in results.cases)["meta: .work ignored"]

            for root in (primary, linked):
                self.assertTrue(work_is_ignored(root), root)
                (root / ".gitignore").write_text("!.work/\n")
                self.assertFalse(work_is_ignored(root), root)

    def test_meta_distinguishes_local_from_system_staging(self):
        harness.TMP.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=harness.TMP) as scratch:
            root = Path(scratch)
            subprocess.run(["git", "init", "-q", str(root)], check=True, capture_output=True)
            scripts = root / "scripts"
            scripts.mkdir()
            staging = scripts / "staging.sh"
            staging.write_text('scratch="$ROOT/.work/tmp"\nmkdir -p "$scratch"\n')

            def temp_paths_ok():
                results = harness.Results()
                with patch.object(harness, "ROOT", root), contextlib.redirect_stdout(io.StringIO()):
                    harness.gate_meta(results, [])
                return dict((name, ok) for name, ok, _ in results.cases)["meta: no system temp paths"]

            self.assertTrue(temp_paths_ok())
            staging.write_text('scratch="/' + 'tmp/outside"\n')
            self.assertFalse(temp_paths_ok())


class ExitCodeTest(unittest.TestCase):
    def test_results_exit_zero_only_when_every_check_passed(self):
        passing = harness.Results()
        failing = harness.Results()
        with contextlib.redirect_stdout(io.StringIO()):
            passing.check("a", True)
            failing.check("a", True)
            failing.check("b", False, "why")
            self.assertEqual(passing.finish(), 0)
            self.assertEqual(failing.finish(), 1)

    def test_a_failing_cargo_run_names_the_failed_test_and_the_reason(self):
        results = harness.Results()
        lines = [f"error: line {number}" for number in range(40)]
        proc = subprocess.CompletedProcess([], 101, "test last_frame ... FAILED\n", "\n".join(lines))
        with contextlib.redirect_stdout(io.StringIO()) as out:
            harness.check_cargo_test(results, "cargo test", proc)
        self.assertIn("test last_frame ... FAILED", out.getvalue())
        self.assertIn("FAIL cargo test: ", out.getvalue())
        self.assertIn("error: line 39", out.getvalue())

    def test_no_gate_prints_usage_and_exits_two(self):
        code, _, err = run_main(["run.sh"])
        self.assertEqual(code, 2)
        self.assertIn("usage: tests/run.sh <gate>", err)
        self.assertIn("suite", err)

    def test_unknown_gate_fails_the_run(self):
        code, out, _ = run_main(["run.sh", "no-such-gate"])
        self.assertEqual(code, 1)
        self.assertIn("FAIL no-such-gate: unknown gate", out)
        self.assertIn("TOTAL 0 passed, 1 failed", out)

    def test_a_gate_that_raises_is_a_failed_check_not_a_crash(self):
        def explode(results, args):
            raise harness.Failure("boom")

        def crash(results, args):
            raise KeyError("missing")

        saved = dict(harness.GATES)
        harness.GATES.update(explode=explode, crash=crash)
        try:
            for name, expected in (("explode", "FAIL explode: boom"), ("crash", "FAIL crash: KeyError")):
                with contextlib.redirect_stderr(io.StringIO()):
                    code, out, _ = run_main(["run.sh", name])
                self.assertEqual(code, 1)
                self.assertIn(expected, out)
        finally:
            harness.GATES.clear()
            harness.GATES.update(saved)


class FixtureGeneratorTest(unittest.TestCase):
    def test_a_generator_that_hangs_names_the_command(self):
        hangs = ("sh", "-c", "echo made one; echo a warning >&2; sleep 57.25; echo late")
        with self.assertRaises(subprocess.TimeoutExpired) as raised:
            harness.run_fixture_generator(1, hangs)
        self.assertIn("made one", raised.exception.output)
        self.assertIn("a warning", raised.exception.output)
        self.assertIn("running: sleep 57.25", raised.exception.output)


if __name__ == "__main__":
    unittest.main()
