use std::time::Duration;
use tokio::process::Command;

const QUERY: &str = r#"query=query {repository(owner:"AlkaidLab",name:"foundation-sunshine"){nameWithOwner visibility viewerHasStarred}}"#;

fn parse_status(bytes: &[u8]) -> Option<bool> {
    let reply: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let repo = &reply["data"]["repository"];
    if reply.get("errors").is_some()
        || repo["nameWithOwner"] != "AlkaidLab/foundation-sunshine"
        || repo["visibility"] != "PUBLIC"
    {
        return None;
    }
    repo["viewerHasStarred"].as_bool()
}

// No executable, arguments, account or repository come from the WebView.
// Only use the standard installation, never a gh.exe in the working directory.
async fn read_status() -> Option<bool> {
    let program = std::path::PathBuf::from(std::env::var_os("ProgramFiles")?)
        .join("GitHub CLI")
        .join("gh.exe");
    if !program.is_absolute() || !program.is_file() {
        return None;
    }
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    let output = tokio::time::timeout(
        Duration::from_secs(3),
        cmd.args(["api", "--hostname", "github.com", "graphql", "-f", QUERY])
            .env("GH_PROMPT_DISABLED", "1")
            .env("GH_NO_UPDATE_NOTIFIER", "1")
            .env_remove("GH_TOKEN")
            .env_remove("GITHUB_TOKEN")
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .ok()?
    .ok()?;
    if !output.status.success() {
        return None;
    }
    parse_status(&output.stdout)
}

#[cfg(not(standalone_test))]
#[tauri::command]
pub async fn check_foundation_star(window: tauri::WebviewWindow) -> Option<bool> {
    if window.label() != "main" {
        return None;
    }
    static ACTIVE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _guard = ACTIVE.try_lock().ok()?;
    read_status().await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_accept_complete_public_repository_results() {
        let valid = r#"{"data":{"repository":{"nameWithOwner":"AlkaidLab/foundation-sunshine","visibility":"PUBLIC","viewerHasStarred":true}}}"#;
        assert_eq!(parse_status(valid.as_bytes()), Some(true));
        assert_eq!(
            parse_status(valid.replace("true", "false").as_bytes()),
            Some(false)
        );
        for bad in [
            valid.replace("true", "null"),
            valid.replace("true", "\"true\""),
            valid.replace("PUBLIC", "PRIVATE"),
            valid.replace("foundation-sunshine", "other"),
            valid.replace("\"data\"", "\"errors\":[{}],\"data\""),
            String::new(),
        ] {
            assert_eq!(parse_status(bad.as_bytes()), None);
        }
    }

    #[tokio::test]
    #[ignore = "requires an authenticated GitHub CLI and network"]
    async fn live_read_only() {
        assert!(read_status().await.is_some());
    }
}
