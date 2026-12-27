"""A plugin with one document hook, for the host's tests of what a build
does when a hook fails while other requests are in flight. Standard-library
Python, on the codec of examples/plugins/txt-parser.

    hook_plugin.py <id> slow           sleeps 0.3 s per request, answers late
    hook_plugin.py <id> fail <marker>  fails if the file <marker> exists
                                       (removing it), else answers at once
    hook_plugin.py <id> old-stage      declares its hook in `structure`, a
                                       stage name from before 1.0-rc.4

It handles one request at a time and ignores `$/cancel`, so requests the
host gave up on are still answered, after it moved on.
"""

import os
import sys
import time
from typing import Any

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, "..", "..", "..", "..", "examples", "plugins", "txt-parser"))

import txt_parser  # noqa: E402

HOOK, MODE = sys.argv[1], sys.argv[2]
MARKER = sys.argv[3] if len(sys.argv) > 3 else None


class Failed(Exception):
    pass


def handle(method: str, params: list[Any]) -> Any:
    if method == "initialize":
        return {
            "protocol_version": txt_parser.PROTOCOL_VERSION,
            "plugin": {"name": HOOK, "version": "1.0.0"},
            "capabilities": {
                "hooks": [
                    {
                        "id": HOOK,
                        "scope": "document",
                        "stage": "structure" if MODE == "old-stage" else "edit",
                        "reads": [{"metadata": "title"}],
                        "writes": [{"metadata": HOOK}],
                    }
                ],
                "max_concurrency": 8,
            },
        }
    if method == "hook/document":
        source = params[0]["document"]["source"]
        if MODE == "slow":
            time.sleep(0.3)
        elif MARKER and os.path.exists(MARKER):
            os.remove(MARKER)
            raise Failed()
        return {
            "metadata": {HOOK: source},
            "diagnostics": [{"severity": "info", "message": f"{HOOK} {source}"}],
        }
    if method == "shutdown":
        return None
    raise KeyError(method)


def main() -> None:
    stdin, stdout = sys.stdin.buffer, sys.stdout.buffer
    sys.stdout = sys.stderr
    while (message := txt_parser.read_message(stdin)) is not None:
        if message[0] == 0:
            _, msgid, method, params = message
            try:
                reply = [1, msgid, None, handle(method, params)]
            except Failed:
                reply = [1, msgid, {"code": -32603, "message": "boom"}, None]
            except KeyError:
                reply = [1, msgid, {"code": -32601, "message": f"no handler for `{method}`"}, None]
            txt_parser.write_message(stdout, reply)
        elif message[0] == 2 and message[1] == "exit":
            break


if __name__ == "__main__":
    main()
