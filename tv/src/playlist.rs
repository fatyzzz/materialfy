//! Adding and removing songs from the account's playlists.
use anyhow::{Result, ensure};
use http::{HeaderMap, HeaderValue, Method, header};
use librespot_core::Session;
use librespot_protocol::playlist4_external::{CreateListReply, ListAttributes, ListAttributesPartialState, Op, OpList, UpdateListAttributes, op};
use protobuf::{Message, MessageField};
use serde_json::{Value, json};

use crate::app_data::Card;
use crate::graphql::graphql;

const HASH: &str = "b907ad6b088d5bf7680fa81198996d58398c2d55dfcdf59fcc959e0be98a418a";

pub async fn add(http: &reqwest::Client, session: &Session, list: &str, song: &str) -> Result<()> {
    let variables = json!({
        "playlistUri": list, "playlistItemUris": [song],
        "newPosition": { "moveType": "BOTTOM_OF_PLAYLIST", "fromUid": null },
    });
    graphql(http, session, "addToPlaylist", HASH, variables).await.map(drop)
}

/// Creates it empty and returns the uri. It isn't in the library yet: the caller adds it.
pub async fn create(session: &Session, name: &str) -> Result<String> {
    let values = ListAttributes { name: Some(name.into()), ..Default::default() };
    let new_ones = ListAttributesPartialState { values: MessageField::some(values), ..Default::default() };
    let change = UpdateListAttributes { new_attributes: MessageField::some(new_ones), ..Default::default() };
    let step = Op { kind: Some(op::Kind::UPDATE_LIST_ATTRIBUTES.into()), update_list_attributes: MessageField::some(change), ..Default::default() };
    let request = OpList { ops: vec![step], ..Default::default() };
    let mut headers = HeaderMap::new();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/x-protobuf"));
    let bytes = session.spclient().request_with_protobuf(&Method::POST, "/playlist/v2/playlist", Some(headers), &request).await?;
    let uri = CreateListReply::parse_from_bytes(&bytes)?.uri().to_owned();
    ensure!(uri.starts_with("spotify:playlist:"), "answer without a playlist: {uri:?}");
    Ok(uri)
}

/// By uid, not by uri: the same song can be in the list twice.
pub async fn remove(http: &reqwest::Client, session: &Session, list: &str, uid: &str) -> Result<()> {
    let variables: Value = json!({ "playlistUri": list, "uids": [uid] });
    graphql(http, session, "removeFromPlaylist", HASH, variables).await.map(drop)
}

/// Joins the context's uids to the cards. Both lists have the same order, but a song that left Spotify doesn't become a card.
pub fn number_rows(cards: &mut [Card], tracks: Vec<(String, String)>) {
    let mut tracks = tracks.into_iter();
    for card in cards {
        let Some((_, uid)) = tracks.find(|(uri, _)| *uri == card.uri) else { return };
        card.uid = uid;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_card_gets_its_own_uid() {
        let pair = |uri: &str, uid: &str| (uri.to_owned(), uid.to_owned());
        let mut cards: Vec<Card> = ["a", "c", "a"].map(|uri| Card { uri: uri.into(), ..Default::default() }).into();
        number_rows(&mut cards, vec![pair("a", "1"), pair("gone", "2"), pair("c", "3"), pair("a", "4")]);
        assert_eq!(cards.iter().map(|c| c.uid.as_str()).collect::<Vec<_>>(), ["1", "3", "4"]);
    }
}
