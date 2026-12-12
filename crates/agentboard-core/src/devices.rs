//! Hardware devices handed to a caged run (`cage.devices = "all"`).
//!
//! Owner decision (plan section 7): every run may use all hardware devices of the machine, with no
//! picker. The cage still builds its own minimal `/dev` (null, zero, random, tty, its own `/dev/pts`
//! and `/dev/shm`); this module only lists which *additional* nodes are bound into it, from fixed
//! classes. Not in any class, and therefore never passed: block devices (disks), `/dev/input`
//! (keyboards: a keylogger), `/dev/dri` and `/dev/fb*` (screen), `uinput`/`uhid` (input injection),
//! `/dev/mem`, `/dev/kmsg`, TPM, MTD flash, and the host's `/dev/pts` and `/dev/shm`.
//!
//! The list is taken once, when the start is previewed, stored with the run and shown in the
//! start dialog. A device plugged in later is only seen by runs started afterwards (directory
//! classes such as `/dev/bus/usb` show later nodes of that directory live, a convenience that does
//! not widen the classes).

use serde::{Deserialize, Serialize};
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::Path;

/// One node (or directory tree of nodes) of the host `/dev` that is bound into the cage.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct DeviceNode {
    /// Absolute path, identical on the host and inside the cage.
    pub path: String,
    /// serial | usb | hid | i2c | spi | gpio | video | sound
    pub class: String,
    /// Whether the owner's user could open it right now (group membership). Inaccessible nodes are
    /// still listed so the owner sees why a serial port does not work yet (`dialout`, `video`, ...).
    pub accessible: bool,
}

/// Prefix patterns of single char-device nodes directly under `/dev`.
const NODE_CLASSES: &[(&str, &[&str])] = &[
    ("serial", &["ttyUSB", "ttyACM", "ttyS", "ttyAMA", "rfcomm"]),
    ("hid", &["hidraw"]),
    ("i2c", &["i2c-"]),
    ("spi", &["spidev"]),
    ("gpio", &["gpiochip"]),
    ("video", &["video", "media", "v4l-subdev"]),
];

/// Directories under `/dev` passed as a whole (they only hold device nodes or links to them).
const DIR_CLASSES: &[(&str, &str)] = &[
    ("usb", "bus/usb"),
    ("sound", "snd"),
    ("serial", "serial"),
    ("video", "v4l"),
];

/// Class of a node name directly under `/dev`, `None` when it is not hardware we pass.
pub fn classify(name: &str) -> Option<&'static str> {
    NODE_CLASSES
        .iter()
        .find(|(_, prefixes)| prefixes.iter().any(|p| name.strip_prefix(p).is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit() || b == b'-' || b == b'.'))))
        .map(|(c, _)| *c)
}

/// Names that exist in every cage `/dev` (created by bubblewrap itself) and are therefore never
/// counted as passed hardware by the isolation probe.
pub const CAGE_OWN_DEV: &[&str] = &["null", "zero", "full", "random", "urandom", "tty", "ptmx", "fd", "stdin", "stdout", "stderr", "core", "pts", "shm", "console"];

fn accessible(path: &Path) -> bool {
    match std::ffi::CString::new(path.as_os_str().as_encoded_bytes()) {
        Ok(c) => unsafe { libc::access(c.as_ptr(), libc::R_OK | libc::W_OK) == 0 },
        Err(_) => false,
    }
}

fn is_dir_with_nodes(p: &Path) -> bool {
    std::fs::metadata(p).map(|m| m.is_dir() && m.mode() & 0o170000 == 0o040000).unwrap_or(false)
}

/// Every hardware node found under `dev_root` (normally `/dev`), sorted by path. Only character
/// devices are taken from the per-node classes; a block device, a regular file or a symlink with a
/// matching name is skipped.
pub fn scan(dev_root: &Path) -> Vec<DeviceNode> {
    let mut out = vec![];
    if let Ok(rd) = std::fs::read_dir(dev_root) {
        for e in rd.flatten() {
            let Some(name) = e.file_name().to_str().map(str::to_owned) else { continue };
            let Some(class) = classify(&name) else { continue };
            let path = e.path();
            // symlink_metadata: do not follow, a link to a disk must not pass as hardware
            let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
            if meta.file_type().is_char_device() {
                out.push(DeviceNode { accessible: accessible(&path), path: path.display().to_string(), class: class.into() });
            }
        }
    }
    for (class, rel) in DIR_CLASSES {
        let p = dev_root.join(rel);
        if is_dir_with_nodes(&p) && std::fs::symlink_metadata(&p).map(|m| m.file_type().is_dir()).unwrap_or(false) {
            out.push(DeviceNode { accessible: accessible(&p), path: p.display().to_string(), class: (*class).into() });
        }
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

/// One-line summary for the preview, e.g. `all hardware: serial 32 (0 usable), usb 1, i2c 15 (0 usable)`.
pub fn summary(nodes: &[DeviceNode]) -> String {
    if nodes.is_empty() {
        return "all hardware: no matching device node found on this machine right now".into();
    }
    let mut classes: Vec<&str> = nodes.iter().map(|n| n.class.as_str()).collect();
    classes.sort();
    classes.dedup();
    let parts: Vec<String> = classes
        .iter()
        .map(|c| {
            let of: Vec<&DeviceNode> = nodes.iter().filter(|n| n.class == *c).collect();
            let usable = of.iter().filter(|n| n.accessible).count();
            if usable == of.len() { format!("{c} {}", of.len()) } else { format!("{c} {} ({usable} usable by your user now)", of.len()) }
        })
        .collect();
    format!("all hardware: {}", parts.join(", "))
}

/// The nodes grouped by class for display: `("serial", ["/dev/ttyS0", "/dev/ttyUSB0 (no access now)"])`.
pub fn listing(nodes: &[DeviceNode]) -> Vec<(String, Vec<String>)> {
    let mut classes: Vec<&str> = nodes.iter().map(|n| n.class.as_str()).collect();
    classes.sort();
    classes.dedup();
    classes
        .into_iter()
        .map(|c| (c.to_string(), nodes.iter().filter(|n| n.class == c).map(|n| if n.accessible { n.path.clone() } else { format!("{} (no access now)", n.path) }).collect()))
        .collect()
}

/// Top-level `/dev` names the isolation probe accepts inside the cage: the cage's own plus every
/// planned node (first path component below `/dev`).
pub fn allowed_dev_names(nodes: &[DeviceNode]) -> Vec<String> {
    let mut v: Vec<String> = nodes
        .iter()
        .filter_map(|n| Path::new(&n.path).strip_prefix("/dev").ok().and_then(|p| p.components().next()).map(|c| c.as_os_str().to_string_lossy().into_owned()))
        .collect();
    v.sort();
    v.dedup();
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classes_match_nodes_and_not_look_alikes() {
        for (n, c) in [("ttyUSB0", "serial"), ("ttyACM12", "serial"), ("ttyS3", "serial"), ("hidraw1", "hid"), ("i2c-10", "i2c"), ("spidev0.1", "spi"), ("gpiochip0", "gpio"), ("video0", "video"), ("media0", "video")] {
            assert_eq!(classify(n), Some(c), "{n}");
        }
        for n in ["tty", "tty0", "ttyprintk", "sda", "nvme0n1", "loop0", "input", "event0", "dri", "fb0", "mem", "kmsg", "uinput", "tpm0", "mtd0", "ptmx", "pts", "shm", "mapper", "videodev", "ttyS", "ttyUSBx"] {
            assert_eq!(classify(n), None, "{n} must not be passed");
        }
    }

    #[test]
    fn summary_and_allowed_names() {
        let nodes = vec![
            DeviceNode { path: "/dev/ttyUSB0".into(), class: "serial".into(), accessible: true },
            DeviceNode { path: "/dev/ttyS0".into(), class: "serial".into(), accessible: false },
            DeviceNode { path: "/dev/bus/usb".into(), class: "usb".into(), accessible: true },
        ];
        assert_eq!(summary(&nodes), "all hardware: serial 2 (1 usable by your user now), usb 1");
        assert_eq!(allowed_dev_names(&nodes), vec!["bus", "ttyS0", "ttyUSB0"]);
        assert!(summary(&[]).contains("no matching device node"));
    }
}
