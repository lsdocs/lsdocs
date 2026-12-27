"""A plugin that generates the page `made.md`, whose directives document one
function by hand and place `geo.area`, for the end-to-end tests of the API
plugins. It uses no lsdocs SDK, as examples/plugins/txt-parser."""

import os
import sys
from typing import Any

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, "..", "..", "..", "..", "examples", "plugins", "txt-parser"))

import txt_parser  # noqa: E402


def directive(name: str, argument: str) -> dict[str, Any]:
    return {"type": "directive", "name": name, "argument": argument, "children": []}


def handle(method: str, params: list[Any]) -> Any:
    if method == "initialize":
        return {
            "protocol_version": txt_parser.PROTOCOL_VERSION,
            "plugin": {"name": "generates-api-page", "version": "1.0.0"},
            "capabilities": {
                "hooks": [
                    {
                        "id": "pages",
                        "scope": "project",
                        "stage": "generate",
                        "reads": [],
                        "writes": [{"documents": {}}],
                    }
                ],
            },
        }
    if method == "hook/project":
        children = [
            directive("py:function", "by_hand(x)"),
            directive("py:auto-function", "geo.area"),
        ]
        page = {"source": "made.md", "metadata": {"title": "Made"}, "children": children}
        return {"documents": [page]}
    if method == "shutdown":
        return None
    raise KeyError(method)


txt_parser.handle = handle

if __name__ == "__main__":
    txt_parser.main()
