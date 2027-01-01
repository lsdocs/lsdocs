"""A renderer of two formats, for the end-to-end tests of `--format`: `text`,
each page's source path in a `.txt` file, with a warning about `index.md`, and
`broken`, which fails on every page. It uses no lsdocs SDK, as
examples/plugins/txt-parser."""

import os
import sys
from typing import Any

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, "..", "..", "..", "..", "examples", "plugins", "txt-parser"))

import txt_parser  # noqa: E402


def handle(method: str, params: list[Any]) -> Any:
    if method == "initialize":
        return {
            "protocol_version": txt_parser.PROTOCOL_VERSION,
            "plugin": {"name": "renders-formats", "version": "1.0.0"},
            "capabilities": {
                "render": {"formats": [{"name": "text"}, {"name": "broken"}]},
            },
        }
    if method == "render":
        source = params[0]["document"]["source"]
        if params[0]["format"]["name"] == "broken":
            raise KeyError(method)
        result: dict[str, Any] = {
            "output": f"{source}\n".encode(),
            "extension": "txt",
        }
        if source == "index.md":
            result["diagnostics"] = [{"severity": "warning", "message": "plain text only"}]
        return result
    if method == "shutdown":
        return None
    raise KeyError(method)


txt_parser.handle = handle

if __name__ == "__main__":
    txt_parser.main()
