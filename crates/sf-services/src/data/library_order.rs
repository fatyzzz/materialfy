//! Порядок «Недавние» библиотеки, как его показывают клиенты Spotify: операция pathfinder `libraryV3`
//! с order = "Recents". В нём учтено прослушанное на всех устройствах, и считает его сам Spotify.
use std::collections::HashMap;

use anyhow::anyhow;
use serde_json::{Value, json};
use sf_api::Http;

use super::persisted;

const HASHES: [&str; 1] = ["83c39c86ce0bd2f045ba068154ef1bf7a75483951fa1c7f1bf28a77b9540f38c"];
/// Столько же строк за запрос берёт веб-плеер.
const PAGE: usize = 50;
/// Дальше порядок недавнего уже не важен.
const MAX_ROWS: usize = 1000;

#[derive(Clone, Debug, Default)]
pub struct LibraryOrder {
    /// ключ строки → место в списке Spotify
    ranks: HashMap<String, usize>,
    /// когда прочитан: сыгранное здесь позже этого — новее ответа Spotify
    pub read_at: String,
}

/// Папка в ответе — `spotify:user:<имя>:folder:<id>`, у нас — `spotify:folder:<id>`.
fn key(uri: &str) -> String {
    match uri.rsplit_once(":folder:") {
        Some((_, id)) => format!("spotify:folder:{id}"),
        None => sf_api::link::canonical_context_uri(uri),
    }
}

impl LibraryOrder {
    pub fn new(uris: impl IntoIterator<Item = String>, read_at: String) -> Self {
        let mut ranks = HashMap::new();
        for (rank, uri) in uris.into_iter().enumerate() {
            ranks.entry(key(&uri)).or_insert(rank);
        }
        Self { ranks, read_at }
    }

    pub fn rank(&self, uri: &str) -> Option<usize> {
        self.ranks.get(&key(uri)).copied()
    }
}

/// Страница ответа: URI строк и сколько их всего.
fn parse(body: &Value) -> anyhow::Result<(Vec<String>, usize)> {
    let page = body.pointer("/data/me/libraryV3").filter(|page| page["items"].is_array());
    let page = page.ok_or_else(|| anyhow!("libraryV3: unexpected answer"))?;
    let uris = page["items"].as_array().into_iter().flatten();
    let uris = uris.map(|row| row.pointer("/item/_uri").and_then(Value::as_str).unwrap_or_default().to_owned()).collect();
    Ok((uris, page["totalCount"].as_u64().unwrap_or(0) as usize))
}

pub async fn recents(http: &Http, session: &sf_player::Session) -> anyhow::Result<LibraryOrder> {
    let read_at = jiff::Timestamp::now().to_string();
    let mut uris = Vec::new();
    while uris.len() < MAX_ROWS {
        let variables = json!({
            "filters": [], "order": "Recents", "textFilter": null,
            "features": ["LIKED_SONGS", "YOUR_EPISODES_V2", "PRERELEASES", "PRERELEASES_V2", "EVENTS"],
            "limit": PAGE, "offset": uris.len(), "flatten": false, "expandedFolders": [], "folderUri": null,
            "includeFoldersWhenFlattening": true,
        });
        let (page, total) = parse(&persisted::query(http, session, "libraryV3", &HASHES, &variables).await?)?;
        let empty = page.is_empty();
        uris.extend(page);
        if empty || uris.len() >= total {
            break;
        }
    }
    Ok(LibraryOrder::new(uris, read_at))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_keep_spotifys_places() {
        let body = json!({ "data": { "me": { "libraryV3": { "__typename": "LibraryPage", "totalCount": 3, "items": [
            { "item": { "_uri": "spotify:user:me:folder:f1" } },
            { "item": { "_uri": "spotify:user:me:playlist:p" } },
            { "item": { "_uri": "spotify:album:a" } },
        ] } } } });
        let (uris, total) = parse(&body).unwrap();
        assert_eq!(total, 3);
        let order = LibraryOrder::new(uris, String::new());
        assert_eq!(order.rank("spotify:folder:f1"), Some(0));
        assert_eq!(order.rank("spotify:playlist:p"), Some(1));
        assert_eq!(order.rank("spotify:album:a"), Some(2));
        assert_eq!(order.rank("spotify:album:other"), None);
    }

    #[test]
    fn an_error_answer_is_not_an_empty_library() {
        assert!(parse(&json!({ "data": { "me": { "libraryV3": { "__typename": "LibraryInvalidSortOrderIdError" } } } })).is_err());
        assert!(parse(&json!({ "errors": [] })).is_err());
    }
}
