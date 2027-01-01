import QtQuick
import QtQuick.Layouts
import Md3
import Materialfy.Core

// Строка очереди: место под ручку перетаскивания (ручка — только в «Далее в очереди» на этом компьютере,
// видна при наведении) · обложка · название/исполнители · длительность 36 px (при наведении — меню).
Item {
    id: root

    property var track: ({})              // строка Player.queue (QUEUE_KEYS)
    property bool current: false
    property bool draggable: false
    // строку можно убрать из очереди: свайп влево на телефоне, Delete на клавиатуре (QueueView)
    property bool removable: false
    // место под ручку: только когда очередь вообще можно переставлять — иначе пустые 32 px слева у каждой строки
    property bool reserveHandle: true
    property bool dragging: false
    property bool compact: false
    // на телефоне ручка и «⋯» видны всегда: наведения нет
    readonly property bool hovered: rowHover.hovered || Theme.mobile

    signal activated()
    signal removed()
    signal dragStarted()
    signal dragMoved(real dy)
    signal dragFinished()

    implicitHeight: Theme.trackRowHeight(compact)
    implicitWidth: 300

    function openMenu(item, x, y) {
        const p = item.mapToItem(null, x, y)
        Catalog.requestTrackMenu(track, p.x, p.y)
    }
    function openMenuAt(button) {   // у кнопки «⋯»
        const p = button.mapToItem(null, 0, 0)
        Catalog.requestTrackMenuAt(track, p.x, p.y, button.width, button.height)
    }
    function _time(ms) {
        const s = Math.round((ms ?? 0) / 1000)
        if (s >= 3600)
            return Math.floor(s / 3600) + ":" + String(Math.floor(s / 60) % 60).padStart(2, "0") + ":" + String(s % 60).padStart(2, "0")
        return Math.floor(s / 60) + ":" + String(s % 60).padStart(2, "0")
    }

    // ---- Телефон: свайп влево — убрать из очереди (зеркально свайпу «в очередь» в TrackRow) ----
    property real _swipeX: 0
    readonly property real _removeAt: 88
    readonly property bool _removeArmed: _swipeX <= -_removeAt
    on_RemoveArmedChanged: if (removeSwipe.active) MobileShell.haptic()
    NumberAnimation {
        id: swipeBack
        target: root; property: "_swipeX"; to: 0
        duration: Theme.motion.spatialDefault
        easing.type: Easing.BezierSpline; easing.bezierCurve: Theme.motion.emphasizedDecelerate
    }
    Rectangle {
        visible: root._swipeX < 0
        anchors.right: parent.right
        height: parent.height
        width: -root._swipeX
        clip: true
        radius: Theme.shape.large
        color: root._removeArmed ? Theme.errorContainer : Theme.surfaceContainerHighest
        Behavior on color { ColorAnimation { duration: Theme.motion.effectsFast } }
        Icon {
            anchors.verticalCenter: parent.verticalCenter
            x: parent.width - size - Math.min(24, Math.max(8, (parent.width - size) / 2))
            name: "remove_circle"
            size: 24
            color: root._removeArmed ? Theme.fgErrorContainer : Theme.fgSurfaceVariant
        }
    }

    Rectangle {
        id: bg
        anchors.fill: parent
        transform: Translate { x: root._swipeX }
        radius: Theme.shape.large
        color: root.dragging ? Theme.surfaceContainerHighest
             : root.current ? Qt.alpha(Theme.primary, 0.12) : "transparent"
        Behavior on color { enabled: !Theme.transitioning; ColorAnimation { duration: Theme.motion.effectsDefault } }
    }
    Elevation { target: bg; level: root.dragging ? 3 : 0 }

    // под содержимым: клик по строке — перейти к ней
    StateLayer {
        anchors.fill: parent
        radius: Theme.shape.large
        dragged: root.dragging
        onClicked: root.activated()
        onPressAndHold: mouse => {
            if (Theme.mobile) {
                MobileShell.haptic()
                root.openMenu(root, mouse.x, mouse.y)
            }
            else
                mouse.accepted = false
        }
    }

    RowLayout {
        anchors.fill: parent
        transform: Translate { x: root._swipeX }
        anchors.leftMargin: root.reserveHandle ? 2 : 10
        anchors.rightMargin: 10
        spacing: 10
        opacity: (root.track.available ?? true) ? 1 : Theme.stateLayer.disabledContent

        Item {
            id: handle
            visible: root.reserveHandle
            Layout.preferredWidth: 22
            Layout.fillHeight: true
            Icon {
                anchors.centerIn: parent
                name: "drag_indicator"
                size: 20
                color: root.dragging ? Theme.primary : handleHover.hovered ? Theme.fgSurface : Theme.fgSurfaceVariant
                visible: root.draggable
                opacity: root.hovered || root.dragging || root.activeFocus ? 1 : 0
                Behavior on opacity { NumberAnimation { duration: Theme.motion.effectsFast } }
            }
            HoverHandler { id: handleHover; enabled: root.draggable; cursorShape: root.dragging ? Qt.ClosedHandCursor : Qt.OpenHandCursor }
            DragHandler {
                enabled: root.draggable
                target: null
                xAxis.enabled: false
                grabPermissions: PointerHandler.CanTakeOverFromAnything
                onActiveChanged: active ? root.dragStarted() : root.dragFinished()
                onTranslationChanged: if (active) root.dragMoved(translation.y)
            }
        }

        MorphImage {
            readonly property real side: root.compact ? 40 : 48
            Layout.preferredWidth: side
            Layout.preferredHeight: side
            source: root.track.cover ?? ""
            fallbackKind: (root.track.album ?? "") !== "" ? "album" : "track"
            fallbackArtist: (root.track.artists ?? "").split(", ")[0]
            fallbackTitle: (root.track.album ?? "") !== "" ? root.track.album : (root.track.title ?? "")
            shape: root.current ? "cookie9" : "softSquare"
        }

        ColumnLayout {
            Layout.fillWidth: true
            spacing: 0
            RowLayout {
                Layout.fillWidth: true
                spacing: 6
                Label {
                    // сжимается до ширины строки (иначе длинное название выталкивает длительность за край)
                    Layout.fillWidth: true
                    Layout.maximumWidth: Math.ceil(implicitWidth)
                    text: root.track.title ?? ""
                    type: "bodyLarge"
                    weight: 500
                    color: root.current ? Theme.primary : Theme.fgSurface
                    Behavior on color { enabled: !Theme.transitioning; ColorAnimation { duration: Theme.motion.effectsDefault } }
                }
                Rectangle {
                    visible: root.track.explicit === true
                    implicitWidth: Math.max(16, Theme.type.labelSmall.size + 5)
                    implicitHeight: Math.max(16, Theme.type.labelSmall.line)
                    radius: 4
                    color: Theme.surfaceContainerHighest
                    Label { anchors.centerIn: parent; text: "E"; type: "labelSmall"; color: Theme.fgSurfaceVariant }
                }
                // рекомендация Smart Shuffle
                Icon {
                    visible: root.track.recommended === true
                    name: "auto_awesome"
                    size: 16
                    fill: 1
                    color: Theme.primary
                }
                Item { Layout.fillWidth: true }
            }
            ArtistLinks {
                Layout.fillWidth: true
                visible: root.track.isEpisode !== true
                refs: root.track.artistRefs ?? []
                text: root.track.artists ?? ""
                type: "bodyMedium"
                color: Theme.fgSurfaceVariant
            }
            LinkLabel {
                Layout.fillWidth: true
                visible: root.track.isEpisode === true
                text: root.track.album || root.track.artists || ""
                type: "bodyMedium"
                color: Theme.fgSurfaceVariant
                linkEnabled: (root.track.showId ?? "") !== ""
                onClicked: Catalog.openShow(root.track.showId)
            }
        }

        // Длительность; при наведении на её месте — «⋯» (панель узкая: отдельная колонка под кнопку
        // отнимала у названия ~40 px, и оно обрезалось даже у коротких треков)
        Item {
            Layout.preferredWidth: 36
            Layout.fillHeight: true
            readonly property bool menuShown: root.hovered || root.activeFocus
                                             || (menuLoader.item !== null && menuLoader.item.pressed)
            Label {
                anchors.fill: parent
                text: root._time(root.track.durationMs)
                type: "bodySmall"
                color: Theme.fgSurfaceVariant
                horizontalAlignment: Text.AlignRight
                opacity: parent.menuShown ? 0 : 1
                Behavior on opacity { NumberAnimation { duration: Theme.motion.effectsFast } }
            }
            // «⋯» создаётся с первого наведения и остаётся: строк много, а наведена одна
            Loader {
                id: menuLoader
                anchors.right: parent.right
                anchors.verticalCenter: parent.verticalCenter
                width: 32
                height: 32
                // активная с клавиатуры строка тоже показывает «⋯», иначе она скрывает длительность без кнопки
                active: root.hovered || root.activeFocus || item !== null
                sourceComponent: IconButton {
                    id: moreButton
                    anchors.fill: parent
                    icon: "more_horiz"
                    size: "xs"
                    iconSize: 22
                    iconWeight: 700
                    opacity: (root.hovered || moreButton.pressed || root.activeFocus) ? 1 : 0
                    visible: opacity > 0
                    Behavior on opacity { NumberAnimation { duration: Theme.motion.effectsFast } }
                    onClicked: root.openMenuAt(moreButton)
                }
            }
        }
    }

    HoverHandler { id: rowHover }

    // Слой поверх строки, как в TrackRow: нажатие держит пассивно, жест забирает, когда палец поехал вбок.
    // Ручка перетаскивания остаётся снаружи: её жест вертикальный и свой
    Item {
        anchors.fill: parent
        anchors.leftMargin: root.reserveHandle ? 32 : 0
        z: 10
        DragHandler {
            id: removeSwipe
            target: null
            enabled: Theme.mobile && root.removable && !root.dragging && !BackStack.hasOverlay
            yAxis.enabled: false
            // translation обнуляется раньше, чем приходит active=false: решение — по _swipeX
            onTranslationChanged: {
                if (!active)
                    return
                const x = Math.min(0, translation.x)
                root._swipeX = x >= -root._removeAt ? x : -root._removeAt + (x + root._removeAt) * 0.3
            }
            onActiveChanged: if (active) swipeBack.stop()
            onGrabChanged: transition => {
                const released = transition === PointerDevice.UngrabExclusive
                if (!released && transition !== PointerDevice.CancelGrabExclusive)
                    return
                if (released && root._removeArmed)
                    root.removed()
                swipeBack.restart()
            }
        }
    }
    TapHandler {
        acceptedButtons: Qt.RightButton
        acceptedDevices: PointerDevice.Mouse | PointerDevice.TouchPad   // касание — не правый клик: у него нет кнопок, TapHandler принял бы любой тап
        onTapped: point => root.openMenu(root, point.position.x, point.position.y)
    }
}
