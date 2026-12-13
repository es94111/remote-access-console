#!/usr/bin/env python3
"""共享通訊錄管理 CLI（對齊 RustDesk Server Pro 的 ab.py）。

用法：
  python ab.py --url http://host:21114 --token <API_TOKEN> list
  python ab.py ... share --guid <ab_guid> --type user|group|everyone --target <user_guid|group_guid> [--perm read|write|control]
  python ab.py ... unshare --guid <ab_guid> --type user|group|everyone [--target <user_guid|group_guid>]
  python ab.py ... permissions --guid <ab_guid>
  python ab.py ... password --guid <ab_guid> --password <pwd>    # 空 = 清除
"""

import argparse
import sys
from urllib.parse import quote

from lib import CliError, add_common_args, out_json, request, require_token


def api(args, path, method="GET", body=None):
    return request(args.url, args.token, path, method, body)


def cmd_list(args):
    require_token(args)
    data = api(args, "/api/admin/ab/all")
    for a in data if isinstance(data, list) else []:
        shared = "共享" if a.get("is_shared") else "個人"
        print(f"{a.get('guid')}\t{a.get('name')}\t{shared}")


def cmd_share(args):
    require_token(args)
    if not args.guid or not args.type or not args.target:
        raise CliError("share 需要 --guid、--type 與 --target")
    out_json(api(args, f"/api/admin/ab/{quote(args.guid, safe="")}/share", "POST", {
        "share_type": args.type,
        "target": args.target,
        "perm": args.perm or "read",
    }), args)


def cmd_unshare(args):
    require_token(args)
    if not args.guid or not args.type or not args.target:
        raise CliError("unshare 需要 --guid、--type 與 --target")
    out_json(api(args, f"/api/admin/ab/{quote(args.guid, safe="")}/unshare", "POST", {
        "share_type": args.type,
        "target": args.target,
        "perm": "",
    }), args)


def cmd_permissions(args):
    require_token(args)
    data = api(args, f"/api/admin/ab/{quote(args.guid, safe="")}/permissions")
    for p in data if isinstance(data, list) else []:
        print(f"{p.get('share_type')}\t{p.get('perm')}\t{p.get('target_name') or ''}\t{p.get('target_guid') or ''}")


def cmd_password(args):
    require_token(args)
    out_json(api(args, f"/api/admin/ab/{quote(args.guid, safe="")}/password", "POST", {"password": args.password or ""}), args)


def cmd_content(args):
    require_token(args)
    guid = quote(getattr(args, "guid", ""), safe="")
    path = f"/api/admin/ab/{guid}"
    method = "GET"
    body = None
    command = args.cmd
    if command in {"add-book", "rename-book"}:
        method = "POST" if command == "add-book" else "PATCH"
        if command == "add-book":
            path = "/api/admin/ab"
        body = {"name": args.name}
    elif command == "delete-book":
        method = "DELETE"
    elif command == "import-devices":
        path += "/peers/import"
        method = "POST"
        body = {"device_ids": args.device_ids}
    elif command in {"peers", "tags"}:
        path = f"/api/ab/{command}/{guid}"
    else:
        operation, item = command.split("-", 1)
        path = f"/api/ab/{item}/{guid}" if operation == "delete" else f"/api/ab/{item}/{operation}/{guid}"
        method = "DELETE" if operation == "delete" else "PUT" if operation == "rename" else "POST"
        if item == "peer":
            body = {"peer_id": args.id}
            if operation != "delete":
                body.update({key: value for key in ("alias", "note", "tags") if (value := getattr(args, key)) is not None})
        else:
            body = {"old": args.name, "new": args.new} if operation == "rename" else {"name": args.name}
            if operation in {"add", "update"} and args.color is not None:
                body["color"] = args.color
    out_json(api(args, path, method, body), args)


def main():
    p = argparse.ArgumentParser(description="RustDesk Server 共享通訊錄管理 CLI")
    add_common_args(p)
    sub = p.add_subparsers(dest="cmd", required=True)

    sub.add_parser("list").set_defaults(fn=cmd_list)
    sp = sub.add_parser("share"); sp.add_argument("--guid", required=True); sp.add_argument("--type", choices=["user", "group", "everyone"], required=True); sp.add_argument("--target", required=True); sp.add_argument("--perm", choices=["read", "write", "control"]); sp.set_defaults(fn=cmd_share)
    sp = sub.add_parser("unshare"); sp.add_argument("--guid", required=True); sp.add_argument("--type", choices=["user", "group", "everyone"], required=True); sp.add_argument("--target", required=True); sp.set_defaults(fn=cmd_unshare)
    sp = sub.add_parser("permissions"); sp.add_argument("--guid", required=True); sp.set_defaults(fn=cmd_permissions)
    sp = sub.add_parser("password"); sp.add_argument("--guid", required=True); sp.add_argument("--password", default=""); sp.set_defaults(fn=cmd_password)

    for name in ("add-book", "rename-book", "delete-book", "import-devices", "peers", "tags",
                 "add-peer", "update-peer", "delete-peer", "add-tag", "update-tag", "rename-tag", "delete-tag"):
        command = sub.add_parser(name)
        command.set_defaults(fn=cmd_content)
        if name != "add-book":
            command.add_argument("--guid", required=True)
        if name in {"add-book", "rename-book"} or name.endswith("-tag"):
            command.add_argument("--name", required=True)
        if name == "import-devices":
            command.add_argument("device_ids", nargs="+")
        if name.endswith("-peer"):
            command.add_argument("--id", required=True)
        if name in {"add-peer", "update-peer"}:
            command.add_argument("--alias")
            command.add_argument("--note")
            command.add_argument("--tags", nargs="*")
        if name in {"add-tag", "update-tag"}:
            command.add_argument("--color", type=int)
        if name == "rename-tag":
            command.add_argument("--new", required=True)

    args = p.parse_args()
    try:
        args.fn(args)
    except CliError as e:
        print(f"錯誤：{e}", file=sys.stderr)
        sys.exit(1)


if __name__ == "__main__":
    main()
