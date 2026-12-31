#!/usr/bin/env python3
"""Synthetic user unit for tests/team-browser.cjs only."""
from pathlib import Path
import os
import sys
import uuid

root = Path(os.environ["TEAM_TEST_HOME"])
args = sys.argv[1:]
assert args[:3] == ["--user", "--no-pager", "--no-ask-password"]
assert args[-2:] == ["--", "team-test.service"]
state = root / "running"
if args[3] == "show":
    running = state.exists()
    print("Id=team-test.service\nLoadState=loaded")
    print("ActiveState=active\nSubState=running\nMainPID=42" if running else
          "ActiveState=inactive\nSubState=dead\nMainPID=0")
    print("NRestarts=0\nInvocationID=" + (state.read_text() if running else ""))
else:
    assert args[3] in ("start", "stop", "restart")
    with (root / "actions").open("a") as log:
        print(args[3], file=log)
    if args[3] == "stop":
        state.unlink()
    else:
        state.write_text(uuid.uuid4().hex)
