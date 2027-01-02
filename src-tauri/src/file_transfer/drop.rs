//! Per-user inbox. Only a single worker may reserve space and commit a file.
use crate::sunshine::{self, HostClient};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
    time::Duration,
};
use uuid::Uuid;

#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Policy {
    enabled: bool,
    devices: Vec<String>,
    directory: PathBuf,
    file_gib: u64,
    batch_gib: u64,
    reserve_mib: u64,
}
fn home() -> Result<PathBuf, String> {
    let dir = dirs::data_local_dir()
        .ok_or("profile")?
        .join("Foundation/Drop");
    fs::create_dir_all(&dir).map_err(|_| "profile")?;
    Ok(dir)
}
fn load() -> Result<Policy, String> {
    let path = home()?.join("policy.json");
    if path.exists() {
        return serde_json::from_slice(&fs::read(path).map_err(|_| "settings")?)
            .map_err(|_| "settings".into());
    }
    Ok(Policy {
        enabled: false,
        devices: vec![],
        directory: dirs::download_dir()
            .ok_or("downloads")?
            .join("Foundation Inbox"),
        file_gib: 16,
        batch_gib: 64,
        reserve_mib: 512,
    })
}
fn persist(path: &Path, data: &impl Serialize) -> Result<(), String> {
    let tmp = path.with_extension(Uuid::new_v4().to_string());
    let mut f = File::create_new(&tmp).map_err(|_| "journal")?;
    serde_json::to_writer(&mut f, data).map_err(|_| "journal")?;
    f.sync_all().map_err(|_| "journal")?;
    drop(f);
    fs::rename(tmp, path).map_err(|_| "journal".into())
}
static POLICY: LazyLock<Mutex<Option<Policy>>> = LazyLock::new(|| Mutex::new(load().ok()));
fn current() -> Result<Policy, String> {
    POLICY.lock().unwrap().clone().ok_or("settings".into())
}

#[tauri::command]
pub async fn drop_settings(policy: Option<Policy>) -> Result<Value, String> {
    if !cfg!(windows) {
        return Err("unsupported".into());
    }
    if let Some(p) = policy {
        if !(1..=1024).contains(&p.file_gib)
            || !(p.file_gib..=4096).contains(&p.batch_gib)
            || p.reserve_mib > 1048576
        {
            return Err("limits".into());
        }
        #[cfg(windows)]
        if p.enabled {
            win::directory(&p.directory)?;
        }
        let mut guard = POLICY.lock().unwrap();
        persist(&home()?.join("policy.json"), &p)?;
        *guard = Some(p);
    }
    Ok(json!({"policy":current()?}))
}

#[tauri::command]
pub async fn drop_devices() -> Result<Value, String> {
    let base = sunshine::get_local_sunshine_url().await?;
    let clients = sunshine::create_https_client()?
        .get(format!("{}/api/clients/list", base.trim_end_matches('/')))
        .send()
        .await
        .map_err(|_| "clients")?
        .error_for_status()
        .map_err(|_| "clients")?
        .json::<Value>()
        .await
        .map_err(|_| "clients")?;
    if !clients["named_certs"].is_array() {
        return Err("clients".into());
    }
    Ok(clients["named_certs"].clone())
}

// Only the worker touches the journal. A confirmation applies to this incident alone.
static INCIDENT: Mutex<Option<(String, bool)>> = Mutex::new(None);
#[tauri::command]
pub fn drop_recovery(confirm: Option<String>) -> Result<Option<String>, String> {
    let mut guard = INCIDENT.lock().unwrap();
    if let Some(token) = confirm {
        let Some((id, ack)) = guard.as_mut() else {
            return Err("expired".into());
        };
        if *id != token {
            return Err("expired".into());
        }
        *ack = true;
    }
    Ok(guard
        .as_ref()
        .filter(|(_, ack)| !*ack)
        .map(|(id, _)| id.clone()))
}
#[tauri::command]
pub fn open_drop_inbox() -> Result<(), String> {
    #[cfg(windows)]
    {
        let path = current()?.directory;
        let _locks = win::directory(&path)?;
        std::process::Command::new("explorer.exe")
            .arg(path)
            .spawn()
            .map_err(|_| "open")?;
    }
    Ok(())
}
#[cfg(windows)]
pub use win::start;
#[cfg(windows)]
mod win {
    use super::*;
    use std::os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    };
    use tauri::Emitter;
    use tauri_plugin_notification::NotificationExt;
    use windows::{
        Win32::{Foundation::HANDLE, Storage::FileSystem::*},
        core::PCWSTR,
    };

    fn wide(p: &Path) -> Vec<u16> {
        p.as_os_str().encode_wide().chain([0]).collect()
    }
    fn handle(f: &File) -> HANDLE {
        HANDLE(f.as_raw_handle())
    }
    fn identity(f: &File) -> Result<[u32; 3], String> {
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        unsafe { GetFileInformationByHandle(handle(f), &mut info) }.map_err(|_| "identity")?;
        Ok([
            info.dwVolumeSerialNumber,
            info.nFileIndexHigh,
            info.nFileIndexLow,
        ])
    }
    // Keep every ancestor open without FILE_SHARE_DELETE. Reject junctions before descending.
    pub(super) fn directory(path: &Path) -> Result<Vec<File>, String> {
        use std::path::{Component, Prefix};
        let mut parts = path.components();
        if !matches!(parts.next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_)))
            || parts.next() != Some(Component::RootDir)
            || !parts.all(|p| matches!(p, Component::Normal(_)))
        {
            return Err("unsafe_directory".into());
        }
        let mut locks = vec![];
        for dir in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
            if locks.is_empty()
                && !matches!(unsafe { GetDriveTypeW(PCWSTR(wide(dir).as_ptr())) }, 2 | 3)
            {
                return Err("unsafe_directory".into());
            }
            if dir == path && !dir.exists() {
                fs::create_dir(dir).map_err(|_| "unsafe_directory")?;
            }
            let f = OpenOptions::new()
                .access_mode(FILE_READ_ATTRIBUTES.0)
                .share_mode(3)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
                .open(dir)
                .map_err(|_| "unsafe_directory")?;
            let meta = f.metadata().map_err(|_| "unsafe_directory")?;
            if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
                return Err("unsafe_directory".into());
            }
            locks.push(f);
        }
        Ok(locks)
    }
    fn valid(name: &str) -> bool {
        crate::file_transfer::inbound::valid_component(name)
            && name.encode_utf16().count() <= 255
            && !matches!(
                name.split('.')
                    .next()
                    .unwrap_or("")
                    .trim_end()
                    .to_ascii_uppercase()
                    .as_str(),
                "CONIN$" | "CONOUT$" | "CLOCK$"
            )
    }
    fn candidate(name: &str, n: u32) -> String {
        if n == 0 {
            return name.into();
        }
        let pos = name.rfind('.').filter(|p| *p > 0).unwrap_or(name.len());
        let suffix = format!(" ({n})");
        let (stem, ext) = name.split_at(pos);
        let budget = 255usize.saturating_sub(suffix.len() + ext.encode_utf16().count());
        let mut used = 0;
        let stem: String = stem
            .chars()
            .take_while(|c| {
                used += c.len_utf16();
                used <= budget
            })
            .collect();
        format!("{stem}{suffix}{ext}")
    }
    // ReplaceIfExists stays false. Rename the same handle that received the data.
    fn publish(file: &File, target: &Path) -> Result<(), i32> {
        let name = wide(target);
        let bytes = (name.len() - 1) * 2;
        let len = std::mem::size_of::<FILE_RENAME_INFO>() + bytes;
        let mut buf = vec![0u64; len.div_ceil(8)];
        unsafe {
            let ptr = buf.as_mut_ptr().cast::<FILE_RENAME_INFO>();
            (*ptr).FileNameLength = bytes as u32;
            std::ptr::copy_nonoverlapping(
                name.as_ptr(),
                std::ptr::addr_of_mut!((*ptr).FileName).cast::<u16>(),
                bytes / 2,
            );
            SetFileInformationByHandle(handle(file), FileRenameInfo, ptr.cast(), len as u32)
                .map_err(|e| e.code().0 & 65535)
        }
    }
    #[derive(Serialize, Deserialize)]
    struct Journal {
        #[serde(default)]
        agent: String,
        job: String,
        index: u64,
        temp: PathBuf,
        id: [u32; 3],
        target: Option<PathBuf>,
    }
    fn journal() -> Result<PathBuf, String> {
        Ok(home()?.join("pending.json"))
    }
    fn discard(f: &File) -> Result<(), String> {
        let info = FILE_DISPOSITION_INFO { DeleteFile: true };
        unsafe {
            SetFileInformationByHandle(
                handle(f),
                FileDispositionInfo,
                std::ptr::from_ref(&info).cast(),
                std::mem::size_of_val(&info) as u32,
            )
        }
        .map_err(|_| "cleanup".into())
    }
    fn saved_receipt(reply: &Value, index: u64, name: &str) -> bool {
        reply["state"] == "saved" && reply["index"] == index && reply["finalName"] == name
    }
    async fn recover() -> Result<bool, String> {
        let path = journal()?;
        if !path.try_exists().map_err(|_| "journal")? {
            return Ok(false);
        }
        let record: Journal = serde_json::from_slice(&fs::read(&path).map_err(|_| "journal")?)
            .map_err(|_| "journal")?;
        let _locks = directory(record.temp.parent().ok_or("journal")?)?;
        let saved = if record.temp.try_exists().map_err(|_| "cleanup")? {
            let f = OpenOptions::new()
                .access_mode(DELETE.0 | FILE_READ_ATTRIBUTES.0)
                .share_mode(0)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
                .open(&record.temp)
                .map_err(|_| "cleanup")?;
            if identity(&f)? != record.id {
                return Err("identity".into());
            }
            discard(&f)?;
            false
        } else if let Some(target) = &record.target {
            let f = OpenOptions::new()
                .read(true)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
                .open(target)
                .map_err(|_| "unknown")?;
            if identity(&f)? != record.id {
                return Err("unknown".into());
            }
            let name = target
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or("unknown")?;
            let url = format!(
                "{}/api/v1/file-drop/agent",
                sunshine::get_local_sunshine_url().await?
            );
            let reply = sunshine::create_https_client()?
                .post(url)
                .json(&json!({
                    "op":"recover","agent":record.agent,"jobId":record.job,
                    "index":record.index,"finalName":name
                }))
                .send()
                .await
                .map_err(|_| "offline")?
                .error_for_status()
                .map_err(|_| "unconfirmed")?
                .json::<Value>()
                .await
                .map_err(|_| "unconfirmed")?;
            if !saved_receipt(&reply, record.index, name) {
                return Err("unconfirmed".into());
            }
            true
        } else {
            false
        };
        fs::remove_file(path).map_err(|_| "cleanup")?;
        Ok(saved)
    }
    struct Agent {
        client: HostClient,
        url: String,
        id: String,
        policy: Policy,
    }
    impl Policy {
        fn same_receiver(&self, other: &Policy) -> bool {
            self.enabled
                && other.enabled
                && self.directory == other.directory
                && self.file_gib == other.file_gib
                && self.batch_gib == other.batch_gib
                && self.reserve_mib == other.reserve_mib
        }
    }

    impl Agent {
        fn enabled(&self) -> bool {
            self.policy.enabled
                && crate::clipboard::agent_active()
                && crate::file_transfer::is_enabled()
                && current().is_ok_and(|p| p.same_receiver(&self.policy))
        }
        fn allowed(&self, task: &Value) -> bool {
            self.enabled()
                && task["client"].as_str().is_some_and(|client| {
                    current().is_ok_and(|p| p.devices.iter().any(|id| id == client))
                })
        }
        async fn post(&self, mut body: Value) -> Result<reqwest::Response, String> {
            body["agent"] = json!(self.id);
            let res = self
                .client
                .post(&self.url)
                .json(&body)
                .send()
                .await
                .map_err(|_| "transfer_failed")?;
            if !res.status().is_success() {
                let err = res.json::<Value>().await.unwrap_or_default();
                return Err(if err["error"] == "changed" {
                    "changed"
                } else {
                    "transfer_failed"
                }
                .into());
            }
            Ok(res)
        }
        async fn receive(&self, task: &Value) -> Result<String, String> {
            let file = &task["file"];
            let name = file["name"]
                .as_str()
                .filter(|s| valid(s))
                .ok_or("invalid_name")?;
            let size = file["size"].as_u64().ok_or("size")?;
            let dir = &self.policy.directory;
            let _locks = directory(dir)?;
            let mut free = 0;
            unsafe { GetDiskFreeSpaceExW(PCWSTR(wide(dir).as_ptr()), Some(&mut free), None, None) }
                .map_err(|_| "disk_full")?;
            if size > free.saturating_sub(self.policy.reserve_mib << 20)
                || size > self.policy.file_gib << 30
            {
                return Err("disk_full".into());
            }
            let temp = dir.join(format!(".{}.part", Uuid::new_v4()));
            let mut out = OpenOptions::new()
                .write(true)
                .access_mode(0x40000000 | DELETE.0 | FILE_READ_ATTRIBUTES.0)
                .create_new(true)
                .share_mode(1)
                .open(&temp)
                .map_err(|_| "write_failed")?;
            let result = async {
                let mut rec = Journal {
                    agent: self.id.clone(),
                    job: task["jobId"].as_str().ok_or("job")?.into(),
                    index: file["index"].as_u64().ok_or("index")?,
                    temp: temp.clone(),
                    id: identity(&out)?,
                    target: None,
                };
                persist(&journal()?, &rec)?;
                let mut offset = 0;
                while offset < size {
                    if !self.allowed(task) {
                        return Err("cancelled".into());
                    }
                    let res = self
                        .post(
                            json!({"op":"pull","jobId":rec.job,"index":rec.index,"offset":offset}),
                        )
                        .await?;
                    let bytes = res.bytes().await.map_err(|_| "transfer_failed")?;
                    if bytes.len() as u64
                        != (size - offset).min(crate::file_transfer::inbound::CHUNK)
                    {
                        return Err("transfer_failed".into());
                    }
                    out.write_all(&bytes).map_err(|_| "write_failed")?;
                    offset += bytes.len() as u64;
                }
                out.sync_all().map_err(|_| "write_failed")?;
                let mut zone = temp.as_os_str().to_owned();
                zone.push(":Zone.Identifier");
                fs::write(zone, b"[ZoneTransfer]\r\nZoneId=3\r\n").map_err(|_| "write_failed")?;
                if !self.allowed(task) {
                    return Err("cancelled".into());
                }
                self.post(json!({"op":"commit","jobId":rec.job,"index":rec.index,"offset":offset}))
                    .await?;
                for n in 0..1000 {
                    let final_name = candidate(name, n);
                    if !valid(&final_name) {
                        return Err("invalid_name".into());
                    }
                    let target = dir.join(&final_name);
                    rec.target = Some(target.clone());
                    persist(&journal()?, &rec)?;
                    match publish(&out, &target) {
                        Ok(()) => return Ok(final_name),
                        Err(80 | 183) => continue,
                        Err(_) => break,
                    }
                }
                Err("write_failed".into())
            }
            .await;
            if result.is_err() {
                discard(&out)?;
                drop(out);
                fs::remove_file(journal()?).map_err(|_| "cleanup")?;
            }
            result
        }
    }

    fn notify(app: &tauri::AppHandle, key: &str) {
        static TEXTS: LazyLock<Value> = LazyLock::new(|| {
            serde_json::from_str(include_str!(
                "../../../src/renderer/desktop/i18n/inbox.json"
            ))
            .expect("bundled inbox translations")
        });
        let locale = crate::tray::notification_locale();
        let msg = TEXTS[locale][key]
            .as_str()
            .or_else(|| TEXTS["en"][key].as_str())
            .unwrap();

        let _ = app
            .notification()
            .builder()
            .title("Foundation Inbox")
            .body(msg)
            .show();
    }
    async fn serve(app: &tauri::AppHandle, p: Policy) -> Result<(), String> {
        let agent = Agent {
            client: sunshine::create_transfer_https_client()?,
            url: format!(
                "{}/api/v1/file-drop/agent",
                sunshine::get_local_sunshine_url().await?
            ),
            id: Uuid::new_v4().to_string(),
            policy: p,
        };
        let heartbeat = async {
            loop {
                let enabled = agent.enabled();
                let res = agent
                    .post(json!({
                        "op": "heartbeat",
                        "enabled": enabled,
                        "devices": current().map(|p| p.devices).unwrap_or_default(),
                        "maxFileBytes": agent.policy.file_gib << 30,
                        "maxBatchBytes": agent.policy.batch_gib << 30
                    }))
                    .await;
                if !enabled {
                    return;
                }
                if res.is_err() {
                    tokio::time::sleep(Duration::from_secs(3)).await;
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        };
        let worker = async {
            let mut failures = 0;
            loop {
                tokio::time::sleep(Duration::from_millis(550)).await;
                if !agent.enabled() {
                    return Ok(());
                }
                let Ok(resp) = agent.post(json!({"op":"claim"})).await else {
                    // Re-read the ACL-protected token after a Core restart.
                    failures += 1;
                    if failures >= 4 {
                        return Err("offline".into());
                    }
                    continue;
                };
                failures = 0;
                let task = resp.json::<Value>().await.map_err(|_| "claim")?;
                if task["jobId"].is_null() {
                    continue;
                }
                let result = agent.receive(&task).await;
                let mut report = json!({"jobId":task["jobId"],"index":task["file"]["index"]});
                match &result {
                    Ok(name) => {
                        report["op"] = json!("saved");
                        report["finalName"] = json!(name);
                    }
                    Err(e) => {
                        report["op"] = json!("failed");
                        report["error"] = json!(e);
                    }
                }
                let mut confirmed = false;
                for _ in 0..4 {
                    if let Ok(response) = agent.post(report.clone()).await {
                        confirmed = match &result {
                            Ok(name) => response.json::<Value>().await.is_ok_and(|reply| {
                                saved_receipt(
                                    &reply,
                                    task["file"]["index"].as_u64().unwrap_or(u64::MAX),
                                    name,
                                )
                            }),
                            Err(_) => true,
                        };
                        if confirmed {
                            break;
                        }
                    }
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
                if result.is_ok() && confirmed {
                    fs::remove_file(journal()?).map_err(|_| "journal")?;
                    let _ = app.emit_to("main", "inbox-received", ());
                    notify(app, "received");
                } else if journal()?.exists() {
                    // Keep this lease and the queued items if only the receipt was lost.
                    if result.is_ok() && matches!(recover().await, Ok(true)) {
                        notify(app, "restored");
                        continue;
                    }
                    return Err("check".into());
                }
            }
        };
        tokio::pin!(worker);
        let result = tokio::select! {result=&mut worker=>result, _=heartbeat=>worker.await};
        if !agent.enabled() {
            let _ = agent.post(json!({"op":"heartbeat", "enabled":false, "devices":[], "maxFileBytes":0,"maxBatchBytes":0})).await;
        }
        result
    }
    pub fn start(app: tauri::AppHandle) {
        tauri::async_runtime::spawn(async move {
            let mut delay = 1;
            loop {
                let confirmed = INCIDENT
                    .lock()
                    .unwrap()
                    .as_ref()
                    .is_some_and(|(_, ack)| *ack);
                let outcome = if confirmed {
                    // Explicit acknowledgment discards metadata only, never user files.
                    journal().and_then(|p| {
                        fs::remove_file(p)
                            .map(|_| false)
                            .map_err(|_| "journal".into())
                    })
                } else {
                    recover().await
                };
                if outcome.is_err() {
                    let first = {
                        let mut pending = INCIDENT.lock().unwrap();
                        let first = pending.is_none();
                        if first || confirmed {
                            *pending = Some((Uuid::new_v4().to_string(), false));
                        }
                        first
                    };
                    if first {
                        notify(&app, "recovering");
                    }
                    tokio::time::sleep(Duration::from_secs(delay)).await;
                    delay = (delay * 2).min(30);
                    continue;
                }
                *INCIDENT.lock().unwrap() = None;
                delay = 1;
                if matches!(outcome, Ok(true)) {
                    notify(&app, "restored");
                }
                if let Ok(p) = current() {
                    if p.enabled
                        && crate::clipboard::agent_active()
                        && crate::file_transfer::is_enabled()
                    {
                        let _ = serve(&app, p).await;
                    }
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        });
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn device_edits_keep_the_receiver_generation() {
            let policy = Policy {
                enabled: true,
                devices: vec!["a".into(), "b".into()],
                directory: "inbox".into(),
                file_gib: 1,
                batch_gib: 2,
                reserve_mib: 32,
            };
            let mut changed = policy.clone();
            changed.devices.reverse();
            assert!(policy.same_receiver(&changed));
            changed.devices = vec!["a".into(), "c".into()];
            assert!(policy.same_receiver(&changed));
            changed.enabled = false;
            assert!(!policy.same_receiver(&changed));
        }
        #[test]
        fn receipt_must_match_saved_item() {
            let mut reply = json!({"state":"saved","index":3,"finalName":"a (1).txt"});
            assert!(saved_receipt(&reply, 3, "a (1).txt"));
            assert!(!saved_receipt(&reply, 2, "a (1).txt"));
            assert!(!saved_receipt(&reply, 3, "a.txt"));
            reply["state"] = json!("unknown");
            assert!(!saved_receipt(&reply, 3, "a (1).txt"));
        }
        #[test]
        fn stale_confirmation_cannot_dismiss_a_new_incident() {
            *INCIDENT.lock().unwrap() = Some(("new".into(), false));
            assert!(drop_recovery(Some("old".into())).is_err());
            assert_eq!(drop_recovery(None).unwrap().as_deref(), Some("new"));
            assert_eq!(drop_recovery(Some("new".into())).unwrap(), None);
            *INCIDENT.lock().unwrap() = None;
        }
        #[test]
        fn components() {
            for bad in [
                "CON.txt", "CONOUT$", "COM²", "x.", "..", "a:b", "a/b", "a\\b", "file ",
            ] {
                assert!(!valid(bad))
            }
            assert!(valid("中文 + 🙃.png"));
            assert!(valid(&candidate(&"a".repeat(255), 1)));
            let numbered = candidate(&format!("{}🙂.png", "a".repeat(245)), 12345);
            assert!(valid(&numbered));
            assert!(numbered.ends_with(" (12345).png"));
            assert_eq!(candidate("a.b.txt", 2), "a.b (2).txt");
        }
        #[test]
        fn inbox_write_and_cleanup() {
            let dir = std::env::temp_dir().join(Uuid::new_v4().to_string());
            let locks = directory(&dir).unwrap();
            let path = dir.join("receive.part");
            let mut out = OpenOptions::new()
                .write(true)
                .access_mode(0x40000000 | DELETE.0 | FILE_READ_ATTRIBUTES.0)
                .create_new(true)
                .share_mode(1)
                .open(&path)
                .unwrap();
            let id = identity(&out).unwrap();
            out.write_all(b"test").unwrap();
            out.sync_all().unwrap();
            let mut zone = path.as_os_str().to_owned();
            zone.push(":Zone.Identifier");
            fs::write(zone, b"[ZoneTransfer]\r\nZoneId=3\r\n").unwrap();
            let target = dir.join("表情 + 🌙.txt");
            publish(&out, &target).unwrap();
            drop(out);
            let f = OpenOptions::new()
                .access_mode(DELETE.0 | FILE_READ_ATTRIBUTES.0)
                .share_mode(0)
                .open(&target)
                .unwrap();
            assert_eq!(identity(&f).unwrap(), id);
            discard(&f).unwrap();
            drop(f);
            assert!(!target.exists());
            drop(locks);
            fs::remove_dir(dir).unwrap();
        }
        #[test]
        fn collision() {
            let dir = std::env::temp_dir().join(Uuid::new_v4().to_string());
            fs::create_dir(&dir).unwrap();
            let existing = dir.join("a");
            fs::write(&existing, b"keep").unwrap();
            let temp = dir.join("tmp");
            let f = OpenOptions::new()
                .access_mode(DELETE.0 | 0x40000000)
                .write(true)
                .create_new(true)
                .open(&temp)
                .unwrap();
            assert!(publish(&f, &existing).is_err());
            assert_eq!(fs::read(&existing).unwrap(), b"keep");
            publish(&f, &dir.join("b")).unwrap();
            drop(f);
            fs::remove_dir_all(dir).unwrap();
        }
    }
}
