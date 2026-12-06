#!/usr/bin/env python3
"""Print one desktop-style line per hook event."""

import json
import sys


def main() -> int:
    for raw in sys.stdin:
        text = raw.strip()
        if not text:
            continue
        try:
            event = json.loads(text)
        except json.JSONDecodeError:
            print("notify: unreadable event", flush=True)
            continue
        state = event.get("to_state") or "event"
        node = event.get("node") or ""
        print(f"notify: {state} {node}".rstrip(), flush=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
