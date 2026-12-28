use super::*;

/// Where each podcast stopped on this TV. The account isn't told about what plays through librespot, so the TV notes it.
#[derive(Default)]
pub(super) struct Stops {
    file: Option<PathBuf>,
    /// uri → (stopped at, in ms; what the account said when it started here; order of use)
    places: HashMap<String, (u32, u32, u64)>,
}

impl Stops {
    pub(super) fn load_from(folder: Option<&Path>) -> Self {
        let file = folder.map(|p| p.join("stops.json"));
        let read_value: Value = file.as_ref().and_then(|a| serde_json::from_slice(&std::fs::read(a).ok()?).ok()).unwrap_or_default();
        let number = |v: &Value, i: usize| v.get(i).and_then(Value::as_u64);
        let places = read_value.as_object().into_iter().flatten().filter_map(|(uri, v)| {
            Some((uri.clone(), (u32::try_from(number(v, 0)?).ok()?, u32::try_from(number(v, 1)?).ok()?, number(v, 2)?)))
        });
        Self { file, places: places.collect() }
    }

    /// The TV's value is used, unless the account moved on another device since then.
    pub(super) fn begin(&mut self, uri: &str, on_account: Option<u32>) -> u32 {
        let ours = self.places.get(uri).copied();
        let ms = match (ours, on_account) {
            (Some((ms, seen, _)), Some(account)) if seen == account => ms,
            (_, Some(account)) => account,
            (Some((ms, ..)), None) => ms,
            (None, None) => 0,
        };
        let seen = on_account.or(ours.map(|(_, seen, _)| seen)).unwrap_or(0);
        self.store_result(uri, ms, seen);
        ms
    }

    pub(super) fn note(&mut self, uri: &str, ms: u32, duration_ms: u32) {
        let ms = if ms.saturating_add(EPISODE_END_MS) >= duration_ms { 0 } else { ms };
        let seen = self.places.get(uri).map_or(0, |(_, seen, _)| *seen);
        self.store_result(uri, ms, seen);
    }

    pub(super) fn store_result(&mut self, uri: &str, ms: u32, seen: u32) {
        let order = self.places.values().map(|(.., o)| *o).max().unwrap_or(0) + 1;
        self.places.insert(uri.to_owned(), (ms, seen, order));
        while self.places.len() > SAVED_STOPS {
            let Some(old) = self.places.iter().min_by_key(|(_, (.., o))| *o).map(|(uri, _)| uri.clone()) else { break };
            self.places.remove(&old);
        }
        let Some(file) = &self.file else { return };
        let everything: serde_json::Map<String, Value> = self.places.iter().map(|(uri, (ms, seen, o))| (uri.clone(), json!([ms, seen, o]))).collect();
        if let Err(e) = write_file(file, Value::Object(everything).to_string().as_bytes()) {
            log::warn!("podcast position not saved: {e}");
        }
    }
}
