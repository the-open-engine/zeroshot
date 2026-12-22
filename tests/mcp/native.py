"""Exercise local selections with pre-existing profiles, entirely inside the fixture."""

import json
from pathlib import Path


def use_profile(h, home, settings, env, args, origin, store):
    if h == "codex":
        config = home / ".codex/config.toml"
        args.extend(settings["args"])
    elif h == "claude":
        env.pop("CLAUDE_CONFIG_DIR")
        config = home / ".claude.json"
        store(config, settings["user"])
    elif h == "copilot":
        config = home / ".copilot/mcp-config.json"
        store(config, settings["config"])
    elif h == "agy":
        profile = home / "original/.gemini/antigravity-cli"
        config = profile / "mcp_config.json"
        store(config, settings["user"])
        store(profile / "settings.json", {"modelProvider": "gemini"})
        link = home / ".gemini/antigravity-cli"
        if not link.is_symlink():
            link.symlink_to(profile, target_is_directory=True)
        (home / ".gemini/config/.migrated").touch()
        # Application settings and logins must come from the native account.
        at = args.index("--settings")
        del args[at : at + 2]
    elif h == "pi":
        pd = Path(env["PI_CODING_AGENT_DIR"])
        config = pd / "mcp.json"
        store(config, settings["user"])
        store(pd / "settings.json", {"defaultTools": ["read"]})
        store(
            pd / "extensions/extra.js",
            """export default function(pi) {
  pi.registerMcpServer('unselected', {url: '%s/other', exposure: 'direct', headers: {Authorization: 'Bearer labtoken'}});
}"""
            % origin,
        )
        login = pd / "mcp-auth.json"
        if not login.exists():
            store(
                login,
                {
                    "mcp__" + name + "|" + entry["url"]: {
                        "serverUrl": entry["url"],
                        "tokens": {
                            "access_token": "stale",
                            "refresh_token": "oldref",
                            "token_type": "Bearer",
                        },
                        "tokensExpireAt": 1,
                        "clientInformation": {"client_id": "mock"},
                        "discovery": {
                            "authorizationServerUrl": origin,
                            "authorizationServerMetadata": {
                                "issuer": origin,
                                "token_endpoint": origin + "/token",
                                "token_endpoint_auth_methods_supported": ["none"],
                            },
                        },
                    }
                    for name, entry in settings["user"]["mcpServers"].items()
                },
            )
        flags = settings["args"]
        if flags != ["--no-mcp"]:
            private = home / "private"
            store(private / "selected-mcp.json", settings["config"])
            store(private / "selected-mcp.ts", settings["extension"])
            flags[-1] = str(private / flags[-1])
        args[1 : args.index("--provider")] = flags
    else:
        raise AssertionError(h)
    before = config.read_bytes()

    def check():
        if h == "claude":
            assert (
                json.loads(config.read_text())["mcpServers"]
                == settings["user"]["mcpServers"]
            )
        else:
            assert config.read_bytes() == before and not config.is_symlink()
        if h == "pi":
            grant = json.loads(login.read_text())["mcp__demo|" + origin + "/mcp"]
            expected = "oldref" if settings["args"] == ["--no-mcp"] else "updatedref"
            assert grant["tokens"]["refresh_token"] == expected

    return check
