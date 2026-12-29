//! Spotify messages, through the same service as the phone app ("speechless"). Only reads and sends; doesn't mark them as read.
use std::collections::HashMap;

use anyhow::Result;
use librespot_core::Session;
use serde_json::Value;

use crate::app_data::Card;
use crate::proto::{bytes_field, fields, inside, send, set_up, at, text};

const MESSAGES: i32 = 40;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChatMessage {
    pub my: bool,
    pub who: String,
    pub at: i64,
    pub text: String,
    /// song, album, artist or playlist that came with it
    pub card: Option<Card>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Chat {
    pub id: String,
    pub name: String,
    pub photo: String,
    /// oldest to newest; the chat list only carries the last one
    pub messages: Vec<ChatMessage>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Content {
    Texto(String),
    SongInfo(String),
}

/// What a message says without asking anything else: (text, shared uri).
fn read_content(no: &[u8]) -> Option<(String, String)> {
    let content = inside(no, &[8, 1]);
    let notice = match bytes_field(&content, 1) {
        Some(free) => (text(&free, &[1]), String::new()),
        None => {
            let uri = text(&content, &[2, 1]);
            if uri.starts_with("spotify:socialsession:") {
                ("Invite to a Jam".into(), String::new())
            } else if !uri.is_empty() {
                (String::new(), uri)
            } else if bytes_field(&content, 6).is_some() {
                ("Sticker".into(), String::new())
            } else if bytes_field(&content, 8).is_some() {
                ("Taste match".into(), String::new())
            } else {
                // joined, left, renamed: a group notice, not a message
                return None;
            }
        }
    };
    // 5 is deleted, hidden or reported
    (bytes_field(no, 5).is_none() && notice != Default::default()).then_some(notice)
}

struct RawMessage {
    id: String,
    name: String,
    members: Vec<String>,
    /// who, when, text, uri
    messages: Vec<(String, i64, String, String)>,
}

fn read_raw(body: &[u8]) -> RawMessage {
    let chat_open = bytes_field(body, 1).unwrap_or_default();
    let messages = fields(body, 2).into_iter().filter_map(|no| {
        let (notice, uri) = read_content(&no)?;
        Some((text(&no, &[6, 1]), at(&inside(&no, &[6, 2, 1])), notice, uri))
    });
    let mut messages: Vec<_> = messages.collect();
    messages.sort_by_key(|m| m.1);
    RawMessage {
        id: text(&chat_open, &[1, 1]),
        name: text(&chat_open, &[4, 1]),
        members: fields(&inside(&chat_open, &[5]), 2).iter().map(|m| text(m, &[1])).collect(),
        messages,
    }
}

/// The account's owner comes as a username, with or without the prefix.
fn user(id: &str) -> &str {
    id.strip_prefix("spotify:user:").unwrap_or(id)
}

async fn complete(http: &reqwest::Client, session: &Session, raw_ones: Vec<RawMessage>) -> Result<Vec<Chat>> {
    let me = session.username();
    let mut persons: Vec<String> = raw_ones.iter().flat_map(|c| c.members.iter().chain(c.messages.iter().map(|m| &m.0))).map(|id| user(id).to_owned()).collect();
    persons.sort();
    persons.dedup();
    let mut uris: Vec<String> = raw_ones.iter().flat_map(|c| &c.messages).map(|m| m.3.clone()).filter(|u| !u.is_empty()).collect();
    uris.sort();
    uris.dedup();
    let profiles = futures::future::join_all(persons.into_iter().map(|id| async {
        let reply = session.spclient().get_user_profile(&id, Some(0), Some(0)).await;
        let profile: Value = reply.ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let field = |name: &str| profile[name].as_str().unwrap_or_default().to_owned();
        let name = field("name");
        (id.clone(), (if name.is_empty() { id } else { name }, field("image_url")))
    }));
    let (profiles, cards) = tokio::join!(profiles, crate::app_data::names(http, session, &uris));
    let profiles: HashMap<String, (String, String)> = profiles.into_iter().collect();
    // without the song's name the chat opens all the same
    let cards = cards.inspect_err(|e| log::warn!("songs in the chat: {e:#}")).unwrap_or_default();
    let chats = raw_ones.into_iter().map(|c| {
        let others: Vec<&(String, String)> = c.members.iter().map(|m| user(m)).filter(|m| *m != me).filter_map(|m| profiles.get(m)).collect();
        let names = || others.iter().map(|p| p.0.as_str()).collect::<Vec<_>>().join(", ");
        // a chat of two carries a code in place of the name
        let name = if others.len() > 1 && !c.name.is_empty() { c.name.clone() } else { names() };
        let messages = c.messages.into_iter().map(|(who, at, notice, uri)| {
            let card = (!uri.is_empty()).then(|| cards.iter().find(|x| x.uri == uri).cloned().unwrap_or_else(|| Card { title: "Spotify".into(), uri, ..Default::default() }));
            let who = user(&who);
            ChatMessage { my: who == me, who: profiles.get(who).map(|p| p.0.clone()).unwrap_or_default(), at, text: notice, card }
        });
        Chat { id: c.id, name, photo: others.first().map(|p| p.1.clone()).unwrap_or_default(), messages: messages.collect() }
    });
    Ok(chats.collect())
}

/// All of them, from the latest to talk to the quietest.
pub async fn chats(http: &reqwest::Client, session: &Session) -> Result<Vec<Chat>> {
    let body = send(session, "/speechless/v1/retrieve/chats-share-set/latest", &set_up(|s| s.write_int32(1, 2))).await?;
    let raw_ones = fields(&body, 1).iter().map(|c| read_raw(c)).filter(|c| !c.id.is_empty()).collect();
    let mut chats = complete(http, session, raw_ones).await?;
    chats.sort_by_key(|c| std::cmp::Reverse(c.messages.last().map_or(0, |m| m.at)));
    Ok(chats)
}

pub async fn chat_open(http: &reqwest::Client, session: &Session, id: &str) -> Result<Chat> {
    let request = set_up(|s| {
        s.write_string(1, id)?;
        s.write_int32(3, MESSAGES)
    });
    let raw = read_raw(&send(session, "/speechless/v1/retrieve/hierarchy", &request).await?);
    complete(http, session, vec![raw]).await?.pop().ok_or_else(|| anyhow::anyhow!("conversa vazia"))
}

fn build_send(id: &str, content: &Content) -> Vec<u8> {
    let content = match content {
        Content::Texto(words) => set_up(|s| s.write_bytes(1, &set_up(|s| s.write_string(1, words)))),
        Content::SongInfo(uri) => set_up(|s| s.write_bytes(2, &set_up(|s| s.write_string(1, uri)))),
    };
    let words = set_up(|s| {
        s.write_string(1, id)?;
        s.write_bytes(2, &content)
    });
    set_up(|s| s.write_bytes(1, &set_up(|s| s.write_bytes(2, &set_up(|s| s.write_bytes(1, &words))))))
}

pub async fn say(session: &Session, id: &str, content: &Content) -> Result<()> {
    send(session, "/speechless/v1/submit/request", &build_send(id, content)).await?;
    Ok(())
}

#[cfg(debug_assertions)]
pub fn samples(photo: impl Fn(usize) -> String) -> Vec<Chat> {
    let words = |my, at, text: &str, card| ChatMessage { my, who: "Bia".into(), at, text: text.into(), card };
    let song = Card { uri: "spotify:track:1".into(), title: "Evidências".into(), subtitle: "Chitãozinho & Xororó".into(), cover: photo(2), ..Default::default() };
    vec![
        Chat { id: "1".into(), name: "Bia".into(), photo: photo(0), messages: vec![words(false, 1, "Heard this one? It's been stuck in my head since yesterday", None), words(false, 2, "", Some(song)), words(true, 3, "Great song", None)] },
        Chat { id: "2".into(), name: "Rafa, Aunt Celia".into(), photo: photo(1), messages: vec![words(false, 1, "Sticker", None)] },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no(who: &str, seconds: i64, content: &[u8]) -> Vec<u8> {
        let when = set_up(|s| s.write_int64(1, seconds));
        let captura = set_up(|s| s.write_bytes(1, &when));
        let author = set_up(|s| {
            s.write_string(1, who)?;
            s.write_bytes(2, &captura)
        });
        let load_state = set_up(|s| s.write_bytes(1, content));
        set_up(|s| {
            s.write_bytes(6, &author)?;
            s.write_bytes(8, &load_state)
        })
    }

    #[test]
    fn a_chat_in_order_without_group_notices_or_deleted_messages() {
        let tell = |words: &str| set_up(|s| s.write_bytes(1, &set_up(|s| s.write_string(1, words))));
        let song = set_up(|s| s.write_bytes(2, &set_up(|s| s.write_string(1, "spotify:track:t"))));
        let notice_text = set_up(|s| s.write_bytes(5, &[]));
        let mut deleted = no("ana", 4, &tell("some"));
        deleted.extend(set_up(|s| s.write_bytes(5, &[])));
        let nodes = [no("ana", 3, &tell("hi")), no("me", 2, &song), no("ana", 1, &notice_text), deleted];
        let chat_open = set_up(|s| s.write_bytes(1, &set_up(|s| s.write_string(1, "id"))));
        let body = set_up(|s| {
            s.write_bytes(1, &chat_open)?;
            nodes.iter().try_for_each(|n| s.write_bytes(2, n))
        });
        let raw = read_raw(&body);
        assert_eq!(raw.id, "id");
        assert_eq!(raw.messages, [("me".into(), 2000, String::new(), "spotify:track:t".into()), ("ana".into(), 3000, "hi".into(), String::new())]);
    }

    #[test]
    fn sending_carries_the_chat_and_the_words() {
        let body = build_send("id", &Content::Texto("hi".into()));
        assert_eq!(text(&body, &[1, 2, 1, 1]), "id");
        assert_eq!(text(&body, &[1, 2, 1, 2, 1, 1]), "hi");
        assert_eq!(text(&build_send("id", &Content::SongInfo("spotify:track:t".into())), &[1, 2, 1, 2, 2, 1]), "spotify:track:t");
    }
}
