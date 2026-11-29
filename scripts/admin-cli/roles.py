#!/usr/bin/env python3
"""管理與指派 RustDesk 管理角色、控制角色。"""

import argparse
import json
from urllib.parse import quote

from lib import CliError, add_common_args, out_json, request, require_token


def run(args):
    require_token(args)
    control = args.kind == "control"
    path = "/api/admin/control-roles" if control else "/api/admin/roles"
    body = None
    method = "GET"
    if args.command in {"add", "update"}:
        body = {"name": args.name, "perms": args.perms}
        if control and args.enabled is not None:
            body["enabled"] = args.enabled
        if not control:
            body["role_type"] = args.role_type
            if args.scope:
                body["scope"] = json.loads(args.scope)
        method = "PUT" if control and args.command == "update" else "POST"
    if args.command in {"update", "delete"}:
        path += "/" + quote(args.guid, safe="")
    if args.command == "delete":
        method = "DELETE"
    if args.command in {"memberships", "assign"}:
        user = quote(args.user, safe="")
        path = f"/api/admin/users/{user}/control-role" if control else f"/api/users/{user}/admin-roles"
    if args.command == "assign":
        method = "POST"
        if control:
            if len(args.roles) > 1:
                raise CliError("控制角色只接受一個角色 GUID")
            body = {"control_role_guid": args.roles[0] if args.roles else ""}
        else:
            body = {"role_guids": args.roles}
    out_json(request(args.url, args.token, path, method, body), args)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    add_common_args(parser)
    parser.add_argument("--kind", required=True, choices=("admin", "control"))
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("list")
    for name in ("add", "update"):
        command = commands.add_parser(name)
        if name == "update":
            command.add_argument("--guid", required=True)
        command.add_argument("--name", required=True)
        command.add_argument("--perms", default="", help="管理角色使用逗號分隔權限，控制角色使用 JSON 物件")
        command.add_argument("--role-type", choices=("global", "individual", "group_scoped"), default="global")
        command.add_argument("--enabled", action=argparse.BooleanOptionalAction, help="啟用或停用控制角色")
        command.add_argument("--scope", help="群組範圍的 JSON 物件")
    commands.add_parser("delete").add_argument("--guid", required=True)
    commands.add_parser("memberships").add_argument("--user", required=True, help="使用者 GUID")
    assign = commands.add_parser("assign")
    assign.add_argument("--user", required=True, help="使用者 GUID")
    assign.add_argument("--roles", nargs="*", required=True, help="角色 GUID，空清單會移除指派")
    try:
        run(parser.parse_args())
    except (CliError, ValueError) as error:
        parser.exit(1, f"錯誤：{error}\n")


if __name__ == "__main__":
    main()
