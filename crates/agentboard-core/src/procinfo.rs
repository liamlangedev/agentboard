//! Process identity that survives PID reuse: (boot id, pid, start time in clock
//! ticks since boot). A PID alone is never treated as proof that a process is
//! still the one we started.

pub fn boot_id() -> Option<String> {
    std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok().map(|s| s.trim().to_string())
}

/// Start time (field 22 of /proc/<pid>/stat) of a process.
pub fn starttime(pid: i64) -> Option<i64> {
    if pid <= 0 {
        return None;
    }
    let s = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // comm (field 2) may contain spaces and parentheses: split after the last ')'.
    let rest = &s[s.rfind(')')? + 1..];
    let fields: Vec<&str> = rest.split_whitespace().collect();
    // rest starts at field 3 (state); field 22 is index 19.
    fields.get(19)?.parse().ok()
}

/// Is the process state zombie/dead?
fn is_zombie(pid: i64) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|s| s.rfind(')').map(|i| s[i + 1..].trim_start().starts_with(['Z', 'X'])))
        .unwrap_or(false)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Liveness {
    /// Same boot, same pid, same start time, not a zombie.
    Alive,
    /// Verified gone (different boot, pid absent, or pid reused by another process).
    Gone,
    /// Not enough recorded information to decide.
    Unknown,
}

pub fn liveness(boot: Option<&str>, pid: Option<i64>, start: Option<i64>) -> Liveness {
    let (Some(boot), Some(pid), Some(start)) = (boot, pid, start) else {
        return Liveness::Unknown;
    };
    match boot_id() {
        Some(b) if b != boot => return Liveness::Gone,
        None => return Liveness::Unknown,
        _ => {}
    }
    match starttime(pid) {
        None => Liveness::Gone,
        Some(s) if s != start => Liveness::Gone,
        Some(_) if is_zombie(pid) => Liveness::Gone,
        Some(_) => Liveness::Alive,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn self_is_alive() {
        let pid = std::process::id() as i64;
        let st = starttime(pid).unwrap();
        assert_eq!(liveness(boot_id().as_deref(), Some(pid), Some(st)), Liveness::Alive);
        assert_eq!(liveness(boot_id().as_deref(), Some(pid), Some(st + 1)), Liveness::Gone);
        assert_eq!(liveness(Some("other-boot"), Some(pid), Some(st)), Liveness::Gone);
        assert_eq!(liveness(None, Some(pid), Some(st)), Liveness::Unknown);
    }
}
