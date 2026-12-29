//! A TV short on memory closes the app mid-song. Here it uses less and drops what can be rebuilt before that happens.
use std::time::{Duration, Instant};

const CHECK_EVERY: Duration = Duration::from_secs(5);
/// With everything open the 2018 LG has about 110 MB left; below this it starts closing apps.
const LOW_KB: u64 = 80 << 10;

#[cfg(target_env = "gnu")]
unsafe extern "C" {
    fn mallopt(option: std::ffi::c_int, value: std::ffi::c_int) -> std::ffi::c_int;
    fn malloc_trim(slack: usize) -> std::ffi::c_int;
}

/// Before creating any thread. Without this glibc keeps what the Canvas and the covers have already given back.
pub fn prepare() {
    #[cfg(target_env = "gnu")]
    {
        const M_MMAP_THRESHOLD: std::ffi::c_int = -3;
        const M_ARENA_MAX: std::ffi::c_int = -8;
        // SAFETY: only changes allocator parameters
        unsafe {
            mallopt(M_MMAP_THRESHOLD, 128 << 10);
            mallopt(M_ARENA_MAX, 2);
        }
    }
    if cfg!(webos) {
        clean_orphans(&std::env::temp_dir());
    }
}

/// librespot downloads the song to a temporary file and, if the TV kills the app, it stays. On LG /tmp is memory.
fn clean_orphans(folder: &std::path::Path) {
    for file in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = file.file_name();
        let from_librespot = name.to_str().and_then(|n| n.strip_prefix(".tmp")).is_some_and(|tail| tail.len() == 6 && tail.bytes().all(|b| b.is_ascii_alphanumeric()));
        // another owner's can't be deleted: /tmp has the sticky bit
        if from_librespot && file.file_type().is_ok_and(|t| t.is_file()) {
            let _ = std::fs::remove_file(file.path());
        }
    }
}

fn value_kb(text: &str, field: &str) -> Option<u64> {
    text.lines().find_map(|line| line.strip_prefix(field)?.trim_start_matches(':').split_whitespace().next()?.parse().ok())
}

fn free_kb() -> Option<u64> {
    value_kb(&std::fs::read_to_string("/proc/meminfo").ok()?, "MemAvailable")
}

/// For the log: how much the app uses and how much the TV has left.
pub fn summary() -> String {
    let used_one = std::fs::read_to_string("/proc/self/status").ok().and_then(|s| value_kb(&s, "VmRSS")).unwrap_or(0);
    format!("app {} MB, free {} MB", used_one >> 10, free_kb().unwrap_or(0) >> 10)
}

pub struct Watcher(Instant);

impl Watcher {
    pub fn new_value() -> Self {
        Self(Instant::now())
    }

    pub fn was_pressed(&mut self) -> bool {
        if self.0.elapsed() < CHECK_EVERY {
            return false;
        }
        self.0 = Instant::now();
        free_kb().is_some_and(|kb| kb < LOW_KB)
    }
}

/// After dropping covers and video: gives it back to the TV right away.
pub fn give_back() {
    #[cfg(target_env = "gnu")]
    // SAFETY: doesn't touch memory in use
    unsafe {
        malloc_trim(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_meminfo_and_only_deletes_librespot_files() {
        assert_eq!(value_kb("MemTotal:  656656 kB\nMemAvailable:   290728 kB\n", "MemAvailable"), Some(290_728));
        let folder = std::env::temp_dir().join(format!("mftv-orphans-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        for name in [".tmpK80RSt", ".tmpfs-x", "materialfy-tv.log"] {
            std::fs::write(folder.join(name), "x").unwrap();
        }
        clean_orphans(&folder);
        let mut stayed: Vec<_> = std::fs::read_dir(&folder).unwrap().flatten().map(|a| a.file_name().into_string().unwrap()).collect();
        stayed.sort();
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(stayed, [".tmpfs-x", "materialfy-tv.log"]);
    }
}
