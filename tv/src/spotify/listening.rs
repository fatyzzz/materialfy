//! How much was heard on this TV. Spotify only gives the whole account's time to the phone app, so the TV keeps its own per day.
use super::*;

/// Window of the chart; the file keeps everything, for the total.
const DAYS: i64 = 30;

#[derive(Default)]
pub(super) struct Listening {
    file: Option<PathBuf>,
    user: String,
    /// day (since 1970, in the TV's time zone) → seconds
    days: HashMap<i64, u32>,
    /// the other accounts that played here, just as they are in the file
    others: serde_json::Map<String, Value>,
}

impl Listening {
    pub(super) fn load_from(folder: Option<&Path>, user: &str) -> Self {
        let file = folder.map(|p| p.join("listening.json"));
        let read_value: Value = file.as_ref().and_then(|a| serde_json::from_slice(&std::fs::read(a).ok()?).ok()).unwrap_or_default();
        let mut others = read_value.as_object().cloned().unwrap_or_default();
        let mine = others.remove(user).unwrap_or_default();
        let days = mine.as_object().into_iter().flatten().filter_map(|(day, s)| Some((day.parse().ok()?, u32::try_from(s.as_u64()?).ok()?))).collect();
        Self { file, user: user.into(), days, others }
    }

    pub(super) fn listened(&mut self, amount: Duration) {
        self.add_seconds(today(), amount.as_secs() as u32);
    }

    fn add_seconds(&mut self, day: i64, seconds: u32) {
        let total = self.days.entry(day).or_default();
        let minute = *total / 60;
        *total = (*total + seconds).min(86_400);
        // one write per minute: the TV's storage wears out
        if *total / 60 == minute {
            return;
        }
        let Some(file) = &self.file else { return };
        let days: serde_json::Map<String, Value> = self.days.iter().map(|(d, s)| (d.to_string(), json!(s))).collect();
        let mut everything = self.others.clone();
        everything.insert(self.user.clone(), Value::Object(days));
        if let Err(e) = write_file(file, Value::Object(everything).to_string().as_bytes()) {
            log::warn!("listening time not saved: {e}");
        }
    }

    /// Everything that ever played here, and since which day.
    fn total(&self) -> (u32, i64) {
        (self.days.values().sum(), self.days.keys().min().copied().unwrap_or_default())
    }

    pub(super) fn show_in(&self, state: &mut State) {
        (state.listening, state.listening_total) = (self.until(today()), self.total());
    }

    /// From the oldest to the given day.
    fn until(&self, day: i64) -> Vec<u32> {
        (day - DAYS + 1..=day).map(|d| self.days.get(&d).copied().unwrap_or(0)).collect()
    }
}

/// Day number in the TV's time zone: in UTC, in Brazil, the day would change at nine in the evening.
fn today() -> i64 {
    use std::ffi::{c_char, c_int, c_long};
    #[repr(C)]
    struct Tm {
        fields: [c_int; 9],
        zone_offset: c_long,
        name: *const c_char,
    }
    unsafe extern "C" {
        fn localtime_r(at: *const c_long, output: *mut Tm) -> *mut Tm;
    }
    let now = std::time::UNIX_EPOCH.elapsed().unwrap_or_default().as_secs();
    let mut tm = Tm { fields: [0; 9], zone_offset: 0, name: std::ptr::null() };
    // SAFETY: both pointers are local, and glibc and bionic have this same struct tm
    unsafe { localtime_r(&(now as c_long), &mut tm) };
    (now as i64 + tm.zone_offset as i64).div_euclid(86_400)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sums_per_day_and_keeps_accounts_apart() {
        let folder = std::env::temp_dir().join(format!("mftv-listening-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let mut listening = Listening::load_from(Some(&folder), "me");
        listening.add_seconds(100, 60);
        listening.add_seconds(129, 90);
        listening.add_seconds(129, 30);
        assert_eq!((listening.until(129)[0], listening.until(129)[29]), (60, 120));
        listening.add_seconds(130, 60);
        let again = Listening::load_from(Some(&folder), "me").until(130);
        assert_eq!((again[28], again[29], again.iter().sum::<u32>()), (120, 60, 180), "day 100 left the window");
        assert_eq!(Listening::load_from(Some(&folder), "me").total(), (240, 100), "but counts in the total");
        let mut other_one = Listening::load_from(Some(&folder), "other");
        assert_eq!(other_one.until(130).iter().sum::<u32>(), 0);
        other_one.add_seconds(130, 60);
        assert_eq!(Listening::load_from(Some(&folder), "me").until(130).iter().sum::<u32>(), 180, "the other account doesn't erase the first");
        std::fs::remove_dir_all(folder).unwrap();
    }
}
