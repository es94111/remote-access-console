#!/usr/bin/env python3
"""上游用戶端 API 呼叫點變化偵測。

掃描上游 rustdesk 用戶端原始碼（Rust + Flutter Dart + Sciter .tis）中
對 API server 的 `/api/...` 呼叫路徑，與 upstream/api-contract.json
的相容清單比對，輸出新增／消失的路徑。升級上游鎖定版本前先跑此腳本，
差異未處理（更新 manifest + 契約測試 + 實作）前不得升版。

用法：
    python3 scripts/check-upstream-api.py <upstream-client-checkout>
    python3 scripts/check-upstream-api.py --self-test

exit code：0 = 與 manifest 一致；1 = 有差異；2 = 用法／輸入錯誤。
只讀取文字，不執行上游程式碼。不連網。
"""

import json
import re
import sys
import tempfile
from pathlib import Path

# 路徑樣式：字串字面值中的 /api/...（含 Dart $var/api/...、Rust format!）
PATH_RE = re.compile(r"/api/[A-Za-z0-9_./${}-]*")
# audit 動態組裝：format!("{}/api/audit/{}", url, typ)，typ 取值固定集合
AUDIT_DYNAMIC_RE = re.compile(r"/api/audit/\{\}")
AUDIT_TYPES = ("conn", "file", "alarm")
# heartbeat URL 字串替換組裝 sysinfo / sysinfo_ver（sync.rs）
REPLACE_RE = re.compile(r'replace\("heartbeat",\s*"(sysinfo|sysinfo_ver)"\)')
# get_audit_server 的 typ 字面值（Dart sessionGetAuditServerSync typ: "conn/active"）
AUDIT_TYP_RE = re.compile(r'typ:\s*"([a-z/]+)"')

SCAN_DIRS = ("src", "flutter/lib")
SCAN_SUFFIXES = (".rs", ".dart", ".tis")
# 非用戶端 runtime：範例腳本、測試 fixture 中的假 URL 不計
SKIP_PARTS = {"test", "tests", "example", "examples"}


def normalize(raw: str) -> str | None:
    """把原始碼中的路徑字面值正規化為 manifest 形式，無法判定回 None。"""
    path = raw.split("?")[0].rstrip("/")
    # Dart/Rust 插值 ${profile.guid}、{guid}、$guid → {guid}
    path = re.sub(r"\$\{[^}]*\}", "{guid}", path)
    path = re.sub(r"\$[A-Za-z_][A-Za-z0-9_]*", "{guid}", path)
    path = re.sub(r"\{[^}]*\}", "{guid}", path)
    if not path.startswith("/api/") or path == "/api":
        return None
    if path.endswith((".dart", ".rs", ".tis")) or "/examples/" in path:
        return None  # 註解中的範例/文件連結誤報
    # 文件 URL 等誤報：路徑段含連字號長詞且非已知端點形狀者交由比對報告，
    # 這裡只濾掉明顯的外部文件連結（/api/ 後接 winuser 等由呼叫端白名單處理）
    return path


def scan_upstream(root: Path) -> dict[str, list[str]]:
    """回傳 {正規化路徑: [檔案:行號, ...]}。"""
    found: dict[str, list[str]] = {}
    for sub in SCAN_DIRS:
        base = root / sub
        if not base.is_dir():
            continue
        for file in sorted(base.rglob("*")):
            if file.suffix not in SCAN_SUFFIXES or not file.is_file():
                continue
            if file.is_symlink():
                continue  # 不跟隨 symlink，避免掃描範圍外檔案/迴圈
            try:
                if file.stat().st_size > 8 * 1024 * 1024:
                    continue  # 單檔上限，避免惡意 checkout 耗盡記憶體
            except OSError:
                continue
            if SKIP_PARTS & set(file.relative_to(root).parts):
                continue
            try:
                text = file.read_text(encoding="utf-8", errors="ignore")
            except OSError:
                continue
            rel = file.relative_to(root).as_posix()
            for lineno, line in enumerate(text.splitlines(), 1):
                if "learn.microsoft.com" in line or "docs.microsoft.com" in line:
                    continue
                if AUDIT_DYNAMIC_RE.search(line):
                    for typ in AUDIT_TYPES:
                        found.setdefault(f"/api/audit/{typ}", []).append(
                            f"{rel}:{lineno} (動態 typ={typ})"
                        )
                    continue
                tm = AUDIT_TYP_RE.search(line)
                if tm and "/" in tm.group(1):
                    found.setdefault(f"/api/audit/{tm.group(1)}", []).append(
                        f"{rel}:{lineno} (audit typ)"
                    )
                m = REPLACE_RE.search(line)
                if m:
                    found.setdefault(f"/api/{m.group(1)}", []).append(
                        f"{rel}:{lineno} (heartbeat replace)"
                    )
                for raw in PATH_RE.findall(line):
                    path = normalize(raw)
                    if path:
                        found.setdefault(path, []).append(f"{rel}:{lineno}")
    return found


def manifest_paths(manifest: dict) -> set[str]:
    """manifest 中上游用戶端會呼叫的路徑（extension 除外）。"""
    return {
        e["path"] for e in manifest["endpoints"] if e["status"] != "extension"
    }


def compare(found: dict[str, list[str]], manifest: dict) -> tuple[list[str], list[str]]:
    expected = manifest_paths(manifest)
    actual = set(found)
    return sorted(actual - expected), sorted(expected - actual)


def load_manifest() -> dict:
    path = Path(__file__).resolve().parent.parent / "upstream" / "api-contract.json"
    return json.loads(path.read_text(encoding="utf-8"))


def main(argv: list[str]) -> int:
    if len(argv) == 2 and argv[1] == "--self-test":
        return self_test()
    if len(argv) != 2:
        print(__doc__)
        return 2
    root = Path(argv[1])
    if not (root / "src").is_dir():
        print(f"錯誤：{root} 不是上游用戶端 checkout（缺 src/）", file=sys.stderr)
        return 2
    manifest = load_manifest()
    found = scan_upstream(root)
    added, removed = compare(found, manifest)
    pinned = manifest["pinned"]["client"]
    print(
        f"manifest 鎖定 client {pinned['version']} ({pinned['revision'][:12]})；"
        f"掃描到 {len(found)} 條上游 API 路徑，manifest 記錄 "
        f"{len(manifest_paths(manifest))} 條。"
    )
    if not added and not removed:
        print("OK：上游呼叫點與 manifest 一致。")
        return 0
    if added:
        print("\n新增路徑（上游有、manifest 無 — 需評估實作並更新 manifest/契約測試）：")
        for path in added:
            sites = ", ".join(found[path][:3])
            print(f"  + {path}  ({sites})")
    if removed:
        print("\n消失路徑（manifest 有、上游無 — 需確認是否移除支援或標 legacy）：")
        for path in removed:
            print(f"  - {path}")
    return 1


def self_test() -> int:
    manifest = {
        "pinned": {"client": {"version": "x", "revision": "0" * 40}},
        "endpoints": [
            {"method": "POST", "path": "/api/login", "status": "verified"},
            {"method": "POST", "path": "/api/ab/tags/{guid}", "status": "verified"},
            {"method": "POST", "path": "/api/audit/conn", "status": "verified"},
            {"method": "POST", "path": "/api/audit/file", "status": "verified"},
            {"method": "POST", "path": "/api/audit/alarm", "status": "verified"},
            {"method": "POST", "path": "/api/sysinfo", "status": "partial"},
            {"method": "GET", "path": "/api/client-config", "status": "extension"},
        ],
    }
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        (root / "src").mkdir()
        (root / "flutter" / "lib").mkdir(parents=True)
        (root / "src" / "a.rs").write_text(
            'let u = format!("{}/api/audit/{}", url, typ);\n'
            'post(url.replace("heartbeat", "sysinfo"));\n'
            '// https://learn.microsoft.com/en-us/windows/win32/api/winuser/x\n',
            encoding="utf-8",
        )
        (root / "flutter" / "lib" / "b.dart").write_text(
            "final api = \"${await bind.mainGetApiServer()}/api/ab/tags/${profile.guid}\";\n"
            "http.post(Uri.parse('$url/api/login'));\n",
            encoding="utf-8",
        )
        found = scan_upstream(root)
        added, removed = compare(found, manifest)
        assert added == [], f"unexpected added: {added}"
        assert removed == [], f"unexpected removed: {removed}"
        # 新增路徑應被抓到
        (root / "src" / "c.rs").write_text(
            'let u = format!("{}/api/new-thing", url);\n', encoding="utf-8"
        )
        added, removed = compare(scan_upstream(root), manifest)
        assert added == ["/api/new-thing"], f"added mismatch: {added}"
        assert removed == [], f"removed mismatch: {removed}"
    print("self-test OK")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
