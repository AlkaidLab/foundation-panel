#[cfg(target_os = "windows")]
pub fn install_file_transfer_menu() -> Result<(), String> {
    use winreg::RegKey;
    use winreg::enums::*;

    let exe = std::env::current_exe().map_err(|e| format!("current_exe failed: {e}"))?;
    let exe = exe.to_string_lossy().to_string();

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (verb, _) = hkcu
        .create_subkey(r"Software\Classes\*\shell\Sunshine.SendToClient")
        .map_err(|e| format!("create context menu key failed: {e}"))?;

    verb.set_value("", &"发送到 Sunshine 客户端")
        .map_err(|e| format!("set context menu title failed: {e}"))?;
    verb.set_value("MUIVerb", &"发送到 Sunshine 客户端")
        .map_err(|e| format!("set context menu verb failed: {e}"))?;
    verb.set_value("Icon", &exe)
        .map_err(|e| format!("set context menu icon failed: {e}"))?;
    verb.set_value("MultiSelectModel", &"Single")
        .map_err(|e| format!("set context menu multiselect failed: {e}"))?;

    let (command, _) = verb
        .create_subkey("command")
        .map_err(|e| format!("create context menu command key failed: {e}"))?;
    let command_line = format!("\"{}\" --send-to-client \"%1\"", exe);
    command
        .set_value("", &command_line)
        .map_err(|e| format!("set context menu command failed: {e}"))?;

    Ok(())
}

#[cfg(target_os = "windows")]
pub fn uninstall_file_transfer_menu() -> Result<(), String> {
    use winreg::RegKey;
    use winreg::enums::*;

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    match hkcu.delete_subkey_all(r"Software\Classes\*\shell\Sunshine.SendToClient") {
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("delete context menu key failed: {e}")),
    }
}

#[cfg(target_os = "windows")]
const FOLDER_VERBS: [(&str, &str); 2] = [
    (r"Software\Classes\Directory\shell\Sunshine.ShareFolder", "%1"),
    (r"Software\Classes\Directory\Background\shell\Sunshine.ShareFolder", "%V"),
];

/// Mixed registration has no single selected state; either action can repair it.
#[cfg(target_os = "windows")]
pub fn file_mapping_menu_registered() -> Option<bool> {
    use winreg::{RegKey, enums::HKEY_CURRENT_USER};
    let root = RegKey::predef(HKEY_CURRENT_USER);
    folder_menu_state(&root).unwrap_or_else(|error| {
        log::warn!("Could not read Explorer folder menu state: {error}");
        None
    })
}

#[cfg(target_os = "windows")]
fn folder_menu_state(root: &winreg::RegKey) -> std::io::Result<Option<bool>> {
    let mut registered = 0;
    for (key, _) in FOLDER_VERBS {
        match root.open_subkey(key) {
            Ok(verb) => match verb.open_subkey("command").and_then(|key| key.get_value::<String, _>("")) {
                Ok(command) if !command.trim().is_empty() => registered += 1,
                Ok(_) => return Ok(None),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(e) => return Err(e),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
    }
    Ok(match registered {
        0 => Some(false),
        2 => Some(true),
        _ => None,
    })
}

#[cfg(target_os = "windows")]
fn notify_explorer() {
    use windows::Win32::UI::Shell::{SHChangeNotify, SHCNE_ASSOCCHANGED, SHCNF_IDLIST};
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
}

#[cfg(target_os = "windows")]
pub fn install_file_mapping_menu() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("current_exe failed: {e}"))?;
    let exe = exe.to_string_lossy().to_string();

    for (key, token) in FOLDER_VERBS {
        install_file_mapping_menu_key(key, &exe, token)?;
    }

    Ok(())
}

#[cfg(target_os = "windows")]
pub fn uninstall_file_mapping_menu() -> Result<(), String> {
    use winreg::RegKey;
    use winreg::enums::*;

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    for (key, _) in FOLDER_VERBS {
        match hkcu.delete_subkey_all(key) {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("delete context menu key failed: {e}")),
        }
    }

    Ok(())
}

#[cfg(target_os = "windows")]
pub fn apply_file_mapping_menu(enabled: bool) -> Result<(), String> {
    let result = if enabled {
        install_file_mapping_menu()
    } else {
        uninstall_file_mapping_menu()
    };
    notify_explorer();
    result
}

#[cfg(target_os = "windows")]
fn install_file_mapping_menu_key(
    key_path: &str,
    exe: &str,
    path_token: &str,
) -> Result<(), String> {
    use winreg::RegKey;
    use winreg::enums::*;

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (verb, _) = hkcu
        .create_subkey(key_path)
        .map_err(|e| format!("create file mapping context menu key failed: {e}"))?;

    verb.set_value("", &"通过 Sunshine 共享")
        .map_err(|e| format!("set file mapping context menu title failed: {e}"))?;
    verb.set_value("MUIVerb", &"通过 Sunshine 共享")
        .map_err(|e| format!("set file mapping context menu verb failed: {e}"))?;
    verb.set_value("Icon", &exe)
        .map_err(|e| format!("set file mapping context menu icon failed: {e}"))?;
    verb.set_value("MultiSelectModel", &"Single")
        .map_err(|e| format!("set file mapping context menu multiselect failed: {e}"))?;

    let (command, _) = verb
        .create_subkey("command")
        .map_err(|e| format!("create file mapping context menu command key failed: {e}"))?;
    let command_line = format!("\"{}\" --quick-share-folder \"{}\"", exe, path_token);
    command
        .set_value("", &command_line)
        .map_err(|e| format!("set file mapping context menu command failed: {e}"))?;

    Ok(())
}

#[cfg(all(test, target_os = "windows"))]
mod tests {
    use super::*;
    use winreg::{RegKey, enums::HKEY_CURRENT_USER};

    #[test]
    fn folder_menu_state_checks_both_explorer_entries() {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let path = format!(r"Software\SunshineGuiMenuTest-{}", uuid::Uuid::new_v4());
        let (root, _) = hkcu.create_subkey(&path).unwrap();
        assert_eq!(folder_menu_state(&root).unwrap(), Some(false));
        for (key, _) in FOLDER_VERBS {
            root.create_subkey(key).unwrap();
        }
        assert_eq!(folder_menu_state(&root).unwrap(), None);
        for (index, (key, _)) in FOLDER_VERBS.iter().enumerate() {
            let verb = root.open_subkey_with_flags(key, winreg::enums::KEY_WRITE).unwrap();
            let (cmd, _) = verb.create_subkey("command").unwrap();
            assert_eq!(folder_menu_state(&root).unwrap(), None);
            cmd.set_value("", &"  ").unwrap();
            assert_eq!(folder_menu_state(&root).unwrap(), None);
            cmd.set_value("", &"test-command").unwrap();
            assert_eq!(folder_menu_state(&root).unwrap(), (index == 1).then_some(true));
        }
        for (key, _) in FOLDER_VERBS {
            root.delete_subkey_all(key).unwrap();
        }
        assert_eq!(folder_menu_state(&root).unwrap(), Some(false));
        drop(root);
        hkcu.delete_subkey_all(path).unwrap();
    }
}
