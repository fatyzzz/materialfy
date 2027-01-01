import QtQuick
import Materialfy.Core

// Плеер ↔ уведомление, экран блокировки и гарнитура Android (MobileShell). Без окна: стоит и в MobileMain,
// и в Headless.qml, где музыка играет без экрана приложения.
Item {
    id: root
    visible: false

    signal backRequested()

    // сердце в карточке плеера системы — как на мини-плеере
    readonly property bool _mediaLiked: Library.savedRevision >= 0 && Player.uri !== "" && Library.isSaved(Player.uri)
    on_MediaLikedChanged: MobileShell.setMediaLiked(_mediaLiked)
    function syncMedia() {
        const cover = Player.coverFile !== "" ? Player.coverFile : (Player.coverLarge !== "" ? Player.coverLarge : Player.cover)
        MobileShell.updateMedia(Player.title, Player.artist, Player.album, cover, Player.durationMs, Player.positionMs,
                                Player.playing, Player.hasTrack, Player.hasTrack, Player.hasTrack, Player.isLocal === true,
                                Player.playing && !Player.narrating && !Player.buffering)
    }
    // Играет другое устройство: кнопки громкости телефона меняют его громкость
    function _syncRemoteVolume() {
        MobileShell.setRemoteVolume(Player.remote === true ? Math.round(Player.volume * 100) : -1, Player.canSetVolume !== false)
    }
    // Сигналы плеера приходят пачкой (трек, состояние, позиция) — одно обновление на пачку. Qt.callLater, а не
    // Timer: таймеры QML идут от отрисовки и в фоне (окно не показано) не срабатывают — уведомление застывало
    function _queueMediaSync() { Qt.callLater(root.syncMedia) }
    Connections {
        target: Player
        function onTrackChanged() {
            root._queueMediaSync()
            root._askMediaCanvas()
            root._tryResume()
        }
        function onStateChanged() {
            root._queueMediaSync()
            root._catchUp()
        }
        function onCoverFileChanged() { root._queueMediaSync() }
        function onDeviceChanged() {
            root._queueMediaSync()
            root._syncRemoteVolume()
        }
        function onVolumeChanged() { root._syncRemoteVolume() }
        // позицию система продолжает сама; обновляем после перемотки (скачок больше 2 с от ожидаемой)
        // и когда длительность пришла позже трека (без неё у карточки плеера нет полоски)
        property real _at: 0
        property real _pos: 0
        property int _duration: 0
        function onPositionChanged() {
            const now = Date.now()
            const expected = _pos + (Player.playing && !Player.narrating && !Player.buffering ? now - _at : 0)
            if (Math.abs(Player.positionMs - expected) > 2000 || Player.durationMs !== _duration)
                root._queueMediaSync()
            _at = now
            _pos = Player.positionMs
            _duration = Player.durationMs
        }
    }
    Connections {
        target: MobileShell
        function onMediaCommand(command, arg) {
            switch (command) {
            case "play": Player.play(); break
            case "pause": root._resumeAt = -1; Player.pause(); break
            case "toggle": Player.togglePlay(); break
            case "next": Player.next(); break
            case "previous": Player.previous(); break
            case "seek": Player.seekMs(arg); break
            case "volume": Player.volume = arg / 100; break
            case "stop": Player.pause(); break
            case "back": root.backRequested(); break     // «Назад» системы (MaterialfyActivity)
            case "like": if (Player.uri !== "") Library.toggleSaved(Player.uri); break   // сердце карточки плеера
            }
        }
    }

    // Фон уведомления «Canvas»: ссылку на видео трека спрашиваем только в этом режиме, кадр берёт Java-часть
    readonly property bool _canvasBackground: MobileShell.android && MobileShell.mediaBackground === "canvas"
    property string _canvasFor: ""
    on_CanvasBackgroundChanged: { _canvasFor = ""; _askMediaCanvas() }
    function _askMediaCanvas() {
        const id = _canvasBackground && !Player.isEpisode ? Player.trackId : ""
        if (id === _canvasFor)
            return
        _canvasFor = id
        MobileShell.setMediaCanvas("")
        if (id !== "")
            Catalog.requestCanvas(id)
    }
    Connections {
        target: root._canvasBackground ? Catalog : null
        function onCanvasReady(trackId, url) {
            if (trackId === root._canvasFor)
                MobileShell.setMediaCanvas(url)
        }
    }

    // ---- Продолжить после запуска (Android: LastPlayed) ----
    // Процесс подняли ради музыки: ждём сохранённый трек и готовый движок, играем. Сохранённая сессия пишется
    // раз в 30 с, поэтому точную позицию, если Android её знает, ставим, когда трек заиграл
    property real _resumeAt: -1
    property real _seekAfterResume: 0
    function _tryResume() {
        if (_resumeAt < 0 || !Player.hasTrack || Auth.playbackState !== "ready")
            return
        const at = _resumeAt
        _resumeAt = -1
        if (Player.playing)
            return
        _seekAfterResume = at
        Player.play()
    }
    function _catchUp() {
        if (_seekAfterResume <= 0 || !Player.playing || Player.buffering)
            return
        const at = _seekAfterResume
        _seekAfterResume = 0
        if (at < Player.durationMs && Math.abs(at - Player.positionMs) > 3000)
            Player.seekMs(at)
    }
    Connections {
        target: Auth
        function onPlaybackChanged() { root._tryResume() }
    }
    Component.onCompleted: {
        MobileShell.setMediaLiked(_mediaLiked)
        _resumeAt = MobileShell.takeResume()
        _tryResume()
    }
}
