# Windows／macOS 安裝檔簽章與憑證管理

本流程適用於本專案自建的 Windows x64 MSI 和 Apple Silicon DMG。內含官方 RustDesk MSI 的部署 ZIP 不重簽官方安裝檔；iPhone TestFlight 使用另一套 [Apple 安裝檔流程](apple-installers.md#iphone-控制端)。

```text
受控工作站建置 → 用自己的發行憑證簽署 → 原生工具驗證 → 封裝到後台
                    └─ macOS：簽署 DMG → Apple 公證 → 附上票證再驗證
取得封裝後 → 比對 SHA-256 → 用原生工具驗證簽章與預期發行者 → 才安裝／交付
```

先依[原生簽署工作站](managed-deployment.md#原生簽署工作站)設定工具鏈和私有入口，從隔離測試站送出一筆對應平台的建置工作。由授權維護者配置簽署憑證、私鑰與公證帳號。私鑰留在核准的硬體、簽章服務或工作站鑰匙圈，依發證者要求保管；不得放入 repo、CI 記錄、聊天、建置封裝或共享目錄。受管工作站須能在實際執行程式的帳號下使用簽署工具與核准的金鑰提供者。首次驗收用 `--once`，不要把實際密碼、Token 或金鑰輸出到終端紀錄。

## Windows：Authenticode 簽署與驗證

1. 以實際執行工作站程式的 Windows 帳號，配置受信任 CA 簽發、具 Code Signing 用途的憑證及其私鑰提供者。現有腳本呼叫 SignTool **未加 `/sm` 或 `/s`**，因此對應的憑證須可由此帳號的預設 `CurrentUser\My` 憑證存放區選取。使用發證者支援的硬體或簽章提供者；不為了讓建置通過而匯出私鑰或匯入不受信任的根憑證。將該憑證的 40 位十六進位指紋（去掉空白）設為 `RUSTDESK_WINDOWS_SIGN_THUMBPRINT`，將信任的 RFC 3161 時間戳服務 HTTPS URL 設為 `RUSTDESK_WINDOWS_SIGN_TIMESTAMP`。指紋是選取憑證用的識別值，不是程式的簽章雜湊演算法。
2. 在 Windows SDK 的 `signtool.exe` 與其他建置工具都在 PATH 的工作站終端，從 repo 根目錄執行 `python upstream/build_worker.py --once`。現有腳本先用 SHA-256 和 RFC 3161 時間戳簽署 EXE、`librustdesk.dll` 和 `dylib_virtual_display.dll`，每個簽後立即用 `signtool verify /pa /all` 驗證。WiX 封裝後再以相同方式簽署及驗證 MSI，有錯誤就不進入成品封裝。
3. 從測試站下載成功工作的 ZIP，解壓後在 MSI 所在目錄執行下列命令。將 SHA-256 與可信工作取得的 `SHA256SUMS` 比對；同一個 ZIP 裡的雜湊本身不能證明發行者。SignTool 需返回 `0`，並在詳細資料中核對簽署者／指紋與事先從可信管道確認的團隊憑證相符，不接受未知發行者。`/pa` 用 Authenticode 原則、`/all` 檢查所有簽章、`/tw` 在缺時間戳時發出警告（返回 `2`，此處也視為驗證不過）。如果需要驗證工作站產出的 EXE／DLL，可用同一條 `verify` 命令逐一代入。

   ```powershell
   Get-FileHash -Algorithm SHA256 -LiteralPath .\rustdesk-managed-windows-x64.msi
   signtool.exe verify /pa /all /tw /v .\rustdesk-managed-windows-x64.msi
   if ($LASTEXITCODE -ne 0) { throw "Authenticode verification failed or warned: $LASTEXITCODE" }
   ```

依[Microsoft SignTool 文件](https://learn.microsoft.com/en-us/windows/win32/seccrypto/signtool)判讀信任鏈和時間戳資訊。只看到雜湊相符或看到簽章欄位，不代表簽章可信。

## macOS：Developer ID 簽署、公證與驗證

1. 使用 Apple Silicon 工作站及符合專案要求的 Xcode。由授權維護者依 [Apple Developer ID](https://developer.apple.com/developer-id/) 配置 **Developer ID Application** 憑證與私鑰；不是 Developer ID Installer 或 Apple Development。設定 `RUSTDESK_MACOS_SIGN_IDENTITY` 為完整的 `Developer ID Application: … (TEAMID)`。依 [Apple 安裝檔指南](apple-installers.md#mac-受控端)的安全提示在鑰匙圈建立並檢查 `notarytool` 設定檔；`RUSTDESK_MACOS_NOTARY_PROFILE` 填設定檔名稱，若指定了鑰匙圈就用同一個 `RUSTDESK_MACOS_NOTARY_KEYCHAIN` 路徑。不要將公證密碼或私鑰直接放在命令參數中。
2. 從 repo 根目錄執行 `python3 upstream/build_worker.py --once`。現有腳本建出 `.app`、核對架構與最低系統版本，完成品牌修改後才呼叫鎖定的上游簽章腳本簽署 App 與內嵌程式，再用 `codesign --verify --deep --strict` 驗證 App。接著建立 DMG、簽署並加時間戳，由 `notarytool submit --wait` 送 Apple 公證。只有 `Accepted` 才附上公證票證（staple），並依序驗證票證、DMG 簽章與 Gatekeeper 評估；這些步驟通過後才封裝。
3. 從測試站下載成功工作的 ZIP，在成品目錄執行下列命令。指令遇到第一個失敗即停止。交付前必須人工核對 `codesign --display` 中的 `Authority` 與事先從可信管道確認的 Developer ID；任一步驟失敗或發行者不符，都不能交付。即使公證已被接受，仍要驗證實際拿到的這份 DMG。

   ```sh
   shasum -a 256 -c SHA256SUMS &&
   xcrun stapler validate ./rustdesk-managed-macos-arm64.dmg &&
   codesign --verify --strict --verbose=2 ./rustdesk-managed-macos-arm64.dmg &&
   spctl --assess --type open --context context:primary-signature --verbose=2 ./rustdesk-managed-macos-arm64.dmg &&
   codesign --display --verbose=4 ./rustdesk-managed-macos-arm64.dmg
   ```

4. DMG 驗證通過後，在測試 Mac 上唯讀掛載 `hdiutil attach -readonly -nobrowse ./rustdesk-managed-macos-arm64.dmg`。依輸出把 `/Volumes/實際卷名/RustDesk.app` 換成實際路徑，無需啟動 App 即可驗證內部簽章。核對 `Authority` 和 `TeamIdentifier`，最後以 `hdiutil detach '/Volumes/實際卷名'` 卸載。

   ```sh
   codesign --verify --deep --strict --verbose=2 '/Volumes/實際卷名/RustDesk.app' &&
   codesign --display --verbose=4 '/Volumes/實際卷名/RustDesk.app'
   ```

參考 [Apple 公證文件](https://developer.apple.com/documentation/security/notarizing-macos-software-before-distribution)。乾淨測試 Mac 的安裝與啟動驗收另見 [Apple 安裝檔指南](apple-installers.md#首版實機驗收)。

## 憑證到期提醒

維護者在首次配置或換證時，從發證者介面或**目前用於新建置的葉憑證**（不是根／中繼憑證或時間戳服務憑證）取得公開的 `NotAfter` 到期時間。Windows 可在憑證檢視工具確認該憑證的指紋與效期；macOS 可在「鑰匙圈存取」檢視已選定憑證的效期。以原始資料的時區換算 UTC，保留到秒，寫成 `YYYY-MM-DDTHH:MM:SSZ`。只傳日期時間給腳本，不用匯出私鑰或提供任何憑證檔。提醒程式使用 Python 3.11 以上，不需要套件、網路或讀取憑證庫。

在 repo 根目錄用以下命令檢查；日期是合成範例，每張憑證各執行一次。Windows 使用同一命令，將 `python3` 換成工作站上可用的 `python`：

```sh
python3 upstream/check_signing_expiry.py 2030-01-01T00:00:00Z --warn-days 30
```

| 輸出 | 結束碼 | 維護者動作 |
| --- | --- | --- |
| `OK` | `0` | 距到期超過提醒天數。 |
| `RENEW` | `1` | 進入提醒區間（含距到期剛好 30 天，預設），開始換證。 |
| `EXPIRED` | `1` | 已達到期時間。暫停新發行，用新憑證重建並驗證。 |
| 參數錯誤 | `2` | 修正日期格式或資料來源；不要當成 `OK`。 |

把兩張憑證的檢查指令加入工作站維護清單，發版前必跑。由維護者自行設定每週行事曆提醒，或交給既有的本機排程（用絕對路徑，分別執行兩張憑證的檢查，記錄輸出並通知維護者任一非零結果）。此 repo 不會自動安裝排程、寄信或延長憑證效期。換證後同步更新工作站的選取設定及提醒用的日期，先在隔離環境簽出測試成品、以可信管道更新預期簽署者，再執行各平台完整驗證。提醒只比較 UTC 時間，不查撤銷、信任鏈、金鑰存取或時間戳；舊成品在憑證到期後能否繼續驗證，由平台根據可信時間戳和信任原則判定，不可只看 `NotAfter`。

## 失敗時怎麼處理

先停止交付，記下建置工作 ID、平台、失敗階段及原生工具的錯誤，分享前移除帳號、敏感路徑和憑證資料。不要停用驗證、跳過公證、變更系統時鐘或把未簽署成品當成替代品。

| 現象 | 在授權測試工作站排查 |
| --- | --- |
| Windows：找不到符合條件的憑證／無法使用私鑰 | 核對執行帳號、指紋、效期、Code Signing 用途及私鑰提供者是否可用；若屬硬體或服務授權問題，由憑證管理者處理。 |
| Windows：時間戳失敗或 `verify` 有警告 | 檢查系統時間、RFC 3161 服務狀態、HTTPS 及代理設定；缺少可信時間戳則以正常服務重新建置並驗證，不省略時間戳。 |
| macOS：找不到身分／簽署 App 失敗 | 核對實際帳號的鑰匙圈搜尋清單、解鎖與授權狀態、憑證類型／Team ID，以及嵌套程式與 entitlements。品牌修改必須在簽署前完成。 |
| macOS：公證連線或授權錯誤 | 使用 [Apple 安裝檔指南](apple-installers.md#mac-受控端)的 `notarytool history`，以相同設定檔和鑰匙圈確認帳號能連線，並核對 Apple 團隊及服務狀態。 |
| macOS：公證被拒／待處理／附票失敗 | 若工作錯誤未附 ID（例如已 `Accepted` 才附票失敗），先執行 `xcrun notarytool history --keychain-profile "$RUSTDESK_MACOS_NOTARY_PROFILE"`；若工作使用自訂鑰匙圈，加上 `--keychain "$RUSTDESK_MACOS_NOTARY_KEYCHAIN"`。依送件時間及檔名 `RustDesk.dmg`（不是 ZIP 內的 `rustdesk-managed-macos-arm64.dmg`）核對紀錄。只有能唯一對應該次工作才取 ID；無法確認時不要猜測或直接取最新一筆。查 `xcrun notarytool log '<送件 ID>' --keychain-profile "$RUSTDESK_MACOS_NOTARY_PROFILE"` 並在使用自訂鑰匙圈時加上 `--keychain "$RUSTDESK_MACOS_NOTARY_KEYCHAIN"`；待處理可用 `notarytool info` 查同一 ID。依 Apple 診斷修正後重建；若已 `Accepted` 但附票失敗，排查網路及 DMG 是否仍是原送件檔，票證和簽章都驗過才交付。 |
| 下載後雜湊、發行者、信任鏈或 Gatekeeper 評估不符 | 不執行、不散布。從可信工作記錄核對來源與預期簽署者，排查檔案變更、簽署後再封裝是否破壞有效性、效期與撤銷狀態；在未被調整信任設定的原生測試機重驗。 |

若懷疑私鑰外洩，停止使用舊身分，由授權憑證管理者通報、依發證者程序撤銷並換證，評估受影響的成品；不要直接回退到有疑慮的憑證。一般建置故障則先維持既有已驗證版本，不改動正式環境。
