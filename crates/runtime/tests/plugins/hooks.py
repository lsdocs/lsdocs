"""A hook plugin written from the wire spec, using the codec and framing of
examples/plugins/txt-parser: it keeps the values the host sends with
`export` and echoes the `greeting` export from its `echo` document hook as
the metadata key `echo`.

With `--duplicate` it declares the hook `echo` twice, which the host must
reject at `initialize`."""

import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, "..", "..", "..", "..", "examples", "plugins", "txt-parser"))

import txt_parser  # noqa: E402

ECHO = {
    "id": "echo",
    "scope": "document",
    "stage": "decorate",
    "reads": [{"export": "greeting"}],
    "writes": [{"metadata": "echo"}],
}

exports = {}


def handle(method: str, params: list):
    if method == "initialize":
        hooks = [ECHO, ECHO] if "--duplicate" in sys.argv else [ECHO]
        return {
            "protocol_version": txt_parser.PROTOCOL_VERSION,
            "plugin": {"name": "hooks", "version": "1.0.0"},
            "capabilities": {"hooks": hooks, "max_concurrency": 1},
        }
    if method == "export":
        p = params[0]
        exports[p["name"]] = p["value"]
        return None
    if method == "hook/document":
        p = params[0]
        if p["hook"] != "echo":
            raise KeyError(method)
        return {"metadata": {"echo": exports.get("greeting")}}
    if method == "shutdown":
        return None
    raise KeyError(method)


txt_parser.handle = handle

if __name__ == "__main__":
    txt_parser.main()
