//! 授權合規頁與對應原始碼提供（AGPL-3.0 §13）。
//!
//! 受管模式的 hbbs/hbbr 與自訂用戶端是修改過的 AGPL-3.0 程式
//! （rustdesk-server / rustdesk / hbb_common）。依 AGPL-3.0 §13，
//! 透過網路與修改版互動的使用者，必須能取得對應原始碼（Corresponding Source）。
//! 本模組提供未登入即可存取的合規頁與原始碼 ZIP：內含全部 patch、
//! 上游鎖定 revision（sources.json）、建置腳本與 AGPL-3.0 全文，
//! 依 README-source.md 的步驟即可取得精確上游原始碼並重現修改版。
//!
//! 內嵌檔案是 `upstream/` 對應檔案的副本（api 的 Docker build context
//! 只有 api/ 目錄，無法直接引用 upstream/）。副本與正本的一致性
//! 由本檔的 `embedded_copies_match_upstream` 測試鎖住，CI 會執行。

use axum::http::{header, StatusCode};
use axum::response::IntoResponse;
use std::io::{Cursor, Write};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

/// (ZIP 內路徑, 內容)。內容以 include_str! 內嵌，確保映像內一定可取得。
const SOURCE_FILES: &[(&str, &str)] = &[
    (
        "README-source.md",
        include_str!("../compliance/README-source.md"),
    ),
    ("AGPL-3.0.txt", include_str!("../compliance/AGPL-3.0.txt")),
    ("sources.json", include_str!("../compliance/sources.json")),
    ("checkout.py", include_str!("../compliance/checkout.py")),
    (
        "build_worker.py",
        include_str!("../compliance/build_worker.py"),
    ),
    ("build_ios.py", include_str!("../compliance/build_ios.py")),
    (
        "managed-core.Dockerfile",
        include_str!("../compliance/managed-core.Dockerfile"),
    ),
    (
        "patches/server.patch",
        include_str!("../compliance/patches/server.patch"),
    ),
    (
        "patches/client.patch",
        include_str!("../compliance/patches/client.patch"),
    ),
    (
        "patches/client-common.patch",
        include_str!("../compliance/patches/client-common.patch"),
    ),
    (
        "patches/ios-controller-common.patch",
        include_str!("../compliance/patches/ios-controller-common.patch"),
    ),
];

const AGPL_TEXT: &str = include_str!("../compliance/AGPL-3.0.txt");
const SOURCES_JSON: &str = include_str!("../compliance/sources.json");

fn upstream_summary() -> (String, String, String, String) {
    let value: serde_json::Value =
        serde_json::from_str(SOURCES_JSON).unwrap_or(serde_json::Value::Null);
    let pick = |kind: &str, field: &str| {
        value[kind][field]
            .as_str()
            .unwrap_or("（見 sources.json）")
            .to_string()
    };
    (
        pick("server", "version"),
        pick("server", "revision"),
        pick("client", "version"),
        pick("client", "revision"),
    )
}

/// 未登入可見的合規頁：商標聲明、AGPL 通知與原始碼下載連結。
pub async fn compliance_page() -> impl IntoResponse {
    let (server_version, server_revision, client_version, client_revision) = upstream_summary();
    let html = format!(
        r#"<!doctype html>
<html lang="zh-Hant">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>授權與原始碼</title>
<style>
body {{ font-family: system-ui, sans-serif; margin: 2rem auto; max-width: 44rem; padding: 0 1rem; line-height: 1.7; }}
code {{ background: #f3f4f6; padding: 0.1em 0.35em; border-radius: 4px; word-break: break-all; }}
</style>
</head>
<body>
<h1>授權與原始碼</h1>
<p>本系統為非官方的自架管理伺服器，未獲 RustDesk / Purslane Tech Pte. Ltd. 背書；
RustDesk 為其商標，本頁與本系統僅以描述相容性的方式提及該名稱。
本系統不是 RustDesk Server Pro，也不包含其程式碼或授權。</p>
<h2>AGPL-3.0 元件與對應原始碼</h2>
<p>受管模式的連線核心（hbbs/hbbr）與自訂用戶端，是修改自下列 AGPL-3.0 開源專案：</p>
<ul>
<li><a href="https://github.com/rustdesk/rustdesk-server">rustdesk-server</a>
{server_version}，鎖定 revision <code>{server_revision}</code>（含 hbb_common 子模組）</li>
<li><a href="https://github.com/rustdesk/rustdesk">rustdesk</a> 用戶端
{client_version}，鎖定 revision <code>{client_revision}</code>（含 hbb_common 子模組）</li>
</ul>
<p>依 GNU Affero General Public License v3.0 第 13 條，透過網路與上述修改版互動的使用者，
可在此取得對應原始碼（Corresponding Source）：</p>
<p><a href="/api/compliance/source.zip"><strong>下載對應原始碼（source.zip）</strong></a></p>
<p>ZIP 內含全部修改 patch、上游鎖定 revision（sources.json）、建置腳本與
<a href="/api/compliance/AGPL-3.0.txt">AGPL-3.0 全文</a>；
依 ZIP 內 README-source.md 的步驟取得精確上游原始碼並套用 patch，
即可重現本系統所用的修改版核心與用戶端。</p>
</body>
</html>
"#
    );
    ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], html)
}

/// AGPL-3.0 全文（純文字）。
pub async fn agpl_text() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        AGPL_TEXT,
    )
}

fn build_source_zip() -> Result<Vec<u8>, zip::result::ZipError> {
    let mut archive = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    for (path, content) in SOURCE_FILES {
        archive.start_file(*path, options)?;
        archive.write_all(content.as_bytes())?;
    }
    Ok(archive.finish()?.into_inner())
}

/// 對應原始碼 ZIP 下載（未登入可存取）。
pub async fn source_zip() -> impl IntoResponse {
    match build_source_zip() {
        Ok(bytes) => (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, "application/zip".to_string()),
                (
                    header::CONTENT_DISPOSITION,
                    "attachment; filename=\"corresponding-source.zip\"".to_string(),
                ),
            ],
            bytes,
        )
            .into_response(),
        Err(error) => {
            tracing::error!("建立對應原始碼 ZIP 失敗：{error}");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "source archive unavailable",
            )
                .into_response()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// 內嵌副本必須與 upstream/ 正本逐字節一致，避免 patch 漂移。
    /// 僅在完整 repo checkout（CI、本機開發）時檢查；只取 api/ 目錄時跳過。
    #[test]
    fn embedded_copies_match_upstream() {
        let upstream = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../upstream");
        if !upstream.is_dir() {
            return;
        }
        let pairs: &[(&str, &str)] = &[
            ("sources.json", "sources.json"),
            ("checkout.py", "checkout.py"),
            ("build_worker.py", "build_worker.py"),
            ("build_ios.py", "build_ios.py"),
            ("managed-core.Dockerfile", "Dockerfile"),
            ("patches/server.patch", "patches/server.patch"),
            ("patches/client.patch", "patches/client.patch"),
            ("patches/client-common.patch", "patches/client-common.patch"),
            (
                "patches/ios-controller-common.patch",
                "patches/ios-controller-common.patch",
            ),
        ];
        for (embedded_path, upstream_path) in pairs {
            let embedded = SOURCE_FILES
                .iter()
                .find(|(path, _)| path == embedded_path)
                .map(|(_, content)| *content)
                .unwrap_or_else(|| panic!("missing embedded file {embedded_path}"));
            let original = std::fs::read_to_string(upstream.join(upstream_path))
                .unwrap_or_else(|e| panic!("read upstream/{upstream_path}: {e}"));
            assert_eq!(
                embedded, original,
                "api/src/compliance/{embedded_path} 與 upstream/{upstream_path} 不一致，\
                 請同步副本（cp upstream/{upstream_path} api/src/compliance/{embedded_path}）"
            );
        }
    }

    #[test]
    fn source_zip_contains_patches_and_license() {
        let bytes = build_source_zip().expect("build zip");
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).expect("open zip");
        let names: Vec<String> = (0..archive.len())
            .map(|i| archive.by_index(i).unwrap().name().unwrap().into_owned())
            .collect();
        for expected in [
            "README-source.md",
            "AGPL-3.0.txt",
            "sources.json",
            "checkout.py",
            "patches/server.patch",
            "patches/client.patch",
        ] {
            assert!(names.iter().any(|n| n == expected), "missing {expected}");
        }
        assert!(AGPL_TEXT.contains("GNU AFFERO GENERAL PUBLIC LICENSE"));
    }
}
