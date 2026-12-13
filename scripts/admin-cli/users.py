#!/usr/bin/env python3
"""使用者管理 CLI（對齊 RustDesk Server Pro 的 users.py）。

用法：
  python users.py --url http://host:21114 --token <API_TOKEN> list
  python users.py ... add --name alice --password 'secret' [--email a@b.c] [--display-name "Alice"] [--admin]
  python users.py ... view --guid <guid>
  python users.py ... delete --guid <guid>
  python users.py ... enable --guid <guid>
  python users.py ... disable --guid <guid>
  python users.py ... group --guid <guid> --group <group_guid|group_name>
  python users.py ... role --guid <guid> --role <role_guid|role_name>
  python users.py ... roles --guid <guid> --roles <r1,r2>
  python users.py ... assign-devices --guid <guid> --devices <d1,d2>
  python users.py ... force-logout --guid <guid>
  python users.py ... ip-whitelist --guid <guid> --ips '1.2.3.4,10.0.0.0/8'
  python users.py ... email-2fa --guid <guid> --on|--off
  python users.py ... tfa-generate --guid <guid>
  python users.py ... tfa-enable --guid <guid> --code <code>
  python users.py ... tfa-disable --guid <guid>
  python users.py ... tfa-backup-codes --guid <guid>
"""

import argparse
import sys
from urllib.parse import quote

from lib import CliError, add_common_args, find_guid, out_json, request, require_token


def api(args, path, method="GET", body=None):
    return request(args.url, args.token, path, method, body)


def _items(data):
    if isinstance(data, dict):
        return data.get("users") or data.get("data") or []
    return data or []


def _resolve_guid(args, value, key, list_path):
    """名稱或 guid → guid。找不到資源時原樣回傳（讓後端報 404）。"""
    if not value:
        return ""
    try:
        data = api(args, list_path)
        return find_guid(_items(data), key, value)
    except CliError:
        return value


def cmd_list(args):
    require_token(args)
    data = api(args, "/api/users")
    items = _items(data)
    if not isinstance(items, list):
        out_json(data, args)
        return
    for u in items:
        status = "啟用" if u.get("status", 1) == 1 else "停用"
        admin = "管理員" if u.get("is_admin") else ""
        print(f"{u.get('guid')}\t{u.get('name')}\t{u.get('display_name') or ''}"
              f"\t{u.get('email') or ''}\t{status}\t{admin}")


def cmd_view(args):
    require_token(args)
    data = api(args, "/api/users")
    for it in _items(data):
        if it.get("guid") == args.guid:
            out_json(it, args)
            return
    raise CliError(f"找不到使用者 {args.guid}")


def cmd_add(args):
    require_token(args)
    if not args.name or not args.password:
        raise CliError("add 需要 --name 與 --password")
    body = {
        "name": args.name,
        "password": args.password,
        "email": args.email or "",
        "display_name": args.display_name or "",
        "is_admin": bool(args.admin),
    }
    out_json(api(args, "/api/users", "POST", body), args)


def cmd_delete(args):
    require_token(args)
    out_json(api(args, f"/api/users/{quote(args.guid, safe="")}", "DELETE"), args)


def cmd_enable(args, enabled):
    require_token(args)
    action = "enable" if enabled else "disable"
    out_json(api(args, f"/api/users/{quote(args.guid, safe="")}/{action}", "POST"), args)


def cmd_group(args):
    require_token(args)
    gid = _resolve_guid(args, args.group, "使用者群組", "/api/admin/groups/users")
    out_json(api(args, f"/api/users/{quote(args.guid, safe="")}/group", "POST", {"group_guid": gid}), args)


def cmd_role(args):
    require_token(args)
    rid = _resolve_guid(args, args.role, "角色", "/api/admin/roles")
    out_json(api(args, f"/api/users/{quote(args.guid, safe="")}/role", "POST", {"role_guid": rid}), args)


def cmd_roles(args):
    require_token(args)
    guids = [g.strip() for g in args.roles.split(",") if g.strip()]
    out_json(api(args, f"/api/users/{quote(args.guid, safe="")}/admin-roles", "POST", {"role_guids": guids}), args)


def cmd_assign_devices(args):
    require_token(args)
    guids = [g.strip() for g in args.devices.split(",") if g.strip()]
    out_json(api(args, f"/api/users/{quote(args.guid, safe="")}/assign-devices", "POST", {"device_guids": guids}), args)


def cmd_force_logout(args):
    require_token(args)
    out_json(api(args, f"/api/users/{quote(args.guid, safe="")}/force-logout", "POST"), args)


def cmd_ip_whitelist(args):
    require_token(args)
    out_json(api(args, f"/api/users/{quote(args.guid, safe="")}/ip-whitelist", "POST", {"whitelist": args.ips}), args)


def cmd_email_2fa(args):
    require_token(args)
    if args.on and args.off:
        raise CliError("email-2fa 不能同時給 --on 與 --off")
    out_json(api(args, f"/api/users/{quote(args.guid, safe="")}/email-2fa", "POST", {"enabled": bool(args.on)}), args)


def cmd_tfa_generate(args):
    require_token(args)
    out_json(api(args, f"/api/admin/users/{quote(args.guid, safe="")}/tfa/generate", "POST"), args)


def cmd_tfa_enable(args):
    require_token(args)
    out_json(api(args, f"/api/admin/users/{quote(args.guid, safe="")}/tfa/enable", "POST", {"code": args.code}), args)


def cmd_tfa_disable(args):
    require_token(args)
    out_json(api(args, f"/api/admin/users/{quote(args.guid, safe="")}/tfa/disable", "POST"), args)


def cmd_tfa_backup(args):
    require_token(args)
    out_json(api(args, f"/api/admin/users/{quote(args.guid, safe="")}/tfa/backup-codes", "GET"), args)


def main():
    p = argparse.ArgumentParser(description="RustDesk Server 使用者管理 CLI")
    add_common_args(p)
    sub = p.add_subparsers(dest="cmd", required=True)

    sp = sub.add_parser("list", help="列出使用者"); sp.set_defaults(fn=cmd_list)
    sp = sub.add_parser("view", help="檢視單一使用者"); sp.add_argument("--guid", required=True); sp.set_defaults(fn=cmd_view)
    sp = sub.add_parser("add", help="新增使用者")
    sp.add_argument("--name", required=True); sp.add_argument("--password", required=True)
    sp.add_argument("--email"); sp.add_argument("--display-name"); sp.add_argument("--admin", action="store_true")
    sp.set_defaults(fn=cmd_add)
    sp = sub.add_parser("delete", help="刪除使用者"); sp.add_argument("--guid", required=True); sp.set_defaults(fn=cmd_delete)
    sp = sub.add_parser("enable", help="啟用使用者"); sp.add_argument("--guid", required=True); sp.set_defaults(fn=lambda a: cmd_enable(a, True))
    sp = sub.add_parser("disable", help="停用使用者"); sp.add_argument("--guid", required=True); sp.set_defaults(fn=lambda a: cmd_enable(a, False))
    sp = sub.add_parser("group", help="指派/移除使用者群組"); sp.add_argument("--guid", required=True); sp.add_argument("--group", default=""); sp.set_defaults(fn=cmd_group)
    sp = sub.add_parser("role", help="指派/移除管理角色"); sp.add_argument("--guid", required=True); sp.add_argument("--role", default=""); sp.set_defaults(fn=cmd_role)
    sp = sub.add_parser("roles", help="設定多個管理角色"); sp.add_argument("--guid", required=True); sp.add_argument("--roles", required=True); sp.set_defaults(fn=cmd_roles)
    sp = sub.add_parser("assign-devices", help="批次指派設備"); sp.add_argument("--guid", required=True); sp.add_argument("--devices", required=True); sp.set_defaults(fn=cmd_assign_devices)
    sp = sub.add_parser("force-logout", help="強制登出"); sp.add_argument("--guid", required=True); sp.set_defaults(fn=cmd_force_logout)
    sp = sub.add_parser("ip-whitelist", help="設定 IP 白名單（空 = 清除）"); sp.add_argument("--guid", required=True); sp.add_argument("--ips", default=""); sp.set_defaults(fn=cmd_ip_whitelist)
    sp = sub.add_parser("email-2fa", help="啟用/停用 Email 登入驗證")
    sp.add_argument("--guid", required=True); sp.add_argument("--on", action="store_true"); sp.add_argument("--off", action="store_true")
    sp.set_defaults(fn=cmd_email_2fa)
    sp = sub.add_parser("tfa-generate", help="產生 TOTP 金鑰"); sp.add_argument("--guid", required=True); sp.set_defaults(fn=cmd_tfa_generate)
    sp = sub.add_parser("tfa-enable", help="啟用 TOTP"); sp.add_argument("--guid", required=True); sp.add_argument("--code", required=True); sp.set_defaults(fn=cmd_tfa_enable)
    sp = sub.add_parser("tfa-disable", help="停用 TOTP"); sp.add_argument("--guid", required=True); sp.set_defaults(fn=cmd_tfa_disable)
    sp = sub.add_parser("tfa-backup-codes", help="取得備份碼"); sp.add_argument("--guid", required=True); sp.set_defaults(fn=cmd_tfa_backup)

    args = p.parse_args()
    try:
        args.fn(args)
    except CliError as e:
        print(f"錯誤：{e}", file=sys.stderr)
        sys.exit(1)


if __name__ == "__main__":
    main()
