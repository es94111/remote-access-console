#!/usr/bin/env python3
"""設備群組管理 CLI（對齊 RustDesk Server Pro 的 device_group.py）。

用法：
  python device_group.py --url http://host:21114 --token <API_TOKEN> list
  python device_group.py ... add --name "機房" [--note "..."] [--relay-region TW]
  python device_group.py ... update --name <guid|name> [--note ...] [--relay-region ...]
  python device_group.py ... delete --name <guid|name>
  python device_group.py ... access add --group <dg_guid> --type user|group --target <guid>
  python device_group.py ... access list
"""

import argparse
import sys
from urllib.parse import quote

from lib import CliError, add_common_args, find_guid, out_json, request, require_token


def api(args, path, method="GET", body=None):
    return request(args.url, args.token, path, method, body)


def cmd_list(args):
    require_token(args)
    data = api(args, "/api/admin/groups/devices")
    for g in data if isinstance(data, list) else []:
        region = g.get("relay_region") or "-"
        print(f"{g.get('guid')}\t{g.get('name')}\t{g.get('note') or ''}\t設備 {g.get('device_count', 0)}\t區域 {region}")


def _body(args):
    body = {"name": args.name or "", "note": args.note if args.note is not None else "",
            "relay_region": args.relay_region if args.relay_region is not None else ""}
    return body


def cmd_add(args):
    require_token(args)
    if not args.name:
        raise CliError("add 需要 --name")
    out_json(api(args, "/api/admin/groups/devices", "POST", {
        "name": args.name, "note": args.note or "", "relay_region": args.relay_region or "",
    }), args)


def cmd_update(args):
    require_token(args)
    data = api(args, "/api/admin/groups/devices")
    gid = find_guid(data if isinstance(data, list) else [], "設備群組", args.guid)
    body = {}
    if args.name is not None:
        body["name"] = args.name
    if args.note is not None:
        body["note"] = args.note
    if args.relay_region is not None:
        body["relay_region"] = args.relay_region
    # 後端 PUT 以 CreateGroupReq 收，需完整欄位
    base = _body(args)
    body = {**base, **body}
    out_json(api(args, f"/api/admin/groups/devices/{quote(gid, safe="")}", "PUT", body), args)


def cmd_delete(args):
    require_token(args)
    data = api(args, "/api/admin/groups/devices")
    gid = find_guid(data if isinstance(data, list) else [], "設備群組", args.guid)
    out_json(api(args, f"/api/admin/groups/devices/{quote(gid, safe="")}", "DELETE"), args)


def cmd_access_list(args):
    require_token(args)
    out_json(api(args, "/api/admin/groups/device-access"), args)


def cmd_access_add(args):
    require_token(args)
    out_json(api(args, "/api/admin/groups/device-access", "POST", {
        "device_group_guid": args.group,
        "target_type": args.type,
        "target_guid": args.target,
    }), args)


def cmd_access_remove(args):
    require_token(args)
    out_json(api(args, "/api/admin/groups/device-access", "DELETE", {
        "device_group_guid": args.group,
        "target_type": args.type,
        "target_guid": args.target,
    }), args)


def main():
    p = argparse.ArgumentParser(description="RustDesk Server 設備群組管理 CLI")
    add_common_args(p)
    sub = p.add_subparsers(dest="cmd", required=True)

    sub.add_parser("list").set_defaults(fn=cmd_list)
    sp = sub.add_parser("add"); sp.add_argument("--name", required=True); sp.add_argument("--note"); sp.add_argument("--relay-region", dest="relay_region"); sp.set_defaults(fn=cmd_add)
    sp = sub.add_parser("update"); sp.add_argument("--guid", required=True); sp.add_argument("--name"); sp.add_argument("--note"); sp.add_argument("--relay-region", dest="relay_region"); sp.set_defaults(fn=cmd_update)
    sp = sub.add_parser("delete"); sp.add_argument("--guid", required=True); sp.set_defaults(fn=cmd_delete)
    sub.add_parser("access-list").set_defaults(fn=cmd_access_list)
    sp = sub.add_parser("access-add"); sp.add_argument("--group", required=True); sp.add_argument("--type", choices=["user", "group"], required=True); sp.add_argument("--target", required=True); sp.set_defaults(fn=cmd_access_add)
    sp = sub.add_parser("access-remove"); sp.add_argument("--group", required=True); sp.add_argument("--type", choices=["user", "group"], required=True); sp.add_argument("--target", required=True); sp.set_defaults(fn=cmd_access_remove)

    args = p.parse_args()
    try:
        args.fn(args)
    except CliError as e:
        print(f"錯誤：{e}", file=sys.stderr)
        sys.exit(1)


if __name__ == "__main__":
    main()
