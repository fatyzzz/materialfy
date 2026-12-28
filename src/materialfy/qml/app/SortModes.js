.pragma library

// Порядки библиотеки: одни и те же в меню страниц и в настройках.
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
