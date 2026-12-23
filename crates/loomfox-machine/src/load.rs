//! CPU and memory in use on the Cloud computer, for the heartbeat.
//!
//! Only the agent, the session host and the bots' programs run in the computer's image, so the
//! container's own cgroup is the room the bots run in: its limits are the computer's size, not
//! the host's. Read in order: cgroup v2 (`cpu.stat`, `cpu.max`, `memory.current`, `memory.max`,
//! `memory.stat`), then cgroup v1, then `/proc/stat` and `/proc/meminfo` (a whole VM).
//!
//! Every parser takes the files' text, so all of it is tested on any system; only reading the
//! files is Linux's.

use std::time::Instant;

/// One look at the counters: CPU time used so far, how many CPUs' worth the computer may use,
/// and memory in use with its limit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Counters {
    /// CPU time used since some fixed point, in microseconds.
    pub cpu_usec: Option<u64>,
    /// How many CPUs' worth of time the computer may use each second.
    pub cpus: f64,
    /// Memory in use and the limit, in bytes.
    pub memory: Option<(u64, u64)>,
}

/// What a heartbeat carries.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Load {
    /// Share of the computer's CPU in use since the last look, 0 to 100. None on the first look.
    pub cpu_percent: Option<f64>,
    /// Memory in use and the limit, in MB.
    pub memory_mb: Option<(u64, u64)>,
}

/// Turns looks at the counters into CPU shares between them. Looked at on every tick, working
/// or not, so the first beat after a quiet stretch measures only the last tick.
#[derive(Debug, Default)]
pub struct Meter {
    last: Option<(u64, Instant)>,
}

impl Meter {
    pub fn load(&mut self, counters: Counters, now: Instant) -> Load {
        let cpu_percent = counters.cpu_usec.and_then(|usec| {
            let last = self.last.replace((usec, now));
            let (before, then) = last?;
            cpu_share(before, usec, now.saturating_duration_since(then).as_micros() as f64, counters.cpus)
        });
        if counters.cpu_usec.is_none() {
            self.last = None;
        }
        let memory_mb = counters.memory.map(|(used, total)| (used / 1_048_576, total / 1_048_576));
        Load { cpu_percent, memory_mb }
    }
}

/// CPU time used between two looks as a share of what `cpus` CPUs could do in `elapsed_usec`.
/// None when no time passed or the counter went back (it was reset).
pub fn cpu_share(before: u64, after: u64, elapsed_usec: f64, cpus: f64) -> Option<f64> {
    if after < before || elapsed_usec <= 0.0 || cpus <= 0.0 {
        return None;
    }
    Some(((after - before) as f64 / (elapsed_usec * cpus) * 100.0).clamp(0.0, 100.0))
}

/// How many CPUs' worth the computer may use: cgroup v2's `cpu.max` (`quota period`, or `max`),
/// else v1's quota and period, else the CPUs online. Never more than the CPUs online.
pub fn cpu_capacity(cpu_max: Option<&str>, cfs_quota: Option<&str>, cfs_period: Option<&str>, online: usize) -> f64 {
    let online = online.max(1) as f64;
    let quota = match cpu_max.map(str::split_whitespace) {
        Some(mut fields) => match (fields.next(), fields.next()) {
            (Some(quota), Some(period)) => ratio(quota, period),
            _ => None,
        },
        None => cfs_quota.zip(cfs_period).and_then(|(quota, period)| ratio(quota, period)),
    };
    quota.map_or(online, |q| q.min(online))
}

/// `quota / period` for a positive quota; "max" or -1 mean no quota.
fn ratio(quota: &str, period: &str) -> Option<f64> {
    let quota: f64 = quota.trim().parse().ok()?;
    let period: f64 = period.trim().parse().ok()?;
    (quota > 0.0 && period > 0.0).then(|| quota / period)
}

/// A `key value` line's value in a stat file (`cpu.stat`, `memory.stat`, `/proc/meminfo`).
fn field(text: &str, key: &str) -> Option<u64> {
    text.lines().find_map(|line| {
        let mut parts = line.split_whitespace();
        let name = parts.next()?.trim_end_matches(':');
        (name == key).then(|| parts.next()?.parse().ok()).flatten()
    })
}

/// CPU time used, in microseconds: v2's `usage_usec`, else v1's `cpuacct.usage` (nanoseconds),
/// else `/proc/stat`'s busy time on all CPUs, counted in `ticks_per_sec`.
pub fn cpu_usec(cpu_stat: Option<&str>, cpuacct_usage: Option<&str>, proc_stat: Option<&str>, ticks_per_sec: u64) -> Option<u64> {
    if let Some(usec) = cpu_stat.and_then(|text| field(text, "usage_usec")) {
        return Some(usec);
    }
    if let Some(ns) = cpuacct_usage.and_then(|text| text.trim().parse::<u64>().ok()) {
        return Some(ns / 1_000);
    }
    let line = proc_stat?.lines().find(|line| line.split_whitespace().next() == Some("cpu"))?;
    let ticks: Vec<u64> = line.split_whitespace().skip(1).filter_map(|n| n.parse().ok()).collect();
    // user nice system idle iowait irq softirq steal: everything but idle and iowait is busy.
    let busy: u64 = ticks.iter().enumerate().filter(|(ix, _)| !matches!(ix, 3 | 4)).take(6).map(|(_, n)| n).sum();
    (ticks.len() >= 4 && ticks_per_sec > 0).then(|| busy.saturating_mul(1_000_000) / ticks_per_sec)
}

/// Memory in use and the limit, in bytes. In use leaves out file cache the kernel can drop at
/// once (`inactive_file`), so a big checkout read once doesn't look like memory running out.
/// The limit is the cgroup's, but never more than the machine has (`MemTotal`): an unlimited
/// cgroup says "max" (v2) or a huge number (v1).
pub fn memory(current: Option<&str>, max: Option<&str>, stat: Option<&str>, meminfo: Option<&str>) -> Option<(u64, u64)> {
    let mem_total = meminfo.and_then(|text| field(text, "MemTotal")).map(|kb| kb * 1024);
    let limit = max.and_then(|text| text.trim().parse::<u64>().ok());
    let total = match (limit, mem_total) {
        (Some(limit), Some(machine)) => limit.min(machine),
        (Some(limit), None) => limit,
        (None, machine) => machine?,
    };
    let used = match current.and_then(|text| text.trim().parse::<u64>().ok()) {
        Some(current) => {
            let inactive = stat.and_then(|text| field(text, "inactive_file").or_else(|| field(text, "total_inactive_file"))).unwrap_or(0);
            current.saturating_sub(inactive)
        },
        None => {
            let available = meminfo.and_then(|text| field(text, "MemAvailable"))? * 1024;
            mem_total?.saturating_sub(available)
        },
    };
    (total > 0).then_some((used.min(total), total))
}

/// The process's own cgroup v2 folder from `/proc/self/cgroup` (`0::/path`), else the root.
pub fn cgroup_v2_dir(self_cgroup: Option<&str>) -> String {
    let path = self_cgroup.and_then(|text| text.lines().find_map(|line| line.strip_prefix("0::"))).map(str::trim).unwrap_or("/");
    format!("/sys/fs/cgroup{}", if path == "/" { "" } else { path })
}

/// Reads the counters through `read` (a file's text by path), as on a Linux machine.
pub fn counters(read: impl Fn(&str) -> Option<String>, online: usize, ticks_per_sec: u64) -> Counters {
    let v2 = read("/sys/fs/cgroup/cgroup.controllers").is_some();
    let (cpu_stat, cpu_max, current, max, stat) = if v2 {
        // In a cgroup namespace the process's folder is the root; outside one, it is named.
        let named = cgroup_v2_dir(read("/proc/self/cgroup").as_deref());
        let dir = if read(&format!("{named}/cpu.stat")).is_some() { named } else { "/sys/fs/cgroup".into() };
        let file = |name: &str| read(&format!("{dir}/{name}"));
        (file("cpu.stat"), file("cpu.max"), file("memory.current"), file("memory.max"), file("memory.stat"))
    } else {
        (None, None, read("/sys/fs/cgroup/memory/memory.usage_in_bytes"), read("/sys/fs/cgroup/memory/memory.limit_in_bytes"), read("/sys/fs/cgroup/memory/memory.stat"))
    };
    let v1 = |name: &str| if v2 { None } else { read(&format!("/sys/fs/cgroup/cpu,cpuacct/{name}")) };
    Counters {
        cpu_usec: cpu_usec(cpu_stat.as_deref(), v1("cpuacct.usage").as_deref(), read("/proc/stat").as_deref(), ticks_per_sec),
        cpus: cpu_capacity(cpu_max.as_deref(), v1("cpu.cfs_quota_us").as_deref(), v1("cpu.cfs_period_us").as_deref(), online),
        memory: memory(current.as_deref(), max.as_deref(), stat.as_deref(), read("/proc/meminfo").as_deref()),
    }
}

/// The counters on this machine. Off Linux there are none, and nothing is sent.
pub fn look() -> Counters {
    #[cfg(target_os = "linux")]
    {
        let online = std::thread::available_parallelism().map_or(1, usize::from);
        // SAFETY: sysconf has no preconditions.
        let ticks = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
        counters(|path| std::fs::read_to_string(path).ok(), online, u64::try_from(ticks).unwrap_or(100))
    }
    #[cfg(not(target_os = "linux"))]
    {
        Counters { cpu_usec: None, cpus: 1.0, memory: None }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::time::Duration;

    use super::*;

    const MEMINFO: &str = "MemTotal:       16384000 kB\nMemFree:         1000000 kB\nMemAvailable:   12288000 kB\n";

    fn files(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        move |path| map.get(path).cloned()
    }

    #[test]
    fn capacity_is_the_cgroup_quota_not_the_hosts_cores() {
        assert_eq!(cpu_capacity(Some("400000 100000\n"), None, None, 64), 4.0);
        assert_eq!(cpu_capacity(Some("max 100000\n"), None, None, 8), 8.0);
        assert_eq!(cpu_capacity(None, Some("200000\n"), Some("100000\n"), 64), 2.0);
        assert_eq!(cpu_capacity(None, Some("-1\n"), Some("100000\n"), 4), 4.0);
        // A quota above the CPUs online can't be used.
        assert_eq!(cpu_capacity(Some("800000 100000"), None, None, 4), 4.0);
        assert_eq!(cpu_capacity(Some("garbage"), None, None, 0), 1.0);
    }

    #[test]
    fn cpu_time_comes_from_v2_then_v1_then_proc_stat() {
        let stat = "usage_usec 123456789\nuser_usec 100000000\nsystem_usec 23456789\n";
        assert_eq!(cpu_usec(Some(stat), Some("5000"), None, 100), Some(123_456_789));
        assert_eq!(cpu_usec(None, Some("7000000000\n"), None, 100), Some(7_000_000));
        // user nice system idle iowait irq softirq steal guest guest_nice
        let proc_stat = "cpu  100 5 50 9000 40 3 2 0 0 0\ncpu0 50 2 25 4500 20 1 1 0 0 0\n";
        assert_eq!(cpu_usec(None, None, Some(proc_stat), 100), Some(160 * 10_000));
        assert_eq!(cpu_usec(None, None, Some("intr 1 2 3\n"), 100), None);
    }

    #[test]
    fn a_share_is_measured_between_two_looks_and_never_on_the_first() {
        let mut meter = Meter::default();
        let t0 = Instant::now();
        let look = |usec| Counters { cpu_usec: Some(usec), cpus: 4.0, memory: Some((3_523_215_360, 8_589_934_592)) };
        let first = meter.load(look(1_000_000), t0);
        assert_eq!(first, Load { cpu_percent: None, memory_mb: Some((3360, 8192)) }, "no share without an earlier look");
        // 40.8 CPU-seconds in 30 seconds on 4 CPUs is 34%.
        let second = meter.load(look(41_800_000), t0 + Duration::from_secs(30));
        assert!((second.cpu_percent.unwrap() - 34.0).abs() < 1e-9);
        // A counter that went back (reset) gives no share, then measures from there.
        assert_eq!(meter.load(look(10), t0 + Duration::from_secs(60)).cpu_percent, None);
        assert_eq!(meter.load(look(10), t0 + Duration::from_secs(90)).cpu_percent, Some(0.0));
        // More than the quota (a burst counted late) is shown as full, never past it.
        assert_eq!(meter.load(look(1_000_000_000), t0 + Duration::from_secs(91)).cpu_percent, Some(100.0));
    }

    #[test]
    fn memory_leaves_out_dropable_cache_and_uses_the_cgroup_limit() {
        let stat = "anon 2147483648\nfile 1073741824\ninactive_file 536870912\nactive_file 536870912\n";
        assert_eq!(memory(Some("3221225472\n"), Some("8589934592\n"), Some(stat), Some(MEMINFO)), Some((2_684_354_560, 8_589_934_592)));
        // Unlimited: the machine's own memory.
        assert_eq!(memory(Some("1073741824"), Some("max\n"), None, Some(MEMINFO)), Some((1_073_741_824, 16_384_000 * 1024)));
        // v1's "unlimited" is a huge number.
        let v1_stat = "cache 100\ntotal_inactive_file 73741824\n";
        assert_eq!(memory(Some("1073741824"), Some("9223372036854771712"), Some(v1_stat), Some(MEMINFO)), Some((1_000_000_000, 16_384_000 * 1024)));
        // No cgroup: MemTotal less MemAvailable.
        assert_eq!(memory(None, None, None, Some(MEMINFO)), Some((4_096_000 * 1024, 16_384_000 * 1024)));
        assert_eq!(memory(None, None, None, None), None);
    }

    #[test]
    fn the_cgroup_folder_is_the_processs_own() {
        assert_eq!(cgroup_v2_dir(Some("0::/\n")), "/sys/fs/cgroup");
        assert_eq!(cgroup_v2_dir(Some("0::/system.slice/machine.service\n")), "/sys/fs/cgroup/system.slice/machine.service");
        assert_eq!(cgroup_v2_dir(None), "/sys/fs/cgroup");
    }

    #[test]
    fn reads_a_v2_container() {
        let read = files(&[
            ("/sys/fs/cgroup/cgroup.controllers", "cpuset cpu io memory pids\n"),
            ("/proc/self/cgroup", "0::/\n"),
            ("/sys/fs/cgroup/cpu.stat", "usage_usec 5000000\n"),
            ("/sys/fs/cgroup/cpu.max", "400000 100000\n"),
            ("/sys/fs/cgroup/memory.current", "4294967296\n"),
            ("/sys/fs/cgroup/memory.max", "8589934592\n"),
            ("/sys/fs/cgroup/memory.stat", "inactive_file 1073741824\n"),
            ("/proc/meminfo", MEMINFO),
            ("/proc/stat", "cpu  1 1 1 1 1 1 1 1\n"),
        ]);
        assert_eq!(counters(read, 32, 100), Counters { cpu_usec: Some(5_000_000), cpus: 4.0, memory: Some((3_221_225_472, 8_589_934_592)) });
    }

    #[test]
    fn reads_a_v1_container_and_a_plain_vm() {
        let v1 = files(&[
            ("/sys/fs/cgroup/cpu,cpuacct/cpuacct.usage", "9000000000\n"),
            ("/sys/fs/cgroup/cpu,cpuacct/cpu.cfs_quota_us", "200000\n"),
            ("/sys/fs/cgroup/cpu,cpuacct/cpu.cfs_period_us", "100000\n"),
            ("/sys/fs/cgroup/memory/memory.usage_in_bytes", "2147483648\n"),
            ("/sys/fs/cgroup/memory/memory.limit_in_bytes", "4294967296\n"),
            ("/sys/fs/cgroup/memory/memory.stat", "total_inactive_file 0\n"),
            ("/proc/meminfo", MEMINFO),
        ]);
        assert_eq!(counters(v1, 16, 100), Counters { cpu_usec: Some(9_000_000), cpus: 2.0, memory: Some((2_147_483_648, 4_294_967_296)) });
        let vm = files(&[("/proc/meminfo", MEMINFO), ("/proc/stat", "cpu  100 0 100 800 0 0 0 0\n")]);
        assert_eq!(counters(vm, 4, 100), Counters { cpu_usec: Some(2_000_000), cpus: 4.0, memory: Some((4_096_000 * 1024, 16_384_000 * 1024)) });
    }
}
