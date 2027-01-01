"""Reconcile Model Router terminal events and normalized USD charge receipts."""
import argparse
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import re
import stat
import sys
import time

from report_file import publish


TERMINAL = {"request body completed", "request stream failed",
            "request body cancelled", "request handler cancelled"}
ID = re.compile(r"[A-Za-z0-9][A-Za-z0-9._-]{0,63}")
REQUEST = re.compile(r"[a-f0-9]{32}")
MAX_LINES = 250_000
MAX_BYTES = 128 * 1024 * 1024
MAX_LINE = 65536


def timestamp(value):
    if not isinstance(value, str) or "T" not in value:
        raise ValueError("Expected ISO timestamp")
    value = datetime.fromisoformat(value.replace("Z", "+00:00"))
    if value.tzinfo is None:
        raise ValueError("Expected a timezone")
    try:
        return value.astimezone(timezone.utc)
    except OverflowError as error:
        raise ValueError("Timestamp outside date range") from error


def unique(pairs):
    row = dict(pairs)
    if len(row) != len(pairs):
        raise ValueError("Duplicate JSON key")
    return row


def invalid_number(_):
    raise ValueError("Invalid JSON number")


def records(paths):
    remaining = MAX_BYTES
    lines = MAX_LINES
    for path in paths:
        with os.fdopen(os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK), "rb") as stream:
            info = os.fstat(stream.fileno())
            if not stat.S_ISREG(info.st_mode) or info.st_size > remaining:
                raise ValueError("Expected bounded regular files")
            while raw := stream.readline(MAX_LINE + 1):
                remaining -= len(raw)
                lines -= 1
                if remaining < 0 or lines < 0 or len(raw) > MAX_LINE:
                    raise ValueError("Input limit exceeded")
                if raw.strip():
                    row = json.loads(raw, object_pairs_hook=unique, parse_constant=invalid_number)
                    if not isinstance(row, dict):
                        raise ValueError("Expected an object")
                    yield row


def terminal(event):
    fields = event.get("fields")
    if not isinstance(fields, dict) or fields.get("message") not in TERMINAL:
        return None
    spans = event.get("spans", [])[:32] + [event.get("span")]
    span = next((s for s in reversed(spans) if isinstance(s, dict) and "request_id" in s), {})
    if span.get("endpoint") == "other":
        return None
    key = span.get("request_id")
    if not isinstance(key, str) or not REQUEST.fullmatch(key):
        raise ValueError("Missing correlation ID")
    tokens = fields.get("total_tokens")
    if tokens is not None and (type(tokens) is not int or not 0 <= tokens <= 10**9):
        raise ValueError("Invalid token count")
    workload = fields.get("class")
    if not isinstance(workload, str) or not workload:
        raise ValueError("Missing workload class")
    return key, (timestamp(event["timestamp"]), workload, tokens, fields["message"])


def dollars(micro):
    return f"${micro // 1_000_000}.{micro % 1_000_000:06d}"


def reconcile(agent, events, receipts, since, until, workload=None):
    if since >= until or until > datetime.now(timezone.utc):
        raise ValueError("Use a completed time window")
    requests = {}
    for event in events:
        result = terminal(event)
        if result is None:
            continue
        key, record = result
        if requests.setdefault(key, record) != record:
            raise ValueError("Conflicting final observations")
    window = {key: record[2] for key, record in requests.items()
              if since <= record[0] < until and (workload is None or record[1] == workload)}
    charges = {}
    for receipt in receipts:
        if set(receipt) != {"agent", "request_id", "cost_microusd"} or receipt["agent"] != agent:
            raise ValueError("Invalid billing scope or fields")
        key, value = receipt["request_id"], receipt["cost_microusd"]
        if (not isinstance(key, str) or not REQUEST.fullmatch(key) or type(value) is not int
                or not 0 <= value <= 10**12):
            raise ValueError("Invalid charge")
        if charges.setdefault(key, value) != value:
            raise ValueError("Conflicting charges")
    matched = charges.keys() & window.keys()
    amount = dollars(sum(charges[key] for key in matched)) if matched else "Unknown"
    tokens = [v for v in window.values() if v is not None]
    complete = bool(matched) and len(matched) == len(window) == len(charges)
    metrics = {
        "Reconciled spend (USD)": amount if complete else "Unknown",
        "Matched charges (USD)": amount,
        "Receipts / final requests": f"{len(matched)} / {len(window)}",
        "Requests missing receipts": len(window) - len(matched),
        "Unmatched receipts": len(charges) - len(matched),
        "Reported tokens": sum(tokens) if tokens else "Unknown",
        "Token samples": len(tokens),
    }
    return dict(version=1, publisher="router-billing", agent=agent, observed=int(time.time() * 1000),
                period=f"{since.isoformat()} to {until.isoformat()} (end excluded)", metrics=metrics)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("agent")
    parser.add_argument("output", type=Path)
    parser.add_argument("--audit", type=Path, action="append", required=True)
    parser.add_argument("--receipts", type=Path, action="append", required=True)
    parser.add_argument("--since", type=timestamp, required=True)
    parser.add_argument("--until", type=timestamp, required=True)
    scope = parser.add_mutually_exclusive_group(required=True)
    scope.add_argument("--dedicated", action="store_true", help="Input belongs entirely to this agent")
    scope.add_argument("--class", dest="workload", help="Exact Router workload class dedicated to this agent")
    parser.add_argument("--interval", type=int, help="Recheck files every 15 to 60 seconds")
    args = parser.parse_args()
    if (not ID.fullmatch(args.agent) or args.output.suffix != ".json"
            or args.workload is not None and (not ID.fullmatch(args.workload) or args.workload == "unknown")
            or args.interval is not None and not 15 <= args.interval <= 60):
        parser.error("Check agent, workload class, .json destination and interval")
    os.umask(0o077)
    while True:
        try:
            report = reconcile(args.agent, records(args.audit), records(args.receipts),
                               args.since, args.until, args.workload)
            publish(args.output, report)
        except (OSError, KeyError, TypeError, ValueError, AttributeError, RecursionError, OverflowError):
            print("Cannot reconcile billing. Check the files, period, agent and conflicting records.",
                  file=sys.stderr)
            return 1
        if args.interval is None:
            return 0
        time.sleep(args.interval)


if __name__ == "__main__":
    try:
        sys.exit(main())
    except KeyboardInterrupt:
        pass
