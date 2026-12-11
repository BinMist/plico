//! 检查更新：读 Gitee 仓库的最新 Release，拿不到就退回 `version.json`。

use std::time::Duration;

use serde::{Deserialize, Serialize};

/// 仓库坐标，发布到别处时只改这两行。
const REPO: &str = "binsail/plico";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    pub current: String,
    pub latest: String,
    pub has_update: bool,
    pub url: String,
    pub notes: String,
    pub published_at: String,
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    created_at: String,
    #[serde(default)]
    html_url: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VersionFile {
    version: String,
    #[serde(default)]
    notes: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    published_at: String,
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(12)))
        .user_agent(concat!("Plico/", env!("CARGO_PKG_VERSION")))
        .build()
        .new_agent()
}

fn get_text(url: &str) -> Result<String, String> {
    let mut response = agent()
        .get(url)
        .call()
        .map_err(|error| format!("请求失败：{error}"))?;
    response
        .body_mut()
        .read_to_string()
        .map_err(|error| format!("读取响应失败：{error}"))
}

/// 0.1.0 / v0.1.0 / 0.1.0-beta 都按数字段比，够用。
fn parse_version(text: &str) -> Vec<u64> {
    text.trim()
        .trim_start_matches('v')
        .split(['.', '-', '+'])
        .map(|part| {
            part.chars()
                .take_while(|c| c.is_ascii_digit())
                .collect::<String>()
        })
        .map(|digits| digits.parse::<u64>().unwrap_or(0))
        .collect()
}

fn is_newer(latest: &str, current: &str) -> bool {
    let latest = parse_version(latest);
    let current = parse_version(current);
    let len = latest.len().max(current.len());
    for index in 0..len {
        let left = *latest.get(index).unwrap_or(&0);
        let right = *current.get(index).unwrap_or(&0);
        if left != right {
            return left > right;
        }
    }
    false
}

fn from_release(current: &str) -> Result<UpdateInfo, String> {
    let url = format!("https://gitee.com/api/v5/repos/{REPO}/releases/latest");
    let text = get_text(&url)?;
    let release: Release =
        serde_json::from_str(&text).map_err(|error| format!("解析 Release 失败：{error}"))?;
    if release.tag_name.trim().is_empty() {
        return Err("Release 里没有版本号".to_string());
    }
    Ok(UpdateInfo {
        current: current.to_string(),
        latest: release.tag_name.trim_start_matches('v').to_string(),
        has_update: is_newer(&release.tag_name, current),
        url: if release.html_url.is_empty() {
            format!("https://gitee.com/{REPO}/releases")
        } else {
            release.html_url
        },
        notes: release.body,
        published_at: release.created_at,
    })
}

fn from_version_file(current: &str) -> Result<UpdateInfo, String> {
    let url = format!("https://gitee.com/{REPO}/raw/main/version.json");
    let text = get_text(&url)?;
    let file: VersionFile =
        serde_json::from_str(&text).map_err(|error| format!("解析 version.json 失败：{error}"))?;
    Ok(UpdateInfo {
        current: current.to_string(),
        latest: file.version.trim_start_matches('v').to_string(),
        has_update: is_newer(&file.version, current),
        url: if file.url.is_empty() {
            format!("https://gitee.com/{REPO}/releases")
        } else {
            file.url
        },
        notes: file.notes,
        published_at: file.published_at,
    })
}

/// 先问 Releases，失败再读仓库里的 `version.json`（还没发版时这条能用）。
pub fn check(current: &str) -> Result<UpdateInfo, String> {
    match from_release(current) {
        Ok(info) => Ok(info),
        Err(release_error) => from_version_file(current)
            .map_err(|file_error| format!("{release_error}；{file_error}")),
    }
}

#[cfg(test)]
mod tests {
    use super::{check, is_newer};

    #[test]
    fn compares_versions() {
        assert!(is_newer("0.1.1", "0.1.0"));
        assert!(is_newer("v0.2", "0.1.9"));
        assert!(is_newer("1.0.0", "0.99.99"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("v0.1", "0.1.0"));
        assert!(!is_newer("0.0.9", "0.1.0"));
    }

    /// 需要联网，默认跳过：`cargo test -p plico -- --ignored`
    #[test]
    #[ignore]
    fn reaches_gitee() {
        let info = check("0.0.1").expect("应该能读到发布信息");
        println!("{info:?}");
        assert!(info.has_update);
        assert!(!info.latest.starts_with('v'));
    }
}