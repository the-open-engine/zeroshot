#!/usr/bin/env python3
"""Deterministic Copilot RPC peer; never contacts a provider."""
import json
import os
import sys
import time

if "CAPTURE_EXECUTION_CONTEXT" in os.environ:
    names = ("ZEROSHOT_RUN_ID", "ZEROSHOT_NODE_NAME", "ZEROSHOT_NODE_KIND",
             "ZEROSHOT_NODE_INSTANCE_ID", "ZEROSHOT_EXECUTION_REF",
             "ZEROSHOT_NODE_ATTEMPT", "ZEROSHOT_NODE_ITERATION")
    with open("execution-context", "a", encoding="utf-8") as context:
        context.write("".join(os.environ[name] + "\n" for name in names))
    assert all(name not in next(arg for arg in sys.argv if arg.startswith("--secret-env-vars="))
               for name in names)

mode = os.environ.get("TEST_MODE", "success")
expected_model = "gateway/fixture" if mode.startswith("registry") else "auto"
expected_session_model = "gpt-5.6-sol" if mode == "registry_command" else expected_model
turn = 0
session = ""

assert "--model" in sys.argv
assert sys.argv[sys.argv.index("--model") + 1] == expected_model
assert "--no-remote-export" not in sys.argv
assert sys.argv[sys.argv.index("--sync-session") + 1] == "off"
secret_environment = next(
    argument for argument in sys.argv if argument.startswith("--secret-env-vars=")
)
assert "DBUS_SESSION_BUS_ADDRESS" in secret_environment
assert "XDG_RUNTIME_DIR" in secret_environment
assert "COPILOT_PROVIDER_BASE_URL" in secret_environment
assert "COPILOT_PROVIDER_API_KEY_COMMAND" in secret_environment
assert "HOST_ONLY_SECRET" not in os.environ
if mode not in ("provider_command", "registry_command"):
    assert "COMMAND_DEPENDENCY" not in os.environ

github_host = os.environ.get("COPILOT_GH_HOST") or os.environ.get("GH_HOST") or "github.com"
if "://" not in github_host:
    github_host = "https://" + github_host
github_host = github_host.rstrip("/")

def frame(message):
    body = json.dumps({"jsonrpc": "2.0", **message}).encode()
    return f"Content-Length: {len(body)}\r\n\r\n".encode() + body

def send(message):
    sys.stdout.buffer.write(frame(message))
    sys.stdout.buffer.flush()

def event(kind, data):
    send({"method": "session.event", "params": {
        "sessionId": session, "event": {"type": kind, "data": data}}})

def read():
    length = None
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            return None
        if line == b"\r\n":
            break
        name, value = line.decode().split(":", 1)
        if name.lower() == "content-length":
            length = int(value)
    return json.loads(sys.stdin.buffer.read(length))

while (message := read()) is not None:
    method = message.get("method")
    params = message.get("params", {})
    if "CAPTURE_PATH" in os.environ:
        with open(os.environ["CAPTURE_PATH"], "a", encoding="utf-8") as capture:
            capture.write(json.dumps(message) + "\n")
    if method == "connect":
        if mode == "protocol_eof":
            break
        if mode == "protocol_truncated":
            sys.stdout.buffer.write(b"Content-Length: 100\r\n\r\n{")
            sys.stdout.buffer.flush()
            break
        if mode == "version":
            print("launch note: gho_fake-secret", file=sys.stderr, flush=True)
        if mode == "http_400_stderr_grammar":
            print(
                "400 Grammar compilation rate limit exceeded (stale stderr)",
                file=sys.stderr,
                flush=True,
            )
        result = {"protocolVersion": 99 if mode == "version" else 3}
        if mode == "inference":
            result = {"protocolVersion": 4}
        if mode == "connect_reply_fixture":
            result = json.loads(os.environ["PROTOCOL_RESULT"])
    elif method in ("session.create", "session.resume"):
        assert "COPILOT_GITHUB_TOKEN" not in os.environ
        assert "COPILOT_GITHUB_TOKEN_EXPIRES_AT" not in os.environ
        assert "GH_TOKEN" not in os.environ
        resumed = method == "session.resume"
        session = params["sessionId"]
        if mode == "inference":
            assert params["model"] == "zeroshot/" + expected_session_model
        else:
            assert params["model"] == expected_session_model
        assert params["requestPermission"] is True
        assert params["streaming"] is True
        registration = params.get("gitHubTokenProviderRegistrationId")
        if params.get("gitHubTokenProviderRegistrationId"):
            send({"id": "auth-1", "method": "gitHubToken.getToken", "params": {
                "registrationId": params["gitHubTokenProviderRegistrationId"],
                "host": github_host, "sessionId": session, "reason": "initial"}})
            auth = read()
            assert auth["result"]["kind"] == "token"
            assert auth["result"]["expiresIn"] > 3600
        elif mode == "inference":
            assert not {"provider", "providers", "models", "gitHubToken"}.intersection(params)
            assert "OPENROUTER_API_KEY" not in os.environ
            assert params["inference"]["models"] == [{"provider": "zeroshot", "id": expected_session_model}]
            assert params["inference"]["providers"] == [{
                "name": "zeroshot", "baseUrl": "https://openrouter.ai/api/v1", "type": "openai",
                "wireApi": "completions", "apiKey": "declared-provider-secret",
            }]
        elif mode in ("explicit_provider", "explicit_provider_grammar_once", "external_quota"):
            assert "gitHubToken" not in params
            assert "gitHubTokenProviderRegistrationId" not in params
            assert "provider" in params
            for name in ("OPENAI_API_KEY", "ANTHROPIC_API_KEY", "OPENROUTER_API_KEY", "GATEWAY_API_KEY"):
                assert name not in os.environ
        elif mode == "provider_command":
            assert "gitHubToken" not in params
            assert "gitHubTokenProviderRegistrationId" not in params
            assert params["provider"]["baseUrl"] == "https://gateway.example/v1"
            assert params["provider"]["apiKeyCommand"] == "provider-key-helper --fresh"
            assert params["provider"]["wireModel"] == "gateway-model"
            assert "apiKey" not in params["provider"]
            assert os.environ["COMMAND_DEPENDENCY"] == "private-command-context"
            assert "COMMAND_DEPENDENCY" in secret_environment
            for name in (
                "COPILOT_PROVIDER_BASE_URL",
                "COPILOT_PROVIDER_API_KEY",
                "COPILOT_PROVIDER_API_KEY_COMMAND",
                "COPILOT_PROVIDER_WIRE_MODEL",
            ):
                assert name not in os.environ
        elif mode == "provider":
            assert "gitHubToken" not in params
            assert "gitHubTokenProviderRegistrationId" not in params
            for name in (
                "COPILOT_PROVIDER_BASE_URL",
                "COPILOT_PROVIDER_TYPE",
                "COPILOT_PROVIDER_API_KEY",
                "COPILOT_PROVIDER_WIRE_API",
                "COPILOT_PROVIDER_WIRE_MODEL",
                "COPILOT_PROVIDER_MAX_OUTPUT_TOKENS",
                "COPILOT_PROVIDER_HEADERS",
            ):
                assert name not in os.environ
            assert params["provider"] == {
                "baseUrl": "https://gateway.example/v1",
                "type": "openai",
                "apiKey": "provider-sensitive-value",
                "wireApi": "responses",
                "modelId": "auto",
                "wireModel": "gateway-model",
                "maxOutputTokens": 4096,
                "headers": {"X-Tenant": "alpha", "X-Route": "beta"},
            }
        elif mode == "provider_overlay":
            assert "gitHubToken" not in params
            assert params["provider"]["baseUrl"] == "https://declared.example/v1"
            assert params["provider"]["apiKey"] == "declared-provider-key"
            assert params["provider"]["wireModel"] == "declared-wire-model"
            assert params["provider"]["modelId"] == "ambient-capability-model"
            assert "apiKeyCommand" not in params["provider"]
            assert "bearerToken" not in params["provider"]
            assert "headers" not in params["provider"]
            for name in (
                "COPILOT_PROVIDER_BASE_URL",
                "COPILOT_PROVIDER_API_KEY",
                "COPILOT_PROVIDER_MODEL_ID",
                "COPILOT_PROVIDER_WIRE_MODEL",
            ):
                assert name not in os.environ
        elif mode == "settings":
            assert os.environ["COPILOT_OFFLINE"] == "true"
            assert os.environ["COPILOT_PROVIDER_BASE_URL"] == "https://gateway.example/v1"
            assert params["provider"]["apiKey"] == "provider-sensitive-value"
            assert "gitHubToken" not in params
        elif mode == "registry":
            assert "provider" not in params
            assert params["providers"][0]["name"] == "gateway"
            assert params["providers"][0]["apiKey"] == "registry-sensitive-value"
            assert params["models"][0]["provider"] == "gateway"
            assert "COPILOT_PROVIDERS_CONFIG" not in os.environ
            assert "COPILOT_PROVIDER_BASE_URL" not in os.environ
        elif mode == "registry_command":
            assert "providers" not in params
            assert "models" not in params
            assert params["provider"]["baseUrl"] == "https://registry.example/v1"
            assert params["provider"]["apiKeyCommand"] == "registry-key-helper --fresh"
            assert params["provider"]["modelId"] == "gpt-5.6-sol"
            assert params["provider"]["wireModel"] == "wire-registry-model"
            assert os.environ["COMMAND_DEPENDENCY"] == "private-command-context"
            assert "COMMAND_DEPENDENCY" in secret_environment
            assert "COPILOT_PROVIDERS_CONFIG" not in os.environ
        elif mode == "declared_token":
            assert params["gitHubToken"] == "declared-copilot-token"
            assert "provider" not in params
            assert "providers" not in params
            assert "models" not in params
            assert "COPILOT_PROVIDERS_CONFIG" not in os.environ
            assert "COPILOT_OFFLINE" not in os.environ
        elif mode == "native":
            assert "gitHubToken" not in params
            assert os.environ["NATIVE_CONTEXT"] == "preserved"
            assert os.environ["HOME"].endswith("/user-home")
            assert os.environ["COPILOT_HOME"].endswith("/copilot-home")
            assert "COPILOT_DISABLE_KEYTAR" not in os.environ
        else:
            assert params["gitHubToken"] == "gho_fake-secret"
        result = {"sessionId": "wrong" if mode == "identity" else session}
    elif method == "session.quota.get":
        assert params["sessionId"] == session
        result = {"snapshots": {"chat": {
            "hasQuota": False, "resetDateEpochMs": int(time.time() + 2) * 1000,
            "isUnlimitedEntitlement": False, "resetDateEstimated": mode == "quota_estimated",
            "usageAllowedWithExhaustedQuota": False, "overageAllowedWithExhaustedQuota": False}}}
    elif method == "session.send":
        turn += 1
        if not resumed and mode in ("quota_once", "quota_estimated", "unrelated_quota", "external_quota"):
            user = {"content": params["prompt"]}
            if mode != "quota_once":
                user["messageId"] = "root"
            event("user.message", user)
            error = {"errorType": "quota", "errorCode": "quota_exceeded",
                     "message": "quota gho_fake-secret",
                     "originatingMessageId": "old" if mode == "unrelated_quota" else "root"}
            event("session.error", error)
            if mode != "unrelated_quota":
                send({"id": message["id"], "error": {
                    "message": error["message"], "code": -32000, "data": error}})
                continue
        if not resumed and mode in ("throttle_rpc", "billing_rpc", "active_tool_rpc"):
            if mode == "active_tool_rpc":
                event("tool.execution_start", {"toolName": "shell", "toolCallId": "local"})
            send({"id": message["id"], "error": {
                "message": "limited gho_fake-secret", "code": -32000, "data": {
                    "errorType": "rate_limit", "statusCode": 429,
                    "errorCode": "insufficient_quota" if mode == "billing_rpc" else None}}})
            continue
        if mode in ("steer", "steer_refused"):
            # Copilot reports every user message that enters the conversation, the prompt included.
            event("user.message", {"content": params["prompt"], "delivery": "idle"})
        rate_limit_attempt = None
        if mode in ("refresh", "refresh_error", "refresh_auth_error", "refresh_auth_rpc_error"):
            send({"id": "auth-refresh", "method": "gitHubToken.getToken", "params": {
                "registrationId": registration, "host": github_host,
                "sessionId": session, "reason": "refresh"}})
            auth = read()
            assert auth["result"]["accessToken"] == "rotated-sensitive-value"
            assert auth["result"]["expiresIn"] > 3600
        assert params["responseFormat"]["jsonSchema"]["strict"] is True
        assert params["sessionId"] == session
        if mode in (
            "grammar_rate_limit_once",
            "explicit_provider_grammar_once",
            "grammar_rate_limit_always",
            "correction_rate_limit_once",
            "grammar_rate_limit_drain_error",
        ):
            attempts_path = os.environ["CAPTURE_PATH"] + ".grammar-rate-limit-attempts"
            try:
                with open(attempts_path, encoding="utf-8") as attempts_file:
                    attempts = int(attempts_file.read())
            except FileNotFoundError:
                attempts = 0
            rate_limit_attempt = attempts
            with open(attempts_path, "w", encoding="utf-8") as attempts_file:
                attempts_file.write(str(attempts + 1))
            should_rate_limit = (
                mode == "grammar_rate_limit_always"
                or (mode in ("grammar_rate_limit_once", "explicit_provider_grammar_once") and attempts == 0)
                or (mode == "correction_rate_limit_once" and attempts == 1)
                or (mode == "grammar_rate_limit_drain_error" and attempts == 0)
            )
            if should_rate_limit:
                event("session.error", {
                    "statusCode": 400, "message": "400 Grammar compilation rate limit exceeded. You can try again later."
                })
                if mode == "grammar_rate_limit_drain_error":
                    event("assistant.usage", {
                        "inputTokens": "invalid", "outputTokens": 1
                    })
                continue
        if mode in ("http_400", "http_400_stderr_grammar"):
            event("session.error", {"message": "HTTP 400: Invalid JSON schema"})
            continue
        event("future.event", {"invalid": [1, 2, 3]})
        usage = {"inputTokens": 7, "outputTokens": 3}
        if mode == "permission":
            usage.update({"cacheReadTokens": 2, "cacheWriteTokens": 1})
        event("assistant.usage", usage)
        if mode.startswith("memory_handoff"):
            import fcntl
            fcntl.fcntl(0, fcntl.F_SETPIPE_SZ, 4096)
            replies = []
            for identifier in (9002, 9003):
                send({"method": "hooks.invoke", "id": identifier, "params": {
                    "sessionId": session, "hookType": "preToolUse",
                    "input": {"toolName": "Read", "toolArgs": {"filePath": "proof.txt"}}}})
                if mode == "memory_handoff_delayed":
                    time.sleep(.8)  # Delay a successful reply; there is no writer-acknowledgement timeout.
                reply = read()
                assert reply["id"] == identifier
                replies.append(reply)
            with open(os.environ["CAPTURE_PATH"] + ".memory-replies", "w") as capture:
                json.dump(replies, capture)
        if mode in ("steer", "steer_refused"):
            from pathlib import Path
            capture = os.environ["CAPTURE_PATH"]
            Path(capture + ".steer-held").touch()
            while not Path(capture + ".steer-release").exists(): time.sleep(.01)
            # Like Copilot 1.0.103: a message sent with mode "immediate" while a turn runs is
            # accepted at once and shown as a user message after the tool call in progress.
            send({"method":"hooks.invoke", "id":9002, "params":{
                "sessionId":session, "hookType":"preToolUse", "input":{"toolName":"Read"}}})
            steer, first = read(), read()
            assert steer["method"] == "session.send" and steer["params"]["mode"] == "immediate"
            assert steer["params"]["sessionId"] == session and "wait" not in steer["params"]
            assert first["id"] == 9002 and first["result"]["output"] is None
            if mode == "steer":
                send({"id": steer["id"], "result": {"messageId": "steer-message"}})
                event("user.message", {"content": steer["params"]["prompt"],
                                       "delivery": "steering", "messageId": "steer-message"})
            else:
                send({"id": steer["id"], "error": {"code": -32602, "message": "unknown mode"}})
            send({"method":"hooks.invoke", "id":9003, "params":{
                "sessionId":session, "hookType":"preToolUse", "input":{"toolName":"Read"}}})
            second = read()
            assert second["id"] == 9003 and second["result"]["output"] is None
            Path(capture + ".steer-replies").write_text(json.dumps([steer, first, second]))
        if mode == "dispatch":
            send({"method": "future.notification", "params": {}})
            send({"method": "future.request", "id": 9001, "params": {}})
            send({"method": "hooks.invoke", "id": 9002, "params": {
                "sessionId": "other-session", "hookType": "preToolUse", "input": {}}})
            send({"method": "hooks.invoke", "id": 9003, "params": {
                "sessionId": session, "hookType": "preToolUse", "input": {}}})
            replies = [read()]
            for identifier in (9002, 9003):
                replies.append(read())
            assert replies[0]["id"] == 9001
            assert replies[0]["error"]["code"] == -32601
            assert [reply["id"] for reply in replies[1:]] == [9002, 9003]
            assert all(reply["result"]["output"] is None for reply in replies[1:])
            with open(os.environ["CAPTURE_PATH"] + ".dispatch", "a", encoding="utf-8") as capture:
                for reply in replies:
                    capture.write(json.dumps(reply) + "\n")
        if mode == "cancel":
            event("tool.execution_start", {"toolName": "ready"})
            time.sleep(60)
        if mode == "error_cleanup":
            # Leave one slot in the Rust durable queue (capacity 1024). The error and
            # trailing usage share one pipe write, so cleanup drains them after failure.
            for _ in range(1022):
                event("assistant.usage", usage)
            messages = [("session.error", {"message": "rejected gho_fake-secret"})]
            messages.extend(("assistant.usage", usage) for _ in range(4))
            sys.stdout.buffer.write(b"".join(frame({"method": "session.event", "params": {
                "sessionId": session, "event": {"type": kind, "data": data}}})
                for kind, data in messages))
            sys.stdout.buffer.flush()
        if mode == "error":
            event("session.error", {"message": "rejected gho_fake-secret"})
        if mode in ("refresh_error", "refresh_auth_error", "refresh_auth_rpc_error"):
            print("refresh failure: rotated-sensitive-value", file=sys.stderr, flush=True)
            detail = {"message": "rejected rotated-sensitive-value"}
            if mode == "refresh_auth_error":
                detail["errorType"] = "authentication"
            if mode == "refresh_auth_rpc_error":
                send({"id": message["id"], "error": {
                    "code": -32000, **detail, "data": {"errorType": "authentication"}}})
            else:
                event("session.error", detail)
        if mode in ("error", "refresh_error", "refresh_auth_error", "refresh_auth_rpc_error", "error_cleanup"):
            continue  # A session error must settle even without the session.send response.
        if mode == "permission":
            event("assistant.message", {
                "parentToolCallId": "tool-child", "content": "ignored child output"})
            event("permission.requested", {"resolvedByHook": True})
            event("tool.execution_start", {"toolName": "contract-check"})
            event("tool.execution_complete", {
                "success": False,
                "error": {"message": "x" * 8191 + "é"},
            })
            event("tool.execution_complete", {"success": True})
            event("permission.requested", {"requestId": "allow-shell", "permissionRequest": {
                "kind": "shell", "commands": [{"identifier": "echo", "readOnly": True}],
                "hasWriteFileRedirection": False}})
            decision = read()
            assert decision["params"]["result"]["kind"] == "approve-once"
            send({"id": decision["id"], "result": {"success": True}})
        if mode == "tool_activity":
            for suffix, success in (("ok", True), ("bad", False), ("unknown", None)):
                call = {"toolCallId": suffix, "toolName": "native-shell",
                        "arguments": {"command": "HEAD gho_fake-secret " + "界" * 9000 + " TAIL"}}
                result = {"toolCallId": suffix,
                          "result": {"content": "HEAD gho_fake-secret " + "é" * 9000 + " TAIL"}}
                if success is not None:
                    result["success"] = success
                if success is False:
                    result["error"] = {"message": "tool-error"}
                for _ in range(2): event("tool.execution_start", call)
                event("tool.execution_partial_result", {"toolCallId": suffix, "partialOutput": "cumulative"})
                for _ in range(2): event("tool.execution_complete", result)
        if mode == "duplex":
            for _ in range(80):
                event("future.event", {"padding": "x" * 1048576})
        answer = "invalid" if (
            mode in ("malformed", "closed_input_invalid")
            or (mode == "correction" and turn == 1)
            or (mode == "correction_rate_limit_once" and rate_limit_attempt == 0)
        ) else 42
        response = {"response": {"answer": answer}}
        if mode in ("validation_secret", "validation_secret_long"):
            padding = ""
            if mode == "validation_secret_long":
                prefix = "provider response must be exactly an object containing response: unknown field `"
                padding = "x" * (8192 - 3 - len(prefix) - 7)
            response[padding + "gho_fake-secret"] = True
        event("assistant.message", {"content": json.dumps(response)})
        result = {"messageId": "message"}
    elif method == "session.detach":
        invalid = {
            "detach_invalid_version": {"jsonrpc": "1.0", "id": message["id"], "result": {"success": True}},
            "detach_invalid_id": {"id": 9999, "result": {"success": True}},
            "detach_missing_result": {"id": message["id"]},
            "detach_missing_success": {"id": message["id"], "result": {}},
            "detach_invalid_success": {"id": message["id"], "result": {"success": "true"}},
            "detach_invalid_error": {"id": message["id"], "error": {"code": -32601}},
            "detach_invalid_error_code": {"id": message["id"], "error": {"code": "-32601", "message": "refused"}},
            "detach_result_and_error": {"id": message["id"], "result": {"success": True},
                "error": {"code": -32601, "message": "refused"}},
            "detach_invalid_event_session": {"method": "session.event", "params": {"sessionId": "wrong",
                "event": {"type": "assistant.usage", "data": {"inputTokens": 1, "outputTokens": 1}}}},
            "detach_invalid_usage": {"method": "session.event", "params": {"sessionId": session,
                "event": {"type": "assistant.usage", "data": {"inputTokens": "invalid", "outputTokens": 1}}}},
        }
        if mode in invalid:
            send(invalid[mode])
            continue
        if mode == "detach_unhandled":
            send({"id": message["id"], "error": {
                "code": -32601, "message": "Unhandled method session.detach"}})
            continue
        result = {"success": mode != "detach_refused"}
    else:
        raise AssertionError(method)
    if method == "session.send" and mode.startswith("closed_input"):
        # Closing before the acknowledgement makes the next write fail deterministically.
        # The complete response remains valid and can be accepted without reading stdin again.
        os.close(sys.stdin.fileno())
        reply = {"id": message["id"], "result": result}
        if mode == "closed_input_truncated":
            sys.stdout.buffer.write(frame(reply) + b"Content-Length: 20\r\n\r\n{")
            sys.stdout.buffer.flush()
        else:
            send(reply)
        if mode == "closed_input_exit":
            break
        time.sleep(60)
        continue
    send({"id": message["id"], "result": result})
