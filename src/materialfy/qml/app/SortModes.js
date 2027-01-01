.pragma library

// Порядки библиотеки и треков в плейлисте: одни и те же в меню страниц и в настройках.
function library(i18n) {
    return [
        { id: "auto", text: i18n.t("Automatic (Spotify)") },
        { id: "recent", text: i18n.t("Recents") },
        { id: "plays", text: i18n.t("Most played") },
        { id: "added", text: i18n.t("Recently added") },
        { id: "alpha", text: i18n.t("Alphabetical") },
        { id: "author", text: i18n.t("Creator") },
        { id: "spotify", text: i18n.t("Custom order") }
    ]
}

function tracks(i18n) {
    return [
        { id: "", text: i18n.t("Playlist order") },
        { id: "title", text: i18n.t("Title") },
        { id: "artist", text: i18n.t("Artist") },
        { id: "album", text: i18n.t("Album") },
        { id: "added", text: i18n.t("Recently added") },
        { id: "duration", text: i18n.t("Duration") }
    ]
}

// Settings.playlistSorts: "id=порядок" через запятую, последние выбранные — в конце
const KEPT = 200

function saved(text, id) {
    const pair = text.split(",").find(p => p.slice(0, p.indexOf("=")) === id)
    return pair === undefined ? null : pair.slice(pair.indexOf("=") + 1)
}

function remember(text, id, sort) {
    const others = text.split(",").filter(p => p !== "" && p.slice(0, p.indexOf("=")) !== id)
    return others.concat([id + "=" + sort]).slice(-KEPT).join(",")
}
