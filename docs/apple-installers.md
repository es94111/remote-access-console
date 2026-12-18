# Mac 與 iPhone 首版安裝檔

Mac 是受控端，交付一份 Apple Silicon `arm64` DMG，適用於 M1 或更新的 Mac，最低版本為 macOS 27.2。iPhone 是控制端，使用本機建置指令產生未簽署的 Xcode 封存檔，配置 Apple 簽署後可匯出供內部 TestFlight 使用的 `.ipa`。兩端使用同一個測試站的 ID Server、HTTPS API Server 和 hbbs 公開金鑰。

## 為什麼目前最低是 macOS 27.2？

- **受控端安裝與執行門檻：** 專案在 [首版 Apple 安裝檔提交 `fef2362`](https://github.com/es94111/remote-access-console/commit/fef2362b9c12610c13b00f05b20e0e25fc873e85) 主動把原先的 `12.3` 建置設定改為 `27.2`。現在 [API](../api/src/routes/client_builds.rs) 仍用 `27.2` 產生預覽與建置工作設定；[工作站腳本](../upstream/build_worker.py) 把它套用到 Rust、vcpkg、CocoaPods 和 Xcode，並在簽署前核對 `Info.plist` 的 `LSMinimumSystemVersion` 與主程式、`service`、Rust 引擎的 Mach-O `minos`。這是本專案對品牌版 DMG 的發行門檻，不是上游門檻。
- **工作站 SDK 門檻：** 同一支腳本另用 `xcrun --sdk macosx --show-sdk-version` 檢查編譯用 SDK 至少為 `27.2`。SDK 是工作站用來編譯的工具，和使用者 Mac 的最低系統版本是兩件事；目前程式只是共用同一個數值。簽署、公證與 Gatekeeper 驗證另有檢查，Git 歷史未記錄當初選定 `27.2` 的具體原因，也沒有證據顯示簽章要求受控端必須使用 `27.2`。
- **上游與降版驗證：** 鎖定的 [RustDesk 1.5.5 發行工作流程](https://github.com/rustdesk/rustdesk/blob/c8fcee54fa301850cbe22190e0c2dc38ba4f67bf/.github/workflows/flutter-build.yml#L1189-L1197) 對 `aarch64-apple-darwin` 明訂 `12.3`，覆寫原始建置設定中的 `10.14`。這是上游的建置目標，不保證本專案的補丁和相依套件可在舊版系統執行。本次僅在 macOS 27.3（Xcode／macOS SDK 27.3）檢查，未安裝或執行候選 DMG。維持 `27.2`，直到能在隔離測試站建出已簽署、公證的候選 DMG，並在候選最低版本的 Apple Silicon 實機通過下方驗收，包括開啟、權限、註冊、連線與受管授權。只改版本欄位或只在新系統測試都不能視為通過。

**舊版 Mac 的選擇：** 若需要品牌版受控端，請使用可升級至 macOS 27.2 以上的 Apple Silicon Mac，或改用支援的裝置（如 [Windows x64 MSI](CLIENT_BUILDER.md)）。若不需要受管受控端功能，可依 [README 的用戶端配置](../README.md#用戶端配置方式)在一般模式使用適用於該 Mac 的官方 RustDesk；這不是品牌版受控端的替代品，不適用於要求受管策略或部署票證的情境。

## 建置工作站

準備一台 Apple Silicon Mac，安裝 Xcode 27.2 與對應的 macOS、iOS SDK、Flutter 3.44.9、Rust 1.99.1、Python 3.11 以上、Pillow、CocoaPods、CMake、Ninja、NASM、Yasm 與 pkg-config。把 GNU sed 的 `gnubin` 放在 PATH 前方，並將 `VCPKG_ROOT` 指向已完成 bootstrap 的 vcpkg 工作目錄。建置採用 RustDesk 1.5.5 鎖定的 vcpkg 基準 `9e593bb18ea69cc5095e012465dcd675a822ed0d`。Mac 另需 create-dmg。[Xcode 支援版本](https://developer.apple.com/xcode/system-requirements/) · [鎖定的 RustDesk 建置環境](https://github.com/rustdesk/rustdesk/blob/c8fcee54fa301850cbe22190e0c2dc38ba4f67bf/.github/workflows/flutter-build.yml)

```sh
rustup target add aarch64-apple-ios
cargo install --locked cargo-expand --version 1.0.95
cargo install --locked flutter_rust_bridge_codegen --version 1.80.1 --features uuid
```

## Mac 受控端

Developer ID 與公證全流程、下載後的信任驗證、到期提醒及失敗排查見[簽章與憑證管理指南](code-signing.md#macosdeveloper-id-簽署公證與驗證)。

1. 依[受管模式部署指南](managed-deployment.md#原生簽署工作站)設定測試站、私有工作站 HTTPS 入口和建置 token。從同一測試站取得 iPhone 用的三項公開連線設定。
2. 在工作站安裝 **Developer ID Application** 憑證及私鑰，並在鑰匙圈配置 `notarytool` 憑證設定檔。以 `RUSTDESK_MACOS_SIGN_IDENTITY` 指定完整簽署身分，將設定檔名稱填入 `RUSTDESK_MACOS_NOTARY_PROFILE`。[Apple Developer ID](https://developer.apple.com/developer-id/)
   用個人 Apple 開發者會員設定公證時，在 Apple 帳號產生 App 專用密碼，再於終端機提示中輸入。把設定檔存進登入鑰匙圈時，工作站使用同一個 `RUSTDESK_MACOS_NOTARY_KEYCHAIN` 路徑查詢及送件。[Apple 公證設定指南](https://developer.apple.com/documentation/technotes/tn3147-migrating-to-the-latest-notarization-tool)

   ```sh
   export RUSTDESK_MACOS_NOTARY_PROFILE=rustdesk-notary
   export RUSTDESK_MACOS_NOTARY_KEYCHAIN="$HOME/Library/Keychains/login.keychain-db"
   xcrun notarytool store-credentials "$RUSTDESK_MACOS_NOTARY_PROFILE" \
     --apple-id '你的 Apple 帳號' --team-id '你的 Team ID' \
     --keychain "$RUSTDESK_MACOS_NOTARY_KEYCHAIN"
   xcrun notarytool history --keychain-profile "$RUSTDESK_MACOS_NOTARY_PROFILE" \
     --keychain "$RUSTDESK_MACOS_NOTARY_KEYCHAIN"
   ```

3. 在測試站管理後台的「原生安裝檔」排定 Apple Silicon 建置。確認可送公證後，工作站執行 `python3 upstream/build_worker.py --once`，會用 vcpkg 安裝以 macOS 27.2 為目標的 Apple Silicon 相依套件並將 DMG 送公證。從同一頁下載 ZIP，可取得 DMG、`SHA256SUMS`、建置紀錄與對應原始碼。

## iPhone 控制端

iPhone 沿用上游 iOS 15.0 的最低版本與 CocoaPods 連結設定。

1. 複製 [iPhone 建置設定範例](../upstream/ios-build.example.json) 到本機設定目錄。換成自己的品牌名稱、1024 × 1024 不透明 PNG、Bundle ID 和測試站的三項公開連線設定。同一張 PNG 用於 App 圖示與啟動畫面，路徑以設定檔所在目錄為基準。每次上傳使用新的建置編號。
2. 先執行未簽署建置。輸出資料夾使用新路徑，內含 `RustDesk-iPhone-unsigned.xcarchive` 與建置紀錄。

   ```sh
   python3 upstream/build_ios.py --config "$HOME/rustdesk-apple/ios-build.json" \
     --mode unsigned --output "$HOME/rustdesk-apple/iphone-unsigned"
   ```

3. 在 **Xcode → Settings → Accounts** 加入付費開發者帳號，於 **Manage Certificates** 檢查 **Apple Development** 和 **Apple Distribution**。在 Apple Developer 註冊明確的 iOS App ID，並在 App Store Connect 建立使用同一個 Bundle ID 的 App 紀錄。將 Apple Team ID 和 Bundle ID 填入設定檔，再執行簽署與匯出。輸出資料夾內含供內部 TestFlight 使用的 `RustDesk-iPhone-TestFlight.ipa`、`SHA256SUMS` 與建置紀錄。[Apple Xcode 憑證管理](https://developer.apple.com/documentation/xcode/sharing-your-teams-signing-certificates) · [Apple Xcode 發布流程](https://developer.apple.com/documentation/xcode/distributing-your-app-for-beta-testing-and-releases)

   ```sh
   python3 upstream/build_ios.py --config "$HOME/rustdesk-apple/ios-build.json" \
     --mode testflight --output "$HOME/rustdesk-apple/iphone-testflight"
   ```

   首次簽署時，若需授權 Xcode 聯絡 Apple Developer 建立或更新簽署資產，在上方指令加上 `--allow-provisioning-updates`。此選項需要主動啟用，IPA 匯出到本機。

4. 取得上傳授權後，使用 Transporter 上傳，於 App Store Connect 完成加密申報。處理完成後，把版本手動加入只含自己帳號的 TestFlight 內部測試群組，用自己的 iPhone 安裝。App Store 頁面維持草稿。每個 TestFlight 版本可用 90 天，到期前遞增建置編號再上傳。[Apple 加密申報](https://developer.apple.com/help/app-store-connect/test-a-beta-version/provide-export-compliance-information-for-beta-builds/) · [Apple 內部 TestFlight 測試](https://developer.apple.com/help/app-store-connect/test-a-beta-version/add-internal-testers/)

## 首版實機驗收

1. 在 Apple Silicon Mac 上核對 DMG 的 SHA-256 與公證票證。從下載的 DMG 將 App 拖入「應用程式」，由 Finder 開啟，確認 Gatekeeper 放行。核對主程式架構與版本。

   ```sh
   shasum -a 256 -c SHA256SUMS
   xcrun stapler validate rustdesk-managed-macos-arm64.dmg
   lipo -archs /Applications/RustDesk.app/Contents/MacOS/RustDesk
   /usr/libexec/PlistBuddy -c 'Print LSMinimumSystemVersion' /Applications/RustDesk.app/Contents/Info.plist
   xcrun vtool -show-build /Applications/RustDesk.app/Contents/MacOS/RustDesk
   ```

2. 依 macOS 提示授予螢幕錄製和輔助使用權限，從測試站核發一次性部署票證，在 Mac 執行下列命令。另找一台 macOS 低於該安裝檔宣告最低版本的 Apple Silicon 測試機，確認 Finder 提示需要更新系統（例如，驗證目前最低為 27.2 的成品時，使用低於 27.2 的系統）。[Apple 最低系統版本設定](https://developer.apple.com/documentation/bundleresources/information-property-list/lsminimumsystemversion)

   ```sh
   /Applications/RustDesk.app/Contents/MacOS/RustDesk --deploy --token '<一次性部署票證>'
   ```

3. 先用官方 iPhone App 手動填入同一組測試站設定，確認能登入並連到 Mac，再從 TestFlight 安裝品牌版。首次啟動核對三項預填設定，登入授權帳號，確認看得到 Mac 畫面並可操作鍵盤與滑鼠。[官方 RustDesk iPhone App](https://apps.apple.com/tw/app/rustdesk-remote-desktop/id1581225015)
4. 在測試站「活動連線」核對一次 P2P 與一次中繼，可在 iPhone 的遠端 ID 後加 `/r` 強制中繼。使用一個無權限的測試帳號確認連線遭拒，再從後台中斷一個已建立的連線，確認 iPhone 離開控制畫面並留下審計記錄。

## 授權與原始碼（TestFlight）

iOS 控制端修改自 AGPL-3.0 的 RustDesk 用戶端。僅供自己帳號的內部
TestFlight 使用時無額外散布義務；**若開放外部測試者（External Testing）
或以其他方式把 IPA 交給他人**，必須同時向取得者提供對應原始碼：
後台合規頁 `/api/compliance` 的原始碼 ZIP 已含 iOS patch
（`patches/ios-controller-common.patch`）、上游鎖定 revision 與建置腳本，
請把該下載連結附在 TestFlight 測試說明中，並保留 AGPL-3.0 通知。
