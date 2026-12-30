from zeroshot import UniformRuntime


def test_uniform_runtime_forwards_max_concurrency_without_inventing_a_default() -> None:
    runtime = UniformRuntime(harness="codex", provider="openai", model="opaque")
    assert "maxConcurrency" not in runtime.to_dict()
    limited = UniformRuntime(harness="codex", provider="openai", model="opaque", max_concurrency=1)
    assert limited.to_dict()["maxConcurrency"] == 1


def test_local_controller_policy_defaults_and_rejects_unknown_modes() -> None:
    import pytest

    from zeroshot import LocalTarget

    assert LocalTarget().controller == "detached"
    with pytest.raises(ValueError, match="controller must be"):
        LocalTarget(controller="automatic")  # type: ignore[arg-type]


def test_uniform_runtime_keeps_mcp_separate_from_environment_connections() -> None:
    assert "mcp" not in UniformRuntime(harness="pi", provider="openai", model="m").to_dict()
    runtime = UniformRuntime(
        harness="codex",
        provider="openai",
        model="opaque",
        connections={"linear": ("TOKEN",)},
        mcp={"linear": ("read", "list"), "logs": "*"},
    )
    value = runtime.to_dict()
    assert value["connections"] == {"linear": ["TOKEN"]}
    assert value["mcp"] == {"linear": ["read", "list"], "logs": "*"}
    assert runtime.to_dict()["mcp"] is not value["mcp"]


def test_uniform_runtime_never_splits_invalid_mcp_string_into_tool_names() -> None:
    runtime = UniformRuntime(
        harness="pi",
        provider="openai",
        model="opaque",
        mcp={"logs": "read"},  # type: ignore[dict-item]
    )
    # Keep invalid JSON values intact for the native validator.
    assert runtime.to_dict()["mcp"] == {"logs": "read"}
