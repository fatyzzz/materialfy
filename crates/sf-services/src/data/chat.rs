//! Spotify messages, as the phone app reads and sends them (spclient `speechless/v1`, protobuf). Field numbers are
//! from the Android client 9.2.10. Checked live (2026-12): the chat list and a chat are read with the session's token;
//! reading does not mark a chat as read.
use serde::Serialize;

use super::wire;

pub const LIST: &str = "/speechless/v1/retrieve/chats-share-set/latest";
pub const READ: &str = "/speechless/v1/retrieve/hierarchy";
pub const SEND: &str = "/speechless/v1/submit/request";
const PAGE: i32 = 50;

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatMessage {
    pub mine: bool,
    /// user id, then the name once the profile is known
    pub author: String,
    /// ms since the epoch
    pub timestamp: i64,
    /// text | share | jam | sticker | taste
    pub kind: &'static str,
    pub text: String,
    pub uri: String,
    pub title: String,
    pub subtitle: String,
    pub cover: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Chat {
    pub id: String,
    /// the group's name; "" for a chat of two until the other's profile is known
    pub name: String,
    pub avatar: String,
    #[serde(skip)]
    pub members: Vec<String>,
    /// oldest first; the chat list only carries the last one
    pub messages: Vec<ChatMessage>,
}

pub fn list_request() -> Vec<u8> {
    wire::encode(|out| out.write_int32(1, 2))
}

pub fn read_request(id: &str) -> Vec<u8> {
    wire::encode(|out| {
        out.write_string(1, id)?;
        out.write_int32(3, PAGE)
    })
}

/// A text, or a spotify: URI shared as a card.
pub fn send_request(id: &str, content: &str) -> Vec<u8> {
    let field = if content.starts_with("spotify:") { 2 } else { 1 };
    let payload = wire::wrap(&[field], wire::encode(|out| out.write_string(1, content)));
    let message = wire::encode(|out| {
        out.write_string(1, id)?;
        out.write_bytes(2, &payload)
    });
    wire::wrap(&[1, 2, 1], message)
}

pub fn user_id(id: &str) -> &str {
    id.strip_prefix("spotify:user:").unwrap_or(id)
}

/// None: a group notice (joined, renamed…) or a deleted, hidden or reported message.
fn message(node: &[u8], me: &str) -> Option<ChatMessage> {
    if wire::first(node, 5).is_some() {
        return None;
    }
    let payload = wire::at(node, &[8, 1]);
    let shared = wire::text(&payload, &[2, 1]);
    let (kind, text, uri) = if let Some(free) = wire::first(&payload, 1) {
        ("text", wire::text(&free, &[1]), String::new())
    } else if shared.starts_with("spotify:socialsession:") {
        ("jam", String::new(), shared)
    } else if !shared.is_empty() {
        ("share", String::new(), shared)
    } else if wire::first(&payload, 6).is_some() {
        ("sticker", String::new(), String::new())
    } else if wire::first(&payload, 8).is_some() {
        ("taste", String::new(), String::new())
    } else {
        return None;
    };
    let author = wire::text(node, &[6, 1]);
    let author = user_id(&author).to_owned();
    Some(ChatMessage { mine: author == me, author, timestamp: wire::timestamp(&wire::at(node, &[6, 2, 1])), kind, text, uri, ..Default::default() })
}

/// `{1: hierarchy, 2: messages}` — an entry of the list or a read chat.
pub fn parse(body: &[u8], me: &str) -> Option<Chat> {
    let head = wire::first(body, 1)?;
    let id = wire::text(&head, &[1, 1]);
    let members: Vec<String> =
        wire::all(&wire::at(&head, &[5]), 2).iter().map(|member| user_id(&wire::text(member, &[1])).to_owned()).filter(|id| id != me).collect();
    let mut messages: Vec<ChatMessage> = wire::all(body, 2).iter().filter_map(|node| message(node, me)).collect();
    messages.sort_by_key(|message| message.timestamp);
    // a chat of two carries a code there instead of a name
    let name = if members.len() > 1 { wire::text(&head, &[4, 1]) } else { String::new() };
    (!id.is_empty()).then_some(Chat { id, name, avatar: String::new(), members, messages })
}

pub fn parse_list(body: &[u8], me: &str) -> Vec<Chat> {
    let mut chats: Vec<Chat> = wire::all(body, 1).iter().filter_map(|entry| parse(entry, me)).collect();
    chats.sort_by_key(|chat| std::cmp::Reverse(chat.messages.last().map_or(0, |message| message.timestamp)));
    chats
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(author: &str, seconds: i64, payload: Vec<u8>) -> Vec<u8> {
        let time = wire::wrap(&[1], wire::encode(|out| out.write_int64(1, seconds)));
        let capture = wire::encode(|out| {
            out.write_string(1, author)?;
            out.write_bytes(2, &time)
        });
        wire::encode(|out| {
            out.write_bytes(6, &capture)?;
            out.write_bytes(8, &wire::wrap(&[1], payload))
        })
    }

    #[test]
    fn a_chat_reads_oldest_first_without_notices_and_deleted_messages() {
        let say = |text: &str| wire::wrap(&[1], wire::encode(|out| out.write_string(1, text)));
        let share = |uri: &str| wire::wrap(&[2], wire::encode(|out| out.write_string(1, uri)));
        let mut deleted = node("alice", 5, say("gone"));
        deleted.extend(wire::wrap(&[5], Vec::new()));
        let nodes = [
            node("alice", 3, say("hi")),
            node("spotify:user:me", 2, share("spotify:track:t")),
            node("alice", 4, share("spotify:socialsession:code")),
            node("alice", 1, wire::wrap(&[5], Vec::new())),
            deleted,
        ];
        let member = |id: &str| wire::encode(|out| out.write_string(1, id));
        let group = wire::encode(|out| {
            out.write_bytes(2, &member("me"))?;
            out.write_bytes(2, &member("alice"))
        });
        let head = wire::encode(|out| {
            out.write_bytes(1, &wire::encode(|out| out.write_string(1, "chat")))?;
            out.write_bytes(5, &group)
        });
        let body = wire::encode(|out| {
            out.write_bytes(1, &head)?;
            nodes.iter().try_for_each(|node| out.write_bytes(2, node))
        });
        let chat = parse(&body, "me").unwrap();
        assert_eq!((chat.id.as_str(), chat.members), ("chat", vec!["alice".to_owned()]));
        let read: Vec<_> = chat.messages.iter().map(|m| (m.kind, m.mine, m.timestamp, m.text.as_str(), m.uri.as_str())).collect();
        assert_eq!(read, [("share", true, 2000, "", "spotify:track:t"), ("text", false, 3000, "hi", ""), ("jam", false, 4000, "", "spotify:socialsession:code")]);
        assert_eq!(parse(&[], "me"), None);
    }

    #[test]
    fn a_link_is_sent_as_a_card_and_anything_else_as_text() {
        let text = send_request("chat", "hi");
        assert_eq!((wire::text(&text, &[1, 2, 1, 1]), wire::text(&text, &[1, 2, 1, 2, 1, 1])), ("chat".into(), "hi".into()));
        assert_eq!(wire::text(&send_request("chat", "spotify:track:t"), &[1, 2, 1, 2, 2, 1]), "spotify:track:t");
    }
}
