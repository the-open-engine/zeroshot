"""Offline contracts for Hermes framing, usage completeness, and startup custody."""
from contextlib import closing
import importlib.util
import io
import json
import os
from pathlib import Path
import shutil
import sqlite3
import subprocess
import sys
import tempfile
from types import ModuleType, SimpleNamespace
import unittest
from unittest.mock import patch

RUNTIME_PATH = Path(__file__).resolve().parents[1] / "native_runtime.py"
spec = importlib.util.spec_from_file_location("hermes_native_runtime_test_subject", RUNTIME_PATH)
runtime = importlib.util.module_from_spec(spec)
spec.loader.exec_module(runtime)


class StartupTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory(prefix="zeroshot-hermes-startup-")
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name).resolve()
        self.home = self.root / "real" / "provider"
        self.home.mkdir(parents=True)
        for asset in RUNTIME_PATH.parent.glob("*.py"):
            shutil.copyfile(asset, self.home / asset.name)
        self.native = self.root / "native"
        package = self.native / "hermes_cli"
        package.mkdir(parents=True)
        (package / "__init__.py").write_text("", encoding="utf-8")
        (package / "main.py").write_text(
            "import os, sys\n"
            "assert os.environ['NATIVE_STARTUP'] == 'preserved'\n"
            "assert sys.argv[1:] == ['--version', '--help']\n"
            "def main():\n    print('native metadata help')\n    return 0\n", encoding="utf-8")
        (self.native / "sitecustomize.py").write_text(
            "import os\nos.environ['NATIVE_STARTUP'] = 'preserved'\n", encoding="utf-8")

    def startup(self, home, marker):
        # Match bootstrap_environment: the private home precedes native Python resources,
        # and the installed launcher receives only the fail-closed metadata arguments.
        environment = {name: value for name, value in os.environ.items()
                       if not name.startswith(("PYTHON", "HERMES_", "ZEROSHOT_"))}
        environment["PYTHONPATH"] = os.pathsep.join(map(str, (home, self.native)))
        if marker is not None:
            environment["ZEROSHOT_HERMES_BRIDGE"] = str(marker)
        result = subprocess.run(
            [sys.executable, "-c", "from hermes_cli.main import main; raise SystemExit(main())",
             "--version", "--help"], cwd=self.root, env=environment, input="",
            capture_output=True, text=True, timeout=10)
        self.assertNotIn("Error in sitecustomize", result.stderr)
        return result

    def test_real_and_symlinked_provider_homes_reach_ready(self):
        homes = [self.home]
        for name, target, suffix in [("direct", self.home, ()),
                                     ("ancestor", self.home.parent, (self.home.name,))]:
            alias = self.root / name
            try:
                alias.symlink_to(target, target_is_directory=True)
            except OSError as error:
                if os.name != "nt" or error.winerror != 1314:
                    raise
                self.skipTest("Creating directory symlinks requires Windows privileges.")
            homes.append(alias.joinpath(*suffix))
        for home in homes:
            for marker in (home / "native_runtime.py", self.home / "native_runtime.py"):
                with self.subTest(home=home, marker=marker):
                    result = self.startup(home, marker)
                    # The real bridge emits ready before native initialization, not exercised here.
                    self.assertNotIn("native metadata help", result.stdout)
                    self.assertEqual(json.loads(result.stdout.splitlines()[0]),
                                     {"type": "ready", "protocol": 1})

    def test_missing_invalid_and_mismatched_markers_remain_inactive(self):
        for marker in (None, "", self.root / "missing.py", self.native / "hermes_cli" / "main.py",
                       self.root / ("x" * 512) / "native_runtime.py",
                       str(self.home / "native_runtime.py") + "/child"):
            with self.subTest(marker=marker):
                result = self.startup(self.home, marker)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(result.stdout, "native metadata help\n")


def _processes(snapshot, current):
    return SimpleNamespace(wait_procs=lambda *_args, **_kwargs: ([], snapshot.copy()),
                           Process=lambda: SimpleNamespace(children=lambda **_: current),
                           STATUS_ZOMBIE="zombie", STATUS_DEAD="dead", Error=Exception,
                           NoSuchProcess=type("Gone", (Exception,), {}),
                           AccessDenied=type("Denied", (Exception,), {}))


class NativeConfigurationTests(unittest.TestCase):
    def test_native_options_overlay_only_selected_nested_values(self):
        loaded = {"agent": {"max_turns": 8, "other_native_setting": True}, "toolsets": ["terminal"]}
        runtime.merge_options(loaded, {"agent": {"max_turns": 12}, "futureNativeKey": 42})
        self.assertEqual(loaded, {"agent": {"max_turns": 12, "other_native_setting": True},
                                  "toolsets": ["terminal"], "futureNativeKey": 42})
        clean = {"agent": {"max_turns": 8}}
        runtime.merge_options(clean, {})
        self.assertEqual(clean, {"agent": {"max_turns": 8}})


class RuntimeProtocolTests(unittest.TestCase):
    def test_tool_activity_carries_only_a_bounded_identity_and_completion(self):
        events = []
        bridge = runtime.Runtime(lambda kind, **event: events.append((kind, event)))
        for call_id in (None, "", "x" * 1025, "call-123"):
            bridge.tool_activity(call_id, False)
        bridge.tool_activity("call-123", True)
        self.assertEqual(events, [("tool_activity", {"callId": "call-123", "completed": completed})
                                  for completed in (False, True)])

    def test_rejects_truncated_and_oversized_control_frames(self):
        for wire in (b'{"type":"stop"}', b'x' * (runtime.MAX_FRAME + 1)):
            with self.assertRaises(runtime.BridgeError):
                runtime.read_frame(io.BytesIO(wire))
        self.assertIsNone(runtime.read_frame(io.BytesIO(b"")))
        self.assertEqual(runtime.read_frame(io.BytesIO(b'{"type":"stop"}\n')), {"type": "stop"})

    def test_rejects_non_object_protocol_frames(self):
        with self.assertRaises(runtime.BridgeError):
            runtime.read_frame(io.BytesIO(b'[]\n'))

    def test_malformed_prompt_stops_without_queuing_model_work(self):
        bridge = runtime.Runtime(lambda *_args, **_kwargs: None)
        bridge.interrupt = lambda: None
        bridge.controls(io.BytesIO(b'{"type":"prompt","text":{}}\n'))
        self.assertTrue(bridge.stop.is_set())
        self.assertTrue(bridge.control_failed)
        self.assertTrue(bridge.commands.empty())

    def test_steer_chunks_make_one_prompt_and_reset_for_the_next_turn(self):
        bridge = runtime.Runtime(lambda *_args, **_kwargs: None)
        bridge.interrupt = lambda: None
        frames = [{"type": "prompt_chunk", "text": "first 🦀\t"},
                  {"type": "prompt_chunk", "text": "second\r\n"},
                  {"type": "prompt", "text": "last"},
                  {"type": "prompt", "text": "next turn"}, {"type": "stop"}]
        bridge.controls(io.BytesIO(b"".join(json.dumps(frame).encode() + b"\n" for frame in frames)))
        self.assertFalse(bridge.control_failed)
        self.assertEqual(bridge.commands.get_nowait(), "first 🦀\tsecond\r\nlast")
        self.assertEqual(bridge.commands.get_nowait(), "next turn")
        self.assertTrue(bridge.commands.empty())

    def test_steer_incomplete_malformed_or_stopped_chunks_never_queue_a_partial_prompt(self):
        for tail, failed in ((b"", True), (b'{"type":"prompt_chunk","text":{}}\n', True),
                             (b'{"type":"stop"}\n', False)):
            with self.subTest(tail=tail):
                bridge = runtime.Runtime(lambda *_args, **_kwargs: None)
                bridge.interrupt = lambda: None
                bridge.controls(io.BytesIO(b'{"type":"prompt_chunk","text":"incomplete"}\n' + tail))
                self.assertTrue(bridge.stop.is_set())
                self.assertEqual(bridge.control_failed, failed)
                self.assertTrue(bridge.commands.empty())


class FailureDiagnosticTests(unittest.TestCase):
    def setUp(self):
        spec = importlib.util.spec_from_file_location("hermes_diagnostic_auth", RUNTIME_PATH.with_name("native_auth.py"))
        auth = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(auth)
        self.bridge = runtime.Runtime(lambda *_args, **_kwargs: None)
        self.bridge.authority = auth.Authority.__new__(auth.Authority)
        self.bridge.authority.redactions = {"fixture-private-credential"}
        self.native_redact = ModuleType("agent.redact")
        self.native_redact.redact_sensitive_text = lambda message, **_: message

    def test_native_failure_is_preserved_bounded_and_credential_redacted(self):
        error = "HTTP 502 from native provider: fixture-private-credential " + "x" * 5000
        with patch.dict("sys.modules", {"agent.redact": self.native_redact}):
            fields = self.bridge.failure_error({"failed": True, "error": error})
        self.assertTrue(fields["error"].startswith("HTTP 502 from native provider: [REDACTED]"))
        self.assertNotIn("fixture-private-credential", fields["error"])
        self.assertEqual(len(fields["error"]), 4096)

    def test_native_rejection_reasons_cross_the_private_bridge_without_text_matching(self):
        for reason in ("auth", "auth_permanent", "model_not_found", "model_entitlement",
                       "rate_limit", "upstream_rate_limit", "billing", "overloaded", "server_error", "timeout"):
            self.assertEqual(self.bridge.failure_error({"failed": True, "failure_reason": reason}),
                             {"failure_reason": reason})
        for flag in ("partial", "interrupted"):
            self.assertEqual(self.bridge.failure_error({"failed": True, flag: True, "failure_reason": "timeout"}), {})
        self.assertEqual(self.bridge.failure_error({"failed": True, "failure_reason": "unknown"}), {})
        self.assertEqual(self.bridge.failure_error({"completed": True, "failure_reason": "auth"}), {})

    def test_success_and_missing_native_errors_never_use_final_response(self):
        for result in ({"completed": True, "error": "stale", "final_response": "successful output"},
                       {"failed": True, "final_response": "response is not a diagnostic"}):
            self.assertIsNone(self.bridge.failure_error(result).get("error"))
        with patch.dict("sys.modules", {"agent.redact": self.native_redact}):
            for flag in ("partial", "interrupted"):
                self.assertEqual(self.bridge.failure_error({flag: True, "error": "native stop reason"}),
                                 {"error": "native stop reason"})


class SessionStoreTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.legacy = self.root / "hermes.sqlite"
        self.current = self.root / "state.db"
        store = ModuleType("persistence_assembly")
        store.profile_scope = lambda home: home
        store.open_persistence = self.open_persistence
        self.opens = []
        modules = patch.dict(sys.modules, {"persistence_assembly": store})
        modules.start()
        self.addCleanup(modules.stop)

    def open_persistence(self, scope, eager):
        self.opens.append((scope, eager))
        with closing(sqlite3.connect(scope / "state.db")) as db:
            return db.execute("SELECT text FROM messages").fetchall()

    def test_interrupted_legacy_restore_recovers_wal_only_messages_on_retry(self):
        with closing(sqlite3.connect(self.root / "source")) as db:
            self.assertEqual(db.execute("PRAGMA journal_mode=WAL").fetchone(), ("wal",))
            db.execute("CREATE TABLE messages (text TEXT)")
            db.execute("PRAGMA wal_checkpoint(TRUNCATE)")
            db.execute("INSERT INTO messages VALUES ('remember me')")
            db.commit()
            for suffix in ("", "-wal", "-shm"):
                shutil.copyfile(self.root / ("source" + suffix), self.root / ("hermes.sqlite" + suffix))

        with patch.object(Path, "rename", side_effect=OSError("interrupted")):
            with self.assertRaisesRegex(OSError, "interrupted"):
                runtime.open_store(self.current)
        self.assertEqual(self.opens, [])
        self.assertTrue(self.legacy.exists())
        self.assertFalse(self.current.exists())

        rename = Path.rename

        def interrupt_after_rename(source, target):
            rename(source, target)
            raise OSError("interrupted after rename")

        with patch.object(Path, "rename", interrupt_after_rename):
            with self.assertRaisesRegex(OSError, "interrupted after rename"):
                runtime.open_store(self.current)
        self.assertEqual(self.opens, [])
        self.assertTrue(self.current.exists())
        for _ in range(2):
            self.assertEqual(runtime.open_store(self.current), [("remember me",)])
        self.assertEqual(self.opens, [(self.root, True)] * 2)
        self.assertFalse(list(self.root.glob("hermes.sqlite*")))

    def test_mixed_or_orphaned_files_never_open_the_new_database(self):
        self.current.write_bytes(b"current")
        for suffix in ("", "-wal", "-shm"):
            with self.subTest(suffix=suffix):
                old = self.root / ("hermes.sqlite" + suffix)
                old.write_bytes(b"legacy")
                with self.assertRaises(runtime.BridgeError):
                    runtime.open_store(self.current)
                self.assertEqual(old.read_bytes(), b"legacy")
                old.unlink()
        self.assertEqual(self.current.read_bytes(), b"current")
        self.assertEqual(self.opens, [])

    def test_busy_legacy_database_is_never_published(self):
        with closing(sqlite3.connect(self.legacy)) as writer:
            writer.execute("PRAGMA journal_mode=WAL")
            writer.execute("CREATE TABLE messages (text TEXT)")
            writer.execute("BEGIN IMMEDIATE")
            with self.assertRaises(runtime.BridgeError):
                runtime.open_store(self.current)
            self.assertTrue(self.legacy.exists())
            self.assertFalse(self.current.exists())
            self.assertEqual(self.opens, [])


class CleanupDiagnosticTests(unittest.TestCase):
    def test_cleanup_reports_safe_stages_and_preserves_confirmed_private_details(self):
        failures = []
        def native_failure():
            raise RuntimeError("unsafe native failure contains fixture-private-credential")
        def owned_failure():
            raise runtime.BridgeError("2 native child process(es) remain (PIDs: 71, 73).")
        runtime.cleanup_action(failures, "native-clients", native_failure)
        runtime.cleanup_action(failures, "children", owned_failure)
        self.assertEqual(failures, ["native-clients", "children: 2 native child process(es) remain (PIDs: 71, 73)."])
        self.assertNotIn("fixture-private-credential", str(failures))
        bridge = runtime.Runtime(lambda *_args, **_kwargs: None)
        self.assertEqual(bridge.diagnostic(runtime.BridgeError(failures[-1])), failures[-1])

    def test_live_child_details_are_sanitized_and_dead_children_are_reaped(self):
        reaped = []
        dead = SimpleNamespace(pid=71, status=lambda: "zombie", wait=lambda **_: reaped.append(71))
        live = SimpleNamespace(pid=73, status=lambda: "sleeping", name=lambda: "fixture-private-credential")
        children = [dead, live]
        psutil = _processes(children, [dead])
        def sanitize(name):
            return name.replace("fixture-private-credential", "[REDACTED]")
        with patch.dict("sys.modules", {"psutil": psutil}):
            with self.assertRaises(runtime.BridgeError) as refusal:
                runtime.confirm_children(children, sanitize)
        self.assertEqual(str(refusal.exception),
                         "1 live native child process(es) remain (PID 73, comm='[REDACTED]', status='sleeping').")
        self.assertEqual(reaped, [71])
        self.assertNotIn("fixture-private-credential", str(refusal.exception))

    def test_only_dead_children_confirm_cleanup(self):
        reaped = []
        dead = SimpleNamespace(pid=71, status=lambda: "dead", wait=lambda **_: reaped.append(71))
        psutil = _processes([], [dead])
        with patch.dict("sys.modules", {"psutil": psutil}):
            runtime.confirm_children([], str)
        self.assertEqual(reaped, [71])


def native_case(*arguments, input_text=None):
    with tempfile.TemporaryDirectory(prefix="zeroshot-hermes-kernel-") as home:
        result = subprocess.run([sys.executable, str(Path(__file__).resolve()), *arguments],
                                cwd=home, env={**os.environ, "HERMES_HOME": home},
                                input=input_text, capture_output=True, text=True, timeout=30)
    if result.returncode != 0:
        raise AssertionError(result.stdout + result.stderr)
    return result.stdout


@unittest.skipUnless(os.environ.get("HERMES_SOURCE"), "Set HERMES_SOURCE to exercise installed native Hermes.")
class NativeKernelTests(unittest.TestCase):
    def test_private_database_keeps_native_soul_and_skills_through_cleanup(self):
        self.assertIn("native SOUL and skills preserved", native_case("--native-profile", input_text="{}\n"))

    def test_native_state_survives_turns_and_owned_shutdown_reaps_kernel(self):
        self.assertIn("native kernel reused and reaped", native_case("--native-kernel"))

    @unittest.skipUnless(os.name == "posix", "Native remote kernels use a POSIX command transport.")
    def test_native_remote_settlement_tracks_retired_and_unregistered_candidates(self):
        scenarios = ["success", "retired-live", "dropped", "malformed", "nonzero", "unregistered"]
        if sys.platform == "linux":
            scenarios.append("descendant-live")
        for scenario in scenarios:
            with self.subTest(scenario=scenario):
                report = json.loads(native_case("--native-remote-kernel", scenario))
                self.assertTrue(report["nativeRegistryRetired"])
                self.assertEqual(report["refused"], scenario not in ("success", "unregistered"))


def native_kernel_proof():
    sys.path.insert(0, os.environ["HERMES_SOURCE"])
    home = Path(os.environ["HERMES_HOME"])
    (home / "config.yaml").write_text(json.dumps({"code_execution": {"timeout": 5}, "approvals": {"mode": "manual"}}))
    from tools.approval_context import set_current_session_key
    from tools.code_execution_tool import execute_code
    from tools import code_kernel
    set_current_session_key("native-kernel-regression")
    try:
        first = json.loads(execute_code("counter=40\nprint(counter)", task_id="first-native-turn"))
        assert "40" in first["output"], first
        kernel = next(iter(code_kernel._KERNELS.values()))
        process = kernel.proc
        second = json.loads(execute_code("counter+=2\nprint(counter)", task_id="second-native-turn"))
        assert "42" in second["output"] and process.poll() is None, second
        assert next(iter(code_kernel._KERNELS.values())).proc is process
        runtime.shutdown_native_kernels()
        assert process.poll() is not None and not code_kernel._KERNELS
        print("native kernel reused and reaped")
    finally:
        code_kernel.shutdown_all_kernels()


def native_profile_proof():
    import contextvars
    import threading
    sys.path.insert(0, os.environ["HERMES_SOURCE"])
    from agent import system_prompt
    from agent.memory_provider import spawn_context_thread
    from hermes_constants import get_hermes_home_override
    from agent.daemon_pool import DaemonThreadPoolExecutor
    home = Path(os.environ["HERMES_HOME"])
    original_environment = {name: os.environ.get(name) for name in ("HOME", "HERMES_HOME")}
    original_override = get_hermes_home_override()
    soul_marker, skill_marker = "native-profile-soul-proof", "native-profile-skill-proof"
    (home / "config.yaml").write_text("{}\n")
    (home / "SOUL.md").write_text(soul_marker)
    skill = home / "skills" / "profile-proof"
    skill.mkdir(parents=True)
    (skill / "SKILL.md").write_text("---\nname: profile-proof\ndescription: " + skill_marker + "\n---\nNative profile skill.\n")
    with tempfile.TemporaryDirectory(prefix="zeroshot-hermes-private-db-") as private:
        db = runtime.open_store(Path(private) / "state.db")
        agent = SimpleNamespace(_session_db=db, persistence=db, load_soul_identity=True, skip_context_files=False,
                                valid_tool_names={"skills_list", "skill_view"}, platform="cli")
        assert system_prompt._agent_home(agent) == Path(private)
        assert soul_marker not in "\n".join(system_prompt._identity_parts(agent, None)[0])
        assert skill_marker not in system_prompt._skills_prompt(agent)
        def inspect():
            assert system_prompt._agent_home(agent) == home
            assert soul_marker in "\n".join(system_prompt._identity_parts(agent, None)[0])
            assert skill_marker in system_prompt._skills_prompt(agent)
        class ProbeRuntime:
            def __init__(self, emit):
                self.emit, self.stop, self.usage = emit, threading.Event(), None
                self.control_failed = False
            def initialize(self, _frame):
                inspect()
                with DaemonThreadPoolExecutor(max_workers=1) as pool:
                    pool.submit(contextvars.copy_context().run, inspect).result()
                observed = []
                thread = spawn_context_thread(lambda: observed.append(system_prompt._agent_home(agent)),
                                              name="native-profile-helper-proof")
                thread.start()
                thread.join(timeout=5)
                assert not thread.is_alive() and observed == [home]
                self.stop.set()
            def controls(self, _stream):
                pass
            def request_stop(self):
                self.stop.set()
            def diagnostic(self, error):
                return type(error).__name__
            def close(self):
                inspect()
                db.close()
        original_stdout = os.dup(sys.stdout.fileno())
        try:
            with patch.object(runtime, "Runtime", ProbeRuntime):
                assert runtime.main() == 0
            assert get_hermes_home_override() == original_override
            assert {name: os.environ.get(name) for name in original_environment} == original_environment
            assert (Path(private) / "state.db").is_file()
            os.write(original_stdout, b"native SOUL and skills preserved\n")
        finally:
            os.close(original_stdout)
            db.close()


class LocalRemoteTransport:
    """Exercise the native remote protocol through local commands, without SSH."""

    def __init__(self, scenario):
        self.scenario = scenario

    def execute(self, command, *, cwd, timeout):
        if self.scenario == "dropped" or (self.scenario == "unregistered" and command.startswith("kill -0")):
            raise ConnectionError("fixture transport dropped")
        if "zeroshot.remote-processes/v1" in command:
            if self.scenario == "malformed":
                return {"returncode": 0, "output": "not a process receipt"}
            if self.scenario == "nonzero":
                return {"returncode": 1, "output": "state inaccessible"}
        result = subprocess.run(command, shell=True, cwd=cwd, timeout=timeout, capture_output=True, text=True)
        return {"returncode": result.returncode, "output": result.stdout + result.stderr}


def remote_test_process(scenario):
    code = 'import time; print("ready",flush=True); time.sleep(60)'
    if scenario == "retired-live":
        code = 'import signal; signal.signal(signal.SIGTERM,signal.SIG_IGN); ' + code
    if scenario == "descendant-live":
        import ctypes
        assert ctypes.CDLL(None).prctl(36, 1, 0, 0, 0) == 0
        child = 'import signal,time; signal.signal(signal.SIGTERM,signal.SIG_IGN); print("ready",flush=True); time.sleep(60)'
        code = ('import subprocess,sys,time; c=subprocess.Popen([sys.executable,"-u","-c",' + repr(child)
                + '],stdout=subprocess.PIPE,text=True); c.stdout.readline(); print(c.pid,flush=True); time.sleep(60)')
    process = subprocess.Popen([sys.executable, "-u", "-c", code], stdout=subprocess.PIPE,
                               text=True, start_new_session=True)
    ready = process.stdout.readline().strip()
    return process, int(ready) if scenario == "descendant-live" else None


def native_remote_kernel_proof(scenario):
    import signal
    sys.path.insert(0, os.environ["HERMES_SOURCE"])
    from tools import code_kernel_remote as native
    tracker = runtime.RemoteKernels()
    process, descendant = remote_test_process(scenario)
    pids = [process.pid] + ([descendant] if descendant else [])
    try:
        kernel = native.RemoteKernel(env=LocalRemoteTransport(scenario), env_type="ssh", pid=str(process.pid),
                                     kernel_dir=str(Path(os.environ["HERMES_HOME"]) / "kernel"),
                                     rpc_token="fixture-rpc-token", owner="native-remote-proof")
        if scenario == "unregistered":
            assert kernel.is_alive() is False and process.poll() is None
        else:
            native._REMOTE_KERNELS[("proof",)] = kernel
        if scenario == "retired-live":
            native._REGISTRY.discard(("proof",), kernel)
        else:
            native.shutdown_all_remote_kernels()
        assert not native._REMOTE_KERNELS
        refused = False
        try:
            tracker.confirm()
        except runtime.BridgeError:
            refused = True
        assert refused == (scenario not in ("success", "unregistered"))
        if scenario in ("success", "unregistered"):
            assert process.poll() is not None
        print(json.dumps({"scenario": scenario, "nativeRegistryRetired": True, "refused": refused}))
    finally:
        for pid in reversed(pids):
            try:
                os.kill(pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
        process.wait(timeout=5)
        if descendant:
            os.waitpid(descendant, 0)


class UsageTests(unittest.TestCase):
    def setUp(self):
        self.events = []
        self.manager = SimpleNamespace(_hooks={"pre_auxiliary_call": [lambda **_: None]})
        self.usage = runtime.Usage(self.manager, lambda kind, **fields: self.events.append({"type": kind, **fields}))
        self.agent = SimpleNamespace(session_id="worker", session_api_calls=0, session_input_tokens=0,
                                     session_output_tokens=0, session_cache_read_tokens=0, session_cache_write_tokens=0)
        self.usage.initialized = True

    def call(self, *, reported=True, session="worker", input_tokens=11, output_tokens=7):
        ident = str(self.agent.session_api_calls + 1)
        self.usage.start(api_request_id=ident, session_id=session)
        self.agent.session_api_calls += 1
        self.agent.session_input_tokens += input_tokens
        self.agent.session_output_tokens += output_tokens
        value = {"input_tokens": input_tokens, "output_tokens": output_tokens} if reported else None
        self.usage.finish(api_request_id=ident, usage=value)

    def test_complete_native_turn_reports_only_its_delta(self):
        for _ in range(2):
            self.usage.begin(self.agent)
            self.call()
            self.assertEqual(self.usage.result({"completed": True}),
                             {"input": 11, "output": 7, "cacheRead": 0, "cacheWrite": 0})
        self.assertEqual(self.events, [])
        self.assertEqual(len(self.manager._hooks["pre_auxiliary_call"]), 2)

    def test_native_uncached_input_and_cache_buckets_remain_separate_on_resume(self):
        # Hermes normalize_usage already separates cache reads/writes before session accumulation.
        for _ in range(2):
            self.usage.begin(self.agent)
            self.call(input_tokens=2, output_tokens=3)
            self.agent.session_cache_read_tokens += 5
            self.agent.session_cache_write_tokens += 7
            self.assertEqual(self.usage.result({"completed": True}),
                             {"input": 2, "output": 3, "cacheRead": 5, "cacheWrite": 7})

    def test_unreported_request_preserves_counts_without_claiming_completeness(self):
        self.usage.begin(self.agent)
        self.call(reported=False)
        self.assertIsNone(self.usage.result({"completed": True}))
        self.assertEqual(self.events[-1]["usage"]["input"], 11)
        self.usage.begin(self.agent)
        self.call()
        self.assertIsNone(self.usage.result({"completed": True}))

    def test_late_auxiliary_and_child_calls_invalidate_a_complete_turn(self):
        self.usage.begin(self.agent)
        self.call()
        self.assertIsNotNone(self.usage.result({"completed": True}))
        self.usage.unknown(aux_task="title_generation")
        self.assertEqual(self.events[-1], {"type": "usage", "usage": None})
        self.usage.begin(self.agent)
        self.call(session="child")
        self.assertIsNone(self.usage.result({"completed": True}))

    def test_failed_turn_and_counter_corruption_never_report_complete_zero(self):
        for result in ({"completed": False}, {"completed": True, "interrupted": True}):
            self.usage.begin(self.agent)
            self.assertIsNone(self.usage.result(result))
        self.agent.session_input_tokens = True
        self.usage.begin(self.agent)
        self.assertIsNone(self.usage.result({"completed": True}))


if __name__ == "__main__":
    if sys.argv[1:] == ["--native-profile"]:
        native_profile_proof()
    elif sys.argv[1:] == ["--native-kernel"]:
        native_kernel_proof()
    elif len(sys.argv) == 3 and sys.argv[1] == "--native-remote-kernel":
        native_remote_kernel_proof(sys.argv[2])
    else:
        unittest.main()
