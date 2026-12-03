"""Public client contract tests."""

from __future__ import annotations

import asyncio
from contextlib import aclosing
from pathlib import Path

import pytest
from conftest import read_invocations

from zeroshot import (
    Client,
    ClientClosedError,
    DirectTarget,
    GraphSpec,
    HostedTarget,
    InvalidRequestError,
    LocalTarget,
    Preset,
    ProtocolError,
    RunFailedError,
    RunNotFoundError,
    RunRequest,
    RunResult,
    RuntimePlan,
    RunWaitTimeout,
    StackDelivery,
    StackRequest,
    StackRun,
    TargetError,
    UniformRuntime,
)


def runtime() -> UniformRuntime:
    return UniformRuntime(
        harness="codex",
        provider="openrouter",
        model="gpt-5.6-luna",
        effort="max",
    )


def test_uniform_runtime_preserves_memory_controls_without_aliasing() -> None:
    settings = {"postmortem": {"enabled": False}}
    selected = UniformRuntime(
        harness="pi",
        provider="bedrock",
        model="caller-model",
        active_memory={
            "repository": False,
            "graph": True,
            "nodeInjectionTokens": 512,
            "hookInjectionTokens": 256,
        },
        global_agents=settings,
        workspace_checkpoints=False,
    )
    encoded = selected.to_dict()
    assert encoded["activeMemory"] == {
        "repository": False,
        "graph": True,
        "nodeInjectionTokens": 512,
        "hookInjectionTokens": 256,
    }
    assert encoded["workspaceCheckpoints"] is False
    assert encoded["globalAgents"] == settings
    settings["postmortem"]["enabled"] = True
    assert encoded["globalAgents"] == {"postmortem": {"enabled": False}}
    assert "workspaceCheckpoints" not in runtime().to_dict()
    assert "activeMemory" not in runtime().to_dict()
    assert "globalAgents" not in runtime().to_dict()


def test_uniform_runtime_requires_an_explicit_harness() -> None:
    with pytest.raises(TypeError, match="harness"):
        UniformRuntime(provider="openrouter", model="gpt-5.6-luna")  # type: ignore[call-arg]


@pytest.mark.parametrize("size", [None, "custom-big-box", "GPU/2027", "tiny", "standard"])
def test_target_owned_size_is_forwarded_without_normalization(
    size: str | None, fake_native: Path
) -> None:
    selected = UniformRuntime(harness="codex", provider="openai", model="caller-model", size=size)

    async def exercise() -> None:
        async with Client(target=HostedTarget("platform"), runtime=selected) as client:
            await client.submit("use the requested size")

    asyncio.run(exercise())
    invocations = [item for item in read_invocations(fake_native) if item["args"][0] == "run"]
    assert len(invocations) == 2
    for invocation in invocations:
        encoded = invocation["--uniform-runtime-config"]
        if size is None:
            assert "size" not in encoded
        else:
            assert encoded["size"] == size


@pytest.mark.parametrize(
    ("target_kind", "workspace_override"),
    [("local", False), ("local", True), ("direct", False), ("direct", True), ("hosted", False)],
)
def test_submission_keeps_opening_folder_after_chdir(
    target_kind: str,
    workspace_override: bool,
    fake_native: Path,
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    launcher = tmp_path / "launcher"
    changed = tmp_path / "changed"
    override = tmp_path / "workspace"
    for directory in (launcher, changed, override):
        (directory / "project").mkdir(parents=True)
    workspace = override if workspace_override else None
    target = {
        "local": LocalTarget(workspace),
        "direct": DirectTarget("http://127.0.0.1:8080", workspace=workspace),
        "hosted": HostedTarget("platform"),
    }[target_kind]
    monkeypatch.chdir(launcher)

    async def exercise() -> None:
        async with Client(target=target, runtime=runtime()) as client:
            monkeypatch.chdir(changed)
            await client.submit("inspect it", cwd="project")

    asyncio.run(exercise())
    invocations = read_invocations(fake_native)
    assert all(item["cwd"] == str(workspace or launcher) for item in invocations)
    runs = [item["args"] for item in invocations if item["args"][0] == "run"]
    assert len(runs) == 2
    for arguments in runs:
        assert arguments[arguments.index("--cwd") + 1] == "project"


def test_one_client_can_select_distinct_folders_per_submission(
    fake_native: Path, tmp_path: Path
) -> None:
    launcher = tmp_path / "launcher"
    first = tmp_path / "first"
    second = tmp_path / "second"
    for directory in (launcher, first, second):
        directory.mkdir()

    async def exercise() -> None:
        async with Client(target=LocalTarget(launcher), runtime=runtime()) as client:
            await client.submit("first task", cwd=first, submission_key="first-folder")
            await client.submit("second task", cwd=second, submission_key="second-folder")

    asyncio.run(exercise())
    runs = [item for item in read_invocations(fake_native) if item["args"][0] == "run"]
    assert len(runs) == 4
    for item, selected in zip(runs, (first, first, second, second), strict=True):
        assert item["cwd"] == str(launcher)
        assert item["args"][item["args"].index("--cwd") + 1] == str(selected)
        assert Path(item["args"][item["args"].index("--input") + 1]).is_absolute()


def test_exact_request_forwards_folder_and_source_only_connection(fake_native: Path) -> None:
    request = RunRequest(
        title="Generic private source",
        graph=GraphSpec.from_dict({"profile": "openengine.graph.full/v1"}),
        initial_input=None,
        runtime=RuntimePlan.from_dict({"harness": "codex", "provider": "openai", "nodes": {}}),
        cwd="../selected-folder",
        repository="https://git.example/nested/team/project.git",
        source_connection="source-private",
        branch="main",
        revision="a" * 64,
    )

    async def exercise() -> None:
        async with Client() as client:
            await client.submit(request)

    asyncio.run(exercise())
    runs = [item["args"] for item in read_invocations(fake_native) if item["args"][0] == "run"]
    for arguments in runs:
        assert arguments[arguments.index("--cwd") + 1] == "../selected-folder"
        assert arguments[arguments.index("--source-connection") + 1] == "source-private"
        assert arguments[arguments.index("--repository") + 1] == request.repository


@pytest.mark.parametrize("method", ["run", "submit"])
@pytest.mark.parametrize("exact", [False, True], ids=["string", "request"])
@pytest.mark.parametrize(
    "options",
    [
        {},
        {"worktree": False},
        {"worktree": True},
        {"worktree": True, "worktree_base": "local"},
        {"worktree": True, "worktree_base": "remote"},
    ],
    ids=["omitted", "false", "default-base", "local", "remote"],
)
def test_worktree_options_reach_preflight_and_submission(
    fake_native: Path, method: str, exact: bool, options: dict[str, object]
) -> None:
    async def exercise() -> None:
        async with Client(runtime=runtime()) as client:
            submit = getattr(client, method)
            common = {
                "cwd": "../selected-folder",
                "source_connection": "source-private",
                "submission_key": "worktree-request",
                **options,
            }
            if exact:
                request = RunRequest(
                    title="Isolated change",
                    graph=GraphSpec.from_dict({"profile": "openengine.graph.full/v1"}),
                    initial_input={"task": "inspect it"},
                    runtime=RuntimePlan.from_dict({"harness": "codex", "nodes": {}}),
                    **common,
                )
                await submit(request)
            else:
                await submit("inspect it", **common)

    asyncio.run(exercise())
    runs = [item for item in read_invocations(fake_native) if item["args"][0] == "run"]
    assert len(runs) == 2
    assert "--validate-only" in runs[0]["args"]
    assert "--detach" not in runs[0]["args"]
    assert "--detach" in runs[1]["args"]
    for item in runs:
        args = item["args"]
        assert ("--worktree" in args) is options.get("worktree", False)
        if "worktree_base" in options:
            assert args[args.index("--worktree-base") + 1] == options["worktree_base"]
        else:
            assert "--worktree-base" not in args
        assert args[args.index("--cwd") + 1] == "../selected-folder"
        assert args[args.index("--source-connection") + 1] == "source-private"
        assert args[args.index("--submission-key") + 1] == "worktree-request"
        assert item["--input"] == {"task": "inspect it"}


@pytest.mark.parametrize("method", ["run", "submit"])
@pytest.mark.parametrize("exact", [False, True], ids=["string", "request"])
@pytest.mark.parametrize(
    ("target", "options", "message"),
    [
        (LocalTarget(), {"worktree_base": "remote"}, "requires --worktree"),
        (LocalTarget(), {"worktree": True, "worktree_base": "other"}, "invalid --worktree-base"),
        (DirectTarget("http://127.0.0.1:8080"), {"worktree": True}, "conflicts with --target"),
        (HostedTarget("platform"), {"worktree": True}, "conflicts with --target"),
    ],
    ids=["missing-worktree", "invalid-base", "direct", "hosted"],
)
def test_worktree_rejection_stops_at_native_preflight(
    fake_native: Path,
    method: str,
    exact: bool,
    target: object,
    options: dict[str, object],
    message: str,
) -> None:
    async def exercise() -> None:
        async with Client(target=target, runtime=runtime()) as client:
            submit = getattr(client, method)
            with pytest.raises(InvalidRequestError, match=message):
                if exact:
                    await submit(
                        RunRequest(
                            title="Invalid isolation",
                            graph=GraphSpec.from_dict({"profile": "openengine.graph.full/v1"}),
                            initial_input=None,
                            runtime=RuntimePlan.from_dict({"harness": "codex", "nodes": {}}),
                            **options,
                        )
                    )
                else:
                    await submit("inspect it", **options)

    asyncio.run(exercise())
    invocations = read_invocations(fake_native)
    assert len(invocations) == 1
    assert invocations[0]["args"][0] == "run"
    assert "--validate-only" in invocations[0]["args"]


@pytest.mark.parametrize("method", ["run", "submit"])
@pytest.mark.parametrize(
    "options", [{"worktree": False}, {"worktree": True}, {"worktree_base": "local"}]
)
def test_exact_request_rejects_worktree_overrides(
    fake_native: Path, method: str, options: dict[str, object]
) -> None:
    request = RunRequest(
        title="Exact request",
        graph=GraphSpec.from_dict({"profile": "openengine.graph.full/v1"}),
        initial_input=None,
        runtime=RuntimePlan.from_dict({"harness": "codex", "nodes": {}}),
    )

    async def exercise() -> None:
        async with Client() as client:
            with pytest.raises(TypeError, match="RunRequest cannot be combined"):
                await getattr(client, method)(request, **options)

    asyncio.run(exercise())
    assert read_invocations(fake_native) == []


@pytest.mark.parametrize("forward", [False, True])
def test_named_submissions_forward_gh_token_only_on_opt_in(
    fake_native: Path, forward: bool
) -> None:
    request = StackRequest(
        title="Release",
        repository="owner/repo",
        branch="main",
        profile="org:software-change",
        delivery="merge",
        expires_at="2026-09-11T00:00:00Z",
        runs={"build": StackRun(input={"task": "build"})},
    )

    async def exercise() -> None:
        async with Client(
            target=HostedTarget("platform"), runtime=runtime(), forward_github_token=forward
        ) as client:
            await client.submit("ship it", repository="owner/repo", branch="main")
            await client.submit_stack(request)

    asyncio.run(exercise())
    submissions = [
        item["args"]
        for item in read_invocations(fake_native)
        if item["args"][0] == "run" or item["args"][:2] == ["stack", "submit"]
    ]
    assert len(submissions) == 3
    for arguments in submissions:
        assert ("--forward-gh-token" in arguments) is forward


def test_forwarding_gh_token_requires_a_named_target() -> None:
    with pytest.raises(InvalidRequestError) as raised:
        Client(forward_github_token=True)
    assert raised.value.code == "target.named_required"


def direct_client(fake_native: Path) -> Client:
    return Client(
        target=DirectTarget("http://127.0.0.1:8080"),
        runtime=runtime(),
        environment={
            "OPENROUTER_API_KEY": "test-only",
            "FAKE_ZEROSHOT_LOG": str(fake_native),
            "FAKE_LIST_ONE": "1",
        },
    )


def test_run_waits_for_terminal_result(fake_native: Path, tmp_path: Path) -> None:
    async def exercise() -> None:
        async with Client(target=LocalTarget(tmp_path), runtime=runtime()) as client:
            result = await client.run("change it", wait_timeout=2)
            assert result.succeeded
            assert result.output == {"ok": True}
            result.raise_for_failure()

    asyncio.run(exercise())
    invocations = read_invocations(fake_native)
    runs = [item for item in invocations if item["args"][0] == "run"]
    assert len(runs) == 2
    assert all(item["--input"] == {"task": "change it"} for item in runs)
    assert all(
        item["--uniform-runtime-config"]
        == {
            "harness": "codex",
            "provider": "openrouter",
            "model": "gpt-5.6-luna",
            "effort": "max",
            "sessionScope": "execution",
        }
        for item in runs
    )
    keys = [item["args"][item["args"].index("--submission-key") + 1] for item in runs]
    assert keys[0] == keys[1]
    assert "--validate-only" in runs[0]["args"]
    assert "--detach" in runs[1]["args"]
    watch = next(item["args"] for item in invocations if item["args"][0] == "watch")
    assert watch[watch.index("--after") + 1] == "v2:0"


def test_unknown_options_fail_before_submission(fake_native: Path, tmp_path: Path) -> None:
    async def exercise() -> None:
        async with Client(target=LocalTarget(tmp_path), runtime=runtime()) as client:
            with pytest.raises(TypeError, match="wait_timout"):
                await client.run("change it", wait_timout=0.01)  # type: ignore[call-arg]
            with pytest.raises(TypeError, match="titel"):
                await client.submit("change it", titel="typo")  # type: ignore[call-arg]

    asyncio.run(exercise())
    assert read_invocations(fake_native) == []


@pytest.mark.parametrize("target_name", [None, "platform", "vm"])
def test_discard_workspace_routes_results_and_errors(
    fake_native: Path, tmp_path: Path, target_name: str | None
) -> None:
    target = LocalTarget(tmp_path) if target_name is None else HostedTarget(target_name)

    async def exercise() -> None:
        async with Client(target=target) as client:
            assert await client.get_run("retained").discard_workspace() is True
            assert await client.get_run("empty").discard_workspace() is False
            with pytest.raises(InvalidRequestError, match="force-stop"):
                await client.get_run("running").discard_workspace()
            with pytest.raises(RunNotFoundError):
                await client.get_run("missing").discard_workspace()

    asyncio.run(exercise())
    calls = [
        i["args"] for i in read_invocations(fake_native) if i["args"][0] == "discard-workspace"
    ]
    route = [] if target_name is None else ["--target", target_name]
    assert calls == [
        ["discard-workspace", run_id, *route]
        for run_id in ("retained", "empty", "running", "missing")
    ]


@pytest.mark.parametrize(
    "result",
    [
        '{"runId": "retained"}',
        '{"runId": "retained", "discarded": 1}',
        '{"runId": "retained", "discarded": "false"}',
        '{"runId": "other", "discarded": true}',
    ],
)
def test_discard_workspace_rejects_malformed_native_result(
    fake_native: Path, tmp_path: Path, monkeypatch: pytest.MonkeyPatch, result: str
) -> None:
    monkeypatch.setenv("FAKE_DISCARD_RESULT", result)

    async def exercise() -> None:
        async with Client(target=LocalTarget(tmp_path)) as client:
            with pytest.raises(ProtocolError, match="discarded"):
                await client.get_run("retained").discard_workspace()

    asyncio.run(exercise())


def test_direct_target_uses_the_same_client_and_durable_run_surface(fake_native: Path) -> None:
    async def exercise() -> None:
        async with direct_client(fake_native) as client:
            run = await client.submit(
                "inspect it",
                repository="owner/repo",
                branch="main",
                revision="0123456789abcdef0123456789abcdef01234567",
            )
            status = await run.status()
            assert status.phase == "admitted"
            summaries = await client.list_runs()
            assert len(summaries) == 1
            assert summaries[0].phase == "admitted"
            logs = [event async for event in run.logs(after="v2:2", execution="worker-1")]
            assert [(event.execution, event.message) for event in logs] == [("worker-1", "done")]
            assert logs[0].timestamp == 1_725_000_000_123
            result = await run.force_stop()
            assert not result.succeeded
            assert result.failure == "force_stopped"

    asyncio.run(exercise())
    arguments = [item["args"] for item in read_invocations(fake_native)]
    assert arguments[0][0] == "run"
    assert "--validate-only" in arguments[0]
    assert arguments[1][:2] == ["target", "add"]
    assert all(args[:2] != ["target", "setup"] for args in arguments)
    run = next(args for args in arguments if args[0] == "run" and "--detach" in args)
    assert run[run.index("--target") : run.index("--target") + 2] == ["--target", "python-sdk"]
    assert run[run.index("--repository") : run.index("--repository") + 2] == [
        "--repository",
        "owner/repo",
    ]
    assert run[run.index("--branch") : run.index("--branch") + 2] == ["--branch", "main"]
    assert run[run.index("--revision") : run.index("--revision") + 2] == [
        "--revision",
        "0123456789abcdef0123456789abcdef01234567",
    ]
    logs = next(args for args in arguments if args[0] == "logs")
    assert logs[logs.index("--after") + 1] == "v2:2"
    assert logs[logs.index("--execution") + 1] == "worker-1"


def test_uniform_runtime_encodes_exact_connection_requirements() -> None:
    selected = UniformRuntime(
        harness="codex",
        provider="openai",
        model="gpt-5.6-luna",
        connections={"subscription": ("SESSION_MARKER",)},
    )

    assert selected.to_dict() == {
        "harness": "codex",
        "provider": "openai",
        "model": "gpt-5.6-luna",
        "sessionScope": "execution",
        "connections": {"subscription": ["SESSION_MARKER"]},
    }


def test_uniform_runtime_encodes_model_limits_only_when_set() -> None:
    selected = UniformRuntime(
        harness="pi",
        provider="gateway",
        model="caller-model",
        context_window=1_000_000,
        max_tokens=32_000,
    )

    encoded = selected.to_dict()
    assert encoded["contextWindow"] == 1_000_000
    assert encoded["maxTokens"] == 32_000
    defaults = runtime().to_dict()
    assert "contextWindow" not in defaults
    assert "maxTokens" not in defaults


def test_custom_graph_and_runtime_are_forwarded_unchanged(fake_native: Path) -> None:
    graph = {"profile": "openengine.graph.full/v1", "root": {"kind": "succeed"}}
    runtime_plan = {
        "harness": "claude",
        "provider": "anthropic",
        "size": "tiny",
        "nodes": {
            "writer": {"kind": "agent", "model": "opaque"},
            "reviewer": {
                "kind": "agent",
                "model": "opaque",
                "harnessConfig": {"args": ["--tools", "Read,Grep,Glob"]},
            },
        },
    }
    request = RunRequest(
        title="Exact request",
        graph=GraphSpec.from_dict(graph),
        initial_input={"ticket": "OE-123"},
        runtime=RuntimePlan.from_dict(runtime_plan),
        repository="owner/repository",
        branch="release",
        revision="0123456789abcdef0123456789abcdef01234567",
        submission_key="oe-123",
    )

    async def exercise() -> None:
        async with Client() as client:
            await client.submit(request)

    asyncio.run(exercise())
    runs = [
        item for item in read_invocations(fake_native) if item["args"] and item["args"][0] == "run"
    ]
    assert len(runs) == 2
    for item in runs:
        assert item["--input"] == {"ticket": "OE-123"}
        assert item["--graph"] == graph
        assert item["--runtime-config"] == runtime_plan
        assert "--uniform-runtime-config" not in item["args"]
        arguments = item["args"]
        assert arguments[arguments.index("--repository") + 1] == "owner/repository"
        assert arguments[arguments.index("--branch") + 1] == "release"
        assert (
            arguments[arguments.index("--revision") + 1]
            == "0123456789abcdef0123456789abcdef01234567"
        )


def test_presets_are_read_from_executable(fake_native: Path) -> None:
    async def exercise() -> None:
        async with Client() as client:
            assert await client.list_presets() == ("single-worker", "software-change")
            graph = await client.get_preset("software-change", delivery="pull_request")
            assert graph.document["name"] == "software-change"
            assert graph.document["delivery"] == "pull_request"

    asyncio.run(exercise())
    arguments = [item["args"] for item in read_invocations(fake_native)]
    assert ["template", "list"] in arguments
    assert [
        "template",
        "show",
        "software-change",
        "--delivery",
        "pull_request",
    ] in arguments


@pytest.mark.parametrize("delivery", [None, "none", "push", "pull_request", "merge"])
def test_preset_defaults_are_native_and_explicit_delivery_is_preserved(
    fake_native: Path, delivery: str | None
) -> None:
    async def exercise() -> None:
        async with Client(
            preset=Preset("software-change", delivery=delivery), runtime=runtime()
        ) as client:
            await client.get_preset("software-change", delivery=delivery)
            await client.submit("inspect it")

    asyncio.run(exercise())
    arguments = [item["args"] for item in read_invocations(fake_native)]
    selected = [
        item for item in arguments if item[:2] == ["template", "show"] or item[:1] == ["run"]
    ]
    assert len(selected) == 3
    for item in selected:
        if delivery is None:
            assert "--delivery" not in item
        else:
            assert item[item.index("--delivery") + 1] == delivery


def test_preset_can_disable_pull_request_feedback(fake_native: Path) -> None:
    async def exercise() -> None:
        async with Client(
            preset=Preset(
                "software-change",
                pull_request_feedback="ignore",
            ),
            runtime=runtime(),
            environment={"FAKE_ZEROSHOT_LOG": str(fake_native)},
        ) as client:
            await client.submit("repair checkout")

    asyncio.run(exercise())
    arguments = next(
        item["args"] for item in read_invocations(fake_native) if item["args"][:1] == ["run"]
    )
    assert "--no-pr-feedback" in arguments


def test_native_validation_error_is_structured_and_redacted(fake_native: Path) -> None:
    secret = "must-not-escape"

    async def exercise() -> None:
        async with Client(
            runtime=runtime(),
            environment={
                "OPENROUTER_API_KEY": secret,
                "FAKE_ZEROSHOT_LOG": str(fake_native),
            },
        ) as client:
            with pytest.raises(InvalidRequestError) as caught:
                await client.submit("invalid")
            assert caught.value.code == "runtime.missing_binding"
            assert caught.value.node == "worker"
            assert secret not in str(caught.value)
            assert "<redacted>" in str(caught.value)

    asyncio.run(exercise())


def test_invalid_direct_run_never_contacts_target(fake_native: Path) -> None:
    async def exercise() -> None:
        async with direct_client(fake_native) as client:
            with pytest.raises(InvalidRequestError):
                await client.submit("invalid")

    asyncio.run(exercise())
    arguments = [item["args"] for item in read_invocations(fake_native)]
    assert len(arguments) == 1
    assert arguments[0][0] == "run"
    assert "--validate-only" in arguments[0]


def test_wait_timeout_carries_run_and_does_not_force_stop(fake_native: Path) -> None:
    async def exercise() -> None:
        async with Client(
            runtime=runtime(),
            environment={
                "FAKE_WATCH_DELAY": "1",
                "FAKE_ZEROSHOT_LOG": str(fake_native),
                "OPENROUTER_API_KEY": "test-only",
            },
        ) as client:
            run = await client.submit("slow")
            with pytest.raises(RunWaitTimeout) as caught:
                await run.wait(wait_timeout=0.01)
            assert caught.value.run is run

    asyncio.run(exercise())
    assert not any(item["args"][0] == "force-stop" for item in read_invocations(fake_native))


def test_missing_runtime_fails_before_native_preflight(fake_native: Path) -> None:
    async def exercise() -> None:
        async with Client() as client:
            with pytest.raises(InvalidRequestError) as caught:
                await client.submit("missing runtime")
            assert caught.value.code == "runtime.required"

    asyncio.run(exercise())
    assert read_invocations(fake_native) == []


def test_closed_client_rejects_run_handle(fake_native: Path) -> None:
    async def exercise() -> None:
        client = Client()
        run = client.get_run("01900000-0000-7000-8000-000000000001")
        await client.aclose()
        with pytest.raises(ClientClosedError):
            await run.status()

    asyncio.run(exercise())


def test_failed_result_has_opt_in_exception_projection() -> None:
    result = RunResult(run_id="run-1", part_id="run-1", succeeded=False, failure="worker_failed")
    with pytest.raises(RunFailedError) as caught:
        result.raise_for_failure()
    assert caught.value.result is result


@pytest.mark.parametrize("delivery", ["merge", "stacked_pull_requests"])
@pytest.mark.parametrize("submission_key", ["release-1", ""])
def test_hosted_stack_submission_uses_one_strict_manifest(
    fake_native: Path,
    submission_key: str,
    delivery: StackDelivery,
) -> None:
    request = StackRequest(
        title="Release",
        repository="owner/repo",
        branch="main",
        profile="org:software-change",
        delivery=delivery,
        expires_at="2026-09-11T00:00:00Z",
        runs={
            "build": StackRun(input={"task": "build"}),
            "integrate": StackRun(input={"task": "integrate"}, needs=("build",)),
        },
        submission_key=submission_key,
    )

    async def exercise() -> None:
        async with Client(target=HostedTarget("platform")) as client:
            stack = await client.submit_stack(request)
            assert stack.id == "01900000-0000-7000-8000-000000000010"

    asyncio.run(exercise())
    invocations = read_invocations(fake_native)
    assert [item["args"][:2] for item in invocations] == [
        ["stack", "validate"],
        ["stack", "submit"],
    ]
    expected = {
        "schema": "zeroshot.stack/v1",
        "title": "Release",
        "source": {"repository": "owner/repo", "branch": "main"},
        "profile": "org:software-change",
        "delivery": delivery,
        "expiresAt": "2026-09-11T00:00:00Z",
        "runs": {
            "build": {"input": {"task": "build"}},
            "integrate": {"input": {"task": "integrate"}, "needs": ["build"]},
        },
    }
    assert all(item["stack"] == expected for item in invocations)
    submitted = invocations[1]["args"]
    assert submitted[submitted.index("--target") + 1] == "platform"
    assert submitted[submitted.index("--submission-key") + 1] == submission_key
    assert "--detach" in submitted


def test_hosted_stack_handle_observes_waits_and_force_stops(fake_native: Path) -> None:
    async def exercise() -> None:
        async with Client(target=HostedTarget("platform")) as client:
            stack = client.get_stack("01900000-0000-7000-8000-000000000010")
            status = await stack.status()
            assert status.stack_id == stack.id
            assert status.state == "queued"
            assert status.runs[0].waiting_reason == "queue_capacity"
            assert status.runs[0].source_branch is None
            snapshots = [item async for item in stack.watch()]
            assert [item.state for item in snapshots] == ["running", "succeeded"]
            assert snapshots[0].runs[0].source_branch == "main"
            terminal = await stack.wait(wait_timeout=2)
            assert terminal.succeeded
            stopped = await stack.force_stop()
            assert stopped.state == "cancelled"

    asyncio.run(exercise())
    arguments = [item["args"] for item in read_invocations(fake_native)]
    assert all(args[args.index("--target") + 1] == "platform" for args in arguments)
    assert any(args[:2] == ["stack", "status"] for args in arguments)
    assert any(args[:2] == ["stack", "watch"] for args in arguments)
    assert any(args[:2] == ["stack", "force-stop"] for args in arguments)


@pytest.mark.parametrize("state", ["failed", "cancelled", "expired"])
def test_hosted_stack_watch_accepts_terminal_status_before_cli_failure(
    fake_native: Path,
    monkeypatch: pytest.MonkeyPatch,
    state: str,
) -> None:
    monkeypatch.setenv("FAKE_STACK_WATCH_TERMINAL", state)

    async def exercise() -> None:
        async with Client(target=HostedTarget("platform")) as client:
            stack = client.get_stack("01900000-0000-7000-8000-000000000010")
            statuses = [status.state async for status in stack.watch()]
            assert statuses == ["running", state]

    asyncio.run(exercise())


def test_hosted_stack_watch_propagates_preterminal_cli_failure(
    fake_native: Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.setenv("FAKE_STACK_WATCH_FAIL_BEFORE_TERMINAL", "1")

    async def exercise() -> None:
        observed = []
        async with Client(target=HostedTarget("platform")) as client:
            stack = client.get_stack("01900000-0000-7000-8000-000000000010")
            with pytest.raises(TargetError, match="failed before terminal") as caught:
                async for status in stack.watch():
                    observed.append(status.state)
        assert caught.value.exit_code == 1
        assert observed == ["running"]

    asyncio.run(exercise())


def test_hosted_stack_watch_propagates_unexpected_failure_after_success(
    fake_native: Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.setenv("FAKE_STACK_WATCH_EXIT_NONZERO", "1")

    async def exercise() -> None:
        observed = []
        async with Client(target=HostedTarget("platform")) as client:
            stack = client.get_stack("01900000-0000-7000-8000-000000000010")
            with pytest.raises(TargetError, match="stack finished unsuccessfully"):
                async for status in stack.watch():
                    observed.append(status.state)
        assert observed == ["running", "succeeded"]

    asyncio.run(exercise())


@pytest.mark.parametrize(
    ("failure", "phases"),
    [("terminal", ["running", "finished"]), ("early", ["running"])],
)
@pytest.mark.parametrize("secret", [None, "1"])
def test_run_watch_ends_normally_when_the_cli_reports_a_failed_run(
    fake_native: Path,
    monkeypatch: pytest.MonkeyPatch,
    failure: str,
    phases: list[str],
    secret: str | None,
) -> None:
    monkeypatch.setenv("FAKE_WATCH_FAILURE", failure)
    environment = (
        {
            "CI": secret,
            "FAKE_WATCH_FAILURE": failure,
            "FAKE_ZEROSHOT_LOG": str(fake_native),
        }
        if secret is not None
        else None
    )

    async def exercise() -> None:
        async with Client(environment=environment) as client:
            run = client.get_run("01900000-0000-7000-8000-000000000001")
            statuses = [status async for status in run.watch()]
            assert [status.phase for status in statuses] == phases
            if failure == "terminal":
                assert statuses[-1].result is not None
                assert statuses[-1].result.failure == "worker_failed"

    asyncio.run(exercise())
    # The explicit failure code needs no status read, even without a terminal snapshot.
    arguments = [item["args"] for item in read_invocations(fake_native)]
    assert all(args[0] != "status" for args in arguments)


@pytest.mark.parametrize("failure", ["outage", "outage_failed_run", "outage_after_terminal"])
def test_run_watch_propagates_transport_failure_regardless_of_run_status(
    fake_native: Path,
    monkeypatch: pytest.MonkeyPatch,
    failure: str,
) -> None:
    monkeypatch.setenv("FAKE_WATCH_FAILURE", failure)

    async def exercise() -> None:
        observed = []
        async with Client() as client:
            run = client.get_run("01900000-0000-7000-8000-000000000001")
            with pytest.raises(TargetError, match="cannot reach target") as caught:
                async for status in run.watch():
                    observed.append(status.phase)
        assert caught.value.exit_code == 1
        assert observed == (
            ["running", "finished"] if failure == "outage_after_terminal" else ["running"]
        )

    asyncio.run(exercise())
    assert all(item["args"][0] != "status" for item in read_invocations(fake_native))


def test_run_watch_rejects_a_failure_for_another_run(
    fake_native: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("FAKE_WATCH_FAILURE", "wrong_run")

    async def exercise() -> None:
        async with Client() as client:
            with pytest.raises(ProtocolError, match="different run"):
                async for _ in client.get_run("requested-run").watch():
                    pass

    asyncio.run(exercise())


@pytest.mark.parametrize("target", ["direct", "hosted"])
def test_run_wait_without_timeout_propagates_observation_outage(
    fake_native: Path, monkeypatch: pytest.MonkeyPatch, target: str
) -> None:
    monkeypatch.setenv("FAKE_WATCH_FAILURE", "outage")

    async def exercise() -> None:
        selected = (
            DirectTarget("http://127.0.0.1:8080") if target == "direct" else HostedTarget("hosted")
        )
        async with Client(target=selected) as client:
            run = client.get_run("01900000-0000-7000-8000-000000000001")
            # This outer guard catches any fallback that would hang after watch exits.
            async with asyncio.timeout(5):
                with pytest.raises(TargetError, match="cannot reach target") as caught:
                    await run.wait()
            assert caught.value.exit_code == 1

    asyncio.run(exercise())
    arguments = [item["args"] for item in read_invocations(fake_native)]
    observations = [args for args in arguments if args[0] in {"status", "watch"}]
    assert [args[0] for args in observations] == ["status", "watch"]
    route = "python-sdk" if target == "direct" else "hosted"
    assert all(args[args.index("--target") + 1] == route for args in observations)


def test_run_watch_rejects_different_ids_that_redact_to_the_same_value(fake_native: Path) -> None:
    async def exercise() -> None:
        async with Client(
            environment={
                "REQUESTED_ID": "requested-run",
                "REPORTED_ID": "another-run",
                "FAKE_WATCH_FAILURE": "wrong_run",
                "FAKE_ZEROSHOT_LOG": str(fake_native),
            }
        ) as client:
            with pytest.raises(ProtocolError, match="different run"):
                async for _ in client.get_run("requested-run").watch():
                    pass

    asyncio.run(exercise())


def test_run_watch_propagates_a_permanent_refusal_without_reading_status(
    fake_native: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("FAKE_WATCH_FAILURE", "invalid_request")

    async def exercise() -> None:
        async with Client() as client:
            with pytest.raises(InvalidRequestError) as caught:
                async for _ in client.get_run("requested-run").watch():
                    pass
            assert caught.value.code == "request.invalid"

    asyncio.run(exercise())
    assert all(item["args"][0] != "status" for item in read_invocations(fake_native))


def test_stack_requires_a_hosted_target(fake_native: Path) -> None:
    request = StackRequest(
        title="Release",
        repository="owner/repo",
        branch="main",
        profile="org:software-change",
        delivery="merge",
        expires_at="2026-09-11T00:00:00Z",
        runs={"build": StackRun(input={"task": "build"})},
    )

    async def exercise() -> None:
        async with Client() as client:
            with pytest.raises(InvalidRequestError, match="stacks require a named hosted target"):
                await client.submit_stack(request)
            with pytest.raises(InvalidRequestError) as caught:
                client.get_stack("01900000-0000-7000-8000-000000000010")
            assert caught.value.code == "target.hosted_required"

    asyncio.run(exercise())
    assert read_invocations(fake_native) == []


def test_uniform_runtime_passes_native_configuration_without_shared_mutable_values() -> None:
    config = {"args": ["--tools", "Read,Grep,Glob"]}
    selected = UniformRuntime(
        harness="claude", provider="anthropic", model="opaque", harness_config=config
    )
    encoded = selected.to_dict()
    assert encoded["harnessConfig"] == config
    config["args"] = ["changed"]
    assert encoded["harnessConfig"] == {"args": ["--tools", "Read,Grep,Glob"]}
    assert "harnessConfig" not in runtime().to_dict()


@pytest.mark.parametrize("forward", [False, True])
@pytest.mark.parametrize("target_kind", ["hosted", "direct"])
def test_suspension_continuation_and_vector_target_arguments(
    fake_native: Path, forward: bool, target_kind: str
) -> None:
    async def scenario() -> None:
        target = (
            HostedTarget("prod")
            if target_kind == "hosted"
            else DirectTarget("https://target.example")
        )
        route = ["--target", "prod" if target_kind == "hosted" else "python-sdk"]
        async with Client(target=target, forward_github_token=forward) as client:
            run = client.get_run("original")
            assert (await run.suspend()).suspend_requested
            resumed = await run.resume()
            assert resumed.id == run.id
            assert resumed.current_part_id == "successor"
            page = await run.vectors(after="cursor", limit=2)
            assert page.next_after == "vector-1"
            assert (await run.vector(page.vectors[0].id)).run_id == "original"
        args = [entry["args"] for entry in read_invocations(fake_native)]
        assert ["suspend", "original", *route] in args
        assert [
            "resume",
            "original",
            "--part" if target_kind == "direct" else "--api-observed-part",
            "original",
            *route,
            *(["--forward-gh-token"] if forward else []),
            *(["--api-require-operation-key"] if target_kind == "hosted" else []),
            "--api-default",
        ] in args
        assert [
            "vectors",
            "original",
            "--limit",
            "2",
            "--after",
            "cursor",
            *route,
        ] in args
        assert ["vectors", "show", "original", "vector-1", *route] in args

    asyncio.run(scenario())


def test_wait_raises_suspended_with_handle_and_status(
    fake_native: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    async def scenario() -> None:
        from zeroshot import RunSuspendedError

        monkeypatch.setenv("FAKE_SUSPEND", "1")
        async with Client(target=LocalTarget()) as client:
            run = client.get_run("original")
            with pytest.raises(RunSuspendedError) as error:
                await run.wait()
            assert error.value.run is run
            assert error.value.status.reason == "wait"
            assert error.value.status.due_at == 1762992000000
            with pytest.raises(RunSuspendedError) as submitted:
                await client.run("change it", preset=Preset("single-worker"), runtime=runtime())
            assert submitted.value.run.id == "01900000-0000-7000-8000-000000000001"
            assert submitted.value.status.reason == "wait"

    asyncio.run(scenario())


def test_request_inbox_and_answer_keep_client_target_arguments(fake_native: Path) -> None:
    async def exercise() -> None:
        async with Client(target=HostedTarget("prod")) as client:
            page = await client.inbox(after="before", limit=2)
            assert page.next_after == "original"
            assert page.requests[0].state == "pending"
            assert page.requests[0].request_id is None
            run = client.get_run("original")
            pending = await run.request()
            assert pending.request.text == "Approve?"
            successor = await run.answer({"signals": {"decision": "approved"}, "output": {}})
            assert successor.id == run.id
            assert successor.current_part_id == "successor"

    asyncio.run(exercise())
    calls = read_invocations(fake_native)
    assert calls[0]["args"] == [
        "inbox",
        "list",
        "--limit",
        "2",
        "--after",
        "before",
        "--target",
        "prod",
    ]
    assert calls[1]["args"] == ["inbox", "show", "original", "--target", "prod"]
    assert calls[2]["--input"] == {"signals": {"decision": "approved"}, "output": {}}
    assert calls[2]["args"][:2] == ["answer", "original"]
    assert "prod" in calls[2]["args"]


def test_request_is_preserved_by_status_and_run_inventory(
    fake_native: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("FAKE_REQUEST_STATUS", "1")
    monkeypatch.setenv("FAKE_LIST_ONE", "1")

    async def exercise() -> None:
        async with Client() as client:
            status = await client.get_run("original").status()
            listed = (await client.list_runs())[0]
            assert status.reason == listed.reason == "request"
            assert status.request == listed.request
            assert status.request is not None
            assert status.request.text == "Approve?"
            assert status.request.expires_at == 2000
            assert status.request.signals == {"decision": ["approved", "rejected"]}

    asyncio.run(exercise())


@pytest.mark.parametrize("text_bytes", [70_000, 1024 * 1024 - 4096])
def test_watch_and_wait_preserve_large_request_suspensions(
    fake_native: Path, monkeypatch: pytest.MonkeyPatch, text_bytes: int
) -> None:
    from zeroshot import RunSuspendedError

    monkeypatch.setenv("FAKE_REQUEST_STREAM_BYTES", str(text_bytes))

    async def exercise() -> None:
        async with Client(target=HostedTarget("prod")) as client:
            run = client.get_run("original")
            assert (await run.status()).phase == "admitted"
            events = [event async for event in run.watch()]
            assert [event.phase for event in events] == ["running", "suspended"]
            suspended = events[-1]
            assert suspended.reason == "request"
            assert suspended.request is not None
            assert suspended.request.text == "?" * text_bytes
            with pytest.raises(RunSuspendedError) as error:
                await run.wait()
            assert error.value.run is run
            assert error.value.status == suspended

    asyncio.run(exercise())
    calls = read_invocations(fake_native)
    assert [call["args"][0] for call in calls] == ["status", "watch", "status", "watch", "status"]
    assert all("prod" in call["args"] for call in calls)


@pytest.mark.parametrize(
    "message",
    ["$.output.feedback required", "already has successor next", "request expired; successor next"],
)
def test_answer_refusals_raise_existing_cli_error(fake_native: Path, message: str) -> None:
    async def exercise() -> None:
        async with Client(
            environment={
                "FAKE_ZEROSHOT_LOG": str(fake_native),
                "FAKE_ANSWER_FAIL": str(
                    [
                        "$.output.feedback required",
                        "already has successor next",
                        "request expired; successor next",
                    ].index(message)
                ),
            }
        ) as client:
            with pytest.raises(InvalidRequestError, match=__import__("re").escape(message)):
                await client.get_run("original").answer({"signals": {}, "output": {}})

    asyncio.run(exercise())
    commands = [call["args"] for call in read_invocations(fake_native)]
    assert all(command[0] != "status" for command in commands)
    assert any(command[0] == "answer" and "--part" not in command for command in commands)


@pytest.mark.parametrize("target_kind", ["local", "direct", "hosted"])
def test_steer_preserves_text_and_uses_run_route(
    fake_native: Path, tmp_path: Path, target_kind: str
) -> None:
    text = "é" * 131068 + "\tline\n\r\n"

    async def exercise() -> None:
        target = (
            LocalTarget(tmp_path)
            if target_kind == "local"
            else DirectTarget("https://target.example")
            if target_kind == "direct"
            else HostedTarget("prod")
        )
        async with Client(target=target) as client:
            steer = await client.get_run("original").steer(text)
            assert steer.id == "steer-1"
            assert steer.text_bytes == 262144
            assert len(steer.excerpt.encode()) == 1024
            assert steer.executions == ()
            assert steer.mode == "standing"
            assert steer.network is None

    asyncio.run(exercise())
    call = next(item for item in read_invocations(fake_native) if item["args"][0] == "steer")
    assert call["text"] == text
    assert call["args"][call["args"].index("--mode") + 1] == "standing"
    assert ("--target" in call["args"]) == (target_kind != "local")
    assert not Path(call["args"][call["args"].index("--text-file") + 1]).exists()


def test_steer_uses_existing_refusal_type(
    fake_native: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("FAKE_STEER_FAIL", "1")

    async def exercise() -> None:
        async with Client(target=HostedTarget("prod")) as client:
            with pytest.raises(InvalidRequestError, match="successor next"):
                await client.get_run("original").steer("direction")

    asyncio.run(exercise())


def test_steer_vectors_preserve_kinds_receipts_and_maximum_full_text(
    fake_native: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("FAKE_STEER_VECTORS", "1")

    async def exercise() -> None:
        async with Client(target=HostedTarget("prod")) as client:
            run = client.get_run("original")
            page = await run.vectors()
            assert [entry.kind for entry in page.vectors] == ["steer", "steer_receipt"]
            assert page.vectors[1].content["execution"] == "execution-1"
            direction = await run.vector(page.vectors[0].id)
            assert direction.content["text"] == "é" * 131072

    asyncio.run(exercise())


@pytest.mark.parametrize("mode", ["once", "standing"])
def test_steer_dispatches_explicit_mode(fake_native: Path, mode: str) -> None:
    async def exercise() -> None:
        async with Client() as client:
            steer = await client.get_run("original").steer("direction", mode=mode)
            assert steer.mode == mode

    asyncio.run(exercise())
    call = next(item for item in read_invocations(fake_native) if item["args"][0] == "steer")
    assert call["args"][call["args"].index("--mode") + 1] == mode


@pytest.mark.parametrize("mode", ["", "ONCE", "other", None, ["once"]])
def test_steer_rejects_invalid_mode_before_dispatch(fake_native: Path, mode: object) -> None:
    async def exercise() -> None:
        async with Client() as client:
            before = read_invocations(fake_native)
            with pytest.raises(ValueError, match="mode must be once or standing"):
                await client.get_run("original").steer("direction", mode=mode)
            assert read_invocations(fake_native) == before

    asyncio.run(exercise())


@pytest.mark.parametrize("target_kind", ["local", "contained", "direct", "hosted"])
@pytest.mark.parametrize("uniform", [False, True])
def test_resume_replaces_runtime_files(fake_native: Path, target_kind: str, uniform: bool) -> None:
    async def scenario() -> None:
        target = {
            "local": LocalTarget(),
            "contained": LocalTarget(controller="contained"),
            "direct": DirectTarget("https://target.example"),
            "hosted": HostedTarget("prod"),
        }[target_kind]
        selected = (
            runtime()
            if uniform
            else RuntimePlan({"harness": "codex", "provider": "openai", "nodes": {}})
        )
        async with Client(target=target) as client:
            resumed = await client.get_run("original").resume(runtime=selected)
            assert resumed.id == "original" and resumed.current_part_id == "successor"
        calls = read_invocations(fake_native)
        assert all(entry["args"][0] != "status" for entry in calls)
        record = next(entry for entry in calls if entry["args"][0] == "resume")
        assert "--part" not in record["args"]
        option = "--uniform-runtime-config" if uniform else "--runtime-config"
        assert record[option] == selected.to_dict()
        if target_kind == "contained":
            assert record["args"][record["args"].index("--controller") + 1] == "contained"
        assert not Path(record["args"][record["args"].index(option) + 1]).exists()

    asyncio.run(scenario())


@pytest.mark.parametrize("controller", ["detached", "contained"])
def test_local_controller_policy_reaches_every_launch_path(
    controller: str, fake_native: Path
) -> None:
    async def exercise() -> None:
        async with Client(
            target=LocalTarget(controller=controller),  # type: ignore[arg-type]
            preset=Preset("single-worker"),
            runtime=runtime(),
        ) as client:
            await client.submit("contained submission")
            run = client.get_run("original")
            await run.status()
            await run.resume()
            await run.answer({"signals": {}, "output": None})
            await run.force_stop()

    asyncio.run(exercise())
    calls = read_invocations(fake_native)
    for name, count in [("run", 2), ("resume", 1), ("answer", 1)]:
        selected = [call for call in calls if call["args"][0] == name]
        assert len(selected) == count
        for call in selected:
            args = call["args"]
            assert args[args.index("--controller") + 1] == controller
            assert "--target" not in args
    assert all(
        "--controller" not in call["args"]
        for call in calls
        if call["args"][0] in ("status", "force-stop")
    )


def test_wait_reopens_when_another_observer_resumes_at_watch_close(
    fake_native: Path, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("FAKE_WATCH_HANDOFF", str(tmp_path / "resumed"))

    async def exercise() -> None:
        async with Client() as client:
            result = await client.get_run("parent").wait(wait_timeout=5)
            assert result.succeeded and result.part_id == "child"

    asyncio.run(exercise())
    watches = [row["args"] for row in read_invocations(fake_native) if row["args"][0] == "watch"]
    assert [args[args.index("--after") + 1] for args in watches] == ["v2:0", "child@v2:1"]


def test_logical_history_crosses_suspension_and_wait_ignores_a_superseded_question(
    fake_native: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("FAKE_HEAD_PART", "part-2")
    monkeypatch.setenv("FAKE_HISTORY_PART", "part-1")

    async def exercise() -> None:
        async with Client() as client:
            run = client.get_run("logical")
            status = await run.status()
            assert status.run_id == run.id
            assert status.part_id == status.current_part_id == "part-2"
            events = [event async for event in run.watch(follow=True)]
            assert all(event.run_id == run.id and event.current_part_id is None for event in events)
            assert [(e.phase, e.part_id) for e in events] == [
                ("suspended", "part-1"),
                ("queued", "part-2"),
                ("running", "part-2"),
                ("finished", "part-2"),
            ]
            result = await run.wait()
            assert result.succeeded and result.part_id == "part-2"
            old = client.get_run(run.id, part_id="part-1")
            old_status = await old.status()
            assert old_status.part_id == "part-1" and old_status.current_part_id == "part-2"
            assert {event.part_id async for event in old.watch()} == {"part-1"}
            assert {log.part_id async for log in old.logs()} == {"part-1"}
            page = await old.vectors()
            assert page.part_id == old.part_id
            assert (await old.vector(page.vectors[0].id)).part_id == "original"
            assert (await old.request()).part_id == old.part_id

    asyncio.run(exercise())
    watches = [row["args"] for row in read_invocations(fake_native) if row["args"][0] == "watch"]
    assert ["--follow" in args for args in watches] == [True, False, False]
    pinned = [row["args"] for row in read_invocations(fake_native) if "--part" in row["args"]]
    assert {args[0] for args in pinned} == {"status", "watch", "logs", "vectors", "inbox"}
    assert all(args[args.index("--part") + 1] == "part-1" for args in pinned)


def test_sending_a_stale_answer_or_resume_never_advances_a_later_part(
    fake_native: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("FAKE_HEAD_PART", "question-a")

    async def exercise() -> None:
        async with Client() as client:
            run = client.get_run("logical")
            old = await run.request()
            monkeypatch.setenv("FAKE_HEAD_PART", "question-b")
            with pytest.raises(InvalidRequestError, match="no longer current"):
                await run.answer({"signals": {}, "output": {}})
            new = await run.request()
            assert new.part_id != old.part_id
            with pytest.raises(InvalidRequestError, match="no longer current"):
                await run.answer({"signals": {}, "output": {}}, part_id=old.part_id)
            with pytest.raises(InvalidRequestError, match="no longer current"):
                await run.resume(part_id=old.part_id)
            resumed = await run.answer({"signals": {}, "output": {}}, part_id=new.part_id)
            assert resumed.id == run.id and resumed.current_part_id == "successor"

    asyncio.run(exercise())


def test_answers_guard_the_last_suspension_yielded_by_watch(
    fake_native: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("FAKE_HISTORY_PART", "question-a")
    monkeypatch.setenv("FAKE_HEAD_PART", "question-b")
    monkeypatch.setenv("FAKE_REQUEST_STREAM_BYTES", "32")

    async def exercise() -> None:
        async with Client() as client:
            run = client.get_run("logical")
            stream = run.watch(follow=True)
            async with aclosing(stream):
                assert (await anext(stream)).part_id == "question-a"
                with pytest.raises(InvalidRequestError, match="no longer current"):
                    await run.answer({"signals": {}, "output": {}})
                assert (await anext(stream)).phase == "queued"
                assert run.current_part_id == "question-a"
                assert (await anext(stream)).phase == "running"
                assert run.current_part_id == "question-a"
                assert (await anext(stream)).part_id == "question-b"
                answered = await run.answer({"signals": {}, "output": {}})
                assert answered.current_part_id == "successor"

    asyncio.run(exercise())


def test_resuming_after_follow_uses_the_part_that_finished(
    fake_native: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("FAKE_HISTORY_PART", "suspended-part")
    monkeypatch.setenv("FAKE_HEAD_PART", "finished-part")
    monkeypatch.setenv("FAKE_WATCH_FAILURE", "terminal")

    async def exercise() -> None:
        async with Client() as client:
            run = client.get_run("logical")
            events = [event async for event in run.watch(follow=True)]
            assert [(event.phase, event.part_id) for event in events] == [
                ("suspended", "suspended-part"),
                ("queued", "finished-part"),
                ("running", "finished-part"),
                ("finished", "finished-part"),
            ]
            resumed = await run.resume()
            assert resumed.id == run.id and resumed.current_part_id == "successor"

    asyncio.run(exercise())


def test_saved_part_alias_resolves_the_root_for_status_watch_steer_and_discard(
    fake_native: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("FAKE_ALIAS", "old-part")
    monkeypatch.setenv("FAKE_HEAD_PART", "tip")
    monkeypatch.setenv("FAKE_WATCH_FAILURE", "terminal")

    async def exercise() -> None:
        async with Client() as client:
            handle = client.get_run("old-part")
            assert (await handle.status()).run_id == handle.id == "logical-root"
            assert handle.current_part_id == "tip"
            events = [event async for event in client.get_run("old-part").watch()]
            assert events[-1].result and events[-1].result.failure == "worker_failed"
            assert events[-1].run_id == "logical-root"
            assert (await client.get_run("old-part").steer("direction")).id == "steer-1"
            assert await client.get_run("old-part").discard_workspace()

    asyncio.run(exercise())
