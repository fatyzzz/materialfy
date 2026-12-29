import QtQuick
import Md3
import Materialfy.Core

// «Видео / Аудио» у песни с клипом. Клип идёт здесь (ClipView), в официальном приложении на устройстве Connect
// (очередь и место те же) или в браузере, «Аудио» возвращает песню.
Item {
    id: root

    property bool iconOnly: false
    property bool live: false              // экран открыт
    property string videoUrl: ""           // клип текущей песни в Spotify, "" — нет
    // меню во всё окно: его кладёт экран, на котором стоит кнопка
    required property var menu
    required property var clip             // ClipView того же экрана

    readonly property bool watching: Player.videoMode === "video"
    readonly property bool remote: Player.remote === true
    // на другом устройстве о клипе знает само устройство
    readonly property bool shown: Player.hasTrack && !Player.isEpisode && (remote ? Player.videoMode !== "" : videoUrl !== "")

    readonly property bool _canAsk: live && !remote && Player.trackId !== "" && !Player.isEpisode
    function _ask() {
        videoUrl = ""
        if (_canAsk)
            Catalog.requestVideo(Player.trackId)
    }
    on_CanAskChanged: _ask()
    Connections {
        target: Player
        function onTrackChanged() { root._ask() }
    }
    Connections {
        target: Catalog
        function onVideoReady(trackId, url) {
            if (root._canAsk && trackId === Player.trackId)
                root.videoUrl = url
        }
    }

    function _items() {
        const list = [{ id: "here", text: I18n.t("Watch here"), icon: "play_arrow" }]
        const m = Devices.devices
        for (let i = 0; m && i < m.count; ++i) {
            const d = m.get(i)
            const kind = (d.type ?? "").toLowerCase().replace(/[_\s-]/g, "")
            // приёмники из локальной сети и колонки клип не покажут
            if (!d.isThisComputer && !d.isRestricted && d.source === "api" && ["tv", "computer", "smartphone", "tablet", "gameconsole"].includes(kind))
                list.push({ id: "device:" + d.id, text: I18n.t("Watch on {0}", d.name), icon: kind === "gameconsole" ? "sports_esports" : kind })
        }
        list.push({ separator: true })
        list.push({ id: "browser", text: I18n.t("Watch in the browser"), icon: "open_in_new" })
        return list
    }
    function activate() {
        if (remote) {
            Player.setVideo(!watching)
            return
        }
        Devices.refresh()
        const p = root.mapToItem(null, 0, 0)
        menu.open(_items(), p, Qt.size(root.width, root.height))
    }
    Connections {
        target: root.menu
        function onTriggered(id, item) {
            if (id.startsWith("device:")) {
                Player.playVideoOn(id.slice(7))
            } else if (id === "here" && root.videoUrl !== "") {
                root.clip.watch(root.videoUrl, Player.title)
            } else if (id === "browser" && root.videoUrl !== "") {
                if (Player.playing)
                    Player.togglePlay()
                Qt.openUrlExternally(root.videoUrl)
            }
        }
    }

    visible: shown
    implicitWidth: iconOnly ? small.implicitWidth : wide.implicitWidth
    implicitHeight: iconOnly ? small.implicitHeight : wide.implicitHeight

    readonly property string label: watching ? I18n.t("Audio") : I18n.t("Video")
    readonly property string icon: watching ? "music_note" : "tv"
    Button {
        id: wide
        visible: !root.iconOnly
        style: "tonal"
        text: root.label
        icon: root.icon
        onClicked: root.activate()
    }
    IconButton {
        id: small
        visible: root.iconOnly
        style: "tonal"
        icon: root.icon
        Accessible.name: root.label
        onClicked: root.activate()
    }
}
