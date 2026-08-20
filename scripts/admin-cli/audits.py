#!/usr/bin/env python3
"""審計日誌查詢 CLI（對齊 RustDesk Server Pro 的 audits.py）。

用法：
  python audits.py --url http://host:21114 --token <API_TOKEN> view [--kind conn|file|alarm|console] [--limit 50] [--offset 0] [--json]
  python audits.py ... export --kind conn [--output out.csv]
"""

import argparse
import sys

from lib import CliError, add_common_args, request, require_token


def cmd_view(args):
    require_token(args)
    params = []
    if args.kind:
        params.append(f"kind={args.kind}")
    if args.limit:
        params.append(f"limit={args.limit}")
    if args.offset:
        params.append(f"offset={args.offset}")
    path = "/api/audits/query" + (("?" + "&".join(params)) if params else "")
    # 舊 token（無權限）與新 token 皆走 X-API-Token（與網頁/SIEM 整合同一入口）
    data = request(args.url, args.token, path, x_api_token=True)
    logs = data.get("logs", []) if isinstance(data, dict) else data
    for l in logs if isinstance(logs, list) else []:
        print(f"{l.get('created_at')}\t{l.get('kind')}\t{l.get('action')}\t"
              f"{l.get('user_name') or ''}\t{l.get('device_name') or ''}\t{(l.get('detail') or '')[:80]}")


def cmd_export(args):
    require_token(args)
    if args.kind not in ("conn", "file", "alarm", "console"):
        raise CliError("export 的 kind 必須是 conn/file/alarm/console")
    import urllib.error
    import urllib.request
    path = f"/api/audits/export/{args.kind}"
    url = args.url.rstrip("/") + path
    req = urllib.request.Request(url)
    req.add_header("Authorization", f"Bearer {args.token}")
    try:
        with urllib.request.urlopen(req) as resp:
            text = resp.read().decode("utf-8")
    except urllib.error.HTTPError as e:
        raise CliError(f"HTTP {e.code}") from e
    if args.output and args.output != "-":
        with open(args.output, "w", encoding="utf-8", newline="") as f:
            f.write(text)
        print(f"已寫入 {args.output}")
    else:
        sys.stdout.write(text)


def main():
    p = argparse.ArgumentParser(description="RustDesk Server 審計日誌 CLI")
    add_common_args(p)
    sub = p.add_subparsers(dest="cmd", required=True)

    sp = sub.add_parser("view", help="查詢審計日誌")
    sp.add_argument("--kind", choices=["conn", "file", "alarm", "console"])
    sp.add_argument("--limit", type=int)
    sp.add_argument("--offset", type=int)
    sp.set_defaults(fn=cmd_view)
    sp = sub.add_parser("export", help="匯出 CSV（需 audits:export 權限）")
    sp.add_argument("--kind", choices=["conn", "file", "alarm", "console"], required=True)
    sp.add_argument("--output", "-o", default="-")
    sp.set_defaults(fn=cmd_export)

    args = p.parse_args()
    try:
        args.fn(args)
    except CliError as e:
        print(f"錯誤：{e}", file=sys.stderr)
        sys.exit(1)


if __name__ == "__main__":
    main()
