import QtCore
import QtQuick
import QtQuick.Layouts
import Md3
import Materialfy.Core

// «Итоги года» Spotify во весь экран, как в приложении телефона: лента вверх-вниз, у каждой истории свой цвет, фон и
// отрывок песни. Тексты, числа и порядок — от Spotify (Social.wrapped), фон рисует wrappedglow.frag, шрифт — свой.
Item {
    id: root

    readonly property var pages: Social.wrapped ?? []
    property bool open: false
    property bool muted: false
    property bool _resume: false
    readonly property var current: feed.currentItem?.view ?? null
    readonly property var song: current?.song ?? {}
    readonly property bool instant: Theme.reducedMotion === true

    function show(from) {
        _resume = Player.playing
        if (_resume)
            Player.togglePlay()
        feed.model = pages.length
        feed.positionViewAtIndex(from ?? 0, ListView.Beginning)
        feed.currentIndex = from ?? 0
        open = true
        BackStack.push(root)
        forceActiveFocus()
        hint.moved = (from ?? 0) > 0
        _play()
    }
    function close() {
        open = false
        BackStack.pop(root)
        feed.model = 0
        Social.playPreview("")
        if (_resume && !Player.playing)
            Player.togglePlay()
        _resume = false
    }
    Component.onDestruction: BackStack.pop(root)
    function step(by) {
        if (by > 0 && current?.advance())
            return
        const to = feed.currentIndex + by
        if (to >= feed.count) return close()
        if (to >= 0) feed.currentIndex = to
    }
    function _play() { Social.playPreview(open && !muted && current?.kind !== "video" ? (song.url ?? "") : "") }
    onMutedChanged: _play()
    onSongChanged: _play()

    visible: opacity > 0
    opacity: open ? 1 : 0
    Behavior on opacity { NumberAnimation { duration: root.instant ? 0 : 200 } }
    focus: open
    Keys.onPressed: event => {
        if (event.key === Qt.Key_Escape || event.key === Qt.Key_Back) close()
        else if (event.key === Qt.Key_Down || event.key === Qt.Key_Space || event.key === Qt.Key_Return || event.key === Qt.Key_PageDown) step(1)
        else if (event.key === Qt.Key_Up || event.key === Qt.Key_PageUp) step(-1)
        else if (event.key === Qt.Key_Right) { if (!current?.sideStep(1)) step(1) }
        else if (event.key === Qt.Key_Left) { if (!current?.sideStep(-1)) step(-1) }
        else if (event.key === Qt.Key_M) muted = !muted
        else return
        event.accepted = true
    }

    Rectangle { anchors.fill: parent; color: "#1F1F1F" }
    ListView {
        id: feed
        anchors.fill: parent
        clip: true
        snapMode: ListView.SnapOneItem
        highlightRangeMode: ListView.StrictlyEnforceRange
        preferredHighlightBegin: 0
        preferredHighlightEnd: height
        highlightMoveDuration: root.instant ? 0 : 420
        boundsBehavior: Flickable.StopAtBounds
        // история начинается заново, когда к ней вернулись: за краем её не держим
        cacheBuffer: 0
        interactive: !(root.current?.locked ?? false)
        onCurrentIndexChanged: if (currentIndex > 0) hint.moved = true
        delegate: Item {
            required property int index
            readonly property alias view: view
            width: feed.width
            height: feed.height
            WrappedPage {
                id: view
                anchors.fill: parent
                page: root.pages[parent.index] ?? {}
                active: root.open && parent.ListView.isCurrentItem
                instant: root.instant
                muted: root.muted
                onNext: root.step(1)
                onPrevious: root.step(-1)
                onClosed: root.close()
                onMuteAsked: root.muted = !root.muted
                onShareAsked: root.share()
                onSongAsked: url => { if (!root.muted) Social.playPreview(url) }
            }
        }
        // колесо: одна прокрутка — одна история
        WheelHandler {
            id: wheel
            property real turned: 0
            onWheel: event => {
                turned += event.angleDelta.y
                if (Math.abs(turned) < 120 || pause.running) return
                root.step(turned < 0 ? 1 : -1)
                turned = 0
                pause.start()
            }
        }
    }

    Timer { id: pause; interval: 450; onTriggered: wheel.turned = 0 }

    // первая история учит жесту
    Rectangle {
        id: hint
        property bool moved: false
        anchors.fill: parent
        color: "#B0000000"
        visible: opacity > 0
        opacity: root.open && !moved && (root.current?.settled ?? false) && wait.done ? 1 : 0
        Behavior on opacity { NumberAnimation { duration: 300 } }
        Timer { id: wait; property bool done: false; interval: 2500; running: root.open && !hint.moved && (root.current?.settled ?? false); onRunningChanged: if (!running && hint.moved) done = false; onTriggered: done = true }
        ColumnLayout {
            anchors.horizontalCenter: parent.horizontalCenter
            y: parent.height * 0.58
            spacing: 12
            Icon {
                id: finger
                Layout.alignment: Qt.AlignHCenter
                name: "touch_app"
                size: 56
                color: "white"
                transform: Translate { id: lift }
                SequentialAnimation {
                    running: hint.visible && !root.instant
                    loops: Animation.Infinite
                    NumberAnimation { target: lift; property: "y"; from: 24; to: -36; duration: 900; easing.type: Easing.InOutCubic }
                    PauseAnimation { duration: 400 }
                }
            }
            Label { text: I18n.t("Swipe up for more"); type: "titleMedium"; weight: 700; color: "white" }
        }
    }

    // шапка: назад, что звучит, звук
    Item {
        visible: root.current?.kind !== "video" || !Theme.mobile || (root.current?.videoFailed ?? false)
        anchors { left: parent.left; right: parent.right; top: parent.top; margins: 12; topMargin: 12 + Theme.safeTop }
        height: 48
        Rectangle {
            width: 48
            height: 48
            radius: 24
            color: "#59000000"
            IconButton { anchors.centerIn: parent; icon: "arrow_back"; iconColor: "white"; Accessible.name: I18n.t("Close"); onClicked: root.close() }
        }
        Rectangle {
            anchors.centerIn: parent
            visible: (root.song.title ?? "") !== ""
            width: Math.min(parent.width - 128, playing.implicitWidth + 32)
            height: 36
            radius: 18
            color: "#59000000"
            Label { id: playing; anchors.centerIn: parent; width: Math.min(implicitWidth, parent.width - 24); fade: true; text: root.song.title + " • " + root.song.artist; type: "labelLarge"; weight: 600; color: "white" }
        }
        Rectangle {
            anchors.right: parent.right
            width: 48
            height: 48
            radius: 24
            color: "#59000000"
            IconButton { anchors.centerIn: parent; icon: root.muted ? "volume_off" : "volume_up"; iconColor: "white"; Accessible.name: root.muted ? I18n.t("Unmute") : I18n.t("Mute"); onClicked: root.muted = !root.muted }
        }
    }

    // снимок самой истории, без кнопок
    function share() {
        const page = current.page
        const folder = StandardPaths.writableLocation(Theme.mobile ? StandardPaths.CacheLocation : StandardPaths.PicturesLocation)
        const path = decodeURIComponent(folder.toString().replace(/^file:\/\/(\/(?=[A-Za-z]:))?/, "")) + "/materialfy-" + (page.id || "wrapped") + (page.kind === "summary" ? "-" + (current.card + 1) : "") + ".png"
        current.canvas.grabToImage(result => {
            if (!result.saveToFile(path))
                notice.show(I18n.t("Couldn't save the picture"))
            else if (Theme.mobile)
                MobileShell.shareImage(path)
            else
                notice.show(I18n.t("Saved to {0}", path))
        })
    }
    Snackbar { id: notice; anchors.fill: parent; z: 6 }
}
