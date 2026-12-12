# Python SDK

The SDK delegates operations to the native CLI and projects its JSON and event streams. Keep
identity, error codes, optional fields and file receipts intact across the Python boundary.
Validate scoped sidecar results against the handle, including every vector page member and named ID.
Launch Python fake sidecars through the fixture's interpreter adapter on every OS; Windows does
not execute shebang scripts. Keep the production native-binary launch path unchanged.
Use the [SDK guide](../../docs/guides/python-sdk.md) and the [public exports](src/zeroshot/__init__.py)
when changing an API. Update its docstrings and executable examples together.

Run the [SDK checks](../../CONTRIBUTING.md#validation) and the
[native CLI boundary tests](../../zeroshot/tests/native_v2_cli_portable/). For hosted recovery
changes, also run the [CLI and SDK recovery test](../../zeroshot/tests/native_v2_hosted_recovery.rs).
For packaging, follow [SDK versions](README.md#packaging-and-versions) and
[publication and recovery](../../PUBLISHING.md).
