use crate::api::{self, PlaylistOrigin};
use crate::config::{self, Config};
use crate::lyrics;
use crate::output::{artists_line, fmt_duration};
use crate::player::{
    self,
    ipc::{self, PlayerClient},
};
use anyhow::{bail, Context, Result};
use qrcode::{Color as QrColor, QrCode};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::path::PathBuf;
use std::process::{Command as ProcessCommand, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tidalrs::{AudioQuality, ResourceType, SearchQuery};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{oneshot, Mutex, RwLock};

pub const DEFAULT_REMOTE_PORT: u16 = 8742;
const REMOTE_UI_HTML: &str = include_str!("remote_ui.html");
#[cfg(windows)]
const FIREWALL_RULE_NAME: &str = "termitide Phone Remote";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum FirewallStatus {
    Allowed,
    BlockedOrMissing,
    NotApplicable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LanInterface {
    pub name: String,
    pub ip: String,
}

#[derive(Debug, Clone)]
pub struct RemoteServerInfo {
    pub url: String,
    pub lan_ip: String,
    pub interface_name: String,
    pub interfaces: Vec<LanInterface>,
    pub port: u16,
    pub token: String,
    pub pid: Option<u32>,
    pub firewall: FirewallStatus,
    pub qr_lines: Vec<String>,
}

impl RemoteServerInfo {
    /// Rebuild URL and QR code for another detected network interface (e.g. Ethernet vs Wi-Fi vs VPN).
    pub fn with_interface(&self, iface: &LanInterface) -> Result<Self> {
        let url = build_remote_url(&iface.ip, self.port, &self.token);
        let qr_lines = render_qr_lines(&url)?;
        Ok(Self {
            url,
            lan_ip: iface.ip.clone(),
            interface_name: iface.name.clone(),
            interfaces: self.interfaces.clone(),
            port: self.port,
            token: self.token.clone(),
            pid: self.pid,
            firewall: self.firewall,
            qr_lines,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct RemoteStateFile {
    pid: u32,
    bind: String,
    port: u16,
    lan_ip: String,
    #[serde(default)]
    interface_name: String,
    #[serde(default)]
    interfaces: Vec<LanInterface>,
    #[serde(default)]
    token: String,
    url: String,
}

pub struct RemoteHandle {
    pub info: RemoteServerInfo,
    shutdown_tx: Arc<Mutex<Option<oneshot::Sender<()>>>>,
}

impl RemoteHandle {
    pub fn stop(&mut self) {
        if let Ok(mut guard) = self.shutdown_tx.try_lock() {
            if let Some(tx) = guard.take() {
                let _ = tx.send(());
            }
        }
    }
}

impl Drop for RemoteHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

struct RemoteState {
    config: Config,
    quality: AudioQuality,
    token: Option<String>,
    liked_ids: RwLock<Option<HashSet<u64>>>,
    shutdown_tx: Arc<Mutex<Option<oneshot::Sender<()>>>>,
}

fn build_remote_url(ip: &str, port: u16, token: &str) -> String {
    if token.is_empty() {
        format!("http://{ip}:{port}/")
    } else {
        format!("http://{ip}:{port}/?token={token}")
    }
}

fn remote_state_path() -> Result<PathBuf> {
    Ok(config::config_dir()?.join("remote_state.json"))
}

pub fn cleanup_state_file() {
    if let Ok(path) = remote_state_path() {
        let _ = std::fs::remove_file(path);
    }
}

fn write_state_file(state: &RemoteStateFile) -> Result<()> {
    let path = remote_state_path()?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let data = serde_json::to_string_pretty(state)?;
    std::fs::write(path, data)?;
    Ok(())
}

fn read_state_file() -> Option<RemoteStateFile> {
    let path = remote_state_path().ok()?;
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

// ============================================================================
// Multi-Interface LAN IP Detection (avoids VPN / WSL / Hyper-V / Docker traps)
// ============================================================================

fn is_virtual_adapter_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [
        "vethernet",
        "wsl",
        "hyper-v",
        "virtualbox",
        "vmware",
        "docker",
        "tailscale",
        "wireguard",
        "zerotier",
        "wintun",
        "tap-",
        "tun",
        "vpn",
        "loopback",
        "bluetooth",
        "nordlynx",
        "proton",
        "hamachi",
        "radmin",
        "vbox",
        "br-",
        "veth",
        "virbr",
        "wg",
        "zt",
    ]
    .iter()
    .any(|kw| lower.contains(kw))
}

fn is_preferred_physical_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("wi-fi")
        || lower.contains("wifi")
        || lower.contains("wireless")
        || lower.contains("wlan")
        || lower.contains("ethernet")
        || lower.starts_with("en")
        || lower.starts_with("eth")
        || lower.starts_with("wl")
}

fn is_usable_lan_ipv4(ip: Ipv4Addr) -> bool {
    !ip.is_loopback() && !ip.is_unspecified() && !ip.is_link_local() && !ip.is_multicast()
}

fn lan_ip_priority(ip: Ipv4Addr, adapter_name: &str) -> u8 {
    let octets = ip.octets();
    let virtual_adapter = is_virtual_adapter_name(adapter_name);
    let physical_adapter = !virtual_adapter && is_preferred_physical_name(adapter_name);

    // 192.168.x.x on a real Wi-Fi/Ethernet adapter is almost always the home/office LAN.
    if octets[0] == 192 && octets[1] == 168 && octets[3] != 1 && physical_adapter {
        return 0;
    }
    if octets[0] == 192 && octets[1] == 168 && !virtual_adapter {
        return 1;
    }
    // 10.x.x.x on a real physical adapter (not VPN/virtual).
    if octets[0] == 10 && physical_adapter {
        return 2;
    }
    // 172.16-31.x.x on a real physical adapter.
    if octets[0] == 172 && (16..=31).contains(&octets[1]) && physical_adapter {
        return 3;
    }
    if !virtual_adapter && ip.is_private() {
        return 4;
    }
    if !virtual_adapter {
        return 5;
    }
    // Virtual / VPN adapters last so phones on Wi-Fi don't time out trying to reach WSL/VPN.
    6
}

#[cfg(any(windows, test))]
fn clean_adapter_name(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches(':').trim();
    for prefix in [
        "Wireless LAN adapter ",
        "Ethernet adapter ",
        "Unknown adapter ",
        "Adaptador de Rede sem Fio ",
        "Adaptador Ethernet ",
        "Adaptador desconhecido ",
    ] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            let cleaned = rest.trim();
            if !cleaned.is_empty() {
                return cleaned.to_string();
            }
        }
    }
    if trimmed.is_empty() {
        "LAN".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Parse Windows `ipconfig` output into prioritized LAN interfaces (adapter name + IPv4).
#[cfg(any(windows, test))]
pub fn parse_ipconfig_ipv4(output: &str) -> Vec<LanInterface> {
    let mut current_adapter = String::new();
    let mut ranked: Vec<(u8, LanInterface)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        // Adapter headers in ipconfig have no leading whitespace and end with ':'.
        if !line.starts_with(' ') && !line.starts_with('\t') && trimmed.ends_with(':') {
            current_adapter = clean_adapter_name(trimmed);
            continue;
        }
        // Look for IPv4 lines (locale-independent: contains "IPv4" or "IP Address" and ": a.b.c.d").
        if let Some((label, val)) = trimmed.split_once(':') {
            let label_l = label.to_ascii_lowercase();
            if label_l.contains("ipv4") || label_l.contains("ip address") || label_l.contains("endereço ipv4") {
                let candidate = val
                    .trim()
                    .split(['(', ' '])
                    .next()
                    .unwrap_or("")
                    .trim();
                if let Ok(ip) = candidate.parse::<Ipv4Addr>() {
                    if is_usable_lan_ipv4(ip) && seen.insert(ip.to_string()) {
                        let prio = lan_ip_priority(ip, &current_adapter);
                        ranked.push((
                            prio,
                            LanInterface {
                                name: if current_adapter.is_empty() {
                                    "LAN".to_string()
                                } else {
                                    current_adapter.clone()
                                },
                                ip: ip.to_string(),
                            },
                        ));
                    }
                }
            }
        }
    }

    ranked.sort_by_key(|(p, _)| *p);
    ranked.into_iter().map(|(_, iface)| iface).collect()
}

/// Parse Linux `ip -4 -o addr show scope global` output into prioritized LAN interfaces.
#[cfg(any(unix, test))]
pub fn parse_linux_ip_addr(output: &str) -> Vec<LanInterface> {
    let mut ranked: Vec<(u8, LanInterface)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    for line in output.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        // Format: "2: wlan0    inet 192.168.1.42/24 brd ..."
        if parts.len() < 4 {
            continue;
        }
        let iface = parts[1];
        if let Some(inet_pos) = parts.iter().position(|&p| p == "inet") {
            if let Some(cidr) = parts.get(inet_pos + 1) {
                let ip_str = cidr.split('/').next().unwrap_or("");
                if let Ok(ip) = ip_str.parse::<Ipv4Addr>() {
                    if is_usable_lan_ipv4(ip) && seen.insert(ip.to_string()) {
                        let prio = lan_ip_priority(ip, iface);
                        ranked.push((
                            prio,
                            LanInterface {
                                name: iface.to_string(),
                                ip: ip.to_string(),
                            },
                        ));
                    }
                }
            }
        }
    }

    ranked.sort_by_key(|(p, _)| *p);
    ranked.into_iter().map(|(_, iface)| iface).collect()
}

fn udp_fallback_lan_ip() -> Option<String> {
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("8.8.8.8:80").ok()?;
    let addr = sock.local_addr().ok()?;
    if !addr.ip().is_loopback() {
        Some(addr.ip().to_string())
    } else {
        None
    }
}

/// Detect all usable LAN IPv4 interfaces (name + IP) on this machine, prioritized with physical
/// Wi-Fi/Ethernet LAN addresses first and VPN/WSL/Hyper-V/Docker virtual adapters last.
pub fn detect_all_lan_interfaces() -> Vec<LanInterface> {
    let mut ifaces: Vec<LanInterface> = Vec::new();

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        if let Ok(out) = ProcessCommand::new("ipconfig")
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .output()
        {
            let text = String::from_utf8_lossy(&out.stdout);
            ifaces = parse_ipconfig_ipv4(&text);
        }
    }

    #[cfg(unix)]
    {
        if let Ok(out) = ProcessCommand::new("ip")
            .args(["-4", "-o", "addr", "show", "scope", "global"])
            .stdin(Stdio::null())
            .output()
        {
            let text = String::from_utf8_lossy(&out.stdout);
            ifaces = parse_linux_ip_addr(&text);
        }
    }

    if let Some(udp_ip) = udp_fallback_lan_ip() {
        if !ifaces.iter().any(|i| i.ip == udp_ip) {
            ifaces.push(LanInterface {
                name: "Default".to_string(),
                ip: udp_ip,
            });
        }
    }

    if ifaces.is_empty() {
        ifaces.push(LanInterface {
            name: "Loopback".to_string(),
            ip: "127.0.0.1".to_string(),
        });
    }
    ifaces
}

// ============================================================================
// Firewall Check & 1-Click Helper (Windows Defender Firewall)
// ============================================================================

/// Check whether the OS firewall (Windows Defender Firewall, Linux `ufw`, or Linux `firewalld`)
/// has an inbound allow rule for the Phone Remote port.
pub fn check_firewall(port: u16) -> FirewallStatus {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let out = ProcessCommand::new("netsh")
            .args([
                "advfirewall",
                "firewall",
                "show",
                "rule",
                &format!("name={FIREWALL_RULE_NAME}"),
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .output();
        match out {
            Ok(o) if o.status.success() => {
                let txt = String::from_utf8_lossy(&o.stdout);
                if txt.contains(&port.to_string()) {
                    FirewallStatus::Allowed
                } else {
                    FirewallStatus::BlockedOrMissing
                }
            }
            _ => FirewallStatus::BlockedOrMissing,
        }
    }
    #[cfg(unix)]
    {
        // 1. Check firewalld (Fedora / RHEL / openSUSE / Arch)
        let firewalld_active = ProcessCommand::new("systemctl")
            .args(["is-active", "--quiet", "firewalld"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if firewalld_active {
            let allowed = ProcessCommand::new("firewall-cmd")
                .args([&format!("--query-port={port}/tcp")])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|s| s.success());
            return if allowed {
                FirewallStatus::Allowed
            } else {
                FirewallStatus::BlockedOrMissing
            };
        }

        // 2. Check ufw (Ubuntu / Debian / Mint / Pop!_OS / Arch)
        let ufw_enabled = std::fs::read_to_string("/etc/ufw/ufw.conf")
            .map(|c| {
                c.lines()
                    .any(|l| l.trim().eq_ignore_ascii_case("ENABLED=yes"))
            })
            .unwrap_or(false);
        if ufw_enabled {
            // Try reading user.rules directly (works if readable) or `ufw status` if root.
            if let Ok(rules) = std::fs::read_to_string("/etc/ufw/user.rules") {
                let needle = format!("--dport {port} ");
                if rules.contains(&needle) {
                    return FirewallStatus::Allowed;
                }
            }
            if let Ok(out) = ProcessCommand::new("ufw")
                .arg("status")
                .stdin(Stdio::null())
                .output()
            {
                if out.status.success() {
                    let txt = String::from_utf8_lossy(&out.stdout);
                    if txt.contains(&format!("{port}/tcp")) && txt.contains("ALLOW") {
                        return FirewallStatus::Allowed;
                    }
                }
            }
            return FirewallStatus::BlockedOrMissing;
        }

        FirewallStatus::NotApplicable
    }
}

#[cfg(unix)]
fn command_exists(bin: &str) -> bool {
    ProcessCommand::new("sh")
        .args(["-c", &format!("command -v {bin} >/dev/null 2>&1")])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Add an inbound firewall rule allowing TCP connections from smartphones on the local Wi-Fi.
/// - Windows: adds a Windows Defender Firewall rule (auto-triggers UAC elevation if needed).
/// - Linux: configures `ufw` or `firewalld` via `pkexec` (graphical Polkit prompt) or `sudo`.
pub fn allow_firewall(port: u16) -> Result<String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        let exe_path = std::env::current_exe()
            .ok()
            .and_then(|p| p.to_str().map(String::from))
            .unwrap_or_default();
        let exe_escaped = exe_path.replace('\'', "''");
        let app_rule = format!("{FIREWALL_RULE_NAME} (App)");

        // PowerShell script that:
        // 1. Removes any Windows-auto-created inbound BLOCK rules for termitide.exe (Block always overrides Allow!)
        // 2. Recreates an inbound TCP port allow rule for all profiles (Private, Domain, Public)
        // 3. Adds an inbound program allow rule for termitide.exe
        let inner_script = format!(
            "Get-NetFirewallApplicationFilter -Program '*termitide*' -ErrorAction SilentlyContinue | \
             Get-NetFirewallRule -ErrorAction SilentlyContinue | \
             Where-Object {{ $_.Action -eq 'Block' -and $_.Direction -eq 'Inbound' }} | \
             Remove-NetFirewallRule -ErrorAction SilentlyContinue; \
             netsh advfirewall firewall delete rule name=\"{FIREWALL_RULE_NAME}\" | Out-Null; \
             netsh advfirewall firewall add rule name=\"{FIREWALL_RULE_NAME}\" dir=in action=allow protocol=TCP localport={port} profile=any enable=yes | Out-Null; \
             if ('{exe_escaped}' -ne '') {{ \
               netsh advfirewall firewall delete rule name=\"{app_rule}\" | Out-Null; \
               netsh advfirewall firewall add rule name=\"{app_rule}\" dir=in action=allow program=\"{exe_escaped}\" profile=any enable=yes | Out-Null; \
             }}"
        );

        // Try directly first (succeeds if already elevated as Administrator).
        let direct = ProcessCommand::new("powershell")
            .args(["-NoProfile", "-Command", &inner_script])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .output();

        if direct.as_ref().is_ok_and(|o| o.status.success())
            && check_firewall(port) == FirewallStatus::Allowed
        {
            return Ok(format!(
                "Windows Firewall updated: cleared any Block rules and allowed TCP port {port} + termitide.exe."
            ));
        }

        // Not elevated: launch elevated PowerShell via UAC prompt.
        let escaped_for_outer = inner_script.replace('"', "\\\"");
        let outer = format!(
            "Start-Process powershell -Verb RunAs -Wait -WindowStyle Hidden -ArgumentList '-NoProfile','-Command',\"{escaped_for_outer}\""
        );
        let status = ProcessCommand::new("powershell")
            .args(["-NoProfile", "-Command", &outer])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .status()
            .context("launching elevated Windows Firewall setup")?;

        if status.success() && check_firewall(port) == FirewallStatus::Allowed {
            Ok(format!(
                "Windows Firewall updated: cleared any Block rules and allowed TCP port {port} + termitide.exe."
            ))
        } else {
            bail!(
                "Firewall rule was not added (UAC cancelled or failed). Run in an Admin PowerShell:\n  netsh advfirewall firewall add rule name=\"{FIREWALL_RULE_NAME}\" dir=in action=allow protocol=TCP localport={port} profile=any"
            );
        }
    }
    #[cfg(unix)]
    {
        let has_pkexec = command_exists("pkexec");
        let is_root = unsafe { libc::geteuid() == 0 };

        // 1. firewalld
        let firewalld_active = ProcessCommand::new("systemctl")
            .args(["is-active", "--quiet", "firewalld"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if firewalld_active && command_exists("firewall-cmd") {
            let script = format!(
                "firewall-cmd --add-port={port}/tcp --permanent && firewall-cmd --reload"
            );
            let status = if is_root {
                ProcessCommand::new("sh").args(["-c", &script]).status()
            } else if has_pkexec {
                ProcessCommand::new("pkexec")
                    .args(["sh", "-c", &script])
                    .status()
            } else {
                ProcessCommand::new("sudo")
                    .args(["sh", "-c", &script])
                    .status()
            };
            if status.is_ok_and(|s| s.success()) {
                return Ok(format!(
                    "Linux firewalld rule added for TCP port {port}."
                ));
            }
            bail!(
                "Could not add firewalld rule automatically. Run manually:\n  sudo firewall-cmd --add-port={port}/tcp --permanent && sudo firewall-cmd --reload"
            );
        }

        // 2. ufw
        if command_exists("ufw") {
            let ufw_enabled = std::fs::read_to_string("/etc/ufw/ufw.conf")
                .map(|c| {
                    c.lines()
                        .any(|l| l.trim().eq_ignore_ascii_case("ENABLED=yes"))
                })
                .unwrap_or(false);
            if ufw_enabled {
                let port_spec = format!("{port}/tcp");
                let status = if is_root {
                    ProcessCommand::new("ufw")
                        .args(["allow", &port_spec])
                        .status()
                } else if has_pkexec {
                    ProcessCommand::new("pkexec")
                        .args(["ufw", "allow", &port_spec])
                        .status()
                } else {
                    ProcessCommand::new("sudo")
                        .args(["ufw", "allow", &port_spec])
                        .status()
                };
                if status.is_ok_and(|s| s.success()) {
                    return Ok(format!("Linux ufw rule added for TCP port {port}."));
                }
                bail!(
                    "Could not add ufw rule automatically. Run manually:\n  sudo ufw allow {port}/tcp"
                );
            }
        }

        Ok(format!(
            "No active Linux firewall (ufw/firewalld) detected — TCP port {port} should already be open on your LAN.\nIf you use nftables/iptables, allow inbound TCP port {port}."
        ))
    }
}

/// Generate a URL-safe alphanumeric pairing token.
pub fn generate_token() -> String {
    const CHARS: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789abcdefghjkmnpqrstuvwxyz";
    (0..12)
        .map(|_| CHARS[fastrand::usize(..CHARS.len())] as char)
        .collect()
}

/// Render a compact Unicode half-block QR code (`▀`, `▄`, `█`, ` `) with quiet zone.
/// Designed for dark terminals (white quiet zone / background, black modules) using inverted
/// blocks so phone cameras scan it reliably in both dark and light terminal themes.
pub fn render_qr_lines(data: &str) -> Result<Vec<String>> {
    let code = QrCode::new(data.as_bytes()).context("encoding QR code")?;
    let width = code.width();
    let colors = code.to_colors();
    let quiet = 1isize;
    let total = width as isize + quiet * 2;

    let is_light = |x: isize, y: isize| -> bool {
        if x < quiet || y < quiet || x >= quiet + width as isize || y >= quiet + width as isize {
            return true; // quiet zone is light
        }
        let ux = (x - quiet) as usize;
        let uy = (y - quiet) as usize;
        colors[uy * width + ux] == QrColor::Light
    };

    let mut lines = Vec::new();
    let mut y = 0isize;
    while y < total {
        let mut row = String::with_capacity(total as usize * 3);
        for x in 0..total {
            let top_light = is_light(x, y);
            let bot_light = if y + 1 < total {
                is_light(x, y + 1)
            } else {
                true
            };
            let ch = match (top_light, bot_light) {
                (true, true) => '█',
                (true, false) => '▀',
                (false, true) => '▄',
                (false, false) => ' ',
            };
            row.push(ch);
        }
        lines.push(row);
        y += 2;
    }
    Ok(lines)
}

/// Start the Phone Web Remote HTTP server in-process in a background tokio task (used in tests).
#[cfg(test)]
pub async fn start_background(
    config: Config,
    quality: AudioQuality,
    bind: &str,
    port: u16,
    no_auth: bool,
) -> Result<RemoteHandle> {
    start_background_with_host(config, quality, bind, port, None, no_auth).await
}

fn select_interface(
    interfaces: &[LanInterface],
    bind: &str,
    host_override: Option<&str>,
) -> (String, String) {
    if let Some(h) = host_override.filter(|s| !s.trim().is_empty()) {
        let ip = h.trim();
        let name = interfaces
            .iter()
            .find(|i| i.ip == ip)
            .map(|i| i.name.clone())
            .unwrap_or_else(|| "Custom".to_string());
        return (name, ip.to_string());
    }
    if bind != "0.0.0.0" && bind != "::" {
        let name = interfaces
            .iter()
            .find(|i| i.ip == bind)
            .map(|i| i.name.clone())
            .unwrap_or_else(|| "Custom".to_string());
        return (name, bind.to_string());
    }
    if let Some(first) = interfaces.first() {
        return (first.name.clone(), first.ip.clone());
    }
    ("Loopback".to_string(), "127.0.0.1".to_string())
}

pub async fn start_background_with_host(
    config: Config,
    quality: AudioQuality,
    bind: &str,
    port: u16,
    host_override: Option<&str>,
    no_auth: bool,
) -> Result<RemoteHandle> {
    let listener = TcpListener::bind((bind, port))
        .await
        .with_context(|| format!("binding Phone Remote server on {bind}:{port}"))?;
    let actual_port = listener.local_addr()?.port();
    let interfaces = detect_all_lan_interfaces();
    let (interface_name, lan_ip) = select_interface(&interfaces, bind, host_override);

    let token = if no_auth {
        String::new()
    } else {
        generate_token()
    };
    let url = build_remote_url(&lan_ip, actual_port, &token);
    let qr_lines = render_qr_lines(&url)?;
    let firewall = check_firewall(actual_port);

    let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();
    let shutdown_arc = Arc::new(Mutex::new(Some(shutdown_tx)));

    let state = Arc::new(RemoteState {
        config,
        quality,
        token: (!token.is_empty()).then_some(token.clone()),
        liked_ids: RwLock::new(None),
        shutdown_tx: Arc::clone(&shutdown_arc),
    });

    // Warm up favorite track IDs in the background so the heart button reflects liked state.
    {
        let st = Arc::clone(&state);
        tokio::spawn(async move {
            if let Ok(client) = api::authenticated_client(&st.config) {
                if let Ok(ids) = api::fetch_favorite_track_ids(&st.config, &client).await {
                    *st.liked_ids.write().await = Some(ids);
                }
            }
        });
    }

    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = &mut shutdown_rx => break,
                accepted = listener.accept() => {
                    let Ok((stream, peer)) = accepted else { continue };
                    let st = Arc::clone(&state);
                    tokio::spawn(async move {
                        let _ = tokio::time::timeout(
                            Duration::from_secs(15),
                            handle_http_connection(stream, peer, st),
                        )
                        .await;
                    });
                }
            }
        }
    });

    Ok(RemoteHandle {
        info: RemoteServerInfo {
            url,
            lan_ip,
            interface_name,
            interfaces,
            port: actual_port,
            token,
            pid: Some(std::process::id()),
            firewall,
            qr_lines,
        },
        shutdown_tx: shutdown_arc,
    })
}

// ============================================================================
// Detached Background Remote Daemon (so CLI & TUI never lock the terminal)
// ============================================================================

async fn ping_remote_daemon(port: u16) -> bool {
    let addr = format!("127.0.0.1:{port}");
    let Ok(Ok(mut stream)) =
        tokio::time::timeout(Duration::from_millis(350), TcpStream::connect(&addr)).await
    else {
        return false;
    };
    let req = format!("GET /api/ping HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    if stream.write_all(req.as_bytes()).await.is_err() {
        return false;
    }
    let mut buf = [0u8; 256];
    matches!(
        tokio::time::timeout(Duration::from_millis(350), stream.read(&mut buf)).await,
        Ok(Ok(n)) if n > 0 && String::from_utf8_lossy(&buf[..n]).contains("200 OK")
    )
}

/// Check if a detached Phone Remote daemon is already running and return its connection info.
pub async fn get_running_daemon() -> Option<RemoteServerInfo> {
    let st = read_state_file()?;
    if !ping_remote_daemon(st.port).await {
        cleanup_state_file();
        return None;
    }
    let interfaces = if st.interfaces.is_empty() {
        detect_all_lan_interfaces()
    } else {
        st.interfaces
    };
    let interface_name = if st.interface_name.is_empty() {
        interfaces
            .iter()
            .find(|i| i.ip == st.lan_ip)
            .map(|i| i.name.clone())
            .unwrap_or_else(|| "LAN".to_string())
    } else {
        st.interface_name
    };
    let qr_lines = render_qr_lines(&st.url).ok()?;
    let firewall = check_firewall(st.port);
    Some(RemoteServerInfo {
        url: st.url,
        lan_ip: st.lan_ip,
        interface_name,
        interfaces,
        port: st.port,
        token: st.token,
        pid: Some(st.pid),
        firewall,
        qr_lines,
    })
}

/// Stop the detached Phone Remote daemon cleanly (HTTP `/api/shutdown` + PID fallback).
pub async fn stop_background_daemon() -> Result<bool> {
    let Some(st) = read_state_file() else {
        return Ok(false);
    };

    // 1. Graceful HTTP shutdown on loopback.
    let addr = format!("127.0.0.1:{}", st.port);
    if let Ok(Ok(mut stream)) =
        tokio::time::timeout(Duration::from_millis(400), TcpStream::connect(&addr)).await
    {
        let token_hdr = if st.token.is_empty() {
            String::new()
        } else {
            format!("X-Remote-Token: {}\r\n", st.token)
        };
        let req = format!(
            "POST /api/shutdown HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n{token_hdr}Content-Length: 0\r\nConnection: close\r\n\r\n",
            st.port
        );
        let _ = stream.write_all(req.as_bytes()).await;
        let mut buf = [0u8; 128];
        let _ = tokio::time::timeout(Duration::from_millis(300), stream.read(&mut buf)).await;
    }

    // Wait briefly for process to exit; force-kill PID if still alive.
    let deadline = Instant::now() + Duration::from_millis(600);
    while Instant::now() < deadline && ping_remote_daemon(st.port).await {
        tokio::time::sleep(Duration::from_millis(60)).await;
    }

    if ping_remote_daemon(st.port).await && st.pid != 0 && st.pid != std::process::id() {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            let _ = ProcessCommand::new("taskkill")
                .args(["/F", "/PID", &st.pid.to_string()])
                .creation_flags(CREATE_NO_WINDOW)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        #[cfg(unix)]
        unsafe {
            let _ = libc::kill(st.pid as libc::pid_t, libc::SIGTERM);
        }
    }

    cleanup_state_file();
    Ok(true)
}

/// Spawn a detached `termitide __remote-daemon` process and wait until it is ready.
pub async fn spawn_detached_daemon(
    bind: &str,
    port: u16,
    host_override: Option<&str>,
    no_auth: bool,
) -> Result<RemoteServerInfo> {
    cleanup_state_file();

    let exe = std::env::current_exe().context("locating current termitide executable")?;
    let mut cmd = ProcessCommand::new(exe);
    cmd.arg("__remote-daemon")
        .args(["--bind", bind, "--port", &port.to_string()]);
    if let Some(h) = host_override.filter(|s| !s.trim().is_empty()) {
        cmd.args(["--host", h.trim()]);
    }
    if no_auth {
        cmd.arg("--no-auth");
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        cmd.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
    }

    cmd.spawn()
        .context("failed to spawn background Phone Remote daemon")?;

    let deadline = Instant::now() + Duration::from_secs(4);
    while Instant::now() < deadline {
        if let Some(info) = get_running_daemon().await {
            return Ok(info);
        }
        tokio::time::sleep(Duration::from_millis(80)).await;
    }

    bail!("Phone Remote daemon started but did not become ready on {bind}:{port} (port may already be in use)")
}

/// Ensure a detached background Phone Remote daemon is running (reusing existing if active).
pub async fn ensure_background_daemon(
    bind: &str,
    port: u16,
    host_override: Option<&str>,
    no_auth: bool,
) -> Result<RemoteServerInfo> {
    if let Some(existing) = get_running_daemon().await {
        if host_override.is_none() || host_override == Some(existing.lan_ip.as_str()) {
            return Ok(existing);
        }
        let _ = stop_background_daemon().await;
    }
    spawn_detached_daemon(bind, port, host_override, no_auth).await
}

/// Entry point for the hidden detached `termitide __remote-daemon` process.
pub async fn run_daemon_forever(
    config: Config,
    quality: AudioQuality,
    bind: &str,
    port: u16,
    host_override: Option<&str>,
    no_auth: bool,
) -> Result<()> {
    let listener = TcpListener::bind((bind, port))
        .await
        .with_context(|| format!("binding Phone Remote daemon on {bind}:{port}"))?;
    let actual_port = listener.local_addr()?.port();
    let interfaces = detect_all_lan_interfaces();
    let (interface_name, lan_ip) = select_interface(&interfaces, bind, host_override);
    let token = if no_auth {
        String::new()
    } else {
        generate_token()
    };
    let url = build_remote_url(&lan_ip, actual_port, &token);

    write_state_file(&RemoteStateFile {
        pid: std::process::id(),
        bind: bind.to_string(),
        port: actual_port,
        lan_ip,
        interface_name,
        interfaces,
        token: token.clone(),
        url,
    })?;

    let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();
    let shutdown_arc = Arc::new(Mutex::new(Some(shutdown_tx)));
    let state = Arc::new(RemoteState {
        config,
        quality,
        token: (!token.is_empty()).then_some(token),
        liked_ids: RwLock::new(None),
        shutdown_tx: Arc::clone(&shutdown_arc),
    });

    // Warm up favorite track IDs in the background.
    {
        let st = Arc::clone(&state);
        tokio::spawn(async move {
            if let Ok(client) = api::authenticated_client(&st.config) {
                if let Ok(ids) = api::fetch_favorite_track_ids(&st.config, &client).await {
                    *st.liked_ids.write().await = Some(ids);
                }
            }
        });
    }

    loop {
        tokio::select! {
            _ = &mut shutdown_rx => break,
            _ = tokio::signal::ctrl_c() => break,
            accepted = listener.accept() => {
                let Ok((stream, peer)) = accepted else { continue };
                let st = Arc::clone(&state);
                tokio::spawn(async move {
                    let _ = tokio::time::timeout(
                        Duration::from_secs(15),
                        handle_http_connection(stream, peer, st),
                    )
                    .await;
                });
            }
        }
    }

    cleanup_state_file();
    Ok(())
}

fn print_remote_banner(info: &RemoteServerInfo, background: bool) {
    println!("◆ Termitide Phone Remote");
    println!("Scan this QR code with your phone (same Wi-Fi network):\n");
    for line in &info.qr_lines {
        println!("  {line}");
    }
    println!();
    println!("Device: {} ({})", info.interface_name, info.lan_ip);
    println!("URL:    {}", info.url);
    if !info.token.is_empty() {
        println!("Token:  {}", info.token);
    }
    if info.interfaces.len() > 1 {
        let others: Vec<&LanInterface> = info
            .interfaces
            .iter()
            .filter(|i| i.ip != info.lan_ip)
            .collect();
        if !others.is_empty() {
            println!(
                "Other devices: {}  (switch with: termitide remote --host <IP>)",
                others
                    .iter()
                    .map(|i| format!("{} ({})", i.name, i.ip))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
    }
    match info.firewall {
        FirewallStatus::Allowed => {
            println!("Firewall: ✓ Allows TCP port {}", info.port);
        }
        FirewallStatus::BlockedOrMissing => {
            println!(
                "\n⚠ OS Firewall may block phone connections (timeout on smartphone)."
            );
            println!(
                "  Fix automatically: termitide remote firewall"
            );
        }
        FirewallStatus::NotApplicable => {}
    }
    if background {
        if let Some(pid) = info.pid {
            println!("\nRunning in background (PID {pid}). Terminal is free!");
        } else {
            println!("\nRunning in background. Terminal is free!");
        }
        println!("Stop with: termitide remote stop  (or termitide kill)");
    } else {
        println!("\nRunning in foreground. Press Ctrl+C to stop.");
    }
}

/// Start Phone Remote from CLI (`termitide remote` — detached background by default).
pub async fn run_cli_start(
    config: Config,
    quality: AudioQuality,
    bind: &str,
    port: u16,
    host: Option<&str>,
    no_auth: bool,
    foreground: bool,
) -> Result<()> {
    if foreground {
        let mut handle =
            start_background_with_host(config, quality, bind, port, host, no_auth).await?;
        print_remote_banner(&handle.info, false);
        tokio::signal::ctrl_c().await?;
        handle.stop();
        println!("\nPhone Remote server stopped.");
        return Ok(());
    }

    let info = ensure_background_daemon(bind, port, host, no_auth).await?;
    print_remote_banner(&info, true);
    Ok(())
}

/// Print status & QR code of the running background Phone Remote daemon.
pub async fn run_cli_status() -> Result<()> {
    if let Some(info) = get_running_daemon().await {
        print_remote_banner(&info, true);
    } else {
        println!("Phone Remote server is not running.");
        println!("Start it with: termitide remote");
    }
    Ok(())
}

/// Stop the background Phone Remote daemon.
pub async fn run_cli_stop() -> Result<()> {
    if stop_background_daemon().await? {
        println!("Phone Remote server stopped.");
    } else {
        println!("Phone Remote server was not running.");
    }
    Ok(())
}

/// Configure OS firewall to allow incoming smartphone connections on the Phone Remote port.
pub fn run_cli_firewall(port: u16) -> Result<()> {
    let msg = allow_firewall(port)?;
    println!("{msg}");
    Ok(())
}

// ============================================================================
// Minimal Async HTTP/1.1 Server
// ============================================================================

async fn handle_http_connection(
    mut stream: TcpStream,
    peer: SocketAddr,
    state: Arc<RemoteState>,
) -> Result<()> {
    let mut buf = Vec::with_capacity(4096);
    let mut tmp = [0u8; 2048];
    let header_end = loop {
        let n = stream.read(&mut tmp).await?;
        if n == 0 {
            return Ok(());
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = find_subsequence(&buf, b"\r\n\r\n") {
            break pos + 4;
        }
        if buf.len() > 64 * 1024 {
            write_http(&mut stream, 413, "application/json", b"{\"error\":\"too large\"}").await?;
            return Ok(());
        }
    };

    let header_str = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let mut lines = header_str.lines();
    let Some(request_line) = lines.next() else {
        return Ok(());
    };
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("GET");
    let raw_target = parts.next().unwrap_or("/");

    let mut headers = HashMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    let content_len: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
        .min(256 * 1024);

    while buf.len() < header_end + content_len {
        let n = stream.read(&mut tmp).await?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&tmp[..n]);
    }
    let body = &buf[header_end..(header_end + content_len).min(buf.len())];

    let (path, query_str) = raw_target
        .split_once('?')
        .unwrap_or((raw_target, ""));
    let query_params = parse_query_string(query_str);

    // Lightweight health ping (used by CLI/TUI to check if the background daemon is alive).
    if method == "GET" && path == "/api/ping" {
        write_json(
            &mut stream,
            200,
            &json!({ "ok": true, "pid": std::process::id() }),
        )
        .await?;
        return Ok(());
    }

    // Serve main HTML UI without requiring header auth (token is embedded in URL query).
    if method == "GET" && (path == "/" || path == "/index.html") {
        write_http(
            &mut stream,
            200,
            "text/html; charset=utf-8",
            REMOTE_UI_HTML.as_bytes(),
        )
        .await?;
        return Ok(());
    }

    // Loopback-only graceful shutdown endpoint (used by `termitide remote stop` & TUI).
    if method == "POST" && path == "/api/shutdown" && peer.ip().is_loopback() {
        write_json(&mut stream, 200, &json!({ "ok": true })).await?;
        if let Some(tx) = state.shutdown_tx.lock().await.take() {
            let _ = tx.send(());
        }
        return Ok(());
    }

    // Authenticate all other `/api/*` requests.
    if let Some(expected) = &state.token {
        let provided = headers
            .get("x-remote-token")
            .map(String::as_str)
            .or_else(|| query_params.get("token").map(String::as_str))
            .unwrap_or("");
        if provided != expected {
            write_json(&mut stream, 401, &json!({ "error": "unauthorized" })).await?;
            return Ok(());
        }
    }

    match (method, path) {
        ("GET", "/api/status") => {
            let snap = tokio::task::spawn_blocking(ipc::poll_snapshot)
                .await
                .unwrap_or_default();
            let current = snap.current_track().cloned();
            let next = snap.next_track().cloned();
            let liked = if let Some(cur) = &current {
                state
                    .liked_ids
                    .read()
                    .await
                    .as_ref()
                    .is_some_and(|set| set.contains(&cur.track_id))
            } else {
                false
            };
            write_json(
                &mut stream,
                200,
                &json!({
                    "running": snap.running,
                    "paused": snap.paused,
                    "buffering": snap.buffering,
                    "position_secs": snap.position_secs,
                    "duration_secs": snap.effective_duration(),
                    "volume": snap.volume,
                    "shuffle": snap.shuffle,
                    "queue_index": snap.queue_index,
                    "queue": snap.queue,
                    "current": current,
                    "next": next,
                    "liked": liked,
                    "bit_depth": snap.bit_depth,
                    "sample_rate": snap.sample_rate,
                    "codec": snap.codec,
                    "bitrate_kbps": snap.bitrate_kbps,
                    "format_label": snap.stream_format_label(),
                    "is_hires": snap.is_hires(),
                }),
            )
            .await?;
        }
        ("POST", "/api/control") => {
            let res = handle_control(body).await;
            send_api_result(&mut stream, res).await?;
        }
        ("POST", "/api/like") => {
            let res = handle_like(body, &state).await;
            send_api_result(&mut stream, res).await?;
        }
        ("POST", "/api/radio") => {
            let res = handle_radio(body, &state).await;
            send_api_result(&mut stream, res).await?;
        }
        ("GET", "/api/search") => {
            let q = query_params.get("q").cloned().unwrap_or_default();
            let kind = query_params
                .get("kind")
                .cloned()
                .unwrap_or_else(|| "track".to_string());
            let res = handle_search(&q, &kind, &state).await;
            send_api_result(&mut stream, res).await?;
        }
        ("POST", "/api/play") => {
            let res = handle_play(body, &state).await;
            send_api_result(&mut stream, res).await?;
        }
        ("GET", "/api/lyrics") => {
            let res = handle_lyrics(&state).await;
            send_api_result(&mut stream, res).await?;
        }
        _ => {
            write_json(&mut stream, 404, &json!({ "error": "not found" })).await?;
        }
    }

    Ok(())
}

#[derive(Deserialize)]
struct ControlReq {
    action: String,
    #[serde(default)]
    position: Option<f64>,
    #[serde(default)]
    level: Option<u8>,
    #[serde(default)]
    index: Option<usize>,
}

async fn handle_control(body: &[u8]) -> Result<Value> {
    let req: ControlReq = serde_json::from_slice(body).context("invalid control payload")?;
    tokio::task::spawn_blocking(move || -> Result<Value> {
        let mut client = PlayerClient::connect()?;
        match req.action.as_str() {
            "toggle" => {
                let paused = client.toggle()?;
                Ok(json!({ "ok": true, "paused": paused }))
            }
            "pause" => {
                client.pause()?;
                Ok(json!({ "ok": true }))
            }
            "resume" => {
                client.resume()?;
                Ok(json!({ "ok": true }))
            }
            "next" => {
                client.next()?;
                Ok(json!({ "ok": true }))
            }
            "prev" => {
                client.prev()?;
                Ok(json!({ "ok": true }))
            }
            "stop" => {
                client.quit();
                Ok(json!({ "ok": true }))
            }
            "shuffle" => {
                let active = client.set_shuffle(None)?;
                Ok(json!({ "ok": true, "shuffle": active }))
            }
            "seek" => {
                let pos = req.position.unwrap_or(0.0).max(0.0);
                client.seek_absolute(pos)?;
                Ok(json!({ "ok": true }))
            }
            "volume" => {
                let lvl = req.level.unwrap_or(100).min(100);
                client.set_volume(lvl)?;
                Ok(json!({ "ok": true }))
            }
            "jump" => {
                let idx = req.index.unwrap_or(0);
                client.jump_to(idx)?;
                Ok(json!({ "ok": true }))
            }
            other => anyhow::bail!("unknown control action: {other}"),
        }
    })
    .await
    .context("control task failed")?
}

#[derive(Deserialize)]
struct LikeReq {
    track_id: u64,
}

async fn handle_like(body: &[u8], state: &RemoteState) -> Result<Value> {
    let req: LikeReq = serde_json::from_slice(body).context("invalid like payload")?;
    let client = api::authenticated_client(&state.config)?;
    let currently_liked = {
        let mut guard = state.liked_ids.write().await;
        if guard.is_none() {
            if let Ok(ids) = api::fetch_favorite_track_ids(&state.config, &client).await {
                *guard = Some(ids);
            }
        }
        guard
            .as_ref()
            .is_some_and(|set| set.contains(&req.track_id))
    };

    let now_liked = !currently_liked;
    if now_liked {
        client
            .add_favorite_track(req.track_id)
            .await
            .context("adding favorite track")?;
    } else {
        client
            .remove_favorite_track(req.track_id)
            .await
            .context("removing favorite track")?;
    }

    if let Some(set) = state.liked_ids.write().await.as_mut() {
        if now_liked {
            set.insert(req.track_id);
        } else {
            set.remove(&req.track_id);
        }
    }

    Ok(json!({ "ok": true, "liked": now_liked }))
}

#[derive(Deserialize)]
struct RadioReq {
    track_id: u64,
}

async fn handle_radio(body: &[u8], state: &RemoteState) -> Result<Value> {
    let req: RadioReq = serde_json::from_slice(body).context("invalid radio payload")?;
    let client = api::authenticated_client(&state.config)?;
    let tracks = api::fetch_track_radio(&state.config, &client, req.track_id, 50).await?;
    let quality = state.quality;
    let count = tokio::task::spawn_blocking(move || player::play_tracks(&tracks, quality, 0, None))
        .await
        .context("radio playback task failed")??
        .len();
    Ok(json!({ "ok": true, "message": format!("Track Radio started ({count} tracks)") }))
}

async fn handle_search(query: &str, kind: &str, state: &RemoteState) -> Result<Value> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Ok(json!({ "items": [] }));
    }
    let client = api::authenticated_client(&state.config)?;

    let items: Vec<Value> = match kind {
        "playlist_user" | "playlist_tidal" => {
            let origin = if kind == "playlist_user" {
                PlaylistOrigin::User
            } else {
                PlaylistOrigin::Tidal
            };
            let playlists =
                api::search_playlists(&state.config, &client, trimmed, origin, 20).await?;
            playlists
                .into_iter()
                .map(|p| {
                    json!({
                        "kind": "playlist",
                        "id": p.uuid,
                        "title": p.title,
                        "subtitle": format!(
                            "{} · {} tracks · {}",
                            api::playlist_origin_label(&p),
                            p.number_of_tracks,
                            fmt_duration(p.duration)
                        )
                    })
                })
                .collect()
        }
        "album" => {
            let mut sq = SearchQuery::new(trimmed);
            sq.limit = Some(20);
            sq.search_types = Some(vec![ResourceType::Album]);
            let res = client.search(sq).await.context("searching albums")?;
            res.albums
                .items
                .into_iter()
                .map(|a| {
                    json!({
                        "kind": "album",
                        "id": a.id,
                        "title": a.title,
                        "subtitle": format!(
                            "{} · {} ({} tracks)",
                            artists_line(&a.artists),
                            api::album_type_label(a.album_type),
                            a.number_of_tracks
                        )
                    })
                })
                .collect()
        }
        _ => {
            let mut sq = SearchQuery::new(trimmed);
            sq.limit = Some(20);
            sq.search_types = Some(vec![ResourceType::Track]);
            let res = client.search(sq).await.context("searching tracks")?;
            res.tracks
                .items
                .into_iter()
                .map(|t| {
                    json!({
                        "kind": "track",
                        "id": t.id,
                        "title": t.title,
                        "subtitle": format!(
                            "{} · {} [{}]",
                            artists_line(&t.artists),
                            t.album.title,
                            fmt_duration(t.duration)
                        )
                    })
                })
                .collect()
        }
    };

    Ok(json!({ "items": items }))
}

#[derive(Deserialize)]
struct PlayReq {
    kind: String,
    id: String,
    #[serde(default)]
    append: bool,
}

async fn handle_play(body: &[u8], state: &RemoteState) -> Result<Value> {
    let req: PlayReq = serde_json::from_slice(body).context("invalid play payload")?;
    let client = api::authenticated_client(&state.config)?;
    let tracks = match req.kind.as_str() {
        "album" => {
            let id: u64 = req.id.parse().context("invalid album ID")?;
            client
                .album_tracks(id, Some(0), Some(player::MAX_QUEUE as u32))
                .await
                .context("fetching album tracks")?
                .items
        }
        "playlist" => client
            .playlist_tracks(&req.id, Some(0), Some(player::MAX_QUEUE as u32))
            .await
            .context("fetching playlist tracks")?
            .items,
        _ => {
            let id: u64 = req.id.parse().context("invalid track ID")?;
            vec![client.track(id).await.context("fetching track")?]
        }
    };

    let quality = state.quality;
    let append = req.append;
    let count = tokio::task::spawn_blocking(move || {
        if append {
            player::append_tracks(&tracks, quality)
        } else {
            player::play_tracks(&tracks, quality, 0, None)
        }
    })
    .await
    .context("playback task failed")??
    .len();

    let msg = if append {
        format!("Queued {count} track(s)")
    } else {
        format!("Playing {count} track(s)")
    };
    Ok(json!({ "ok": true, "message": msg }))
}

async fn handle_lyrics(state: &RemoteState) -> Result<Value> {
    let snap = tokio::task::spawn_blocking(ipc::poll_snapshot)
        .await
        .unwrap_or_default();
    let Some(track) = snap.current_track().cloned() else {
        return Ok(json!({ "synced": [], "plain": [] }));
    };
    let data = lyrics::fetch_lyrics(
        &state.config,
        track.track_id,
        &track.title,
        &track.artist,
        track.duration,
    )
    .await?;
    match data {
        Some(l) => Ok(json!({
            "provider": l.provider,
            "synced": l.synced.into_iter().map(|s| json!({
                "time_secs": s.time_secs,
                "text": s.text,
            })).collect::<Vec<_>>(),
            "plain": l.plain,
        })),
        None => Ok(json!({ "synced": [], "plain": [] })),
    }
}

async fn send_api_result(stream: &mut TcpStream, res: Result<Value>) -> Result<()> {
    match res {
        Ok(val) => write_json(stream, 200, &val).await,
        Err(e) => write_json(stream, 400, &json!({ "error": format!("{e:#}") })).await,
    }
}

async fn write_json(stream: &mut TcpStream, status: u16, value: &Value) -> Result<()> {
    let body = serde_json::to_vec(value)?;
    write_http(stream, status, "application/json; charset=utf-8", &body).await
}

async fn write_http(
    stream: &mut TcpStream,
    status: u16,
    content_type: &str,
    body: &[u8],
) -> Result<()> {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        413 => "Payload Too Large",
        _ => "Error",
    };
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\n\
         Content-Type: {content_type}\r\n\
         Content-Length: {}\r\n\
         Cache-Control: no-store\r\n\
         Connection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes()).await?;
    stream.write_all(body).await?;
    stream.flush().await?;
    Ok(())
}

fn find_subsequence(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

pub fn parse_query_string(query: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        map.insert(percent_decode(k), percent_decode(v));
    }
    map
}

fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                    out.push((hi << 4) | lo);
                    i += 3;
                } else {
                    out.push(b'%');
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_scannable_unicode_qr_code() {
        let lines = render_qr_lines("http://192.168.1.42:8742/?token=ABC123").unwrap();
        assert!(lines.len() >= 10);
        // Every row should have uniform character count
        let first_len = lines[0].chars().count();
        assert!(first_len >= 20);
        assert!(lines.iter().all(|l| l.chars().count() == first_len));
    }

    #[test]
    fn parses_query_string_and_percent_decodes() {
        let map = parse_query_string("q=aphex+twin%20xtal&kind=track&token=abc%21123");
        assert_eq!(map.get("q").map(String::as_str), Some("aphex twin xtal"));
        assert_eq!(map.get("kind").map(String::as_str), Some("track"));
        assert_eq!(map.get("token").map(String::as_str), Some("abc!123"));
    }

    #[test]
    fn generates_pairing_token() {
        let t1 = generate_token();
        assert_eq!(t1.len(), 12);
        assert!(t1.chars().all(|c| c.is_ascii_alphanumeric()));
    }

    #[test]
    fn prioritizes_wifi_lan_ip_over_wsl_and_vpn_in_ipconfig() {
        let sample = "\
Ethernet adapter vEthernet (WSL (Hyper-V firewall)):
   IPv4 Address. . . . . . . . . . . : 172.24.160.1(Preferred)

Unknown adapter Tailscale:
   IPv4 Address. . . . . . . . . . . : 100.88.12.5(Preferred)

Adaptador de Rede sem Fio Wi-Fi:
   Endereço IPv4. . . . . . . .  . . . . . . . : 192.168.15.23(Preferencial)
";
        let ifaces = parse_ipconfig_ipv4(sample);
        assert_eq!(ifaces[0].ip, "192.168.15.23");
        assert_eq!(ifaces[0].name, "Wi-Fi");
        assert!(ifaces.iter().any(|i| i.ip == "172.24.160.1"));
        assert!(ifaces.iter().any(|i| i.ip == "100.88.12.5" && i.name == "Tailscale"));
    }

    #[test]
    fn prioritizes_wlan_over_docker_in_linux_ip_addr() {
        let sample = "\
3: docker0    inet 172.17.0.1/16 brd 172.17.255.255 scope global docker0
2: wlan0      inet 192.168.1.42/24 brd 192.168.1.255 scope global dynamic wlan0
";
        let ifaces = parse_linux_ip_addr(sample);
        assert_eq!(ifaces[0].ip, "192.168.1.42");
        assert_eq!(ifaces[0].name, "wlan0");
        assert_eq!(ifaces[1].ip, "172.17.0.1");
        assert_eq!(ifaces[1].name, "docker0");
    }
}
