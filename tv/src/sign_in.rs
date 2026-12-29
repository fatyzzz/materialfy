//! Sign in from the TV itself: it shows a QR for spotify.com/pair, the person approves on Spotify's page and the account is saved.
//! The password never goes through here.
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use librespot_core::authentication::Credentials;
use qrcode::{Color, EcLevel, QrCode};
use serde_json::Value;

const ASK_CODE: &str = "https://accounts.spotify.com/oauth2/device/authorize";
const SWAP_CODE: &str = "https://accounts.spotify.com/api/token";
/// The same client desktop Materialfy uses to play.
const CLIENT_ID: &str = "65b708073fc0480ea92a077233ca87bd";

#[derive(Clone, Debug, PartialEq)]
pub struct Qr {
    /// for those who would rather type at spotify.com/pair
    pub code: String,
    pub side: usize,
    /// true: dark square
    pub dots: Vec<bool>,
}

struct SignInCode {
    device_id: String,
    qr: Qr,
    interval: Duration,
    expires: Instant,
}

#[derive(Debug, PartialEq)]
enum Answer {
    Token(String),
    WaitFor,
    SlowDown,
    /// expired or refused by the person: another code
    Renew,
}

fn build_qr(address: &str, code: String) -> Result<Qr> {
    let qr = QrCode::with_error_correction_level(address, EcLevel::M)?;
    Ok(Qr { code, side: qr.width(), dots: qr.into_colors().into_iter().map(|c| c == Color::Dark).collect() })
}

pub fn qr_for(address: &str) -> Option<Qr> {
    build_qr(address, String::new()).ok()
}

fn read_code(body: &Value) -> Result<SignInCode> {
    let text = |field: &str| body[field].as_str().map(str::to_owned).ok_or_else(|| anyhow!("sign-in: no {field}"));
    let address = text("verification_uri_complete")?;
    Ok(SignInCode {
        device_id: text("device_code")?,
        qr: build_qr(&address, text("user_code")?)?,
        interval: Duration::from_secs(body["interval"].as_u64().unwrap_or(5).clamp(1, 60)),
        expires: Instant::now() + Duration::from_secs(body["expires_in"].as_u64().unwrap_or(600).clamp(60, 3600)),
    })
}

fn read_answer(body: &Value) -> Result<Answer> {
    if let Some(token) = body["access_token"].as_str() {
        return Ok(Answer::Token(token.to_owned()));
    }
    Ok(match body["error"].as_str().unwrap_or_default() {
        "authorization_pending" => Answer::WaitFor,
        "slow_down" => Answer::SlowDown,
        "expired_token" | "access_denied" | "invalid_grant" => Answer::Renew,
        other => bail!("sign-in refused: {other}"),
    })
}

/// Shows one code after another until someone approves.
pub async fn with_qr(http: &reqwest::Client, show_in: impl Fn(Option<Qr>)) -> Result<Credentials> {
    loop {
        let request = [("client_id", CLIENT_ID), ("scope", "streaming")];
        let body = http.post(ASK_CODE).form(&request).send().await.context("asking for the code")?.error_for_status()?.json().await?;
        let mut code = read_code(&body)?;
        show_in(Some(code.qr.clone()));
        log::info!("QR on screen, waiting for approval");
        while Instant::now() < code.expires {
            tokio::time::sleep(code.interval).await;
            let swap = [
                ("client_id", CLIENT_ID),
                ("device_code", &code.device_id),
                ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
            ];
            // a Wi-Fi hiccup doesn't throw the code away
            let Ok(reply) = http.post(SWAP_CODE).form(&swap).send().await else { continue };
            let Ok(body) = reply.json().await else { continue };
            match read_answer(&body)? {
                Answer::Token(token) => {
                    show_in(None);
                    return Ok(Credentials::with_access_token(token));
                }
                Answer::WaitFor => {}
                Answer::SlowDown => code.interval += Duration::from_secs(5),
                Answer::Renew => break,
            }
        }
    }
}

/// Fake code for the screen's pictures.
#[cfg(debug_assertions)]
pub fn example() -> Qr {
    let body = serde_json::json!({ "device_code": "", "user_code": "A1B2C3", "verification_uri_complete": "https://spotify.com/pair?code=A1B2C3" });
    read_code(&body).expect("sample code").qr
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_code_becomes_a_square_qr() {
        let body = json!({ "device_code": "d", "user_code": "8ASVDM", "verification_uri_complete": "https://spotify.com/pair?code=8ASVDM", "interval": 5, "expires_in": 3599 });
        let code = read_code(&body).unwrap();
        assert_eq!((code.qr.code.as_str(), code.interval.as_secs()), ("8ASVDM", 5));
        assert_eq!(code.qr.dots.len(), code.qr.side * code.qr.side);
        // the corner of a QR always starts dark
        assert!(code.qr.dots[0]);
        assert!(read_code(&json!({})).is_err());
    }

    #[test]
    fn spotify_answers() {
        let load_from = |body| read_answer(&body).ok();
        assert_eq!(load_from(json!({ "access_token": "t" })), Some(Answer::Token("t".into())));
        assert_eq!(load_from(json!({ "error": "authorization_pending" })), Some(Answer::WaitFor));
        assert_eq!(load_from(json!({ "error": "slow_down" })), Some(Answer::SlowDown));
        assert_eq!(load_from(json!({ "error": "expired_token" })), Some(Answer::Renew));
        assert_eq!(load_from(json!({ "error": "invalid_client" })), None);
    }
}
