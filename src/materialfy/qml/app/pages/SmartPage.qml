import QtQuick
import Md3
import Materialfy.Core
import ".."

// Умные плейлисты: сверху — сохранённые, ниже — треки открытого, собранные по его правилам.
TrackListPage {
    id: page

    readonly property bool signedIn: Auth.state === "signedIn"
    readonly property var current: SmartPlaylists.playlists.find(p => p.id === SmartPlaylists.current) ?? null

    title: current?.name ?? I18n.t("Smart playlists")
    overline: I18n.t("SMART PLAYLIST")
    heroIcon: "auto_awesome"
    heroShape: "clover4"
    subtitle: current ? I18n.n(SmartPlaylists.tracks.count, "{0} track", "{0} tracks") : I18n.t("Rules over your Liked Songs")
    model: signedIn && current ? SmartPlaylists.tracks : null
    showPlayButtons: current !== null
    emptyIcon: "auto_awesome"
    emptyTitle: !signedIn ? I18n.t("Sign in to see your Liked Songs") : current ? I18n.t("No liked song fits these rules") : I18n.t("No smart playlists yet")
    emptyText: signedIn && !current ? I18n.t("For example, songs you liked and haven’t played for 90 days") : ""
    emptyActionText: signedIn && !current ? I18n.t("New smart playlist") : ""
    emptyActionIcon: "add"
    onEmptyAction: dialog.open()

    headerExtra: Row {
        spacing: 4
        IconButton { visible: page.current !== null; icon: "edit"; size: "m"; Accessible.name: I18n.t("Edit"); onClicked: dialog.open(page.current) }
        IconButton {
            visible: page.current !== null
            icon: "delete"
            size: "m"
            Accessible.name: I18n.t("Delete playlist")
            onClicked: {
                const gone = page.current
                if (SmartPlaylists.remove(gone.id))
                    page.Window.window?.notify(I18n.t("Playlist deleted"), I18n.t("Undo"), () => SmartPlaylists.save(gone))
            }
        }
    }

    heroNote: Flow {
        spacing: 8
        Repeater {
            model: SmartPlaylists.playlists
            Chip {
                required property var modelData
                text: modelData.name
                selected: modelData.id === SmartPlaylists.current
                onClicked: SmartPlaylists.open(modelData.id)
            }
        }
        Chip { visible: page.current !== null; text: I18n.t("New smart playlist"); icon: "add"; onClicked: dialog.open() }
    }

    SmartPlaylistDialog { id: dialog; z: 10 }
}
