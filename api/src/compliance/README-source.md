# 對應原始碼（Corresponding Source）說明

本 ZIP 是依 GNU Affero General Public License v3.0（AGPL-3.0）第 13 條
提供的對應原始碼材料，涵蓋本系統所用的修改版 AGPL 元件：

- 受管模式連線核心 hbbs/hbbr：修改自
  [rustdesk-server](https://github.com/rustdesk/rustdesk-server)
  （含 `libs/hbb_common` 子模組）。
- 自訂用戶端（Windows / macOS / iOS）：修改自
  [rustdesk](https://github.com/rustdesk/rustdesk)
  （含 `libs/hbb_common` 子模組）。

## 內容

- `sources.json`：上游 repo 網址、鎖定 revision 與版本（精確對應實際建置）。
- `patches/server.patch`：對 rustdesk-server 的全部修改。
- `patches/client.patch`、`patches/client-common.patch`：對 rustdesk 用戶端
  與其 hbb_common 的全部修改。
- `patches/ios-controller-common.patch`：iOS 控制端對 hbb_common 的修改。
- `checkout.py`：依 `sources.json` 取得精確上游原始碼並套用 patch 的腳本。
- `build_worker.py`、`build_ios.py`：用戶端建置腳本。
- `managed-core.Dockerfile`：受管核心 hbbs/hbbr 的建置定義。
- `AGPL-3.0.txt`：授權全文。

## 重現修改版原始碼

需要 Python 3 與 Git。在本 ZIP 解壓目錄執行：

```sh
# 受管核心（hbbs/hbbr）
python3 checkout.py server ./rustdesk-server-src

# 用戶端
python3 checkout.py client ./rustdesk-client-src

# iOS 控制端
python3 checkout.py client ./rustdesk-ios-src --profile ios-controller
```

腳本會依 `sources.json` 抓取鎖定 revision（含子模組）、驗證 commit，
再套用對應 patch，產出的目錄即為實際建置所用的完整修改版原始碼。
核心二進位以 `managed-core.Dockerfile` 的步驟建置
（`cargo build --locked --release --bin hbbs --bin hbbr`）；
用戶端以 `build_worker.py` / `build_ios.py` 建置。

## 商標聲明

本系統為非官方專案，未獲 RustDesk / Purslane Tech Pte. Ltd. 背書；
RustDesk 為其商標，此處僅以描述相容性的方式提及。
