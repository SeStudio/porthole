//! Firewall on the virtual adapter only: without it everyone on the LAN reaches every listening
//! program. The addon decides the policy; this turns it into rules (iptables chain, or an nftables
//! table where there is no iptables / netsh scoped to the subnet / pf anchor). Order: own-connection replies, allowed ports, blocked ports, then
//! the tail (everything else in, or nothing). Allowed ports are taken out of the block lists first,
//! so an exception wins even where the firewall ranks a block above an allow (Windows).

use std::fmt::Write as _;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Open,
    Protect,
    Strict,
}

impl Mode {
    pub fn parse(s: &str) -> Option<Mode> {
        match s {
            "open" | "off" => Some(Mode::Open),
            "protect" => Some(Mode::Protect),
            "strict" => Some(Mode::Strict),
            _ => None,
        }
    }
}

/// Inclusive port ranges per protocol, sorted and merged.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ports {
    pub tcp: Vec<(u16, u16)>,
    pub udp: Vec<(u16, u16)>,
}

impl Ports {
    /// "445, 27015-27030, tcp:22, udp:137-138": bare entries mean both protocols.
    pub fn parse(spec: &str) -> Result<Ports, String> {
        let mut ports = Ports::default();
        for entry in spec.split([',', ' ', ';']).map(str::trim).filter(|e| !e.is_empty()) {
            let (proto, range) = match entry.split_once(':') {
                Some((p, r)) => (Some(p.trim().to_ascii_lowercase()), r.trim()),
                None => (None, entry),
            };
            let (lo, hi) = match range.split_once('-') {
                Some((a, b)) => (a.trim().parse::<u16>(), b.trim().parse::<u16>()),
                None => (range.parse::<u16>(), range.parse::<u16>()),
            };
            let (Ok(lo), Ok(hi)) = (lo, hi) else { return Err(format!("bad port {entry:?}")) };
            if lo == 0 || lo > hi {
                return Err(format!("bad port range {entry:?}"));
            }
            match proto.as_deref() {
                None => {
                    ports.tcp.push((lo, hi));
                    ports.udp.push((lo, hi));
                }
                Some("tcp") => ports.tcp.push((lo, hi)),
                Some("udp") => ports.udp.push((lo, hi)),
                Some(other) => return Err(format!("unknown protocol {other:?} in {entry:?}")),
            }
        }
        ports.tcp = merge(ports.tcp);
        ports.udp = merge(ports.udp);
        Ok(ports)
    }

    /// Skips and names bad entries: one mistyped rule must not stop the LAN.
    pub fn parse_lenient(spec: &str) -> (Ports, Vec<String>) {
        let mut ports = Ports::default();
        let mut bad = Vec::new();
        for entry in spec.split([',', ' ', ';']).map(str::trim).filter(|e| !e.is_empty()) {
            match Ports::parse(entry) {
                Ok(p) => {
                    ports.tcp.extend(p.tcp);
                    ports.udp.extend(p.udp);
                }
                Err(e) => bad.push(e),
            }
        }
        ports.tcp = merge(ports.tcp);
        ports.udp = merge(ports.udp);
        (ports, bad)
    }

    pub fn is_empty(&self) -> bool {
        self.tcp.is_empty() && self.udp.is_empty()
    }

    fn of(&self, proto: &str) -> &[(u16, u16)] {
        if proto == "tcp" { &self.tcp } else { &self.udp }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Policy {
    pub mode: Mode,
    pub block: Ports,
    pub allow: Ports,
}

impl Policy {
    pub fn new(mode: Mode, block: Ports, allow: Ports) -> Policy {
        let block = Ports { tcp: subtract(&block.tcp, &allow.tcp), udp: subtract(&block.udp, &allow.udp) };
        Policy { mode, block, allow }
    }

    pub fn summary(&self) -> String {
        let count = |r: &[(u16, u16)]| r.iter().map(|(lo, hi)| u32::from(hi - lo) + 1).sum::<u32>();
        match self.mode {
            Mode::Open => "firewall open: everything on the LAN reaches this machine".into(),
            Mode::Protect => format!(
                "firewall on: {} tcp and {} udp ports blocked on the adapter, {} allowed by exception",
                count(&self.block.tcp),
                count(&self.block.udp),
                count(&self.allow.tcp) + count(&self.allow.udp)
            ),
            Mode::Strict => format!(
                "firewall strict: only {} tcp and {} udp ports reach this machine from the LAN",
                count(&self.allow.tcp),
                count(&self.allow.udp)
            ),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cmd {
    pub argv: Vec<String>,
    pub quiet: bool,
}

fn cmd(quiet: bool, parts: &[&str]) -> Cmd {
    Cmd { argv: parts.iter().map(|s| s.to_string()).collect(), quiet }
}

// ---- linux: an iptables chain the INPUT chain jumps to for the interface ----

/// One chain per adapter, so two Portholes on one PC never flush each other's rules.
fn chain(iface: &str) -> String {
    format!("PORTHOLE_{iface}")
}

pub fn linux_apply(iface: &str, policy: &Policy) -> Vec<Cmd> {
    // Built beside the chain in use and swapped in at the end: flushing the live chain first left
    // the adapter unfiltered for as long as the rules took to add.
    let live = chain(iface);
    let chain = format!("{live}_N");
    let mut out = vec![
        cmd(true, &["iptables", "-N", &chain]),
        cmd(false, &["iptables", "-F", &chain]),
        cmd(false, &["iptables", "-A", &chain, "-m", "conntrack", "--ctstate", "ESTABLISHED,RELATED", "-j", "ACCEPT"]),
    ];
    for proto in ["tcp", "udp"] {
        for chunk in multiport_chunks(policy.allow.of(proto)) {
            out.push(cmd(false, &["iptables", "-A", &chain, "-p", proto, "-m", "multiport", "--dports", &chunk, "-j", "ACCEPT"]));
        }
    }
    if policy.mode == Mode::Protect {
        for proto in ["tcp", "udp"] {
            for chunk in multiport_chunks(policy.block.of(proto)) {
                out.push(cmd(false, &["iptables", "-A", &chain, "-p", proto, "-m", "multiport", "--dports", &chunk, "-j", "DROP"]));
            }
        }
    }
    match policy.mode {
        Mode::Strict => {
            out.push(cmd(false, &["iptables", "-A", &chain, "-p", "icmp", "-j", "ACCEPT"]));
            out.push(cmd(false, &["iptables", "-A", &chain, "-j", "DROP"]));
        }
        _ => out.push(cmd(false, &["iptables", "-A", &chain, "-j", "ACCEPT"])),
    }
    out.extend([
        cmd(false, &["iptables", "-I", "INPUT", "1", "-i", iface, "-j", &chain]),
        cmd(true, &["iptables", "-D", "INPUT", "-i", iface, "-j", &live]),
        // The plain accept rule earlier versions left on the interface.
        cmd(true, &["iptables", "-D", "INPUT", "-i", iface, "-j", "ACCEPT"]),
        cmd(true, &["iptables", "-F", &live]),
        cmd(true, &["iptables", "-X", &live]),
        // The jump in INPUT follows the rename.
        cmd(false, &["iptables", "-E", &chain, &live]),
    ]);
    // The LAN ends at this machine. Where it also routes (containers, VMs), members would reach
    // its other networks through it, and firewalld's trusted zone lets forwarded packets pass.
    for side in ["-i", "-o"] {
        out.insert(out.len() - 1, cmd(true, &["iptables", "-D", "FORWARD", side, iface, "-j", "DROP"]));
        out.insert(out.len() - 1, cmd(false, &["iptables", "-I", "FORWARD", "1", side, iface, "-j", "DROP"]));
    }
    out
}

pub fn linux_remove(iface: &str) -> Vec<Cmd> {
    let chain = chain(iface);
    vec![
        cmd(true, &["iptables", "-D", "INPUT", "-i", iface, "-j", &chain]),
        cmd(true, &["iptables", "-D", "INPUT", "-i", iface, "-j", "ACCEPT"]),
        cmd(true, &["iptables", "-F", &chain]),
        cmd(true, &["iptables", "-X", &chain]),
        // A swap cut short leaves the one being built.
        cmd(true, &["iptables", "-D", "INPUT", "-i", iface, "-j", &format!("{chain}_N")]),
        cmd(true, &["iptables", "-F", &format!("{chain}_N")]),
        cmd(true, &["iptables", "-X", &format!("{chain}_N")]),
        cmd(true, &["iptables", "-D", "FORWARD", "-i", iface, "-j", "DROP"]),
        cmd(true, &["iptables", "-D", "FORWARD", "-o", iface, "-j", "DROP"]),
        cmd(true, &["nft", "delete", "table", "ip", &nft_table(iface)]),
        cmd(true, &["firewall-cmd", "--zone=trusted", &format!("--remove-interface={iface}")]),
    ]
}

// ---- linux without iptables: the same policy as an nftables table of the adapter's own ----

fn nft_table(iface: &str) -> String {
    let name: String = iface.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    format!("porthole_{name}")
}

/// One transaction: the table is replaced whole, so the adapter is never left unfiltered.
pub fn nft_rules(iface: &str, policy: &Policy) -> String {
    let table = nft_table(iface);
    let set = |ranges: &[(u16, u16)]| {
        let ports: Vec<String> = ranges.iter().map(|&(lo, hi)| if lo == hi { lo.to_string() } else { format!("{lo}-{hi}") }).collect();
        ports.join(", ")
    };
    let mut rules = format!(
        "add table ip {table}\ndelete table ip {table}\ntable ip {table} {{\n\tchain input {{\n\t\ttype filter hook input priority filter; policy accept;\n\t\tiifname != \"{iface}\" return\n\t\tct state established,related accept\n"
    );
    for proto in ["tcp", "udp"] {
        if !policy.allow.of(proto).is_empty() {
            let _ = writeln!(rules, "\t\t{proto} dport {{ {} }} accept", set(policy.allow.of(proto)));
        }
    }
    if policy.mode == Mode::Protect {
        for proto in ["tcp", "udp"] {
            if !policy.block.of(proto).is_empty() {
                let _ = writeln!(rules, "\t\t{proto} dport {{ {} }} drop", set(policy.block.of(proto)));
            }
        }
    }
    if policy.mode == Mode::Strict {
        rules.push_str("\t\tip protocol icmp accept\n\t\tdrop\n");
    }
    let _ = write!(
        rules,
        "\t}}\n\tchain forward {{\n\t\ttype filter hook forward priority filter; policy accept;\n\t\tiifname \"{iface}\" drop\n\t\toifname \"{iface}\" drop\n\t}}\n}}\n"
    );
    rules
}

pub fn nft_apply(iface: &str, policy: &Policy) -> Vec<Cmd> {
    vec![cmd(false, &["nft", &nft_rules(iface, policy)])]
}

/// firewalld judges every packet in a table of its own, where an adapter it was never told about
/// falls to the default zone: ports our rules let through would still be closed there. In its
/// trusted zone only our rules decide.
pub fn firewalld_trust(iface: &str) -> Cmd {
    cmd(false, &["firewall-cmd", "--zone=trusted", &format!("--change-interface={iface}")])
}

#[cfg(target_os = "linux")]
fn installed(tool: &str) -> bool {
    tool_path(tool).is_some()
}

/// PATH and the admin folders a service's PATH may leave out; the last two are NixOS's.
fn tool_path(tool: &str) -> Option<std::path::PathBuf> {
    const USUAL: [&str; 8] = ["/usr/sbin", "/usr/bin", "/sbin", "/bin", "/usr/local/sbin", "/usr/local/bin", "/run/wrappers/bin", "/run/current-system/sw/bin"];
    let mut dirs: Vec<std::path::PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    dirs.extend(USUAL.map(std::path::PathBuf::from));
    dirs.iter().map(|d| d.join(tool)).find(|p| p.is_file())
}

/// multiport takes 15 port numbers per rule, a range counting as two.
fn multiport_chunks(ranges: &[(u16, u16)]) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut current: Vec<String> = Vec::new();
    let mut weight = 0;
    for &(lo, hi) in ranges {
        let w = if lo == hi { 1 } else { 2 };
        if weight + w > 15 {
            chunks.push(current.join(","));
            current.clear();
            weight = 0;
        }
        current.push(if lo == hi { lo.to_string() } else { format!("{lo}:{hi}") });
        weight += w;
    }
    if !current.is_empty() {
        chunks.push(current.join(","));
    }
    chunks
}

// ---- windows: netsh advfirewall rules scoped to the LAN's subnet ----

/// The rule earlier versions added, kept as the name of the tail allow so it gets replaced.
pub const WIN_ALLOW: &str = "Porthole virtual LAN";
const WIN_NAMES: [&str; 5] = [
    WIN_ALLOW,
    "Porthole virtual LAN allow tcp",
    "Porthole virtual LAN allow udp",
    "Porthole virtual LAN block tcp",
    "Porthole virtual LAN block udp",
];

pub fn windows_apply(subnet: &str, policy: &Policy) -> Vec<Cmd> {
    let mut out = windows_remove();
    let remote = format!("remoteip={subnet}");
    let add = |name: &str, action: &str, proto: &str, ports: &str| {
        cmd(
            false,
            &[
                "netsh",
                "advfirewall",
                "firewall",
                "add",
                "rule",
                &format!("name={name}"),
                "dir=in",
                &format!("action={action}"),
                &format!("protocol={proto}"),
                &format!("localport={ports}"),
                &remote,
            ],
        )
    };
    for proto in ["tcp", "udp"] {
        let allowed = policy.allow.of(proto);
        if !allowed.is_empty() {
            out.push(add(&format!("Porthole virtual LAN allow {proto}"), "allow", proto, &netsh_ports(allowed)));
        }
        // A block outranks any allow on Windows, so strict blocks the complement of the allowed
        // ports rather than "everything", and protect blocks the (exception-free) list.
        let blocked = match policy.mode {
            Mode::Open => Vec::new(),
            Mode::Protect => policy.block.of(proto).to_vec(),
            Mode::Strict => complement(allowed),
        };
        if !blocked.is_empty() {
            out.push(add(&format!("Porthole virtual LAN block {proto}"), "block", proto, &netsh_ports(&blocked)));
        }
    }
    if policy.mode != Mode::Strict {
        out.push(cmd(
            false,
            &["netsh", "advfirewall", "firewall", "add", "rule", &format!("name={WIN_ALLOW}"), "dir=in", "action=allow", &remote],
        ));
    }
    out
}

pub fn windows_remove() -> Vec<Cmd> {
    WIN_NAMES
        .iter()
        .map(|name| cmd(true, &["netsh", "advfirewall", "firewall", "delete", "rule", &format!("name={name}")]))
        .collect()
}

fn netsh_ports(ranges: &[(u16, u16)]) -> String {
    ranges.iter().map(|&(lo, hi)| if lo == hi { lo.to_string() } else { format!("{lo}-{hi}") }).collect::<Vec<_>>().join(",")
}

// ---- macos: a pf anchor ----

/// macOS's stock pf.conf evaluates only anchors under com.apple/; a top-level anchor never runs.
pub const PF_ANCHOR: &str = "com.apple/porthole.lan";

pub fn pf_rules(iface: &str, subnet: &str, policy: &Policy) -> String {
    let mut text = String::new();
    let list = |ranges: &[(u16, u16)]| {
        ranges.iter().map(|&(lo, hi)| if lo == hi { lo.to_string() } else { format!("{lo}:{hi}") }).collect::<Vec<_>>().join(", ")
    };
    for proto in ["tcp", "udp"] {
        let allowed = policy.allow.of(proto);
        if !allowed.is_empty() {
            let _ = writeln!(text, "pass in quick on {iface} proto {proto} from {subnet} to any port {{ {} }}", list(allowed));
        }
        if policy.mode == Mode::Protect {
            let blocked = policy.block.of(proto);
            if !blocked.is_empty() {
                let _ = writeln!(text, "block in quick on {iface} proto {proto} from any to any port {{ {} }}", list(blocked));
            }
        }
    }
    match policy.mode {
        Mode::Strict => {
            let _ = writeln!(text, "pass in quick on {iface} proto icmp all");
            let _ = writeln!(text, "block in quick on {iface} all");
        }
        _ => {
            let _ = writeln!(text, "pass in quick on {iface} all");
        }
    }
    text
}

pub fn macos_apply(rules_file: &str) -> Vec<Cmd> {
    vec![
        cmd(false, &["pfctl", "-q", "-a", PF_ANCHOR, "-f", rules_file]),
        // Enabling pf when it already is fails harmlessly.
        cmd(true, &["pfctl", "-q", "-e"]),
    ]
}

pub fn macos_remove() -> Vec<Cmd> {
    vec![cmd(true, &["pfctl", "-q", "-a", PF_ANCHOR, "-F", "all"])]
}

// ---- running the plan ----

pub fn apply(iface: &str, subnet: &str, policy: &Policy) -> std::io::Result<Vec<String>> {
    let mut notes = vec![policy.summary()];
    let plan = plan_apply(iface, subnet, policy, &mut notes);
    #[cfg(target_os = "linux")]
    if plan.is_empty() || !run(&plan) {
        return Err(std::io::Error::other("could not apply the Virtual LAN firewall; disconnecting the adapter"));
    }
    #[cfg(not(target_os = "linux"))]
    if !run(&plan) {
        notes.push("some firewall rules did not apply; the LAN may be more open than the setting says".into());
    }
    Ok(notes)
}

pub fn remove(iface: &str) {
    run(&plan_remove(iface));
}

#[cfg(target_os = "linux")]
fn plan_apply(iface: &str, _subnet: &str, policy: &Policy, notes: &mut Vec<String>) -> Vec<Cmd> {
    let mut plan = if tool_path("iptables").is_some_and(|p| crate::adapter::sh_quiet(&p.to_string_lossy(), &["-w", "2", "-S", "INPUT"])) {
        linux_apply(iface, policy)
    } else if installed("nft") {
        nft_apply(iface, policy)
    } else {
        return Vec::new();
    };
    if crate::adapter::sh_quiet("firewall-cmd", &["--state"]) {
        notes.push("firewalld is running: the adapter is in its trusted zone while the LAN is up, the rules above still apply".into());
        plan.push(firewalld_trust(iface));
    }
    plan
}

#[cfg(target_os = "windows")]
fn plan_apply(_iface: &str, subnet: &str, policy: &Policy, _notes: &mut Vec<String>) -> Vec<Cmd> {
    windows_apply(subnet, policy)
}

#[cfg(target_os = "macos")]
fn plan_apply(iface: &str, subnet: &str, policy: &Policy, notes: &mut Vec<String>) -> Vec<Cmd> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    // Root loads this file: a fresh name, created here and readable by root alone, so nothing
    // placed in the shared temp folder beforehand (a link, another user's file) is ever used.
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let file = std::env::temp_dir().join(format!("porthole-lan-{}-{nanos}.pf", std::process::id()));
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&file)
        .and_then(|mut f| f.write_all(pf_rules(iface, subnet, policy).as_bytes()));
    if let Err(e) = written {
        notes.push(format!("could not write the pf rules: {e}"));
        return Vec::new();
    }
    let path = file.to_string_lossy().into_owned();
    let mut plan = macos_apply(&path);
    plan.push(cmd(true, &["rm", "-f", &path]));
    plan
}

#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
fn plan_apply(_iface: &str, _subnet: &str, _policy: &Policy, notes: &mut Vec<String>) -> Vec<Cmd> {
    notes.push("no firewall on this OS".into());
    Vec::new()
}

#[cfg(target_os = "linux")]
fn plan_remove(iface: &str) -> Vec<Cmd> {
    linux_remove(iface)
}

#[cfg(target_os = "windows")]
fn plan_remove(_iface: &str) -> Vec<Cmd> {
    windows_remove()
}

#[cfg(target_os = "macos")]
fn plan_remove(_iface: &str) -> Vec<Cmd> {
    macos_remove()
}

#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
fn plan_remove(_iface: &str) -> Vec<Cmd> {
    Vec::new()
}

fn run(plan: &[Cmd]) -> bool {
    let mut all_ok = true;
    for c in plan {
        let args: Vec<&str> = c.argv[1..].iter().map(String::as_str).collect();
        let program = tool_path(&c.argv[0]).map_or_else(|| c.argv[0].clone(), |p| p.to_string_lossy().into_owned());
        let ok = if c.quiet { crate::adapter::sh_quiet(&program, &args) } else { crate::adapter::sh(&program, &args) };
        if !ok && !c.quiet {
            if cfg!(target_os = "linux") {
                return false;
            }
            all_ok = false;
        }
    }
    all_ok
}

// ---- range arithmetic ----

fn merge(mut ranges: Vec<(u16, u16)>) -> Vec<(u16, u16)> {
    ranges.sort_unstable();
    let mut out: Vec<(u16, u16)> = Vec::new();
    for (lo, hi) in ranges {
        match out.last_mut() {
            Some(last) if u32::from(lo) <= u32::from(last.1) + 1 => last.1 = last.1.max(hi),
            _ => out.push((lo, hi)),
        }
    }
    out
}

fn subtract(ranges: &[(u16, u16)], minus: &[(u16, u16)]) -> Vec<(u16, u16)> {
    let mut out = Vec::new();
    for &(lo, hi) in ranges {
        let mut start = u32::from(lo);
        let end = u32::from(hi);
        for &(mlo, mhi) in minus {
            let (mlo, mhi) = (u32::from(mlo), u32::from(mhi));
            if mhi < start || mlo > end {
                continue;
            }
            if mlo > start {
                out.push((start as u16, (mlo - 1) as u16));
            }
            start = mhi + 1;
            if start > end {
                break;
            }
        }
        if start <= end {
            out.push((start as u16, end as u16));
        }
    }
    out
}

fn complement(ranges: &[(u16, u16)]) -> Vec<(u16, u16)> {
    subtract(&[(1, 65535)], ranges)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn specs_parse_merge_and_subtract() {
        let p = Ports::parse("445, 137-139, tcp:22, udp:137-138, 138").unwrap();
        assert_eq!(p.tcp, [(22, 22), (137, 139), (445, 445)]);
        assert_eq!(p.udp, [(137, 139), (445, 445)]);
        assert!(Ports::parse("").unwrap().is_empty());
        assert!(Ports::parse("0").is_err() && Ports::parse("9-1").is_err() && Ports::parse("x").is_err());
        assert!(Ports::parse("sctp:9").is_err());
        let (lenient, bad) = Ports::parse_lenient("445, tcp:0, 27015-27030, x");
        assert_eq!(lenient, Ports::parse("445,27015-27030").unwrap());
        assert_eq!(bad.len(), 2);

        let policy = Policy::new(Mode::Protect, Ports::parse("135,137-139,445").unwrap(), Ports::parse("138").unwrap());
        assert_eq!(policy.block.tcp, [(135, 135), (137, 137), (139, 139), (445, 445)]);
        assert_eq!(complement(&[(27015, 27030), (65535, 65535)]), [(1, 27014), (27031, 65534)]);
        assert_eq!(merge(vec![(5, 6), (1, 3), (4, 4)]), [(1, 6)]);
    }

    #[test]
    fn linux_rules_follow_the_order() {
        let policy = Policy::new(Mode::Protect, Ports::parse("445,137-139").unwrap(), Ports::parse("tcp:27015").unwrap());
        let plan = linux_apply("porthole0", &policy);
        let lines: Vec<String> = plan.iter().map(|c| c.argv.join(" ")).collect();
        let at = |needle: &str| lines.iter().position(|l| l.contains(needle)).unwrap_or_else(|| panic!("{needle} in {lines:?}"));
        assert!(at("ESTABLISHED") < at("--dports 27015 -j ACCEPT"));
        assert!(at("--dports 27015 -j ACCEPT") < at("--dports 137:139,445 -j DROP"));
        let rules_end = at("-I INPUT 1");
        assert!(lines[rules_end - 1].ends_with("PORTHOLE_porthole0_N -j ACCEPT"), "the chain is complete before INPUT jumps to it");
        assert!(at("-I INPUT 1") < at("-D INPUT -i porthole0 -j PORTHOLE_porthole0"), "the new chain filters before the old one goes");
        assert_eq!(lines.last().unwrap(), "iptables -E PORTHOLE_porthole0_N PORTHOLE_porthole0");
        assert!(plan[0].quiet && !plan[2].quiet);

        let strict = linux_apply("porthole0", &Policy::new(Mode::Strict, Ports::default(), Ports::parse("25565").unwrap()));
        let lines: Vec<String> = strict.iter().map(|c| c.argv.join(" ")).collect();
        assert!(lines.iter().any(|l| l.contains("-p icmp -j ACCEPT")));
        assert!(lines.iter().any(|l| l.ends_with("PORTHOLE_porthole0_N -j DROP")));
        assert!(linux_apply("porthole1", &policy).iter().all(|c| !c.argv.iter().any(|a| a == "PORTHOLE_porthole0")), "each adapter its own chain");
        assert!(!lines.iter().any(|l| l.contains("DROP") && l.contains("--dports")));

        let many: Vec<String> = (1..=20).map(|p| (p * 100).to_string()).collect();
        assert_eq!(multiport_chunks(&Ports::parse(&many.join(",")).unwrap().tcp).len(), 2);
        assert!(at("-I FORWARD 1 -i porthole0 -j DROP") < lines.len() - 1 && lines.iter().any(|l| l == "iptables -I FORWARD 1 -o porthole0 -j DROP"));
        assert_eq!(linux_remove("porthole0").len(), 11);
    }

    #[test]
    fn nft_rules_carry_the_same_policy() {
        let policy = Policy::new(Mode::Protect, Ports::parse("445,137-139").unwrap(), Ports::parse("tcp:27015").unwrap());
        let rules = nft_rules("porthole0", &policy);
        let at = |needle: &str| rules.find(needle).unwrap_or_else(|| panic!("{needle} in {rules}"));
        assert!(rules.starts_with("add table ip porthole_porthole0\ndelete table ip porthole_porthole0\ntable ip porthole_porthole0 {"));
        assert!(at("iifname != \"porthole0\" return") < at("ct state established,related accept"));
        assert!(at("tcp dport { 27015 } accept") < at("tcp dport { 137-139, 445 } drop"));
        assert!(rules.contains("udp dport { 137-139, 445 } drop") && !rules.contains("udp dport { 27015 }"));

        let strict = nft_rules("lan-1", &Policy::new(Mode::Strict, Ports::default(), Ports::parse("25565").unwrap()));
        assert!(strict.contains("table ip porthole_lan_1 {") && strict.contains("iifname != \"lan-1\" return"));
        assert!(strict.contains("ip protocol icmp accept\n\t\tdrop\n") && !strict.contains("} drop"));
        let open = nft_rules("porthole0", &Policy::new(Mode::Open, Ports::default(), Ports::default()));
        assert!(!open.contains("dport") && !open.contains("\t\tdrop"));
        assert!(open.contains("type filter hook forward") && open.contains("iifname \"porthole0\" drop\n\t\toifname \"porthole0\" drop"));
        assert_eq!(nft_apply("porthole0", &policy)[0].argv[0], "nft");
        assert_eq!(firewalld_trust("porthole0").argv.join(" "), "firewall-cmd --zone=trusted --change-interface=porthole0");
    }

    #[test]
    fn windows_strict_blocks_the_complement() {
        let policy = Policy::new(Mode::Strict, Ports::parse("445").unwrap(), Ports::parse("27015-27030").unwrap());
        let plan = windows_apply("10.99.0.0/24", &policy);
        let lines: Vec<String> = plan.iter().map(|c| c.argv.join(" ")).collect();
        assert!(lines.iter().any(|l| l.contains("action=allow") && l.contains("localport=27015-27030")));
        assert!(lines.iter().any(|l| l.contains("action=block") && l.contains("localport=1-27014,27031-65535")));
        assert!(!lines.iter().any(|l| l.contains(&format!("name={WIN_ALLOW} dir=in"))), "strict has no allow-all tail");

        let open = windows_apply("10.99.0.0/24", &Policy::new(Mode::Open, Ports::parse("445").unwrap(), Ports::default()));
        let lines: Vec<String> = open.iter().map(|c| c.argv.join(" ")).collect();
        assert!(!lines.iter().any(|l| l.contains("action=block")));
        assert!(lines.last().unwrap().contains(&format!("name={WIN_ALLOW} dir=in action=allow")));
    }

    #[test]
    fn pf_rules_read_as_expected() {
        let policy = Policy::new(Mode::Protect, Ports::parse("445,tcp:22").unwrap(), Ports::parse("udp:9987").unwrap());
        let text = pf_rules("utun3", "10.99.0.0/24", &policy);
        assert!(text.contains("pass in quick on utun3 proto udp from 10.99.0.0/24 to any port { 9987 }"));
        assert!(text.contains("block in quick on utun3 proto tcp from any to any port { 22, 445 }"));
        assert!(text.trim_end().ends_with("pass in quick on utun3 all"));
        let strict = pf_rules("utun3", "10.99.0.0/24", &Policy::new(Mode::Strict, Ports::default(), Ports::default()));
        assert!(strict.trim_end().ends_with("block in quick on utun3 all"));
    }

    #[test]
    fn pf_rules_load_where_the_stock_pf_conf_evaluates_them() {
        assert!(PF_ANCHOR.starts_with("com.apple/"));
        let load = macos_apply("/tmp/rules");
        assert!(format!("{:?}", load[0]).contains(PF_ANCHOR));
        assert!(format!("{:?}", macos_remove()[0]).contains(PF_ANCHOR));
    }
}
