//! Отчёт о прослушивании в Spotify: одно событие RawCoreStream на трек (POST {spclient}/gabo-receiver-service/v3/events/,
//! тело PublishEventsRequest). librespot этого не делает (librespot-org/librespot#913). Набор полей — как у Sonora
//! (sonorahq/spotiffi, event_sender.rs): только то, что плеер знает о прослушивании, id клиента и версия ядра, без
//! которой приёмник событие пропускает. Версию приложения, систему, SDK и чужие события мы не изображаем.
//! Выключено по умолчанию (настройка reportPlays). Один запрос на трек и без повторов: ошибка только пишется в лог.
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::LazyLock;
use std::time::Duration;

use librespot_core::Session;
use protobuf::CodedOutputStream;
use reqwest::header::CONTENT_TYPE;

const ENDPOINT: &str = "/gabo-receiver-service/v3/events/";
const TIMEOUT: Duration = Duration::from_secs(20);

static ENABLED: AtomicBool = AtomicBool::new(false);
/// Приёмник отбрасывает событие, чьи sequence_id и номер уже видел: у каждого запуска свой случайный id, счёт с 1.
static SEQUENCE: LazyLock<([u8; 20], AtomicI64)> = LazyLock::new(|| (rand::random(), AtomicI64::new(1)));
/// Ядро и стек плеера: событие без правдоподобных значений приёмник пропускает.
const CORE_VERSION: i64 = 6005400000002005;
const PLAYBACK_STACK: &str = "boombox";

pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

/// Одно прослушивание на этом ПК.
#[derive(Clone, Debug, PartialEq)]
pub struct Play {
    /// spotify:track:… | spotify:episode:…
    pub uri: String,
    /// "" — играл без контекста
    pub context_uri: String,
    pub ms_played: u32,
    /// unix-время начала, мс
    pub started_ms: i64,
    /// unix-время конца, мс
    pub ended_ms: i64,
    /// trackdone | clickrow | …
    pub reason_start: &'static str,
    pub reason_end: &'static str,
    pub shuffle: bool,
}

/// Причина конца: доигран сам — trackdone, иначе — endplay (пропуск, выбор другого, стоп).
pub fn reason_end(natural: bool) -> &'static str {
    if natural { "trackdone" } else { "endplay" }
}

/// Причина начала: после доигранного — trackdone, иначе — выбор пользователя.
pub fn reason_start(previous_natural: bool) -> &'static str {
    if previous_natural { "trackdone" } else { "clickrow" }
}

fn encode(write: impl FnOnce(&mut CodedOutputStream) -> protobuf::Result<()>) -> Vec<u8> {
    let mut out = Vec::new();
    let mut stream = CodedOutputStream::vec(&mut out);
    // запись в Vec не отказывает
    let _ = write(&mut stream).and_then(|()| stream.flush());
    drop(stream);
    out
}

fn context_of(play: &Play) -> &str {
    if play.context_uri.is_empty() { &play.uri } else { &play.context_uri }
}

/// RawCoreStream; номера полей — из дескриптора настольного клиента.
pub fn raw_core_stream(play: &Play, stream_id: &[u8; 16]) -> Vec<u8> {
    encode(|out| {
        out.write_string(10, play.reason_start)?;
        out.write_string(12, play.reason_end)?;
        out.write_int64(13, play.started_ms)?;
        out.write_int32(14, i32::try_from(play.ms_played).unwrap_or(i32::MAX))?;
        out.write_bool(21, play.shuffle)?;
        out.write_string(23, context_of(play))?;
        out.write_string(24, &play.uri)?;
        out.write_int64(37, CORE_VERSION)?;
        out.write_string(45, PLAYBACK_STACK)?;
        out.write_bytes(53, stream_id)?;
        out.write_int64(56, play.ended_ms)
    })
}

fn fragment(name: &str, data: &[u8]) -> Vec<u8> {
    encode(|out| {
        out.write_string(1, name)?;
        out.write_bytes(2, data)
    })
}

/// EventEnvelope: имя, сообщение и id клиента, без которого приёмник событие пропускает.
fn envelope(client_id: &[u8], message: &[u8]) -> Vec<u8> {
    let (sequence_id, next) = &*SEQUENCE;
    let client = encode(|out| out.write_bytes(1, client_id));
    encode(|out| {
        out.write_string(2, "RawCoreStream")?;
        out.write_bytes(3, &fragment("message", message))?;
        out.write_bytes(3, &fragment("context_client_id", &client))?;
        out.write_bytes(4, sequence_id)?;
        out.write_int64(5, next.fetch_add(1, Ordering::Relaxed))
    })
}

/// Ошибки по событиям из PublishEventsResponse: (index, transient, reason).
pub fn response_errors(body: &[u8]) -> Vec<(i32, bool, i32)> {
    let mut errors = Vec::new();
    let mut input = protobuf::CodedInputStream::from_bytes(body);
    while let Ok(Some(tag)) = input.read_raw_tag_or_eof() {
        if tag >> 3 != 1 {
            if input.skip_field(protobuf::rt::WireType::new(tag & 7).unwrap_or(protobuf::rt::WireType::LengthDelimited)).is_err() {
                break;
            }
            continue;
        }
        let Ok(bytes) = input.read_bytes() else { break };
        let mut error = (0, false, 0);
        let mut item = protobuf::CodedInputStream::from_bytes(&bytes);
        while let Ok(Some(tag)) = item.read_raw_tag_or_eof() {
            match tag {
                8 => error.0 = item.read_int32().unwrap_or_default(),
                16 => error.1 = item.read_bool().unwrap_or_default(),
                24 => error.2 = item.read_int32().unwrap_or_default(),
                _ => break,
            }
        }
        errors.push(error);
    }
    errors
}

/// Один POST protobuf на spclient токеном сессии; тело ответа — при 2xx.
async fn post(session: &Session, http: &reqwest::Client, path: &str, body: Vec<u8>) -> anyhow::Result<Vec<u8>> {
    let token = session.login5().auth_token().await?;
    let base = session.spclient().base_url().await?;
    let mut request = http
        .post(format!("{base}{path}"))
        .bearer_auth(&token.access_token)
        .header(CONTENT_TYPE, "application/x-protobuf")
        .body(body)
        .timeout(TIMEOUT);
    if let Ok(client_token) = session.spclient().client_token().await {
        request = request.header("client-token", client_token);
    }
    let response = request.send().await.map_err(reqwest::Error::without_url)?;
    let status = response.status();
    let reply = response.bytes().await.map_err(reqwest::Error::without_url)?;
    if !status.is_success() {
        anyhow::bail!("{path}: HTTP {status}: {}", String::from_utf8_lossy(&reply[..reply.len().min(200)]));
    }
    Ok(reply.to_vec())
}

/// Отправить одно прослушивание. Одна попытка: при ошибке HTTP событие теряется. `http` — общий клиент
/// приложения (с прокси).
pub async fn report(session: &Session, http: &reqwest::Client, play: &Play) -> anyhow::Result<()> {
    let client_id = hex::decode(session.client_id()).unwrap_or_default();
    let event = envelope(&client_id, &raw_core_stream(play, &rand::random()));
    let reply = post(session, http, ENDPOINT, encode(|out| out.write_bytes(1, &event))).await?;
    let errors = response_errors(&reply);
    if !errors.is_empty() {
        anyhow::bail!("rejected (index, transient, reason): {errors:?}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn play() -> Play {
        Play {
            uri: "spotify:track:4uLU6hMCjMI75M1A2tKUQC".into(),
            context_uri: "spotify:playlist:37i9dQZF1DXcBWIGoYBM5M".into(),
            ms_played: 212_000,
            started_ms: 1_790_000_000_000,
            ended_ms: 1_790_000_212_000,
            reason_start: reason_start(false),
            reason_end: reason_end(true),
            shuffle: true,
        }
    }

    /// Поле `number` сообщения как сырые байты/varint (для проверки без сгенерированных типов).
    fn field(message: &[u8], number: u32) -> Option<Vec<u8>> {
        let mut input = protobuf::CodedInputStream::from_bytes(message);
        while let Ok(Some(tag)) = input.read_raw_tag_or_eof() {
            let value = match tag & 7 {
                0 => input.read_raw_varint64().ok()?.to_le_bytes().to_vec(),
                1 => input.read_raw_little_endian64().ok()?.to_le_bytes().to_vec(),
                2 => input.read_bytes().ok()?,
                _ => return None,
            };
            if tag >> 3 == number {
                return Some(value);
            }
        }
        None
    }

    #[test]
    fn a_finished_play_carries_its_uris_reasons_and_time() {
        let message = raw_core_stream(&play(), &[2; 16]);
        assert_eq!(field(&message, 24).unwrap(), b"spotify:track:4uLU6hMCjMI75M1A2tKUQC");
        assert_eq!(field(&message, 23).unwrap(), b"spotify:playlist:37i9dQZF1DXcBWIGoYBM5M");
        assert_eq!(field(&message, 10).unwrap(), b"clickrow");
        assert_eq!(field(&message, 12).unwrap(), b"trackdone");
        assert_eq!(field(&message, 13).unwrap(), 1_790_000_000_000i64.to_le_bytes());
        assert_eq!(field(&message, 14).unwrap()[..4], 212_000u32.to_le_bytes());
        assert_eq!(field(&message, 21).unwrap()[0], 1);
        assert_eq!(field(&message, 53).unwrap(), [2; 16]);
        assert_eq!(field(&message, 56).unwrap(), 1_790_000_212_000i64.to_le_bytes());
    }

    #[test]
    fn without_a_context_the_track_is_its_own_context() {
        let message = raw_core_stream(&Play { context_uri: String::new(), ..play() }, &[2; 16]);
        assert_eq!(field(&message, 23).unwrap(), b"spotify:track:4uLU6hMCjMI75M1A2tKUQC");
    }

    #[test]
    fn events_of_one_run_share_an_id_and_count_up() {
        let (a, b) = (envelope(&[1], &[]), envelope(&[1], &[]));
        let number = |event: &[u8]| i64::from_le_bytes(field(event, 5).unwrap().try_into().unwrap());
        assert_eq!(field(&a, 2).unwrap(), b"RawCoreStream");
        assert_eq!(field(&a, 4), field(&b, 4));
        assert!(number(&b) > number(&a));
    }

    #[test]
    fn rejected_events_are_read_from_the_response() {
        // error { index: 0, transient: true, reason: 7 }
        let body = [0x0a, 0x06, 0x08, 0x00, 0x10, 0x01, 0x18, 0x07];
        assert_eq!(response_errors(&body), [(0, true, 7)]);
        assert!(response_errors(&[]).is_empty());
    }
}


