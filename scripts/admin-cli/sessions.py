#!/usr/bin/env python3
"""列出受管工作階段、中斷工作階段或核發設備部署票證。"""

import argparse
from urllib.parse import quote

from lib import CliError, add_common_args, out_json, request, require_token


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    add_common_args(parser)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("list")
    commands.add_parser("disconnect").add_argument("--id", required=True, help="工作階段 UUID")
    enroll = commands.add_parser("enroll")
    enroll.add_argument("--device", required=True, help="RustDesk 設備 ID")
    enroll.add_argument("--allow-guest", action="store_true", help="允許未登入操作者連線")
    args = parser.parse_args()
    try:
        require_token(args)
        if args.command == "list":
            result = request(args.url, args.token, "/api/admin/sessions")
        elif args.command == "disconnect":
            session = quote(args.id, safe="")
            result = request(args.url, args.token, f"/api/admin/sessions/{session}/disconnect", "POST", {})
        else:
            result = request(args.url, args.token, "/api/admin/device-enrollment", "POST",
                             {"device_id": args.device, "allow_guest": args.allow_guest})
        out_json(result, args)
    except CliError as error:
        parser.exit(1, f"錯誤：{error}\n")


if __name__ == "__main__":
    main()
