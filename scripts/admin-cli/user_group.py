#!/usr/bin/env python3
"""使用者群組管理 CLI（對齊 RustDesk Server Pro 的 user_group.py）。

用法：
  python user_group.py --url http://host:21114 --token <API_TOKEN> list
  python user_group.py ... add --name "業務部" [--note "..."]
  python user_group.py ... delete --guid <guid>|<name>
  python user_group.py ... access add --from <g1> --to <g2>
  python user_group.py ... access list
  python user_group.py ... access remove --from <g1> --to <g2>
"""

import argparse
import sys
from urllib.parse import quote

from lib import CliError, add_common_args, find_guid, out_json, request, require_token


def api(args, path, method="GET", body=None):
    return request(args.url, args.token, path, method, body)


def cmd_list(args):
    require_token(args)
    data = api(args, "/api/admin/groups/users")
    for g in data if isinstance(data, list) else []:
        print(f"{g.get('guid')}\t{g.get('name')}\t{g.get('note') or ''}\t成員 {g.get('member_count', 0)}")


def cmd_add(args):
    require_token(args)
    if not args.name:
        raise CliError("add 需要 --name")
    out_json(api(args, "/api/admin/groups/users", "POST", {"name": args.name, "note": args.note or ""}), args)


def cmd_delete(args):
    require_token(args)
    data = api(args, "/api/admin/groups/users")
    gid = find_guid(data if isinstance(data, list) else [], "使用者群組", args.name)
    out_json(api(args, f"/api/admin/groups/users/{quote(gid, safe="")}", "DELETE"), args)


def cmd_access_list(args):
    require_token(args)
    out_json(api(args, "/api/admin/groups/access"), args)


def cmd_access_add(args):
    require_token(args)
    out_json(api(args, "/api/admin/groups/access", "POST", {
        "from_group_guid": args.from_guid,
        "to_group_guid": args.to_guid,
    }), args)


def cmd_access_remove(args):
    require_token(args)
    out_json(api(args, "/api/admin/groups/access", "DELETE", {
        "from_group_guid": args.from_guid,
        "to_group_guid": args.to_guid,
    }), args)


def main():
    p = argparse.ArgumentParser(description="RustDesk Server 使用者群組管理 CLI")
    add_common_args(p)
    sub = p.add_subparsers(dest="cmd", required=True)

    sub.add_parser("list").set_defaults(fn=cmd_list)
    sp = sub.add_parser("add"); sp.add_argument("--name", required=True); sp.add_argument("--note"); sp.set_defaults(fn=cmd_add)
    sp = sub.add_parser("delete"); sp.add_argument("--name", required=True); sp.set_defaults(fn=cmd_delete)
    sp = sub.add_parser("access", help="跨群組存取規則").set_defaults(fn=lambda a: print("access 需要子指令：list / add / remove"))
    sp2 = sub.add_parser("access-list"); sp2.set_defaults(fn=cmd_access_list)
    sp2 = sub.add_parser("access-add"); sp2.add_argument("--from", dest="from_guid", required=True); sp2.add_argument("--to", dest="to_guid", required=True); sp2.set_defaults(fn=cmd_access_add)
    sp2 = sub.add_parser("access-remove"); sp2.add_argument("--from", dest="from_guid", required=True); sp2.add_argument("--to", dest="to_guid", required=True); sp2.set_defaults(fn=cmd_access_remove)

    args = p.parse_args()
    try:
        args.fn(args)
    except CliError as e:
        print(f"錯誤：{e}", file=sys.stderr)
        sys.exit(1)


if __name__ == "__main__":
    main()
