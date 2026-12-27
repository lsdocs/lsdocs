"""The txt parser of examples/plugins/txt-parser, but it exits with status 3
when asked to parse text containing `EXIT 3`, or once when the file named by
its first argument exists (it is removed first):
a plugin that dies mid-build, for the end-to-end tests of what lsdocs does
then."""

import os
import sys
from typing import Any

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, "..", "..", "..", "..", "examples", "plugins", "txt-parser"))

import txt_parser  # noqa: E402

_parse = txt_parser.parse


def parse(source: str, text: str) -> dict[str, Any]:
    if "EXIT 3" in text:
        os._exit(3)
    if len(sys.argv) > 1 and os.path.exists(sys.argv[1]):
        os.remove(sys.argv[1])
        os._exit(3)
    return _parse(source, text)


txt_parser.parse = parse

if __name__ == "__main__":
    txt_parser.main()
