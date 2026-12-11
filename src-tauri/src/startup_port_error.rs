use std::{fs::File, io::Read, path::Path, time::SystemTime};

/// A Windows Core writes this one-line file before exiting on a required TCP bind failure.
pub(crate) const FILE_NAME: &str = "startup-port-error";

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct PortBindFailure {
    pub port: u16,
    pub winsock_code: u16,
    // A new explicit start can fail on the same port again.
    modified: SystemTime,
}

fn parse(text: &str, modified: SystemTime) -> Option<PortBindFailure> {
    let (port, winsock_code) = text.strip_suffix('\n')?.split_once(' ')?;
    let port = port.parse().ok()?;
    let winsock_code = winsock_code.parse().ok()?;
    if port == 0 || !matches!(winsock_code, 10013 | 10048) {
        return None;
    }
    Some(PortBindFailure {
        port,
        winsock_code,
        modified,
    })
}

pub(crate) fn read(path: &Path) -> Option<PortBindFailure> {
    let file = File::open(path).ok()?;
    let modified = file.metadata().ok()?.modified().ok()?;
    let mut text = String::new();
    file.take(32).read_to_string(&mut text).ok()?;
    parse(&text, modified)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_required_port_and_both_supported_winsock_errors() {
        for (record, port, code) in [
            ("47990 10013\n", 47990, 10013),
            ("48010 10048\n", 48010, 10048),
        ] {
            let failure = parse(record, SystemTime::UNIX_EPOCH).unwrap();
            assert_eq!((failure.port, failure.winsock_code), (port, code));
        }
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
            assert!(parse(record, SystemTime::UNIX_EPOCH).is_none(), "{record}");
        }
    }

    #[test]
    fn a_new_failure_on_the_same_port_can_be_reported() {
        let old = parse("47990 10013\n", SystemTime::UNIX_EPOCH);
        let new = parse(
            "47990 10013\n",
            SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1),
        );
        assert_ne!(old, new);
    }
}
