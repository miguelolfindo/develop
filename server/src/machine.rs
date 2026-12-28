//! What the server asks of the machine it runs on: free memory, how busy the processor is, and
//! free disk space. Each system has its own way to tell; nothing about the machine is assumed,
//! and what can't be told is left out.

use std::path::Path;
use std::time::Duration;

/// Memory this server may use, in bytes: what's free, or a container's limit if lower.
#[cfg(target_os = "linux")]
pub fn free_memory() -> Option<u64> {
    let free = std::fs::read_to_string("/proc/meminfo").ok()?.lines().find(|l| l.starts_with("MemAvailable:"))?.split_whitespace().nth(1)?.parse::<u64>().ok()? * 1024;
    let limit = ["/sys/fs/cgroup/memory.max", "/sys/fs/cgroup/memory/memory.limit_in_bytes"].iter().filter_map(|f| std::fs::read_to_string(f).ok()?.trim().parse::<u64>().ok()).next();
    Some(limit.map_or(free, |l| l.min(free)))
}

#[cfg(windows)]
pub fn free_memory() -> Option<u64> {
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut m = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    // SAFETY: a plain query into a struct of the documented size.
    unsafe { GlobalMemoryStatusEx(&mut m) }.ok()?;
    Some(m.ullAvailPhys)
}

#[cfg(target_os = "macos")]
pub fn free_memory() -> Option<u64> {
    // Pages nothing uses, and those kept only in case they are wanted again.
    let out = std::process::Command::new("/usr/bin/vm_stat").output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    vm_stat_free(&text)
}

#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
pub fn free_memory() -> Option<u64> {
    None
}

/// Free memory from macOS's `vm_stat`: free, inactive and speculative pages.
#[cfg(any(target_os = "macos", test))]
fn vm_stat_free(text: &str) -> Option<u64> {
    let page: u64 = text.lines().next()?.split("page size of ").nth(1)?.split_whitespace().next()?.parse().ok()?;
    let pages = |name: &str| text.lines().find_map(|l| l.strip_prefix(name)?.trim().trim_end_matches('.').parse::<u64>().ok()).unwrap_or(0);
    Some((pages("Pages free:") + pages("Pages inactive:") + pages("Pages speculative:")) * page)
}

/// How busy the processor is with other programs' work, in percent over the last second: the
/// server's own work doesn't count. None where this can't be told (the server then always helps).
pub fn busy() -> Option<f32> {
    let ((t0, i0), o0) = (ticks()?, own_ticks().unwrap_or(0));
    std::thread::sleep(Duration::from_secs(1));
    let ((t1, i1), o1) = (ticks()?, own_ticks().unwrap_or(0));
    // (Wrapping: macOS counts in 32 bits.)
    let total = t1.wrapping_sub(t0).max(1) as f32;
    let quiet = i1.wrapping_sub(i0).saturating_add(o1.saturating_sub(o0));
    Some((100.0 * (1.0 - quiet as f32 / total)).clamp(0.0, 100.0))
}

/// Processor time this program has used, counted as `ticks` counts.
#[cfg(target_os = "linux")]
fn own_ticks() -> Option<u64> {
    let text = std::fs::read_to_string("/proc/self/stat").ok()?;
    // (After the name, which is in brackets and may hold spaces: user time and system time.)
    let mut after = text.rsplit_once(')')?.1.split_whitespace().skip(11);
    Some(after.next()?.parse::<u64>().ok()? + after.next()?.parse::<u64>().ok()?)
}

#[cfg(windows)]
fn own_ticks() -> Option<u64> {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    let (mut start, mut end, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
    // SAFETY: a plain query into four times, about this process.
    unsafe { GetProcessTimes(GetCurrentProcess(), &mut start, &mut end, &mut kernel, &mut user) }.ok()?;
    let n = |f: FILETIME| (f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64;
    Some(n(kernel) + n(user))
}

#[cfg(target_os = "macos")]
fn own_ticks() -> Option<u64> {
    // SAFETY: a plain query into a struct of the documented size, all zeros being a valid one.
    let used = unsafe {
        let mut u: libc::rusage = std::mem::zeroed();
        (libc::getrusage(libc::RUSAGE_SELF, &mut u) == 0).then_some(u)
    }?;
    // (The machine's time is counted in hundredths of a second.)
    let n = |t: libc::timeval| t.tv_sec as u64 * 100 + t.tv_usec as u64 / 10_000;
    Some(n(used.ru_utime) + n(used.ru_stime))
}

#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
fn own_ticks() -> Option<u64> {
    None
}

/// Processor time so far: in all, and idle.
#[cfg(target_os = "linux")]
fn ticks() -> Option<(u64, u64)> {
    let text = std::fs::read_to_string("/proc/stat").ok()?;
    let line = text.lines().next()?;
    let v: Vec<u64> = line.split_whitespace().skip(1).filter_map(|x| x.parse().ok()).collect();
    let idle = v.get(3)? + v.get(4).unwrap_or(&0);
    Some((v.iter().sum(), idle))
}

#[cfg(windows)]
fn ticks() -> Option<(u64, u64)> {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Threading::GetSystemTimes;
    let (mut idle, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
    // SAFETY: a plain query into three times.
    unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }.ok()?;
    let n = |f: FILETIME| (f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64;
    // (The kernel's time includes the idle time.)
    Some((n(kernel) + n(user), n(idle)))
}

#[cfg(target_os = "macos")]
fn ticks() -> Option<(u64, u64)> {
    let mut info = [0u32; 4];
    let mut count = info.len() as u32;
    // SAFETY: HOST_CPU_LOAD_INFO (3) fills four 32-bit counts: user, system, idle, nice.
    let ok = unsafe { host_statistics(mach_host_self(), 3, info.as_mut_ptr(), &mut count) } == 0;
    ok.then(|| (info.iter().map(|&n| n as u64).sum(), info[2] as u64))
}

#[cfg(target_os = "macos")]
extern "C" {
    fn mach_host_self() -> u32;
    fn host_statistics(host: u32, flavor: i32, info: *mut u32, count: *mut u32) -> i32;
}

#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
fn ticks() -> Option<(u64, u64)> {
    None
}

/// Free space, in bytes, on the disk `dir` is on.
#[cfg(not(windows))]
pub fn free_space(dir: &Path) -> Option<u64> {
    let out = std::process::Command::new("df").args(["-Pk"]).arg(dir).output().ok()?;
    Some(String::from_utf8_lossy(&out.stdout).lines().nth(1)?.split_whitespace().nth(3)?.parse::<u64>().ok()? * 1024)
}

#[cfg(windows)]
pub fn free_space(dir: &Path) -> Option<u64> {
    use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let mut free = 0u64;
    // SAFETY: the path is a null-terminated string that outlives the call.
    unsafe { GetDiskFreeSpaceExW(&windows::core::HSTRING::from(dir.as_os_str()), Some(&mut free), None, None) }.ok()?;
    Some(free)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_machine_answers() {
        assert!(free_memory().is_some_and(|m| m > 1 << 20));
        assert!(free_space(&std::env::temp_dir()).is_some_and(|b| b > 0));
        assert!(busy().is_some_and(|b| (0.0..=100.0).contains(&b)));
    }

    #[test]
    fn its_own_work_is_told_apart() {
        let work = |time: Duration| {
            let end = std::time::Instant::now() + time;
            while std::time::Instant::now() < end {
                std::hint::black_box(0);
            }
        };
        let ((t0, i0), o0) = (ticks().unwrap(), own_ticks().unwrap());
        work(Duration::from_millis(1000));
        let ((t1, i1), o1) = (ticks().unwrap(), own_ticks().unwrap());
        // In the same units as the whole machine's: a second of one processor, at least half of
        // which it got, and never more than was used in all.
        let second = (t1 - t0) as f32 / std::thread::available_parallelism().unwrap().get() as f32;
        let own = (o1 - o0) as f32;
        assert!(own > second * 0.4, "{own} of {second}");
        assert!(own <= (t1 - t0).saturating_sub(i1 - i0) as f32 + second * 0.2, "{own}");
    }

    #[test]
    fn a_macs_free_memory() {
        let text = "Mach Virtual Memory Statistics: (page size of 16384 bytes)\nPages free:                               10.\nPages active:                            500.\nPages inactive:                           20.\nPages speculative:                         5.\n";
        assert_eq!(vm_stat_free(text), Some(35 * 16384));
    }
}
