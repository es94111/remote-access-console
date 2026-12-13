#!/usr/bin/env python3
"""策略管理 CLI（對齊 RustDesk Server Pro 的 strategies.py）。

用法：
  python strategies.py --url http://host:21114 --token <API_TOKEN> list
  python strategies.py ... add --name "辦公室" [--enabled] [--settings '{"key":"value"}']
  python strategies.py ... update --guid <guid> [--name ...] [--enabled|--disabled] [--settings ...]
  python strategies.py ... delete --guid <guid>
  python strategies.py ... assign --guid <strategy_guid> --type user|device|device_group --target <guid>
  python strategies.py ... unassign --guid <strategy_guid> --type user|device|device_group --target <guid>
  python strategies.py ... assignments --guid <strategy_guid>
  python strategies.py ... duplicate --guid <strategy_guid> [--name <new_name>]
  python strategies.py ... catalog
"""

import argparse
import sys
from urllib.parse import quote

from lib import CliError, add_common_args, out_json, request, require_token


def api(args, path, method="GET", body=None):
    return request(args.url, args.token, path, method, body)


def cmd_list(args):
    require_token(args)
    data = api(args, "/api/admin/strategies")
    for s in data if isinstance(data, list) else []:
        state = "啟用" if s.get("enabled") else "停用"
        print(f"{s.get('guid')}\t{s.get('name')}\t{state}\t{s.get('settings') or '{}'}")


def cmd_add(args):
    require_token(args)
    if not args.name:
        raise CliError("add 需要 --name")
    out_json(api(args, "/api/admin/strategies", "POST", {
        "name": args.name,
        "enabled": bool(args.enabled),
        "settings": args.settings or "{}",
    }), args)


def cmd_update(args):
    require_token(args)
    body = {}
    if args.name is not None:
        body["name"] = args.name
    if args.enabled or args.disabled:
        body["enabled"] = bool(args.enabled)
    if args.settings is not None:
        body["settings"] = args.settings
    out_json(api(args, f"/api/admin/strategies/{quote(args.guid, safe="")}", "PUT", body), args)


def cmd_delete(args):
    require_token(args)
    out_json(api(args, f"/api/admin/strategies/{quote(args.guid, safe="")}", "DELETE"), args)


def cmd_assign(args, assign):
    require_token(args)
    method = "POST" if assign else "DELETE"
    out_json(api(args, f"/api/admin/strategies/{quote(args.guid, safe="")}/assign", method, {
        "target_type": args.type,
        "target_guid": args.target,
    }), args)


def cmd_assignments(args):
    require_token(args)
    out_json(api(args, f"/api/admin/strategies/{quote(args.guid, safe="")}/assignments"), args)


def cmd_duplicate(args):
    require_token(args)
    out_json(api(args, f"/api/admin/strategies/{quote(args.guid, safe="")}/duplicate", "POST", {"name": args.name or ""}), args)


def cmd_catalog(args):
    require_token(args)
    out_json(api(args, "/api/admin/strategies/catalog"), args)


def main():
    p = argparse.ArgumentParser(description="RustDesk Server 策略管理 CLI")
    add_common_args(p)
    sub = p.add_subparsers(dest="cmd", required=True)

    sub.add_parser("list").set_defaults(fn=cmd_list)
    sp = sub.add_parser("add"); sp.add_argument("--name", required=True); sp.add_argument("--enabled", action="store_true"); sp.add_argument("--settings"); sp.set_defaults(fn=cmd_add)
    sp = sub.add_parser("update"); sp.add_argument("--guid", required=True); sp.add_argument("--name"); sp.add_argument("--enabled", action="store_true"); sp.add_argument("--disabled", action="store_true"); sp.add_argument("--settings"); sp.set_defaults(fn=cmd_update)
    sp = sub.add_parser("delete"); sp.add_argument("--guid", required=True); sp.set_defaults(fn=cmd_delete)
    sp = sub.add_parser("assign"); sp.add_argument("--guid", required=True); sp.add_argument("--type", choices=["user", "device", "device_group"], required=True); sp.add_argument("--target", required=True); sp.set_defaults(fn=lambda a: cmd_assign(a, True))
    sp = sub.add_parser("unassign"); sp.add_argument("--guid", required=True); sp.add_argument("--type", choices=["user", "device", "device_group"], required=True); sp.add_argument("--target", required=True); sp.set_defaults(fn=lambda a: cmd_assign(a, False))
    sp = sub.add_parser("assignments"); sp.add_argument("--guid", required=True); sp.set_defaults(fn=cmd_assignments)
    sp = sub.add_parser("duplicate"); sp.add_argument("--guid", required=True); sp.add_argument("--name"); sp.set_defaults(fn=cmd_duplicate)
    sub.add_parser("catalog").set_defaults(fn=cmd_catalog)

    args = p.parse_args()
    try:
        args.fn(args)
    except CliError as e:
        print(f"錯誤：{e}", file=sys.stderr)
        sys.exit(1)


if __name__ == "__main__":
    main()
