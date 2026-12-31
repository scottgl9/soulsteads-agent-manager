"""Publish session metadata using the Hermes read-only persistence interface.

Run with the Python interpreter from the Hermes installation. No Manager
modules, Harness, model calls, terminal scraping or database migrations.
"""
import argparse
import json
import os
from pathlib import Path
import re
import stat
import sys
import tempfile
import time


def project(entries, agent):
    items, events = [], []
    metrics = {"Sessions shown": len(entries), "Unread": 0}
    for entry in entries:
        row = entry.as_list_row()
        sid = str(row["id"])
        started, ended = row["started_at"], row.get("ended_at")
        state = "Ended" if ended is not None else "Open"
        if entry.unread:
            metrics["Unread"] += 1
            state += " · Unread"
        summary = [str(row.get("model") or "Model unknown")[:100]]
        for name, label in (("message_count", "messages"), ("tool_call_count", "tool calls"),
                            ("api_call_count", "requests"), ("input_tokens", "input tokens"),
                            ("output_tokens", "output tokens")):
            value = row.get(name)
            if type(value) is int and value >= 0:
                summary.append(f"{value} {label}")
        for name, label in (("actual_cost_usd", "billed"), ("estimated_cost_usd", "estimated")):
            value = row.get(name)
            if type(value) in (float, int) and value >= 0:
                summary.append(f"${value:.6f} {label}")
                break
        items.append(dict(title=sid, session=sid, detail=" · ".join(summary), state=state))
        for when, verb in ((started, "started"), (ended, "ended")):
            if when is not None:
                events.append(dict(id=f"{sid}/{verb}", session=sid, at=int(when * 1000),
                                   title="Hermes session " + verb))
    return dict(version=1, publisher="hermes", agent=agent, observed=int(time.time() * 1000),
                items=items, events=events, metrics=metrics, period="Latest 20 visible sessions")


def snapshot(home, agent):
    from persistence_assembly import open_persistence_reader
    from persistence.conversation.sessions import SessionQuery, SessionWindow
    with open_persistence_reader(home, patience_s=1, record_init_error=False) as db:
        rows = db.sessions.list_sessions(SessionQuery(), SessionWindow(limit=20),
                                         compact_rows=True, include_preview=False)
        return project(rows, agent)


def publish(path, data):
    directory = path.parent.lstat()
    if (not stat.S_ISDIR(directory.st_mode) or directory.st_uid != os.getuid()
            or directory.st_mode & 0o077):
        raise ValueError("Use a private output directory")
    if path.is_symlink():
        raise ValueError("Use a dedicated report file")
    if path.exists():
        info = path.lstat()
        if (not stat.S_ISREG(info.st_mode) or info.st_size > 1024 * 1024
                or info.st_uid != os.getuid() or info.st_mode & 0o077):
            raise ValueError("Use an owned private report file")
        previous = json.loads(path.read_bytes())
        if previous.get("publisher") != "hermes" or previous.get("agent") != data["agent"]:
            raise ValueError("Refusing to replace an unrelated file")
    with tempfile.NamedTemporaryFile(mode="w", dir=path.parent, delete=False) as output:
        tmp = Path(output.name)
        try:
            json.dump(data, output, allow_nan=False)
            output.close()
            tmp.replace(path)
        finally:
            tmp.unlink(missing_ok=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("home", type=Path, help="Existing Hermes profile home")
    parser.add_argument("agent", help="Exact target ID for the report registration")
    parser.add_argument("output", type=Path, help="Dedicated .json file outside the profile")
    parser.add_argument("--interval", type=int, help="Period in seconds, 15 to 60. Default runs once")
    args = parser.parse_args()
    if not re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9._-]{0,63}", args.agent):
        parser.error("Expected a simple agent ID")
    if args.interval is not None and not 15 <= args.interval <= 60:
        parser.error("Interval must be 15 to 60 seconds")
    if not args.home.is_dir() or args.output.suffix != ".json" or args.output.resolve().is_relative_to(args.home.resolve()):
        parser.error("Choose an existing profile and a dedicated .json output outside it")
    os.umask(0o077)
    while True:
        try:
            publish(args.output, snapshot(args.home.resolve(), args.agent))
        except Exception:
            print("Unable to update the report. Check the Hermes environment, profile and output directory.",
                  file=sys.stderr)
            if args.interval is None:
                return 1
        if args.interval is None:
            return 0
        time.sleep(args.interval)


if __name__ == "__main__":
    try:
        sys.exit(main())
    except KeyboardInterrupt:
        pass
