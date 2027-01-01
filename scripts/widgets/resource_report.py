"""Publish Linux cgroup v2 resource measurements for explicitly named services."""
import argparse
import os
from pathlib import Path
import re
import sys
import time

from report_file import publish


ID = re.compile(r"[a-zA-Z0-9][a-zA-Z0-9._-]{0,63}")


def groups(values, root=Path("/sys/fs/cgroup")):
    # The common root is intentional. Never add child usage to the parent
    # that already includes it, or silently count the same service twice.
    if not 1 <= len(values) <= 32 or not (root / "cgroup.controllers").is_file():
        raise ValueError("Expected one to 32 services on cgroup v2")
    paths = {}
    for value in values:
        name, _, location = value.partition("=")
        path = Path(location)
        if not ID.fullmatch(name) or name in paths or not path.is_absolute():
            raise ValueError("Expected unique name=/sys/fs/cgroup/... entries")
        path = path.resolve()
        if not path.is_relative_to(root):
            raise ValueError("Use paths within the cgroup v2 mount")
        if any(path.is_relative_to(old) or old.is_relative_to(path) for old in paths.values()):
            raise ValueError("Service groups must not overlap")
        paths[name] = path
    return paths


def counter(path, key=None):
    try:
        text = path.read_text()
        value = int(dict(line.split() for line in text.splitlines())[key] if key else text)
        return value if value >= 0 else None
    except (OSError, KeyError, ValueError):
        return None


def sample(paths):
    rows = {}
    for name, path in paths.items():
        try:
            before = path.stat()
            cpu = counter(path / "cpu.stat", "usage_usec")
            memory = counter(path / "memory.current")
            tasks = counter(path / "pids.current")
            if not os.path.samestat(before, path.stat()):
                continue
            rows[name] = (before.st_dev, before.st_ino), cpu, memory, tasks
        except OSError:
            continue
    return time.monotonic(), rows


def project(agent, paths, previous, current):
    elapsed = current[0] - previous[0]
    items = []
    cores, memory, tasks = [], [], []
    for name in paths:
        old = previous[1].get(name)
        row = current[1].get(name)
        if not row or row[1:] == (None, None, None):
            items.append(dict(title=name, state="Unavailable"))
            continue
        _, cpu, size, count = row
        detail = []
        if (elapsed > 0 and old and row[0] == old[0] and old[1] is not None
                and cpu is not None and cpu >= old[1]):
            usage = (cpu - old[1]) / 1_000_000 / elapsed
            cores.append(usage)
            detail.append(f"{usage:.3f} CPU cores")
        else:
            detail.append("CPU unknown")
        if size is not None:
            memory.append(size)
        if count is not None:
            tasks.append(count)
        detail.append("Memory unknown" if size is None else f"{size / 2**20:.1f} MiB")
        detail.append("Tasks unknown" if count is None else f"{count} tasks")
        items.append(dict(title=name, detail=" · ".join(detail)))
    metrics = {
        "Average CPU cores": f"{sum(cores):.3f}" if len(cores) == len(paths) else "Unknown",
        "Current memory (MiB)": f"{sum(memory) / 2**20:.1f}" if len(memory) == len(paths) else "Unknown",
        "Current tasks": sum(tasks) if len(tasks) == len(paths) else "Unknown",
    }
    return dict(version=1, publisher="cgroup-v2", agent=agent, observed=int(time.time() * 1000),
                items=items, metrics=metrics, period=f"CPU over {elapsed:.2f} s · memory and tasks at end")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("agent", help="Exact target ID for the report registration")
    parser.add_argument("output", type=Path, help="Dedicated private .json report")
    parser.add_argument("services", nargs="+", help="label=/sys/fs/cgroup/path")
    parser.add_argument("--interval", type=int, default=15, help="Sampling interval in seconds (1 to 60)")
    parser.add_argument("--once", action="store_true", help="Publish one interval and exit")
    args = parser.parse_args()
    if not ID.fullmatch(args.agent) or args.output.suffix != ".json" or not 1 <= args.interval <= 60:
        parser.error("Check the agent ID, .json destination and interval")
    try:
        paths = groups(args.services)
    except (ValueError, OSError) as error:
        parser.error(str(error))
    os.umask(0o077)
    previous = sample(paths)
    while True:
        time.sleep(args.interval)
        current = sample(paths)
        try:
            publish(args.output, project(args.agent, paths, previous, current))
        except (ValueError, OSError, AttributeError):
            print("Unable to update the private resource report. Check the destination.", file=sys.stderr)
            return 1
        if args.once:
            return 0
        previous = current


if __name__ == "__main__":
    try:
        sys.exit(main())
    except KeyboardInterrupt:
        pass
