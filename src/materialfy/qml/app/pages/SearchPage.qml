import QtQuick
import QtQuick.Layouts
import QtCore as Persist
import Md3
import Materialfy.Core
import ".."

// Поиск: поле с задержкой ввода, фильтры-чипы. «Всё» — лучший результат + по несколько из каждой
// категории, остальные фильтры — полный список одной категории.
Page {
    id: page
    title: I18n.t("Search")
    showHeader: false

    property string initialQuery: Catalog.searchQuery
    property int filter: 0
    readonly property var filters: [
        { text: I18n.t("All"), type: "all" }, { text: I18n.t("Tracks"), type: "tracks" }, { text: I18n.t("Albums"), type: "albums" },
        { text: I18n.t("Artists"), type: "artists" }, { text: I18n.t("Playlists"), type: "playlists" },
        { text: I18n.t("Podcasts"), type: "shows" }, { text: I18n.t("Episodes"), type: "episodes" }
    ]
    function showFilter(type) { filter = Math.max(0, filters.findIndex(f => f.type === type)) }
    readonly property string type: filters[filter].type
    readonly property bool all: type === "all"
    readonly property bool signedIn: Auth.state === "signedIn"
    // в старом бинарнике новых моделей поиска может ещё не быть
    readonly property var showsModel: Catalog.searchShows ?? null
    readonly property var episodesModel: Catalog.searchEpisodes ?? null
    // телефон: не меньше двух плиток в ряд (на 360 dp плитка 168 вставала одна), как на странице исполнителя
    readonly property real tileGap: Theme.mobile ? 16 : 20
    readonly property int perRow: Theme.mobile ? Math.max(2, Math.floor((width - 2 * sideMargin + tileGap) / (140 + tileGap)))
                                               : Math.max(1, Math.floor((width - 2 * sideMargin + tileGap) / (168 + tileGap)))
    readonly property real tileSize: Theme.mobile ? Math.floor((width - 2 * sideMargin - (perRow - 1) * tileGap) / perRow) : 168

    function followersText(n) {
        if (!(n > 0))
            return ""
        return I18n.nCompact(n, "{0} follower", "{0} followers")
    }
    function focusSearch() { field.inputItem.forceActiveFocus() }
    // Catalog has already started the search before opening the page.
    property bool _showingQuery: false
    function showQuery(q) {
        if (q === "")
            return
        _showingQuery = true
        filter = 0
        field.text = q
        debounce.stop()
        _showingQuery = false
    }
    Component.onCompleted: {
        showQuery(initialQuery)
        // телефон: клавиатура — только по касанию поля, а не при каждом входе в раздел
        if (!Theme.mobile)
            Qt.callLater(focusSearch)
    }

    Timer {
        id: debounce
        interval: 350
        onTriggered: Catalog.search(field.text, page.type)
    }
    onTypeChanged: if (!_showingQuery && field.text.trim() !== "") Catalog.search(field.text, page.type)

    SearchField {
        id: field
        Layout.fillWidth: true
        Layout.maximumWidth: 720
        Layout.alignment: Qt.AlignHCenter
        Layout.topMargin: 8
        implicitHeight: 56
        // телефон: коротко — длинная подсказка не помещается в поле
        placeholder: Theme.mobile ? I18n.t("Search") : I18n.t("Track, album, artist, playlist or podcast")
        onTextChanged: if (!page._showingQuery) debounce.restart()
        // Enter — искать сразу, не дожидаясь паузы ввода; Esc — очистить поле
        onAccepted: {
            debounce.stop()
            if (field.text.trim() !== "")
                Catalog.search(field.text, page.type)
        }
        Keys.onEscapePressed: event => {
            if (field.text !== "")
                field.text = ""
            else
                event.accepted = false
        }
    }

    Flow {
        Layout.fillWidth: true
        Layout.maximumWidth: 720
        Layout.alignment: Qt.AlignHCenter
        spacing: 8
        Repeater {
            model: page.filters
            Chip {
                required property var modelData
                required property int index
                text: modelData.text
                selected: page.filter === index
                onClicked: page.filter = index
            }
        }
    }

    // ---- Недавние запросы ----
    Persist.Settings {
        id: history
        location: Persist.StandardPaths.writableLocation(Persist.StandardPaths.AppConfigLocation) + "/search-history.ini"
        category: "Search"
        property string queries: "[]"
    }
    readonly property var recentQueries: {
        try {
            return JSON.parse(history.queries)
        } catch (e) {
            return []   // файл испорчен: начинаем заново
        }
    }
    property string _lastRemembered: ""
    // Поиск идёт по ходу ввода («мад», «мадруг»): дописанный запрос заменяет свой обрывок
    function _remember(query) {
        const q = query.trim()
        if (q === "" || q.indexOf("://") >= 0)
            return
        const same = q.toLowerCase()
        const typed = _lastRemembered.toLowerCase()
        const rest = recentQueries.filter(x => {
            const old = x.toLowerCase()
            return old !== same && !(old === typed && same.startsWith(typed))
        })
        _lastRemembered = q
        history.queries = JSON.stringify([q].concat(rest).slice(0, 10))
    }
    Connections {
        target: Catalog
        function onSearchChanged() { if (Catalog.searchState === "ok") page._remember(Catalog.searchQuery) }
    }
    readonly property bool showRecent: signedIn && field.text === "" && recentQueries.length > 0
    SectionHeader {
        visible: page.showRecent
        text: I18n.t("Recent searches")
        actionText: I18n.t("Clear")
        onAction: history.queries = "[]"
    }
    Flow {
        visible: page.showRecent
        Layout.fillWidth: true
        spacing: 8
        Repeater {
            model: page.showRecent ? page.recentQueries : []
            Chip {
                required property string modelData
                icon: "history"
                text: modelData
                onClicked: {
                    page.showQuery(modelData)
                    Catalog.search(modelData, page.type)
                }
            }
        }
    }

    // ---- Состояния ----
    EmptyState {
        Layout.alignment: Qt.AlignHCenter
        Layout.topMargin: 48
        visible: !page.signedIn || Catalog.searchState === "idle" || Catalog.searchState === "empty" || Catalog.searchState === "error"
        icon: !page.signedIn ? "login" : Catalog.searchState === "empty" ? "search_off"
            : Catalog.searchState === "error" ? "cloud_off" : "travel_explore"
        title: !page.signedIn ? I18n.t("Sign in to search")
             : Catalog.searchState === "empty" ? I18n.t("Nothing found")
             : Catalog.searchState === "error" ? I18n.t("Search didn't respond")
             : I18n.t("What do you want to hear?")
        text: !page.signedIn ? I18n.t("Search works through your Spotify account")
            : Catalog.searchState === "empty" ? I18n.t("Try different wording or another filter")
            : Catalog.searchState === "error" ? I18n.t("Check your connection and try again")
            : I18n.t("Search for tracks, albums, artists, playlists and podcasts. You can also just paste an open.spotify.com link")
        actionText: !page.signedIn ? I18n.t("Sign in") : Catalog.searchState === "error" ? I18n.t("Retry") : ""
        actionIcon: !page.signedIn ? "login" : "refresh"
        onAction: {
            if (!page.signedIn)
                page.router.reset("account")
            else
                Catalog.search(field.text, page.type)
        }
    }
    LoadingIndicator {
        Layout.alignment: Qt.AlignHCenter
        Layout.topMargin: 48
        size: 64
        contained: true
        visible: page.signedIn && Catalog.searchState === "loading"
    }

    // ---- Результаты ----
    ColumnLayout {
        id: results
        Layout.fillWidth: true
        spacing: 24
        visible: page.signedIn && Catalog.searchState === "ok"

        // Лучший результат
        Item {
            id: bestCard
            readonly property var best: Catalog.best
            readonly property var item: best.item ?? ({})
            visible: page.all && best.type !== undefined
            Layout.fillWidth: true
            Layout.preferredHeight: 168

            Rectangle {
                anchors.fill: parent
                radius: Theme.shape.extraLarge
                color: Theme.surfaceContainerHigh
            }
            StateLayer {
                anchors.fill: parent
                radius: Theme.shape.extraLarge
                onClicked: page.openBest()
            }
            RowLayout {
                anchors.fill: parent
                anchors.margins: 20
                spacing: 24
                MorphImage {
                    Layout.preferredWidth: 128
                    Layout.preferredHeight: 128
                    source: bestCard.item.coverLarge || bestCard.item.cover || ""
                    shape: bestCard.best.type === "artist" ? "circle" : "softSquare"
                }
                ColumnLayout {
                    Layout.fillWidth: true
                    spacing: 4
                    Label {
                        text: (({ track: I18n.t("Track"), album: bestCard.item.kind ? I18n.any(bestCard.item.kind) : I18n.t("Album"), artist: I18n.t("Artist"), playlist: I18n.t("Playlist"), show: I18n.t("Podcast") })[bestCard.best.type] ?? "").toUpperCase()
                        type: "labelLarge"
                        color: Theme.primary
                        font.letterSpacing: 1.2
                    }
                    Label {
                        Layout.fillWidth: true
                        text: bestCard.item.title ?? bestCard.item.name ?? ""
                        type: "headlineMedium"
                        weight: 700
                    }
                    Label {
                        Layout.fillWidth: true
                        visible: text !== ""
                        text: bestCard.item.artists || bestCard.item.owner || bestCard.item.publisher
                              || page.followersText(bestCard.item.followers ?? 0)
                              || bestCard.item.genres || ""
                        type: "bodyLarge"
                        color: Theme.fgSurfaceVariant
                    }
                }
                PlayButton {
                    visible: bestCard.best.type === "track"
                    size: 64
                    playing: Player.playing && Player.trackId === (bestCard.item.trackId ?? "-")
                    onClicked: page.openBest()
                }
            }
        }

        // Треки
        SectionHeader {
            visible: Catalog.searchTracks.count > 0 && (page.all || page.type === "tracks")
            text: I18n.t("Tracks")
            actionText: page.all && Catalog.totals.tracks > 5 ? I18n.t("Show all") : ""
            onAction: page.showFilter("tracks")
        }
        ColumnLayout {
            Layout.fillWidth: true
            Layout.topMargin: -12
            visible: page.all || page.type === "tracks"
            spacing: 0
            Repeater {
                model: Catalog.searchTracks
                TrackRow {
                    required property int index
                    required property var model
                    visible: !page.all || index < 5
                    Layout.fillWidth: true
                    trackId: model.trackId
                    title: model.title
                    version: model.version
                    artists: model.artists
                    artistRefs: model.artistRefs
                    albumId: model.albumId
                    album: model.album
                    cover: model.cover
                    durationMs: model.durationMs
                    explicit: model.explicit
                    available: model.available
                    liked: Library.likesRevision >= 0 && Library.isLiked(model.trackId)
                    current: model.trackId === Player.trackId
                    onActivated: Player.playFrom(Catalog.searchTracks, index)
                    onLikeClicked: Library.toggleLike(Catalog.searchTracks.get(index))
                    track: Catalog.searchTracks.get(index)
                }
            }
        }

        // Исполнители
        SectionHeader {
            visible: Catalog.searchArtists.count > 0 && (page.all || page.type === "artists")
            text: I18n.t("Artists")
            actionText: page.all && Catalog.totals.artists > page.perRow ? I18n.t("Show all") : ""
            onAction: page.showFilter("artists")
        }
        Flow {
            Layout.fillWidth: true
            visible: page.all || page.type === "artists"
            spacing: page.tileGap
            Repeater {
                model: Catalog.searchArtists
                MediaTile {
                    required property int index
                    required property var model
                    visible: !page.all || index < page.perRow
                    size: Theme.mobile ? page.tileSize : 148
                    round: true
                    placeholderIcon: "person"
                    cover: model.cover
                    title: model.name
                    onClicked: Catalog.openArtist(model.artistId)
                }
            }
        }

        // Альбомы
        SectionHeader {
            visible: Catalog.searchAlbums.count > 0 && (page.all || page.type === "albums")
            text: I18n.t("Albums")
            actionText: page.all && Catalog.totals.albums > page.perRow ? I18n.t("Show all") : ""
            onAction: page.showFilter("albums")
        }
        Flow {
            Layout.fillWidth: true
            visible: page.all || page.type === "albums"
            spacing: page.tileGap
            Repeater {
                model: Catalog.searchAlbums
                MediaTile {
                    required property int index
                    required property var model
                    visible: !page.all || index < page.perRow
                    size: page.tileSize
                    cover: model.cover
                    title: model.title
                    subtitle: [model.artists, model.year || ""].filter(x => x).join(" · ")
                    explicit: model.explicit
                    onClicked: Catalog.openAlbum(model.albumId)
                }
            }
        }

        // Плейлисты
        SectionHeader {
            visible: Catalog.searchPlaylists.count > 0 && (page.all || page.type === "playlists")
            text: I18n.t("Playlists")
            actionText: page.all && Catalog.totals.playlists > page.perRow ? I18n.t("Show all") : ""
            onAction: page.showFilter("playlists")
        }
        Flow {
            Layout.fillWidth: true
            visible: page.all || page.type === "playlists"
            spacing: page.tileGap
            Repeater {
                model: Catalog.searchPlaylists
                MediaTile {
                    required property int index
                    required property var model
                    visible: !page.all || index < page.perRow
                    size: page.tileSize
                    placeholderIcon: "queue_music"
                    cover: model.cover
                    title: model.title
                    subtitle: model.owner
                    onClicked: {
                        const p = Catalog.searchPlaylists.get(index)
                        Catalog.openPlaylist({ playlistId: p.playlistId, title: p.title, cover: p.cover })
                    }
                }
            }
        }

        // Подкасты
        SectionHeader {
            visible: page.showsModel !== null && page.showsModel.count > 0 && (page.all || page.type === "shows")
            text: I18n.t("Podcasts")
            actionText: page.all && (Catalog.totals.shows ?? 0) > page.perRow ? I18n.t("Show all") : ""
            onAction: page.showFilter("shows")
        }
        Flow {
            Layout.fillWidth: true
            visible: page.all || page.type === "shows"
            spacing: page.tileGap
            Repeater {
                model: page.showsModel
                MediaTile {
                    required property int index
                    required property var model
                    visible: !page.all || index < page.perRow
                    size: page.tileSize
                    placeholderIcon: "podcasts"
                    cover: model.cover
                    title: model.name
                    subtitle: model.publisher
                    explicit: model.explicit
                    onClicked: Catalog.openShow(model.showId)
                }
            }
        }

        // Выпуски
        SectionHeader {
            visible: page.episodesModel !== null && page.episodesModel.count > 0 && (page.all || page.type === "episodes")
            text: I18n.t("Episodes")
            actionText: page.all && (Catalog.totals.episodes ?? 0) > 3 ? I18n.t("Show all") : ""
            onAction: page.showFilter("episodes")
        }
        ColumnLayout {
            Layout.fillWidth: true
            Layout.topMargin: -12
            visible: page.all || page.type === "episodes"
            spacing: 0
            Repeater {
                model: page.episodesModel
                EpisodeRow {
                    required property int index
                    visible: !page.all || index < 3
                    Layout.fillWidth: true
                    compact: true
                    episode: page.episodesModel.get(index)
                }
            }
        }
    }

    function openBest() {
        const b = Catalog.best
        if (!b.type)
            return
        if (b.type === "artist") Catalog.openArtist(b.item.artistId)
        else if (b.type === "album") Catalog.openAlbum(b.item.albumId)
        else if (b.type === "playlist") Catalog.openPlaylist({ playlistId: b.item.playlistId, title: b.item.title, cover: b.item.cover })
        else if (b.type === "show") Catalog.openShow(b.item.showId)
        else if (b.type === "track") {
            const row = Catalog.searchTracks.find("trackId", b.item.trackId)
            if (row >= 0) Player.playFrom(Catalog.searchTracks, row)
        }
    }
}
