import QtQuick
import QtQuick.Layouts
import Md3
import Materialfy.Core
import ".."

// Профиль пользователя: аватар, имя, подписчики, публичные плейлисты.
Page {
    id: page

    property string userId
    readonly property QtObject user: Catalog.user(userId)
    readonly property var info: user ? user.info : ({})
    readonly property bool own: userId !== "" && userId === (Auth.account?.id ?? "")
    readonly property bool loaded: user !== null && !user.loading && user.errorText === ""
    property bool allPlaylists: false

    title: info.name ?? ""
    showHeader: false
    readonly property bool heroTitle: true     // имя — в шапке; в верхней панели — после прокрутки

    underlay: HeroShapes {
        width: page.width
        active: page.visible && !Theme.mobile
        headerHeight: hero.height + 24
        scroll: page.flickable.contentY
        contentX: page.sideMargin - 16
        contentWidth: page.width - 2 * contentX
        seed: page.info.name ?? ""
        shapesOpacity: 0.6
    }

    // ---- Шапка ----
    Item {
        id: hero
        visible: page.loaded
        Layout.fillWidth: true
        Layout.preferredHeight: heroRow.implicitHeight + 32

        GridLayout {
            id: heroRow
            anchors.left: parent.left
            anchors.right: parent.right
            anchors.verticalCenter: parent.verticalCenter
            columns: Theme.mobile ? 1 : 2
            rowSpacing: 16
            columnSpacing: page.width < 560 ? 20 : 32

            Avatar {
                size: Theme.mobile ? 136 : page.width < 560 ? 104 : 144
                name: page.info.name ?? ""
                source: page.info.avatar ?? ""
            }
            ColumnLayout {
                Layout.fillWidth: true
                spacing: 4
                Label { text: I18n.t("PROFILE"); type: "labelLarge"; color: Theme.primary; font.letterSpacing: 1.2 }
                Label {
                    Layout.fillWidth: true
                    text: (page.info.name ?? "") + (page.own ? I18n.t(" (you)") : "")
                    type: page.width > 760 ? "displayMedium" : page.width < 560 ? "headlineMedium" : "displaySmall"
                    weight: 700
                    wrapMode: Text.WordWrap
                    maximumLineCount: 2
                }
                Label {
                    visible: (page.info.followers ?? 0) > 0
                    Layout.fillWidth: true
                    text: I18n.nCompact(page.info.followers ?? 0, "{0} follower", "{0} followers")
                    type: "bodyLarge"
                    color: Theme.fgSurfaceVariant
                }
            }
        }
    }

    LoadingIndicator {
        Layout.alignment: Qt.AlignHCenter
        Layout.topMargin: 48
        size: 64
        contained: true
        visible: page.user !== null && page.user.loading
    }
    EmptyState {
        Layout.alignment: Qt.AlignHCenter
        Layout.topMargin: 48
        visible: page.user !== null && page.user.errorText !== ""
        icon: "person_off"
        title: I18n.t("Couldn't load profile")
        text: page.user ? page.user.errorText : ""
    }
    EmptyState {
        Layout.alignment: Qt.AlignHCenter
        Layout.topMargin: 48
        visible: page.loaded && page.user.playlists.count === 0
        icon: "queue_music"
        title: I18n.t("No public playlists")
    }

    // ---- Публичные плейлисты ----
    SectionHeader {
        visible: page.loaded && page.user.playlists.count > 0
        text: I18n.t("Public playlists")
        actionText: visible && page.user.playlists.count > tilesPerRow.value * 2 ? (page.allPlaylists ? I18n.t("Show less") : I18n.t("All")) : ""
        onAction: page.allPlaylists = !page.allPlaylists
    }
    QtObject {
        id: tilesPerRow
        // как на странице исполнителя: на телефоне две колонки во всю ширину
        readonly property real gap: Theme.mobile ? 16 : 20
        readonly property real room: page.width - 2 * page.sideMargin + gap
        readonly property int value: Theme.mobile ? Math.max(2, Math.floor(room / (140 + gap))) : Math.max(1, Math.floor(room / (168 + gap)))
        readonly property real tile: Theme.mobile ? Math.floor((room - value * gap) / value) : 168
    }
    // скрытые за «Все» плитки не создаются
    Flow {
        Layout.fillWidth: true
        spacing: tilesPerRow.gap
        Repeater {
            model: page.user ? page.user.playlists : null
            Loader {
                id: slot
                required property int index
                required property var model
                active: page.allPlaylists || index < tilesPerRow.value * 2
                visible: active
                sourceComponent: MediaTile {
                    size: tilesPerRow.tile
                    placeholderIcon: "queue_music"
                    cover: slot.model.cover
                    title: slot.model.title
                    showPlay: true
                    playing: Player.playing && Player.contextUri === slot.model.uri
                    onPlayClicked: Player.contextUri === slot.model.uri ? Player.togglePlay() : Player.playContext(slot.model.uri, "")
                    onClicked: Catalog.openPlaylist({ playlistId: slot.model.playlistId, title: slot.model.title, cover: slot.model.cover })
                }
            }
        }
    }
}
