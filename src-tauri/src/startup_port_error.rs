use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read},
    os::windows::io::AsRawHandle,
    path::{Path, PathBuf},
    time::SystemTime,
};
use windows::Win32::{
    Foundation::HANDLE,
    Storage::FileSystem::{FILE_ID_INFO, FileIdInfo, GetFileInformationByHandleEx},
};

/// A Windows Core writes this one-line file before exiting on a required TCP bind failure.
const FILE_NAME: &str = "startup-port-error";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct FileIdentity {
    volume: u64,
    id: [u8; 16],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PortBindFailure {
    pub port: u16,
    pub winsock_code: u16,
    modified: SystemTime,
    // Core creates a new file for each failure. Its identity can change even
    // when the same port fails within the filesystem's timestamp resolution.
    file_identity: Option<FileIdentity>,
}

fn file_identity(file: &File) -> Option<FileIdentity> {
    let mut info = FILE_ID_INFO::default();
    // The file remains open for the query, and info is a FILE_ID_INFO buffer.
    unsafe {
        GetFileInformationByHandleEx(
            HANDLE(file.as_raw_handle()),
            FileIdInfo,
            (&raw mut info).cast(),
            std::mem::size_of::<FILE_ID_INFO>() as u32,
        )
    }
    .ok()?;
    Some(FileIdentity {
        volume: info.VolumeSerialNumber,
        id: info.FileId.Identifier,
    })
}

fn parse(text: &str) -> Option<(u16, u16)> {
    let (port, winsock_code) = text.strip_suffix('\n')?.split_once(' ')?;
    let port = port.parse().ok()?;
    let winsock_code = winsock_code.parse().ok()?;
    if port == 0 || !matches!(winsock_code, 10013 | 10048) {
        return None;
    }
    Some((port, winsock_code))
}

fn read(path: &Path) -> Option<PortBindFailure> {
    let file = File::open(path).ok()?;
    let modified = file.metadata().ok()?.modified().ok()?;
    let file_identity = file_identity(&file);
    let mut text = String::new();
    file.take(32).read_to_string(&mut text).ok()?;
    let (port, winsock_code) = parse(&text)?;
    Some(PortBindFailure {
        port,
        winsock_code,
        modified,
        file_identity,
    })
}

pub(crate) fn read_for_install() -> Option<PortBindFailure> {
    read(&crate::sunshine::config_dir().join(FILE_NAME))
}

/// The startup decision and the last diagnostic shown to this user for this install.
pub(crate) struct PortErrorWatch {
    pub(crate) previous_attempt: Option<PortBindFailure>,
    reported: Option<PortBindFailure>,
    report_path: Option<PathBuf>,
}

impl PortErrorWatch {
    pub(crate) fn for_install(previous_attempt: Option<PortBindFailure>) -> Self {
        let report_path = crate::test_isolation::data_local_dir()
            .map(|dir| report_path(&dir, &crate::sunshine::config_dir()));
        Self::open(previous_attempt, report_path)
    }

    fn open(previous_attempt: Option<PortBindFailure>, report_path: Option<PathBuf>) -> Self {
        let reported = report_path
            .as_ref()
            .and_then(|path| File::open(path).ok())
            .and_then(|file| serde_json::from_reader(file).ok());
        Self {
            previous_attempt,
            reported,
            report_path,
        }
    }

    pub(crate) fn should_report(&mut self, failure: &PortBindFailure) -> bool {
        if self.reported.as_ref() == Some(failure) {
            return false;
        }
        self.reported = Some(*failure);
        if let Some(path) = &self.report_path {
            if let Err(error) = save_report(path, failure) {
                log::warn!("Could not remember the reported Sunshine port failure: {error}");
            }
        }
        true
    }
}

fn report_path(data_dir: &Path, config_dir: &Path) -> PathBuf {
    let install = config_dir.to_string_lossy().to_lowercase();
    let key = Sha256::digest(install.as_bytes());
    data_dir
        .join("Sunshine GUI")
        .join("startup-port-errors")
        .join(format!("{key:x}.json"))
}

fn save_report(path: &Path, failure: &PortBindFailure) -> io::Result<()> {
    let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(dir)?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer(&mut file, failure)?;
    file.persist(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_required_port_and_both_supported_winsock_errors() {
        assert_eq!(parse("47990 10013\n"), Some((47990, 10013)));
        assert_eq!(parse("48010 10048\n"), Some((48010, 10048)));
    }

    #[test]
    fn ignores_incomplete_stale_formats_and_unrelated_errors() {
        for record in [
            "47990 10013",
            "47990 5\n",
            "0 10013\n",
            "65536 10048\n",
            "47990 10013\nextra",
        ] {
            assert!(parse(record).is_none(), "{record}");
        }
    }

    #[test]
    fn a_replacement_record_on_the_same_port_can_be_reported_after_a_panel_reopens() {
        let dir = tempfile::tempdir().unwrap();
        let record = dir.path().join(FILE_NAME);
        let replacement = dir.path().join("new-failure");
        let seen = report_path(dir.path(), &dir.path().join("install-b"));
        fs::write(&record, "47990 10013\n").unwrap();
        let first = read(&record).unwrap();

        let mut watch = PortErrorWatch::open(None, Some(seen.clone()));
        assert!(watch.should_report(&first));
        assert!(!watch.should_report(&first));
        drop(watch);
        let mut reopened = PortErrorWatch::open(Some(first), Some(seen.clone()));
        assert!(!reopened.should_report(&first));

        // Keep the bytes and last-write time identical across two Core attempts.
        fs::write(&replacement, "47990 10013\n").unwrap();
        File::options()
            .write(true)
            .open(&replacement)
            .unwrap()
            .set_times(fs::FileTimes::new().set_modified(first.modified))
            .unwrap();
        fs::rename(replacement, &record).unwrap();
        let second = read(&record).unwrap();
        assert_eq!(second.modified, first.modified);
        assert_ne!(second, first);
        assert!(reopened.should_report(&second));
        assert!(!PortErrorWatch::open(None, Some(seen)).should_report(&second));
        let another_install = report_path(dir.path(), &dir.path().join("install-a"));
        assert!(PortErrorWatch::open(None, Some(another_install)).should_report(&second));
    }
}
