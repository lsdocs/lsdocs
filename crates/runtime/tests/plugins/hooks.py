"""A hook plugin written from the wire spec, using the codec and framing of
examples/plugins/txt-parser: it keeps the entries the host sends with
`collection` and echoes the first `greeting` entry's value from its `echo`
document hook as the metadata key `echo`.

With `--duplicate` it declares the hook `echo` twice, which the host must
reject at `initialize`. So it must the name of the format that it renders
with `--format NAME`, if that is no valid one."""

import os
import sys
from typing import Any

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, "..", "..", "..", "..", "examples", "plugins", "txt-parser"))

import txt_parser  # noqa: E402

ECHO = {
    "id": "echo",
    "scope": "document",
    "stage": "layout",
    "reads": [{"collection": {"name": "greeting", "shape": "string"}}],
    "writes": [{"metadata": "echo"}],
}

collections: dict[str, Any] = {}


def handle(method: str, params: list[Any]) -> Any:
    if method == "initialize":
        hooks = [ECHO, ECHO] if "--duplicate" in sys.argv else [ECHO]
        capabilities: dict[str, Any] = {"hooks": hooks, "max_concurrency": 1}
        if "--format" in sys.argv:
            name = sys.argv[sys.argv.index("--format") + 1]
            capabilities["render"] = {"formats": [{"name": name}]}
        return {
            "protocol_version": txt_parser.PROTOCOL_VERSION,
            "plugin": {"name": "hooks", "version": "1.0.0"},
            "capabilities": capabilities,
        }
    if method == "collection":
        p = params[0]
        collections[p["name"]] = p["entries"]
        return None
    if method == "hook/document":
        p = params[0]
        if p["hook"] != "echo":
            raise KeyError(method)
        entries = collections.get("greeting") or [{"value": None}]
        return {"metadata": {"echo": entries[0]["value"]}}
    if method == "shutdown":
        return None
    raise KeyError(method)


txt_parser.handle = handle

if __name__ == "__main__":
    txt_parser.main()
