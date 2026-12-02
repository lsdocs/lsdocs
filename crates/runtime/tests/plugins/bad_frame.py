"""The txt parser of examples/plugins/txt-parser, but asked to parse, it
writes a frame header longer than any host accepts and stays running: a
plugin whose connection breaks while its process is still alive."""

import os
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, "..", "..", "..", "..", "examples", "plugins", "txt-parser"))

import txt_parser  # noqa: E402

_handle = txt_parser.handle


def handle(method: str, params: list):
    if method == "parse":
        sys.__stdout__.buffer.write(b"\xff\xff\xff\xff")
        sys.__stdout__.buffer.flush()
        time.sleep(30)
    return _handle(method, params)


txt_parser.handle = handle

if __name__ == "__main__":
    txt_parser.main()
