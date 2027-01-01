import QtQuick
import Materialfy.Core

// Таймер сна, как в телефоне: пауза через N минут или в конце текущего трека. Один на окно (win.sleepTimer),
// пункты — в меню трека; между запусками не запоминается.
QtObject {
    id: root

    // момент паузы, мс эпохи; 0 — по минутам не ждём
    property double endsAt: 0
    property bool endOfTrack: false
    readonly property bool active: endsAt > 0 || endOfTrack
    property bool _wasPlaying: false
    property string _trackId: ""

    // минут до паузы, с округлением вверх (для подписи в меню)
    function minutesLeft() { return Math.max(1, Math.ceil((endsAt - Date.now()) / 60000)) }
    function start(minutes) {
        endOfTrack = false
        endsAt = Date.now() + minutes * 60000
        _wasPlaying = Player.playing
    }
    function stopAfterTrack() {
        endsAt = 0
        _trackId = Player.trackId
        endOfTrack = true
    }
    function cancel() {
        endsAt = 0
        endOfTrack = false
    }
    function _fire() {
        cancel()
        Player.pause()
    }

    property Connections _player: Connections {
        target: Player
        enabled: root.active
        // Время проверяем по позиции плеера, а не таймером: таймеры QML идут от отрисовки, и в телефоне
        // с выключенным экраном музыка играла бы дальше
        function onPositionChanged() {
            if (!Player.playing)
                return
            if (root.endsAt > 0) {
                if (Date.now() >= root.endsAt)
                    root._fire()
                return
            }
            // пауза за полсекунды до конца, чтобы следующий трек не успел зазвучать; смена трека — запасной путь
            if (Player.trackId === root._trackId && Player.durationMs > 0 && Player.durationMs - Player.positionMs < 500)
                root._fire()
        }
        // время вышло на паузе: включённая потом музыка не должна сразу остановиться
        function onStateChanged() {
            if (Player.playing && !root._wasPlaying && root.endsAt > 0 && Date.now() >= root.endsAt)
                root.cancel()
            root._wasPlaying = Player.playing
        }
        function onTrackChanged() {
            if (root.endOfTrack && Player.trackId !== root._trackId)
                root._fire()
        }
    }
}
