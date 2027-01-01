//! Queries of Spotify's web player. Each one has a hash that changes from time to time; then the new one is found on the site.
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail, ensure};
use librespot_core::Session;
use serde_json::{Value, json};

use crate::language;

const GRAPHQL: &str = "https://api-partner.spotify.com/pathfinder/v2/query";
/// The web player, where the new hash comes from when Spotify retires one of these.
const WEB_PLAYER: &str = "https://open.spotify.com/";

/// Hashes found in the web player since the app opened.
static NEW_HASHES: LazyLock<Mutex<HashMap<String, String>>> = LazyLock::new(Default::default);

pub async fn graphql(http: &reqwest::Client, session: &Session, operation: &str, hash: &str, variables: Value) -> Result<Value> {
    let new_value = NEW_HASHES.lock().unwrap().get(operation).cloned();
    let body = pathfinder(http, session, operation, new_value.as_deref().unwrap_or(hash), &variables).await?;
    if !body["errors"].to_string().contains("PersistedQueryNotFound") {
        return check_size(operation, body);
    }
    let new_value = web_player_hash(http, operation).await.context("Spotify changed the hash and the new one didn't show up")?;
    log::info!("{operation}: new hash found in the web player");
    NEW_HASHES.lock().unwrap().insert(operation.to_owned(), new_value.clone());
    check_size(operation, pathfinder(http, session, operation, &new_value, &variables).await?)
}

fn check_size(operation: &str, body: Value) -> Result<Value> {
    ensure!(body.get("data").is_some_and(|d| !d.is_null()), "{operation}: {}", body["errors"]);
    Ok(body)
}

async fn pathfinder(http: &reqwest::Client, session: &Session, operation: &str, hash: &str, variables: &Value) -> Result<Value> {
    let token = session.login5().auth_token().await.map_err(|e| anyhow!("login5: {e}"))?;
    let body = json!({
        "operationName": operation,
        "variables": variables,
        "extensions": { "persistedQuery": { "version": 1, "sha256Hash": hash } },
    });
    let reply = http
        .post(GRAPHQL)
        .bearer_auth(&token.access_token)
        .header("app-platform", "WebPlayer")
        .header("accept-language", language::spotify_code())
        .json(&body)
        .send()
        .await
        .with_context(|| operation.to_owned())?;
    let status = reply.status();
    reply.json().await.with_context(|| format!("{operation} {status}"))
}

/// `"operation","query","<64 hex digits>"` in the web player's JavaScript.
fn find_hash(js: &str, operation: &str) -> Option<String> {
    ["query", "mutation"].iter().find_map(|kind| {
        let marker = format!("\"{operation}\",\"{kind}\",\"");
        let hash = js.split_once(&marker)?.1.get(..64)?;
        hash.bytes().all(|b| b.is_ascii_hexdigit()).then(|| hash.to_owned())
    })
}

async fn web_player_hash(http: &reqwest::Client, operation: &str) -> Result<String> {
    let page = http.get(WEB_PLAYER).send().await?.error_for_status()?.text().await?;
    let scripts = page.split('"').filter(|t| {
        t.starts_with("https://open.spotifycdn.com/") && t.ends_with(".js") && t.contains("/web-player.")
    });
    for address in scripts {
        let js = http.get(address).timeout(Duration::from_secs(60)).send().await?.error_for_status()?.text().await?;
        if let Some(hash) = find_hash(&js, operation) {
            return Ok(hash);
        }
    }
    bail!("{operation} is not in the web player")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hash_comes_out_of_the_javascript_and_junk_does_not() {
        let hash = "ab".repeat(32);
        let js = format!("x=new a.l(\"libraryV3\",\"query\",\"{hash}\",null),y=new a.l(\"add\",\"mutation\",\"{hash}\",null),z=(\"bad\",\"query\",\"{}\")", "zz".repeat(32));
        assert_eq!((find_hash(&js, "libraryV3"), find_hash(&js, "add")), (Some(hash.clone()), Some(hash)));
        assert_eq!((find_hash(&js, "bad"), find_hash(&js, "other"), find_hash("\"a\",\"query\",\"ab", "a")), (None, None, None));
    }
}
