//! Admin strategy write schema and managed delivery key allowlist.
use serde::Serialize;
use serde_json::{json, Value};
use std::net::IpAddr;

use crate::error::ApiError;

// Bump when the editor schema changes; keep the legacy `options` envelope.
const VERSION: u32 = 2;
// Supported managed build baseline, not a claim about older stock client releases.
const MIN_CLIENT_VERSION: &str = "1.5.5";

pub(super) struct OptionSpec {
    pub(super) key: &'static str,
    pub(super) aliases: &'static [&'static str],
    label: &'static str,
    category: &'static str,
    description: &'static str,
    sensitive: bool,
    rule: Rule,
}

#[derive(Clone, Copy)]
enum Rule {
    Bool(bool),
    Number {
        min: u64,
        max: u64,
        default: u64,
        unit: &'static str,
    },
    Enum {
        choices: &'static [&'static str],
        default: &'static str,
    },
    IdWhitelist,
    IpWhitelist,
}

const fn toggle(
    key: &'static str,
    aliases: &'static [&'static str],
    label: &'static str,
    category: &'static str,
    description: &'static str,
    default: bool,
) -> OptionSpec {
    OptionSpec {
        key,
        aliases,
        label,
        category,
        description,
        sensitive: true,
        rule: Rule::Bool(default),
    }
}

pub(super) const OPTIONS: &[OptionSpec] = &[
    toggle("enable-keyboard", &[], "允許鍵盤與滑鼠", "permissions", "允許控制端操作鍵盤與滑鼠。", true),
    toggle("enable-clipboard", &["allow-clipboard"], "允許剪貼簿", "permissions", "允許同步剪貼簿內容。", true),
    toggle("enable-file-transfer", &["allow-file-transfer"], "允許檔案傳輸", "permissions", "允許控制端與受控端互傳檔案。", true),
    toggle("enable-audio", &[], "啟用音訊", "permissions", "允許傳送受控端音訊。", true),
    toggle("enable-camera", &[], "啟用攝影機", "permissions", "允許控制端查看受控端攝影機。", true),
    toggle("enable-terminal", &[], "啟用終端機", "permissions", "允許使用遠端終端機。", true),
    toggle("enable-tunnel", &[], "啟用 TCP 通道", "permissions", "允許使用 TCP 通道轉送連線。", true),
    toggle("enable-remote-restart", &["allow-restart", "allow-remote-restart"], "允許遠端重新啟動", "permissions", "允許控制端重新啟動受控端。", true),
    toggle("allow-remote-config-modification", &[], "允許遠端配置修改", "security", "允許從遠端更改受控端設定。", false),
    toggle("allow-auto-disconnect", &[], "啟用閒置自動中斷", "session", "逾閒置時間後中斷連線。", false),
    OptionSpec {
        key: "auto-disconnect-timeout", aliases: &[], label: "閒置中斷時間", category: "session",
        description: "以分鐘計算的整數（0–65535）；0 代表沿用用戶端預設 10 分鐘。需啟用閒置自動中斷。",
        sensitive: false,
        // Match the pinned client's desktop input range and its runtime fallback.
        rule: Rule::Number { min: 0, max: 65535, default: 10, unit: "minutes" },
    },
    toggle("enable-remote-printer", &["allow-remote-printing"], "允許遠端列印", "permissions", "允許使用遠端列印功能。", true),
    toggle("enable-privacy-mode", &[], "允許隱私模式", "security", "允許控制端啟用隱私模式。", true),
    toggle("enable-record-session", &["enable-record"], "允許錄製工作階段", "session", "允許錄製遠端工作階段。", true),
    toggle("enable-block-input", &["block-input"], "封鎖使用者輸入", "security", "允許控制端封鎖受控端本機輸入。", true),
    toggle("allow-auto-record-incoming", &["allow-auto-record"], "自動錄製傳入連線", "session", "自動錄製傳入的遠端工作階段。", false),
    OptionSpec {
        key: "id-whitelist", aliases: &[], label: "設備 ID 允許清單", category: "security",
        description: "以逗號分隔設備 ID，可含伺服器後綴與萬用字元 *、?；項目內不可含空白或分號。空字串（或單一逗號）表示不限制 ID；此清單不代替身分驗證。",
        sensitive: true, rule: Rule::IdWhitelist,
    },
    OptionSpec {
        key: "access-mode", aliases: &[], label: "傳入連線存取模式", category: "security",
        description: "選擇傳入連線的權限模式。",
        sensitive: true,
        rule: Rule::Enum { choices: &["custom", "full", "view"], default: "custom" },
    },
    OptionSpec {
        key: "approve-mode", aliases: &[], label: "傳入連線核准方式", category: "security",
        description: "選擇以密碼或手動確認接受傳入連線。",
        sensitive: true,
        rule: Rule::Enum { choices: &["password", "click", "password-click"], default: "password-click" },
    },
    OptionSpec {
        key: "verification-method", aliases: &[], label: "密碼驗證方式", category: "security",
        description: "選擇允許使用臨時密碼、永久密碼或兩者。",
        sensitive: true,
        rule: Rule::Enum { choices: &["use-temporary-password", "use-permanent-password", "use-both-passwords"], default: "use-both-passwords" },
    },
    OptionSpec {
        key: "temporary-password-length", aliases: &[], label: "臨時密碼長度", category: "security",
        description: "臨時密碼只能設定為 6、8 或 10 位數。",
        sensitive: true,
        rule: Rule::Enum { choices: &["6", "8", "10"], default: "6" },
    },
    toggle("enable-lan-discovery", &[], "允許區域網路探索", "network", "允許區域網路上的對等端探索此設備。", true),
    toggle("allow-numeric-one-time-password", &[], "允許數字一次性密碼", "security", "允許使用純數字格式的一次性（臨時）密碼。", false),
    toggle("allow-only-conn-window-open", &[], "僅在主視窗開啟時允許連線", "security", "啟用後，受控端 RustDesk 主視窗未開啟時會拒絕傳入連線。", false),
    OptionSpec {
        key: "whitelist", aliases: &[], label: "IP 允許清單", category: "network",
        description: "以逗號分隔 IPv4／IPv6 位址或 CIDR 網段。空字串（或單一逗號）表示不限制來源 IP。",
        sensitive: true,
        rule: Rule::IpWhitelist,
    },
];

#[derive(Serialize)]
struct CatalogOption {
    key: &'static str,
    label: &'static str,
    #[serde(rename = "type")]
    kind: &'static str,
    category: &'static str,
    default: Value,
    description: &'static str,
    min_client_version: &'static str,
    sensitive: bool,
    aliases: &'static [&'static str],
    #[serde(skip_serializing_if = "Option::is_none")]
    min: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    unit: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    format: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    choices: Option<Vec<&'static str>>,
}

pub(super) fn catalog() -> Value {
    let options: Vec<_> = OPTIONS
        .iter()
        .map(|spec| {
            let (kind, default, bounds, unit, format, choices) = match spec.rule {
                Rule::Bool(default) => ("bool", json!(default), None, None, None, None),
                Rule::Number {
                    min,
                    max,
                    default,
                    unit,
                } => (
                    "number",
                    json!(default),
                    Some((min, max)),
                    Some(unit),
                    None,
                    None,
                ),
                Rule::Enum { choices, default } => (
                    "enum",
                    json!(default),
                    None,
                    None,
                    None,
                    Some(choices.to_vec()),
                ),
                Rule::IdWhitelist => ("string", json!(""), None, None, Some("id-whitelist"), None),
                Rule::IpWhitelist => ("string", json!(","), None, None, Some("ip-whitelist"), None),
            };
            CatalogOption {
                key: spec.key,
                label: spec.label,
                kind,
                category: spec.category,
                default,
                description: spec.description,
                min_client_version: MIN_CLIENT_VERSION,
                sensitive: spec.sensitive,
                aliases: spec.aliases,
                min: bounds.map(|(min, _)| min),
                max: bounds.map(|(_, max)| max),
                unit,
                format,
                choices,
            }
        })
        .collect();
    json!({ "version": VERSION, "options": options })
}

pub(super) fn validate_settings(settings: &str, previous: Option<&str>) -> Result<(), ApiError> {
    // Existing records can contain historical data that would not pass today's validation.
    if previous == Some(settings) {
        return Ok(());
    }
    let new: Value = serde_json::from_str(settings)
        .map_err(|e| ApiError::bad_request(format!("settings 非合法 JSON: {e}")))?;
    let new = new
        .as_object()
        .ok_or_else(|| ApiError::bad_request("settings 必須為 JSON 物件"))?;
    let previous: Option<Value> = previous.and_then(|old| serde_json::from_str(old).ok());
    let previous = previous.as_ref().and_then(Value::as_object);
    for (key, value) in new {
        if previous.and_then(|old| old.get(key)) == Some(value) {
            continue;
        }
        let spec = OPTIONS
            .iter()
            .find(|spec| spec.key == key || spec.aliases.contains(&key.as_str()))
            .ok_or_else(|| ApiError::bad_request(format!("settings 不支援設定鍵 {key:?}")))?;
        if !spec.rule.accepts(value) {
            return Err(ApiError::bad_request(format!(
                "settings.{key} 格式錯誤：{}",
                spec.rule.expected()
            )));
        }
    }
    Ok(())
}

impl Rule {
    fn accepts(self, value: &Value) -> bool {
        match self {
            Self::Bool(_) => value.is_boolean() || matches!(value.as_str(), Some("Y" | "N")),
            Self::Number { min, max, .. } => value
                .as_u64()
                .or_else(|| {
                    let text = value.as_str()?;
                    if !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit()) {
                        text.parse().ok()
                    } else {
                        None
                    }
                })
                .is_some_and(|number| (min..=max).contains(&number)),
            Self::Enum { choices, .. } => value
                .as_str()
                .is_some_and(|choice| choices.contains(&choice)),
            Self::IdWhitelist => value.as_str().is_some_and(|text| {
                if text.chars().any(char::is_control) {
                    return false;
                }
                let text = text.trim();
                // The stock and customized client use "" and "," respectively to clear it.
                matches!(text, "" | ",")
                    || text.split(',').all(|entry| {
                        let entry = entry.trim();
                        !entry.is_empty()
                            && !entry.chars().any(|ch| ch.is_whitespace() || ch == ';')
                    })
            }),
            Self::IpWhitelist => value.as_str().is_some_and(|text| {
                if text.chars().any(char::is_control) {
                    return false;
                }
                let text = text.trim();
                matches!(text, "" | ",")
                    || text.split(',').all(|entry| {
                        let entry = entry.trim();
                        !entry.is_empty()
                            && !entry.chars().any(|ch| ch.is_whitespace() || ch == ';')
                            && (entry.parse::<IpAddr>().is_ok()
                                || entry.parse::<ipnet::IpNet>().is_ok())
                    })
            }),
        }
    }

    fn expected(self) -> String {
        match self {
            Self::Bool(_) => "請使用布林值 true／false 或字串 Y／N".into(),
            Self::Number { min, max, unit, .. } => {
                let label = if unit == "port" {
                    "連接埠"
                } else {
                    "分鐘"
                };
                format!("請輸入 {min}–{max} 的整數{label}或數字字串")
            }
            Self::Enum { choices, .. } => {
                format!("請選擇以下其中一個值：{}", choices.join("、"))
            }
            Self::IdWhitelist => "請使用以逗號分隔的設備 ID 字串".into(),
            Self::IpWhitelist => "請使用以逗號分隔的 IPv4／IPv6 位址或 CIDR 網段".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::routes::managed::managed_strategy_options;
    use std::collections::BTreeSet;

    #[test]
    fn catalog_matches_client_allowlist_and_has_complete_metadata() {
        let payload = catalog();
        assert_eq!(payload["version"], 2);
        let options = payload["options"].as_array().unwrap();
        assert_eq!(options.len(), 25);
        let keys: BTreeSet<_> = options
            .iter()
            .map(|option| option["key"].as_str().unwrap())
            .collect();
        assert_eq!(keys.len(), options.len());
        let patch = include_str!("../compliance/patches/client.patch");
        assert_eq!(
            patch,
            include_str!("../../../upstream/patches/client.patch")
        );
        let (_, list) = patch
            .split_once("const POLICY_OPTIONS: &[&str] = &[\n")
            .unwrap();
        let (list, _) = list.split_once("+    ];").unwrap();
        let client_keys: BTreeSet<_> = list
            .lines()
            .map(|line| {
                line.strip_prefix("+        \"")
                    .unwrap()
                    .strip_suffix("\",")
                    .unwrap()
            })
            .collect();
        assert_eq!(keys, client_keys);
        let mut all_names = keys.clone();
        let mut settings = serde_json::Map::new();
        for option in options {
            for field in ["label", "description", "category", "min_client_version"] {
                assert!(!option[field].as_str().unwrap().is_empty());
            }
            for alias in option["aliases"].as_array().unwrap() {
                assert!(all_names.insert(alias.as_str().unwrap()));
            }
            assert!(option["sensitive"].is_boolean());
            match option["type"].as_str().unwrap() {
                "bool" => assert!(option["default"].is_boolean()),
                "number" => {
                    assert!(option["min"].as_u64().is_some());
                    assert!(option["max"].as_u64().is_some());
                    match option["key"].as_str().unwrap() {
                        "auto-disconnect-timeout" => {
                            assert_eq!(
                                (option["min"].as_u64(), option["max"].as_u64()),
                                (Some(0), Some(65535))
                            );
                            assert_eq!(option["unit"], "minutes");
                        }
                        other => panic!("Unexpected numeric option {other}"),
                    }
                }
                "string" => {
                    assert!(matches!(
                        option["format"].as_str(),
                        Some("id-whitelist" | "ip-whitelist")
                    ));
                    assert_eq!(option["sensitive"], true);
                }
                "enum" => {
                    let choices = option["choices"].as_array().unwrap();
                    assert!(!choices.is_empty());
                    assert!(choices.contains(&option["default"]));
                }
                other => panic!("Unexpected catalog type {other}"),
            }
            settings.insert(
                option["key"].as_str().unwrap().into(),
                option["default"].clone(),
            );
        }
        assert_eq!(all_names.len(), 33); // 25 canonical keys plus 8 historical aliases.
        let settings = Value::Object(settings);
        assert!(validate_settings(&settings.to_string(), None).is_ok());
        let delivered = managed_strategy_options(&settings);
        assert_eq!(
            delivered
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect::<BTreeSet<_>>(),
            keys
        );
    }

    #[test]
    fn managed_client_patch_has_a_complete_managed_module_hunk() {
        let patch = include_str!("../compliance/patches/client.patch");
        let managed = patch.split_once("+++ b/src/managed.rs\n").unwrap().1;
        let (hunk, _) = managed.split_once("\ndiff --git ").unwrap();
        let (header, body) = hunk.split_once('\n').unwrap();
        let declared_lines = header
            .strip_prefix("@@ -0,0 +1,")
            .unwrap()
            .strip_suffix(" @@")
            .unwrap()
            .parse::<usize>()
            .unwrap();
        let actual_lines = body
            .lines()
            .take_while(|line| line.starts_with('+'))
            .count();
        assert_eq!(declared_lines, actual_lines);
    }

    #[test]
    fn writes_validate_types_ranges_and_client_wire_formats() {
        for valid in [
            "{}",
            r#"{"enable-audio":false,"allow-clipboard":"Y","enable-record":"N"}"#,
            r#"{"auto-disconnect-timeout":0}"#,
            r#"{"auto-disconnect-timeout":"65535"}"#,
            r#"{"id-whitelist":"123456789, office*, desk?@example.com:21116, 台北"}"#,
            r#"{"id-whitelist":""}"#,
            r#"{"id-whitelist":","}"#,
            r#"{"access-mode":"custom","approve-mode":"password-click","verification-method":"use-both-passwords","temporary-password-length":"6"}"#,
            r#"{"enable-lan-discovery":true,"allow-numeric-one-time-password":true,"allow-only-conn-window-open":false}"#,
            r#"{"allow-only-conn-window-open":true,"whitelist":"192.168.1.0/24,2001:db8::1"}"#,
            r#"{"whitelist":""}"#,
            r#"{"whitelist":","}"#,
        ] {
            assert!(validate_settings(valid, None).is_ok(), "{valid}");
        }
        for invalid in [
            "{",
            "[]",
            "null",
            r#"{"enable-audio":"true"}"#,
            r#"{"allow-clipboard":1}"#,
            r#"{"auto-disconnect-timeout":-1}"#,
            r#"{"auto-disconnect-timeout":3.5}"#,
            r#"{"auto-disconnect-timeout":65536}"#,
            r#"{"auto-disconnect-timeout":"1e2"}"#,
            r#"{"access-mode":"admin"}"#,
            r#"{"approve-mode":"always"}"#,
            r#"{"verification-method":"none"}"#,
            r#"{"temporary-password-length":"7"}"#,
            r#"{"enable-lan-discovery":"true"}"#,
            r#"{"allow-numeric-one-time-password":"true"}"#,
            r#"{"allow-only-conn-window-open":1}"#,
            r#"{"direct-server":true}"#,
            r#"{"direct-access-port":21118}"#,
            r#"{"whitelist":["192.168.1.1"]}"#,
            r#"{"whitelist":"192.168.1.999"}"#,
            r#"{"whitelist":"192.168.1.0/99"}"#,
            r#"{"whitelist":"192.168.1.0/24,,10.0.0.1"}"#,
            r#"{"id-whitelist":["office"]}"#,
            r#"{"id-whitelist":"desk one"}"#,
            r#"{"id-whitelist":"office;desk"}"#,
            r#"{"id-whitelist":"office,,desk"}"#,
            r#"{"old-unlisted-setting":true}"#,
        ] {
            let err = validate_settings(invalid, None).expect_err(invalid);
            assert_eq!(err.status, axum::http::StatusCode::BAD_REQUEST);
        }
    }

    #[test]
    fn historical_values_round_trip_without_expanding_delivery() {
        let previous = r#"{"old-unlisted-setting":{"description":"old"},"enable-audio":"old-format","allow-restart":false,"allow-remote-restart":true,"allow-clipboard":false,"enable-clipboard":"Y"}"#;
        let next = r#"{"old-unlisted-setting":{"description":"old"},"enable-audio":"old-format","allow-restart":false,"allow-remote-restart":true,"allow-clipboard":false,"enable-clipboard":"Y","auto-disconnect-timeout":5}"#;
        assert!(validate_settings(next, Some(previous)).is_ok());
        assert!(validate_settings(next, None).is_err());
        assert!(
            validate_settings(&next.replace("\"old\"", "\"changed\""), Some(previous)).is_err()
        );
        assert!(validate_settings(
            &next.replace("old-format", "another-format"),
            Some(previous)
        )
        .is_err());
        assert!(validate_settings("[]", Some("[]")).is_ok());
        assert_eq!(
            managed_strategy_options(&serde_json::from_str(next).unwrap()),
            json!({
                "enable-audio": "old-format", "enable-remote-restart": "N",
                "enable-clipboard": "Y", "auto-disconnect-timeout": "5"
            })
        );
    }
}
