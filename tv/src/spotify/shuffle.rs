//! The shuffle button and Spotify's suggestions inside the playlist.
use super::*;

/// Asks Spotify for the playlist with its suggestions already in it.
pub(super) const WITH_SUGGESTIONS: &str = "?spotify-apply-lenses=enhance";

/// The playlist's context with Smart Shuffle on.
pub fn enhanced(playlist: &str) -> String {
    format!("{playlist}{WITH_SUGGESTIONS}")
}

pub(super) fn is_suggestion(track: &ProvidedTrack) -> bool {
    track.metadata.get("provider").is_some_and(|p| p == "enhanced_recommendation")
}

/// The suggestions live in the list itself: adding or removing them means loading the list again, from the same point.
pub(super) fn reload(now: &State, with_suggestions: bool) -> LoadRequest {
    let track = if now.uid.is_empty() { PlayingTrack::Uri(now.uri.clone()) } else { PlayingTrack::Uid(now.uid.clone()) };
    let modes = Options { shuffle: with_suggestions, repeat: now.repeat_mode == RepeatMode::All, repeat_track: now.repeat_mode == RepeatMode::One };
    let options = LoadRequestOptions {
        start_playing: now.playing,
        seek_to: now.position_now(),
        context_options: Some(LoadContextOptions::Options(modes)),
        playing_track: Some(track),
    };
    LoadRequest::from_context_uri(format!("{}{}", now.context, if with_suggestions { WITH_SUGGESTIONS } else { "" }), options)
}

#[derive(Debug, PartialEq)]
pub(super) enum ShuffleStep {
    TurnOn,
    Enhance,
    /// removes the suggestions and goes on in order
    Back,
    TurnOff,
}

/// Off, shuffle, Smart Shuffle. Only playlists have the third. A suggestion doesn't exist in the regular list, so with one
/// playing it only turns off; the list is swapped when it ends.
pub(super) fn shuffle_step(now: &State) -> ShuffleStep {
    match (now.shuffle, now.smart) {
        (false, _) => ShuffleStep::TurnOn,
        (true, true) if !now.suggested => ShuffleStep::Back,
        // the DJ is nothing but suggestions already
        (true, false) if now.context.starts_with("spotify:playlist:") && now.context != app_data::DJ => ShuffleStep::Enhance,
        _ => ShuffleStep::TurnOff,
    }
}

/// Smart Shuffle was turned off with a suggestion playing, and it has ended.
pub(super) fn suggestion_left_over(now: &State) -> bool {
    now.with_suggestions && !now.shuffle && !now.suggested && !now.context.is_empty()
}

/// Only at the very start of the track and already playing: at the change the position may still be the previous song's.
pub(super) fn time_to_clean(now: &State) -> bool {
    now.playing && now.position_now() < 5000
}
