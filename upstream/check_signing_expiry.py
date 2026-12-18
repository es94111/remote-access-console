#!/usr/bin/env python3
"""Remind operators to renew using only the signing certificate's public NotAfter value."""

import argparse
from datetime import datetime, timezone
import re


def utc_expiry(value):
    if re.fullmatch(r"[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z", value):
        try:
            return datetime.fromisoformat(value)
        except ValueError:
            pass
    raise argparse.ArgumentTypeError("expected a valid UTC timestamp: YYYY-MM-DDTHH:MM:SSZ")


def nonnegative_days(value):
    try:
        days = int(value)
        if days >= 0:
            return days
    except ValueError:
        pass
    raise argparse.ArgumentTypeError("expected a nonnegative number of days")


def expiry_status(expires, now, warn_days):
    seconds_left = (expires - now).total_seconds()
    if seconds_left <= 0:
        return "EXPIRED"
    if seconds_left <= warn_days * 86400:
        return "RENEW"
    return "OK"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("not_after", type=utc_expiry, metavar="NOT_AFTER_UTC")
    parser.add_argument("--warn-days", type=nonnegative_days, default=30)
    args = parser.parse_args()
    status = expiry_status(args.not_after, datetime.now(timezone.utc), args.warn_days)
    expiry = args.not_after.isoformat().replace("+00:00", "Z")
    print(f"{status}: NotAfter={expiry}, warning window={args.warn_days} days")
    return 0 if status == "OK" else 1


if __name__ == "__main__":
    raise SystemExit(main())
