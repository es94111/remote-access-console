#!/usr/bin/env python3
"""設備管理 CLI（對齊 RustDesk Server Pro 的 devices.py）。

用法：
  python devices.py --url http://host:21114 --token <API_TOKEN> list [--q keyword] [--status 1|0]
  python devices.py ... view --guid <guid>
  python devices.py ... delete --guid <guid>
  python devices.py ... enable --guid <guid>
  python devices.py ... disable --guid <guid>
  python devices.py ... group --guid <guid> --group <dg_guid|dg_name>   # 空 = 移除群組
  python devices.py ... history --guid <guid>
  python devices.py ... assign --id <rustdesk_id> [--user <user_name>] [--strategy <name>] [--device-group <name>] [--note ...]
"""

import argparse
import sys
import urllib.parse
from urllib.parse import quote

from lib import CliError, add_common_args, find_guid, out_json, request, require_token


def api(args, path, method="GET", body=None):
    return request(args.url, args.token, path, method, body)


def cmd_list(args):
    require_token(args)
    params = ""
    if args.q:
        params = urllib.parse.urlencode({"q": args.q})
    path = "/api/devices" + (f"?{params}" if params else "")
    data = api(args, path)
    devices = data.get("devices", []) if isinstance(data, dict) else data
    for d in devices if isinstance(devices, list) else []:
        status = "啟用" if d.get("status", 1) == 1 else "停用"
        online = "在線" if d.get("last_online") else "離線"
        print(f"{d.get('guid')}\t{d.get('name') or ''}\t{d.get('os') or ''}\t"
              f"{d.get('device_group_name') or ''}\t{status}\t{online}")


def cmd_view(args):
    require_token(args)
    data = api(args, "/api/devices")
    devices = data.get("devices", []) if isinstance(data, dict) else data
    for d in devices if isinstance(devices, list) else []:
        if d.get("guid") == args.guid:
            out_json(d, args)
            return
    raise CliError(f"找不到設備 {args.guid}")


def cmd_delete(args):
    require_token(args)
    out_json(api(args, f"/api/devices/{quote(args.guid, safe="")}", "DELETE"), args)


def cmd_enable(args, enabled):
    require_token(args)
    action = "enable" if enabled else "disable"
    out_json(api(args, f"/api/devices/{quote(args.guid, safe="")}/{action}", "POST"), args)


def cmd_group(args):
    require_token(args)
    gid = ""
    if args.group:
        data = api(args, "/api/admin/groups/devices")
        gid = find_guid(data if isinstance(data, list) else [], "設備群組", args.group)
    out_json(api(args, f"/api/devices/{quote(args.guid, safe="")}/group", "POST", {"device_group_guid": gid}), args)


def cmd_history(args):
    require_token(args)
    out_json(api(args, f"/api/devices/{quote(args.guid, safe="")}/history"), args)


def cmd_assign(args):
    """對應官方 `rustdesk.exe --assign`，經 /api/devices/cli。"""
    require_token(args)
    if not args.id:
        raise CliError("assign 需要 --id（RustDesk ID）")
    body = {"id": args.id}
    if args.user:
        body["user_name"] = args.user
    if args.strategy:
        body["strategy_name"] = args.strategy
    if args.device_group:
        body["device_group_name"] = args.device_group
    if args.note:
        body["note"] = args.note
    out_json(api(args, "/api/devices/cli", "POST", body), args)


def main():
    p = argparse.ArgumentParser(description="RustDesk Server 設備管理 CLI")
    add_common_args(p)
    sub = p.add_subparsers(dest="cmd", required=True)

    sp = sub.add_parser("list"); sp.add_argument("--q"); sp.set_defaults(fn=cmd_list)
    sp = sub.add_parser("view"); sp.add_argument("--guid", required=True); sp.set_defaults(fn=cmd_view)
    sp = sub.add_parser("delete"); sp.add_argument("--guid", required=True); sp.set_defaults(fn=cmd_delete)
    sp = sub.add_parser("enable"); sp.add_argument("--guid", required=True); sp.set_defaults(fn=lambda a: cmd_enable(a, True))
    sp = sub.add_parser("disable"); sp.add_argument("--guid", required=True); sp.set_defaults(fn=lambda a: cmd_enable(a, False))
    sp = sub.add_parser("group"); sp.add_argument("--guid", required=True); sp.add_argument("--group", default=""); sp.set_defaults(fn=cmd_group)
    sp = sub.add_parser("history"); sp.add_argument("--guid", required=True); sp.set_defaults(fn=cmd_history)
    sp = sub.add_parser("assign"); sp.add_argument("--id", required=True); sp.add_argument("--user"); sp.add_argument("--strategy"); sp.add_argument("--device-group", dest="device_group"); sp.add_argument("--note"); sp.set_defaults(fn=cmd_assign)

    args = p.parse_args()
    try:
        args.fn(args)
    except CliError as e:
        print(f"錯誤：{e}", file=sys.stderr)
        sys.exit(1)


if __name__ == "__main__":
    main()
