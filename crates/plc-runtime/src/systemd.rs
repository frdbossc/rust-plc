//! Minimal pure-Rust `sd_notify` client for systemd (`READY=1`, `WATCHDOG=1`, `STOPPING=1`).
//!
//! Sends datagrams to `NOTIFY_SOCKET` on Unix without unsafe code or external crates.
//! No-op when `NOTIFY_SOCKET` is unset or on non-Unix platforms.

use std::env;
use std::ffi::OsStr;
use std::time::Duration;

/// Notify systemd that the service has finished starting.
pub fn ready() -> bool {
    notify("READY=1")
}

/// Notify systemd that the service is shutting down.
pub fn stopping() -> bool {
    notify("STOPPING=1")
}

/// Ping the systemd software watchdog.
pub fn watchdog() -> bool {
    notify("WATCHDOG=1")
}

/// Send an `sd_notify` state message to `NOTIFY_SOCKET`, if set.
pub fn notify(state: &str) -> bool {
    let Some(socket) = env::var_os("NOTIFY_SOCKET") else {
        return false;
    };
    notify_at(&socket, state)
}

/// Send an `sd_notify` state message to a specific socket path (or `@abstract` name on Linux).
pub fn notify_at(socket: &OsStr, state: &str) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::net::UnixDatagram;
        use std::path::Path;

        let bytes = socket.as_bytes();
        if bytes.is_empty() {
            return false;
        }
        let Ok(sock) = UnixDatagram::unbound() else {
            return false;
        };
        #[cfg(target_os = "linux")]
        if let Some(abstract_name) = bytes.strip_prefix(b"@") {
            use std::os::linux::net::SocketAddrExt;
            use std::os::unix::net::SocketAddr;
            let Ok(addr) = SocketAddr::from_abstract_name(abstract_name) else {
                return false;
            };
            return sock.send_to_addr(state.as_bytes(), &addr).is_ok();
        }
        sock.send_to(state.as_bytes(), Path::new(socket)).is_ok()
    }
    #[cfg(not(unix))]
    {
        let _ = (socket, state);
        false
    }
}

/// Half of `WATCHDOG_USEC` when systemd's software watchdog is enabled for this process.
pub fn watchdog_interval() -> Option<Duration> {
    let usec = env::var("WATCHDOG_USEC").ok();
    let pid = env::var("WATCHDOG_PID").ok();
    parse_watchdog_usec(usec.as_deref(), pid.as_deref(), std::process::id())
}

fn parse_watchdog_usec(
    usec: Option<&str>,
    pid: Option<&str>,
    current_pid: u32,
) -> Option<Duration> {
    if let Some(pid) = pid {
        let parsed: u32 = pid.trim().parse().ok()?;
        if parsed != current_pid {
            return None;
        }
    }
    let usec: u64 = usec?.trim().parse().ok()?;
    if usec == 0 {
        return None;
    }
    Some(Duration::from_micros((usec / 2).max(1)))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn parses_watchdog_usec_and_respects_watchdog_pid() {
        assert_eq!(parse_watchdog_usec(None, None, 42), None);
        assert_eq!(parse_watchdog_usec(Some("0"), None, 42), None);
        assert_eq!(parse_watchdog_usec(Some("abc"), None, 42), None);
        assert_eq!(
            parse_watchdog_usec(Some("10000000"), None, 42),
            Some(Duration::from_secs(5))
        );
        assert_eq!(
            parse_watchdog_usec(Some("10000000"), Some("42"), 42),
            Some(Duration::from_secs(5))
        );
        assert_eq!(parse_watchdog_usec(Some("10000000"), Some("99"), 42), None);
        assert_eq!(
            parse_watchdog_usec(Some("1"), None, 42),
            Some(Duration::from_micros(1))
        );
    }

    #[cfg(unix)]
    #[test]
    fn sends_ready_watchdog_and_stopping_datagrams_to_notify_socket() {
        use std::os::unix::net::UnixDatagram;

        let path =
            std::env::temp_dir().join(format!("rust-plc-sd-notify-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let server = UnixDatagram::bind(&path).unwrap();
        server
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();

        for msg in ["READY=1", "WATCHDOG=1", "STOPPING=1"] {
            assert!(notify_at(path.as_os_str(), msg), "{msg}");
            let mut buf = [0u8; 64];
            let n = server.recv(&mut buf).unwrap();
            assert_eq!(&buf[..n], msg.as_bytes());
        }
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn systemd_unit_configures_notify_project_watchdog_and_restart() {
        let unit_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../deploy/rust-plc.service");
        let unit = std::fs::read_to_string(&unit_path)
            .unwrap_or_else(|e| panic!("cannot read {}: {e}", unit_path.display()));
        assert!(unit.contains("Type=notify"), "{unit}");
        assert!(unit.contains("WatchdogSec="), "{unit}");
        // SIGABRT, which systemd uses otherwise, leaves the outputs as they are.
        assert!(unit.contains("WatchdogSignal=SIGTERM"), "{unit}");
        assert!(unit.contains("--project "), "{unit}");
        assert!(unit.contains("--fieldbus ethercat"), "{unit}");
        assert!(unit.contains("--watchdog /dev/watchdog"), "{unit}");
        assert!(!unit.contains("--fieldbus sim"), "{unit}");
        assert!(unit.contains("Restart=on-failure"), "{unit}");
        assert!(unit.contains("RestartPreventExitStatus=2"), "{unit}");
        assert!(unit.contains("CAP_SYS_NICE"), "{unit}");
        assert!(unit.contains("CAP_IPC_LOCK"), "{unit}");
        assert!(unit.contains("CAP_NET_RAW"), "{unit}");
    }
}
