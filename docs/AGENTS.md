# Documentation

Use the [site navigation](../mkdocs.yml) to find the page that documents the behavior.

- Regenerate [CLI references](../CONTRIBUTING.md#generated-files) from Clap and the
  [Cluster API reference](../crates/AGENTS.md) from the Rust testkit.
- Python API pages render the [SDK's exports and docstrings](../sdks/python/AGENTS.md). Keep
  `reference/python/*.md` out of Prettier to preserve mkdocstrings indentation.
- Put page descriptions in front matter. For generated pages, edit the [build hook](../scripts/docs_hook.py).
- To refresh the home page graph, follow the [asset sources and export steps](brand/README.md#example-graph).

Use the [docs build command](../CONTRIBUTING.md#validation). Check fenced `zeroshot run` examples
with the [CLI parser tests](../zeroshot/src/native_v2_cli/tests/documented_examples.rs). The
[quick-start test](../tests/tooling/docs-agent-contract.test.js) compares `llms.txt` with the
first-run guide. For version or URL changes, follow the [publication contract](project/versioning.md).
