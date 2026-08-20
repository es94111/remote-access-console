#!/usr/bin/env python3
"""RustDesk Server 管理 CLI 共用函式庫。

純 Python 標準函式庫（urllib），無第三方依賴。
每支 CLI 用 API Token 認證：
- 資源管理端點：`Authorization: Bearer <token>`
- 稽核查詢（audits.py）：`X-API-Token <token>`（與網頁/SIEM 整合同一入口，向後相容舊 token）

可用環境變數縮寫：`RD_SERVER_URL`、`RD_API_TOKEN`。
"""

import argparse
import json
import os
import sys
import urllib.error
import urllib.request

DEFAULT_URL = "http://localhost:21114"


class CliError(Exception):
    """可預期的 CLI 錯誤（例：找不到資源），印出訊息後以非零碼結束。"""


def _json_error_body(e: urllib.error.HTTPError) -> str:
    raw = e.read()
    try:
        err = json.loads(raw.decode("utf-8", "replace"))
        return err.get("error") or err.get("message") or str(e)
    except (ValueError, AttributeError):
        return raw.decode("utf-8", "replace") or str(e)


def request(base_url, token, path, method="GET", body=None, timeout=30, x_api_token=False):
    """送出 API 請求並回傳解析後的 JSON。錯誤統一轉成 CliError。"""
    url = base_url.rstrip("/") + path
    data = json.dumps(body).encode("utf-8") if body is not None else None
    req = urllib.request.Request(url, data=data, method=method)
    if x_api_token:
        req.add_header("X-API-Token", token)
    else:
        req.add_header("Authorization", f"Bearer {token}")
    if body is not None:
        req.add_header("Content-Type", "application/json")
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            raw = resp.read()
            if not raw:
                return {}
            return json.loads(raw.decode("utf-8"))
    except urllib.error.HTTPError as e:
        raise CliError(f"HTTP {e.code}: {_json_error_body(e)}") from e
    except urllib.error.URLError as e:
        raise CliError(f"無法連線 {url}: {e.reason}") from e
    except json.JSONDecodeError as e:
        raise CliError(f"回應不是 JSON：{e}") from e


def add_common_args(parser):
    """每支腳本的共通參數。"""
    parser.add_argument("--url", default=os.environ.get("RD_SERVER_URL", DEFAULT_URL),
                        help=f"API 伺服器位址（預設 {DEFAULT_URL}；或設 RD_SERVER_URL）")
    parser.add_argument("--token", default=os.environ.get("RD_API_TOKEN", ""),
                        help="API Token（或設 RD_API_TOKEN）")
    parser.add_argument("--json", action="store_true", dest="raw_json",
                        help="以原始 JSON 輸出（不排版）")
    return parser


def require_token(args):
    if not args.token:
        raise CliError("缺少 API Token：請用 --token 或設 RD_API_TOKEN 環境變數")


def out_json(data, args):
    print(json.dumps(data, ensure_ascii=False, indent=None if getattr(args, "raw_json", False) else 2))


def find_guid(items, key, name):
    """依名稱（或直接給 guid）在資源清單中找到 guid。name 若已是 guid 且存在則直接採用。"""
    for it in items:
        if it.get("guid") == name:
            return name
    for it in items:
        if it.get("name") == name:
            return it.get("guid")
    raise CliError(f"找不到「{name}」的 {key}")
