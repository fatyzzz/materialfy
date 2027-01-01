//! Friends and Jam, through the same addresses as Spotify's desktop app (sf-services/src/social.rs in desktop Materialfy).
use anyhow::{Context, Result};
use http::Method;
use librespot_core::Session;
use librespot_core::error::ErrorKind;
use serde_json::Value;

use crate::app_data::Card;
use crate::sign_in::{Qr, qr_for};
use crate::proto::{bytes_field, fields, inside, send, at, text as text_of};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Friend {
    pub name: String,
    pub photo: String,
    /// when the song started, in ms since 1970
    pub at: i64,
    /// the song; the context, if that is all Spotify says
    pub listening_to: Card,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Member {
    pub name: String,
    pub photo: String,
    pub owner_name: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Jam {
    id: String,
    pub my: bool,
    pub members: Vec<Member>,
    pub invite: Option<Qr>,
}

fn text(value: &Value, path: &str) -> String {
    value.pointer(path).and_then(Value::as_str).unwrap_or_default().trim().to_owned()
}

/// The covers here come over http, and the same server answers https.
fn secure(url: String) -> String {
    url.strip_prefix("http://").map(|tail| format!("https://{tail}")).unwrap_or(url)
}

/// Latest listener first. None: this isn't a friends list.
fn read_friends(body: &Value) -> Option<Vec<Friend>> {
    let mut friends: Vec<Friend> = body["friends"]
        .as_array()?
        .iter()
        .filter_map(|a| {
            let user = text(a, "/user/uri");
            let song = Card {
                uri: text(a, "/track/uri"),
                title: text(a, "/track/name"),
                subtitle: text(a, "/track/artist/name"),
                cover: secure(text(a, "/track/imageUrl")),
                album_uri: Some(text(a, "/track/album/uri")).filter(|u| u.starts_with("spotify:album:")).unwrap_or_default(),
                artist_uri: Some(text(a, "/track/artist/uri")).filter(|u| u.starts_with("spotify:artist:")).unwrap_or_default(),
                ..Default::default()
            };
            let context = || Card { uri: text(a, "/track/context/uri"), title: text(a, "/track/context/name"), ..Default::default() };
            let listening_to = if song.uri.is_empty() { context() } else { song };
            let name = Some(text(a, "/user/name")).filter(|n| !n.is_empty()).or_else(|| user.rsplit(':').next().map(str::to_owned))?;
            let at = a["timestamp"].as_i64().or_else(|| a["timestamp"].as_str()?.parse().ok()).unwrap_or(0);
            (!user.is_empty() && !listening_to.uri.is_empty()).then(|| Friend { name, photo: secure(text(a, "/user/imageUrl")), at, listening_to })
        })
        .collect();
    friends.sort_by_key(|a| std::cmp::Reverse(a.at));
    Some(friends)
}

fn read_jam(body: &Value) -> Option<Jam> {
    let id = text(body, "/session_id");
    if id.is_empty() || body["active"] == false {
        return None;
    }
    let owner_name = text(body, "/session_owner_id");
    let members = body["session_members"].as_array().into_iter().flatten().map(|m| Member {
        name: ["/display_name", "/username"].iter().map(|c| text(m, c)).find(|n| !n.is_empty()).unwrap_or_default(),
        photo: secure(text(m, "/image_url")),
        owner_name: !owner_name.is_empty() && text(m, "/id") == owner_name,
    });
    let code = text(body, "/join_session_token");
    let invite = (!code.is_empty() && code.bytes().all(|b| b.is_ascii_alphanumeric())).then(|| qr_for(&format!("https://open.spotify.com/socialsession/{code}"))).flatten();
    Some(Jam { my: body["is_session_owner"] == true, members: members.collect(), invite, id })
}

async fn ask(session: &Session, method: Method, path: &str) -> Result<Value, librespot_core::Error> {
    let bytes = session.spclient().request_as_json(&method, path, None, None).await?;
    Ok(serde_json::from_slice(&bytes).unwrap_or_default())
}

/// (who, what played, from where, when), from the service the phone app uses today.
fn read_activity(body: &[u8]) -> Vec<(String, String, String, i64)> {
    // 1 is a person, 2 is someone the account follows; 3 is a group, which doesn't say who listened
    let persons = fields(body, 1).into_iter().filter_map(|item| bytes_field(&item, 1).or_else(|| bytes_field(&item, 2)));
    persons.map(|p| (text_of(&p, &[1]), text_of(&p, &[2, 1]), text_of(&p, &[2, 2]), at(&inside(&p, &[2, 4])))).filter(|p| !p.0.is_empty() && !p.1.is_empty()).collect()
}

async fn activity(http: &reqwest::Client, session: &Session) -> Result<Vec<Friend>> {
    // the server refuses an empty body
    let lines = read_activity(&send(session, "/listening-activity/v1/feed", &[8, 0]).await?);
    if lines.is_empty() {
        return Ok(Vec::new());
    }
    let uris: Vec<String> = lines.iter().map(|l| l.1.clone()).collect();
    let profiles = futures::future::join_all(lines.iter().map(|l| async {
        let id = l.0.strip_prefix("spotify:user:").unwrap_or(&l.0);
        let bytes = session.spclient().get_user_profile(id, Some(0), Some(0)).await.ok()?;
        serde_json::from_slice::<Value>(&bytes).ok()
    }));
    let (songs, profiles) = tokio::join!(crate::app_data::names(http, session, &uris), profiles);
    let songs = songs?;
    let friends = lines.into_iter().zip(profiles).filter_map(|((who, uri, _, at), profile)| {
        let profile = profile.unwrap_or_default();
        let name = Some(text(&profile, "/name")).filter(|n| !n.is_empty()).or_else(|| who.rsplit(':').next().map(str::to_owned))?;
        Some(Friend { name, photo: secure(text(&profile, "/image_url")), at, listening_to: songs.iter().find(|m| m.uri == uri)?.clone() })
    });
    Ok(friends.collect())
}

pub async fn friends(http: &reqwest::Client, session: &Session) -> Result<Vec<Friend>> {
    let (new_ones, legacy_friends) = tokio::join!(activity(http, session), ask(session, Method::GET, "/presence-view/v1/buddylist"));
    // people on an older app only show up in the old list
    let legacy_friends = legacy_friends.map_err(anyhow::Error::from).and_then(|body| read_friends(&body).context("the answer isn't a friends list"));
    let (mut friends, legacy_friends) = match (new_ones, legacy_friends) {
        (Err(e), Err(_)) => return Err(e),
        (new_ones, legacy_friends) => (new_ones.inspect_err(|e| log::warn!("atividade dos amigos: {e:#}")).unwrap_or_default(), legacy_friends.unwrap_or_default()),
    };
    for legacy in legacy_friends {
        if !friends.iter().any(|a| a.name == legacy.name) {
            friends.push(legacy);
        }
    }
    friends.sort_by_key(|a| std::cmp::Reverse(a.at));
    Ok(friends)
}

/// None: the account isn't in one.
pub async fn current_jam(session: &Session) -> Result<Option<Jam>> {
    match ask(session, Method::GET, "/social-connect/v3/sessions/current").await {
        Ok(body) => Ok(read_jam(&body)),
        Err(e) if e.kind == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

pub async fn start_jam(session: &Session) -> Result<Option<Jam>> {
    let path = format!("/social-connect/v2/sessions/current_or_new?activate=true&local_device_id={}&type=REMOTE", session.device_id());
    Ok(Some(read_jam(&ask(session, Method::GET, &path).await?).context("the Jam didn't start")?))
}

/// Whoever started it ends it for everyone; a guest only leaves.
pub async fn leave_jam(session: &Session, jam: &Jam) -> Result<Option<Jam>> {
    let path = format!("/social-connect/v3/sessions/{}", jam.id);
    let came_out = if jam.my { ask(session, Method::DELETE, &path).await } else { ask(session, Method::POST, &format!("{path}/leave")).await };
    match came_out {
        Err(e) if e.kind != ErrorKind::NotFound => Err(e.into()),
        _ => Ok(None),
    }
}

#[cfg(debug_assertions)]
pub fn sample_jam(photo: impl Fn(usize) -> String) -> Jam {
    let member = |(i, name): (usize, &str)| Member { name: name.into(), photo: photo(i), owner_name: i == 0 };
    Jam { id: "j".into(), my: true, members: ["Vitz", "Bia", "Rafa"].into_iter().enumerate().map(member).collect(), invite: qr_for("https://open.spotify.com/socialsession/7uVvNohpFt5ZsOdgfYewlh") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_new_activity_says_who_heard_what_and_when() {
        use crate::proto::set_up;
        let when = set_up(|s| s.write_int64(1, 1_798_483_900));
        let played = set_up(|s| {
            s.write_string(1, "spotify:track:t")?;
            s.write_string(2, "spotify:playlist:p")?;
            s.write_bytes(4, &when)
        });
        let person = set_up(|s| {
            s.write_string(1, "spotify:user:ana")?;
            s.write_bytes(2, &played)
        });
        let group = set_up(|s| s.write_bytes(3, &person));
        let item = set_up(|s| s.write_bytes(1, &person));
        let body = set_up(|s| {
            s.write_bytes(1, &group)?;
            s.write_bytes(1, &item)
        });
        assert_eq!(read_activity(&body), [("spotify:user:ana".into(), "spotify:track:t".into(), "spotify:playlist:p".into(), 1_798_483_900_000)]);
        assert_eq!(read_activity(&[0xff, 0xff]), []);
    }

    #[test]
    fn friends_come_latest_first_without_empty_rows() {
        let body = json!({ "friends": [
            { "timestamp": 1000, "user": { "uri": "spotify:user:ana", "name": "Ana", "imageUrl": "http://i/a" },
              "track": { "uri": "spotify:track:t", "name": "Evidências", "imageUrl": "http://i/c", "artist": { "uri": "spotify:artist:x", "name": "Chitãozinho" }, "album": { "uri": "spotify:album:y" } } },
            { "timestamp": "3000", "user": { "uri": "spotify:user:bob" }, "track": { "context": { "uri": "spotify:playlist:p", "name": "Mix" } } },
            { "timestamp": 9000, "user": { "uri": "spotify:user:vazio", "name": "Vazio" } }
        ] });
        let friends = read_friends(&body).unwrap();
        assert_eq!(friends.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["bob", "Ana"]);
        assert_eq!((friends[0].listening_to.uri.as_str(), friends[1].photo.as_str(), friends[1].listening_to.album_uri.as_str()), ("spotify:playlist:p", "https://i/a", "spotify:album:y"));
        assert!(read_friends(&json!({ "error": 1 })).is_none());
    }

    #[test]
    fn an_ended_jam_does_not_count_and_the_owner_shows() {
        let mut body = json!({ "session_id": "s", "join_session_token": "7uVvNohpFt5ZsOdgfYewlh", "session_owner_id": "1", "is_session_owner": true, "active": true,
            "session_members": [{ "id": "1", "display_name": "Ana" }, { "id": "2", "display_name": "", "username": "bob" }] });
        let jam = read_jam(&body).unwrap();
        assert!(jam.my && jam.invite.is_some());
        assert_eq!(jam.members.iter().map(|m| (m.name.as_str(), m.owner_name)).collect::<Vec<_>>(), [("Ana", true), ("bob", false)]);
        body["active"] = json!(false);
        assert!(read_jam(&body).is_none());
    }
}
