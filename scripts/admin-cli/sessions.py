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
    enroll.add_argument("--device-uuid", default="", help="綁定裝置 UUID（選填；全新設備非管理員發票時必填其一）")
    enroll.add_argument("--public-key", default="", help="綁定裝置 Ed25519 公鑰 base64（選填，與 --device-uuid 二選一）")
    args = parser.parse_args()
    try:
        require_token(args)
        if args.command == "list":
            result = request(args.url, args.token, "/api/admin/sessions")
        elif args.command == "disconnect":
            session = quote(args.id, safe="")
            result = request(args.url, args.token, f"/api/admin/sessions/{session}/disconnect", "POST", {})
        else:
            body = {"device_id": args.device, "allow_guest": args.allow_guest}
            # R2-N6：發票時帶入裝置綁定；未帶時後端自動綁定已登記裝置，
            # 全新設備僅管理員可核發無綁定票證。
            if args.device_uuid:
                body["device_uuid"] = args.device_uuid
            if args.public_key:
                body["public_key"] = args.public_key
            result = request(args.url, args.token, "/api/admin/device-enrollment", "POST", body)
        out_json(result, args)
    except CliError as error:
        parser.exit(1, f"錯誤：{error}\n")


if __name__ == "__main__":
    main()
