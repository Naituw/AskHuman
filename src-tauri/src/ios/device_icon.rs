//! Canonical connected-device icons and local hardware detection.
//!
//! Icons travel as lowercase kebab-case strings (`mac-mini`, `macbook`, `iphone`, …) and decode
//! forward-compatibly so older clients ignore unknown future values.

use std::sync::OnceLock;

const DEFAULT_COMPUTER_ICON: &str = "pc";

/// Supported preset device icons, mirrored in Desktop (`src/lib/deviceIcons.ts`) and iOS (`DeviceIcon`).
pub const DEVICE_ICONS: &[&str] = &[
    "macbook",
    "mac-mini",
    "mac-studio",
    "imac",
    "mac-pro",
    "pc",
    "server",
    "cloud",
    "iphone",
    "ipad",
    "android-phone",
    "android-tablet",
];

/// Normalize a wire/config icon string to its canonical value, or `None` if empty/unknown.
pub fn normalize(raw: &str) -> Option<&'static str> {
    let key = raw.trim().to_ascii_lowercase();
    DEVICE_ICONS.iter().copied().find(|&icon| icon == key)
}

/// Infer a preset icon from an Apple product name (`ioreg`) or model identifier (`sysctl hw.model`).
pub fn parse_apple_product(name: &str) -> Option<&'static str> {
    let normalized: String = name
        .trim()
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if normalized.starts_with("macmini") {
        Some("mac-mini")
    } else if normalized.starts_with("macstudio") {
        Some("mac-studio")
    } else if normalized.starts_with("macbook") {
        Some("macbook")
    } else if normalized.starts_with("imac") {
        Some("imac")
    } else if normalized.starts_with("macpro") {
        Some("mac-pro")
    } else {
        None
    }
}

/// Infer a preset icon from Linux kernel release and SMBIOS DMI fields.
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
pub fn parse_linux_dmi(
    kernel_release: Option<&str>,
    chassis_type: Option<&str>,
    sys_vendor: Option<&str>,
    product_name: Option<&str>,
) -> Option<&'static str> {
    if kernel_release.is_some_and(|k| k.to_ascii_lowercase().contains("microsoft")) {
        return Some("pc");
    }
    let vendor_and_product = format!(
        "{} {}",
        sys_vendor.unwrap_or_default(),
        product_name.unwrap_or_default()
    )
    .to_ascii_lowercase();
    const VM_MARKERS: &[&str] = &[
        "qemu",
        "kvm",
        "bochs",
        "vmware",
        "virtualbox",
        "innotek",
        "xen",
        "parallels",
        "amazon ec2",
        "google compute engine",
        "digitalocean",
        "hetzner",
        "linode",
        "vultr",
        "scaleway",
        "openstack",
        "cloud",
        "virtual machine",
    ];
    if VM_MARKERS.iter().any(|m| vendor_and_product.contains(m)) {
        return Some("cloud");
    }
    if let Some(product) = product_name {
        if let Some(apple) = parse_apple_product(product) {
            return Some(apple);
        }
    }
    match chassis_type.map(str::trim) {
        Some("17" | "18" | "19" | "20" | "21" | "22" | "23" | "24" | "28") => Some("server"),
        Some(
            "3" | "4" | "5" | "6" | "7" | "8" | "9" | "10" | "13" | "14" | "15" | "16" | "31"
            | "32" | "35",
        ) => Some("pc"),
        _ => None,
    }
}

#[cfg(target_os = "macos")]
fn probe_local() -> &'static str {
    use std::process::Command;

    // Apple Silicon exposes marketing product-name in IOKit; Intel Macs fall back to hw.model.
    if let Ok(output) = Command::new("ioreg")
        .args(["-rd1", "-n", "product"])
        .output()
    {
        if output.status.success() {
            let stdout = String::from_utf8_lossy(&output.stdout);
            if let Some(name) = extract_ioreg_product_name(&stdout) {
                if let Some(icon) = parse_apple_product(name) {
                    return icon;
                }
            }
        }
    }
    if let Ok(output) = Command::new("sysctl").args(["-n", "hw.model"]).output() {
        if output.status.success() {
            let stdout = String::from_utf8_lossy(&output.stdout);
            if let Some(icon) = parse_apple_product(&stdout) {
                return icon;
            }
        }
    }
    DEFAULT_COMPUTER_ICON
}

#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
fn extract_ioreg_product_name(stdout: &str) -> Option<&str> {
    for line in stdout.lines() {
        let Some(pos) = line.find("\"product-name\"") else {
            continue;
        };
        let rest = &line[pos + "\"product-name\"".len()..];
        let start = rest.find("<\"")? + 2;
        let tail = &rest[start..];
        let end = tail.find("\">")?;
        let value = tail[..end].trim();
        if !value.is_empty() {
            return Some(value);
        }
    }
    None
}

#[cfg(target_os = "linux")]
fn probe_local() -> &'static str {
    let read = |path: &str| std::fs::read_to_string(path).ok();
    let kernel = read("/proc/sys/kernel/osrelease");
    let chassis = read("/sys/class/dmi/id/chassis_type");
    let vendor = read("/sys/class/dmi/id/sys_vendor");
    let product = read("/sys/class/dmi/id/product_name");
    parse_linux_dmi(
        kernel.as_deref(),
        chassis.as_deref(),
        vendor.as_deref(),
        product.as_deref(),
    )
    .unwrap_or(DEFAULT_COMPUTER_ICON)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn probe_local() -> &'static str {
    DEFAULT_COMPUTER_ICON
}

/// Auto-detected preset icon for this machine, cached once per process.
pub fn detect_local() -> &'static str {
    static DETECTED: OnceLock<&'static str> = OnceLock::new();
    DETECTED.get_or_init(probe_local)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_known_icons_and_rejects_unknowns() {
        assert_eq!(normalize("Mac-Mini"), Some("mac-mini"));
        assert_eq!(normalize("  macbook "), Some("macbook"));
        assert_eq!(normalize("iphone"), Some("iphone"));
        assert_eq!(normalize("ipad"), Some("ipad"));
        assert_eq!(normalize(""), None);
        assert_eq!(normalize("future-robot"), None);
    }

    #[test]
    fn detects_apple_models_from_marketing_name_and_hw_model() {
        assert_eq!(parse_apple_product("Mac mini (2024)"), Some("mac-mini"));
        assert_eq!(parse_apple_product("Macmini9,1"), Some("mac-mini"));
        assert_eq!(parse_apple_product("Mac Studio"), Some("mac-studio"));
        assert_eq!(parse_apple_product("MacBook Pro"), Some("macbook"));
        assert_eq!(parse_apple_product("MacBookAir10,1"), Some("macbook"));
        assert_eq!(parse_apple_product("iMac21,1"), Some("imac"));
        assert_eq!(parse_apple_product("Mac Pro"), Some("mac-pro"));
        assert_eq!(parse_apple_product("Mac14,12"), None);
    }

    #[test]
    fn parses_ioreg_product_name_line() {
        let sample = r#"
  +-o product  <class IOPlatformExpertDevice>
    {
      "product-name" = <"Mac Studio">
    }
"#;
        assert_eq!(extract_ioreg_product_name(sample), Some("Mac Studio"));
    }

    #[test]
    fn detects_linux_dmi_and_virtualization() {
        assert_eq!(
            parse_linux_dmi(
                Some("6.6.87-microsoft-standard-WSL2"),
                Some("1"),
                Some("Microsoft"),
                Some("Virtual Machine")
            ),
            Some("pc")
        );
        assert_eq!(
            parse_linux_dmi(
                Some("6.8.0"),
                Some("1"),
                Some("Amazon EC2"),
                Some("c7g.large")
            ),
            Some("cloud")
        );
        assert_eq!(
            parse_linux_dmi(Some("6.8.0"), Some("10"), Some("LENOVO"), Some("ThinkPad")),
            Some("pc")
        );
        assert_eq!(
            parse_linux_dmi(None, Some("10"), Some("Apple Inc."), Some("MacBookPro15,1")),
            Some("macbook")
        );
        assert_eq!(
            parse_linux_dmi(
                Some("6.8.0"),
                Some("23"),
                Some("Dell Inc."),
                Some("PowerEdge")
            ),
            Some("server")
        );
        assert_eq!(
            parse_linux_dmi(Some("6.8.0"), Some("3"), Some("ASUS"), Some("Desktop")),
            Some("pc")
        );
    }
}
