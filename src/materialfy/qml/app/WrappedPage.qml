import QtQuick
import QtQuick.Layouts
import Md3
import Materialfy.Core

// Одна история «Итогов года»: фон, текст, полоса вступления внизу. Полоса дошла — на её месте «Дальше» и «Поделиться».
Item {
    id: root

    required property var page
    property bool active: false
    property bool instant: false
    property bool muted: false
    readonly property alias canvas: canvas              // то, что уходит в «Поделиться»
    readonly property var items: page.items ?? []
    readonly property string kind: page.kind ?? ""
    readonly property string name: page.id ?? ""
    readonly property color accent: page.accent || "#A1A2F7"
    readonly property bool narrow: width < 720
    readonly property bool low: height < 620
    readonly property bool locked: kind === "cards" && !(cards.item?.done ?? true)
    readonly property int card: side.count > 0 ? Math.max(0, side.currentIndex) : 0
    readonly property var song: {
        const own = kind === "cards" ? (cards.item?.index >= 0 ? items[cards.item.index]?.song : null)
                  : kind === "carousel" && card > 0 ? items[card - 1]?.song : null
        return (own?.url ?? "") !== "" ? own : (page.song ?? {})
    }
    readonly property int length: kind === "count" ? ((page.steps ?? []).length > 0 ? 7500 : 3200) : kind === "video" || kind === "cards" ? 0 : 3000
    property real clock: 0                              // мс от начала вступления
    readonly property bool settled: clock >= length

    signal next()
    signal previous()
    signal closed()
    signal muteAsked()
    signal shareAsked()
    signal songAsked(string url)

    // текст всплывает по очереди: доля показа элемента, который начинает в at
    function shown(at) { return instant ? 1 : 1 - Math.pow(1 - Math.max(0, Math.min(1, (clock - at) / 600)), 3) }

    // true — шаг ушёл внутрь страницы
    function advance() { return cards.item ? cards.item.advance() : false }
    function sideStep(by) {
        if (side.count < 2 || card + by < 0 || card + by >= side.count)
            return false
        side.currentIndex = card + by
        return true
    }

    onActiveChanged: active ? _start() : _stop()
    Component.onCompleted: if (active) _start()
    Component.onDestruction: _stop()
    function _start() {
        if (instant) clock = length
        else if (clock === 0) intro.start()
        if (kind === "live") Social.refreshWrappedCounter()
        if (kind === "video") { _videoAsked = true; Catalog.openClip("manifest:" + page.video, page.title) }
    }
    function _stop() {
        if (_videoAsked) {
            _videoAsked = false
            film.source = ""
            if (Theme.mobile) MobileShell.closeStory()
        }
    }
    NumberAnimation { id: intro; target: root; property: "clock"; from: 0; to: root.length; duration: root.length }

    // ---- привет от исполнителя: на телефоне WebView поверх окна, на компьютере QtWebEngine ----
    property bool _videoAsked: false
    property bool videoFailed: false
    onMutedChanged: if (_videoAsked) { if (Theme.mobile) MobileShell.muteStory(muted); else if (film.item) film.item.mute(muted) }
    function _told(what) {
        if (!_videoAsked) return
        if (what === "next" || what === "end") next()
        else if (what === "prev") previous()
        else if (what === "close") closed()
        else if (what === "mute") muteAsked()
        else if (what === "failed") { _stop(); videoFailed = true }
    }
    Connections {
        target: root._videoAsked ? Catalog : null
        function onClipReady(address, error) {
            if (address === "") root._told("failed")
            else if (Theme.mobile) MobileShell.openStory(address, root.muted)
            else film.setSource("ClipPage.qml", { url: address, story: true, muted: root.muted })
        }
    }
    Connections {
        target: Theme.mobile && root._videoAsked ? MobileShell : null
        function onMediaCommand(command) { if (command.startsWith("story:")) root._told(command.slice(6)) }
    }

    readonly property int glow: {
        if (kind === "live") return 7
        if (name.startsWith("minutes")) return 1
        if (name.startsWith("top-genre") || name.startsWith("top-playlists")) return 2
        if (name.startsWith("top-song") || name.startsWith("intro-track") || name.startsWith("summary")) return 3
        if (name.startsWith("artist") || name.startsWith("top-artist") || name.startsWith("relationship") || name.startsWith("wrapped-places")) return 4
        if (name.startsWith("wrapped-twin")) return 5
        if (name.startsWith("time-machine")) return 6
        return 0
    }
    readonly property var glowColors: accent.r > accent.b && accent.r > accent.g ? ["#8A2A22", "#38C24A", "#5FB8FF"]
                                 : accent.g > accent.b ? ["#2C6B12", "#FF6B4A", "#A9DDF5"] : ["#3A2AA0", "#7D8CF2", "#8FA62A"]

    Item {
        id: canvas
        anchors.fill: parent

        Rectangle { anchors.fill: parent; color: root.kind === "video" ? "black" : "#1F1F1F" }
        ShaderEffect {
            id: backdrop
            visible: root.kind !== "video"
            anchors.fill: parent
            opacity: root.length === 0 ? 1 : root.shown(0)
            property real time: 0
            property real style: root.glow
            property real aspect: width / Math.max(1, height)
            property color low: root.glowColors[0]
            property color mid: root.glowColors[1]
            property color high: root.glowColors[2]
            fragmentShader: "shaders/wrappedglow.frag.qsb"
            // медленному свечению хватает 30 кадров, батарее легче
            Timer { interval: 33; repeat: true; running: root.active && !root.instant && backdrop.visible; onTriggered: backdrop.time += 0.033 }
        }

        component Line: Label {
            property real at: 0
            Layout.fillWidth: true
            visible: text !== ""
            horizontalAlignment: Text.AlignHCenter
            wrapMode: Text.WordWrap
            elide: Text.ElideNone
            color: root.accent
            opacity: root.shown(at)
            transform: Translate { y: (1 - root.shown(at)) * 26 }
        }
        component Cover: MorphImage {
            Layout.alignment: Qt.AlignHCenter
            shape: "square"
            eager: true
        }

        ColumnLayout {
            id: body
            readonly property real square: Math.min(root.width - 72, root.height * 0.38, 460)
            anchors.centerIn: parent
            // между шапкой и кнопками внизу
            anchors.verticalCenterOffset: collage.on ? 6 : root.kind === "hero" || root.kind === "list" ? -24 : 0
            width: Math.min(root.width - 40, 760)
            spacing: 14

            // ---- сообщение ----
            Line { visible: root.kind === "message" && text !== ""; text: root.page.title ?? ""; type: root.page.big ? "titleLarge" : "headlineLarge"; weight: 800 }
            Line { visible: root.kind === "message" && text !== ""; at: 250; text: root.page.big ?? ""; type: "headlineLarge"; weight: 800 }
            // два слушателя и исполнители между ними
            Grid {
                visible: root.kind === "message" && root.items.length > 0
                Layout.alignment: Qt.AlignHCenter
                Layout.topMargin: 12
                Layout.bottomMargin: 12
                columns: 2
                spacing: 14
                Repeater {
                    model: root.kind === "message" ? root.items : []
                    MorphImage {
                        id: face
                        required property var modelData
                        required property int index
                        width: 124
                        height: 124
                        eager: true
                        source: modelData.cover
                        shape: index === 0 ? "circle" : "square"
                        scale: 0.6 + 0.4 * root.shown(500 + index * 300)
                        opacity: root.shown(500 + index * 300)
                        Rectangle { visible: face.index === 0; anchors.fill: parent; anchors.margins: -3; radius: width / 2; color: "transparent"; border.width: 4; border.color: "#FF6B7A" }
                    }
                }
                // лица второго слушателя Spotify не показывает
                Rectangle {
                    visible: root.items.length === 3
                    width: 124
                    height: 124
                    radius: 62
                    color: "transparent"
                    border.width: 4
                    border.color: root.accent
                    opacity: root.shown(1400)
                    Icon { anchors.centerIn: parent; name: "headphones"; size: 56; color: root.accent }
                }
            }
            Line { visible: root.kind === "message" && text !== ""; at: 700; text: root.page.text ?? ""; type: "bodyLarge" }

            // ---- сколько людей уже посмотрели ----
            Line {
                id: live
                visible: root.kind === "live"
                property real value: root.page.count ?? 0
                readonly property real goal: root.page.countTo ?? 0
                onGoalChanged: if (root.active) grow()
                function grow() {
                    climb.stop()
                    climb.from = Math.max(value, root.page.count ?? 0)
                    climb.to = Math.max(climb.from, goal)
                    climb.start()
                }
                NumberAnimation { id: climb; target: live; property: "value"; duration: (root.page.seconds ?? 1) * 1000 }
                Timer { interval: climb.duration; repeat: true; running: root.kind === "live" && root.active; onTriggered: Social.refreshWrappedCounter() }
                text: Math.round(value).toLocaleString(Qt.locale(), "f", 0)
                type: "displaySmall"
                weight: 900
                at: 300
            }
            Line { visible: root.kind === "live"; at: 800; text: root.page.text ?? ""; type: "bodyLarge" }

            // ---- число ----
            Line { visible: root.kind === "count" && !minutes.steps.length; text: root.page.title ?? ""; type: "titleLarge"; weight: 800 }
            Line {
                visible: minutes.steps.length > 0
                text: root.settled ? "" : (minutes.step.name ?? "")
                type: "titleLarge"
                weight: 700
                color: minutes.step.value || root.accent
                Layout.minimumHeight: 30
                Layout.preferredHeight: root.settled ? 0 : -1
            }
            Line {
                id: minutes
                readonly property var steps: root.kind === "count" ? (root.page.steps ?? []) : []
                // последняя ступень держится дольше: число уже близко к своему
                readonly property var step: steps[Math.min(steps.length - 1, Math.floor(Math.max(0, root.clock - 300) / Math.max(1, root.length) * (steps.length + 1.5)))] ?? {}
                readonly property real part: Math.max(0, Math.min(1, (root.clock - 300) / Math.max(1, root.length - 900)))
                readonly property real eased: steps.length > 0 ? (part < 0.5 ? 16 * Math.pow(part, 5) : 1 - Math.pow(2 - 2 * part, 5) / 2) : 1 - Math.pow(1 - part, 3)
                visible: root.kind === "count"
                text: Math.round((root.page.count ?? 0) * eased).toLocaleString(Qt.locale(), "f", 0)
                type: "displayLarge"
                font.pixelSize: Math.min(root.width * (steps.length > 0 ? 0.2 : 0.42), root.height * 0.3, steps.length > 0 ? 150 : 260)
                lineHeight: 1.05
                lineHeightMode: Text.ProportionalHeight
                weight: 900
                color: !root.settled && steps.length > 0 ? (step.value || root.accent) : root.accent
            }
            Line { visible: minutes.steps.length > 0; text: root.page.title ?? ""; type: "titleLarge"; weight: 800; color: minutes.color }
            Line { visible: root.kind === "count" && text !== ""; text: root.page.text ?? ""; type: "bodyLarge"; opacity: root.settled ? 1 : 0; Behavior on opacity { NumberAnimation { duration: 400 } } }

            // ---- одна обложка ----
            Cover {
                visible: root.kind === "hero" && (root.page.cover ?? "") !== ""
                Layout.preferredWidth: body.square
                Layout.preferredHeight: body.square
                source: root.kind === "hero" ? (root.page.cover ?? "") : ""
                shape: root.name.startsWith("time-machine") ? "circle" : "square"
                scale: 0.3 + 0.7 * root.shown(0)
                opacity: root.shown(0)
            }
            Line { visible: root.kind === "hero"; at: 600; text: root.page.title ?? ""; type: root.page.big ? "titleLarge" : "headlineMedium"; weight: root.page.big ? 600 : 800 }
            Line { visible: root.kind === "hero" && text !== ""; at: 800; text: root.page.big ?? ""; type: "headlineLarge"; weight: 800; maximumLineCount: 3; elide: Text.ElideRight }
            Line { visible: root.kind === "hero" && text !== ""; at: 1200; text: root.page.text ?? ""; type: "bodyLarge" }

            // ---- «Другой вы»: приметы парами ----
            Line { visible: root.kind === "facts"; text: root.page.title ?? ""; type: "titleLarge" }
            Line { visible: root.kind === "facts"; at: 200; text: root.page.big ?? ""; type: "headlineLarge"; weight: 800 }
            GridLayout {
                visible: root.kind === "facts"
                Layout.alignment: Qt.AlignHCenter
                Layout.fillWidth: true
                Layout.maximumWidth: 560
                Layout.topMargin: 20
                columns: 2
                columnSpacing: 16
                rowSpacing: 22
                Repeater {
                    model: root.kind === "facts" ? root.page.facts : []
                    ColumnLayout {
                        id: fact
                        required property var modelData
                        required property int index
                        Layout.fillWidth: true
                        Layout.preferredWidth: 1
                        Layout.alignment: Qt.AlignTop
                        Line { at: 500 + fact.index * 200; text: fact.modelData.name; type: "bodyLarge" }
                        Line { at: 500 + fact.index * 200; text: fact.modelData.value; type: "titleLarge"; weight: 800 }
                    }
                }
            }

            // ---- пятёрки ----
            Line { visible: root.kind === "list"; text: root.page.title ?? ""; type: root.page.big ? "titleLarge" : "headlineSmall"; weight: 800 }
            Line { visible: root.kind === "list" && text !== ""; at: 200; text: root.page.big ?? ""; type: "headlineLarge"; weight: 800 }
            Line { visible: root.kind === "list" && text !== ""; at: 400; text: root.page.text ?? ""; type: "bodyLarge" }
            Item {
                id: collage
                // плейлисты, альбомы и исполнители — ворохом картинок над списком
                readonly property bool faces: root.name.startsWith("artist")
                readonly property bool on: root.kind === "list" && !root.low && (faces || root.name.startsWith("top-playlists") || root.name.startsWith("top-albums"))
                readonly property var places: faces ? [[0, 0, 0.44, 0], [0.5, 0.12, 0.36, 0], [0.02, 0.5, 0.28, 0], [0.34, 0.52, 0.24, 0], [0.62, 0.56, 0.2, 0]]
                                                    : [[0.08, 0.02, 0.36, 3], [0.46, 0.08, 0.37, 7], [0.18, 0.4, 0.33, -3], [0.44, 0.5, 0.27, -4], [0.66, 0.42, 0.26, 2]]
                visible: on
                Layout.alignment: Qt.AlignHCenter
                Layout.preferredWidth: Math.min(root.width - 60, root.height * 0.3, 420)
                Layout.preferredHeight: Layout.preferredWidth * 0.8
                Repeater {
                    model: collage.on ? root.items : []
                    MorphImage {
                        required property var modelData
                        required property int index
                        readonly property var place: collage.places[index] ?? [0.4, 0.3, 0.2, 0]
                        z: -index
                        x: place[0] * collage.width
                        y: place[1] * collage.width
                        width: place[2] * collage.width
                        height: width
                        rotation: place[3]
                        eager: true
                        source: modelData.cover
                        shape: collage.faces ? "circle" : "square"
                        scale: 0.5 + 0.5 * root.shown(300 + index * 160)
                        opacity: root.shown(300 + index * 160)
                    }
                }
            }
            Repeater {
                model: root.kind === "list" ? root.items : []
                Item {
                    id: row
                    required property var modelData
                    required property int index
                    readonly property bool plain: modelData.cover === ""
                    readonly property string piece: modelData.song?.url ?? ""
                    readonly property bool playing: plain && piece !== "" && root._piece === piece
                    Layout.fillWidth: true
                    implicitHeight: collage.on ? (modelData.subtitle !== "" ? 42 : 32) : root.low ? 48 : 70
                    opacity: root.shown(500 + index * 220)
                    transform: Translate { y: (1 - row.opacity) * 20 }
                    Rectangle { visible: row.plain; anchors.top: parent.top; width: parent.width; height: 1; color: root.accent; opacity: 0.6 }
                    Rectangle { visible: row.plain && row.index === root.items.length - 1; anchors.bottom: parent.bottom; width: parent.width; height: 1; color: root.accent; opacity: 0.6 }
                    StateLayer {
                        anchors.fill: parent
                        enabled: row.piece !== ""
                        onClicked: { root._piece = row.piece; root.songAsked(row.piece) }
                    }
                    RowLayout {
                        anchors.fill: parent
                        anchors.leftMargin: 8
                        anchors.rightMargin: 8
                        spacing: 14
                        Label { Layout.preferredWidth: 24; horizontalAlignment: Text.AlignHCenter; text: row.index + 1; type: "titleMedium"; color: row.playing ? "white" : root.accent }
                        MorphImage {
                            visible: !row.plain && !collage.on
                            Layout.preferredWidth: row.implicitHeight - 4
                            Layout.preferredHeight: row.implicitHeight - 4
                            source: visible ? row.modelData.cover : ""
                            shape: "square"
                        }
                        ColumnLayout {
                            Layout.fillWidth: true
                            spacing: 0
                            Label { Layout.fillWidth: true; text: row.modelData.title; type: row.plain ? "headlineSmall" : "titleMedium"; weight: 800; color: row.playing ? "white" : root.accent }
                            Label { Layout.fillWidth: true; visible: text !== ""; text: row.playing ? I18n.t("Tap another to change the song") : row.modelData.subtitle; type: "bodySmall"; color: row.playing ? "white" : root.accent; opacity: 0.85 }
                        }
                        Icon { visible: row.plain && row.piece !== ""; name: row.playing ? "graphic_eq" : "play_arrow"; color: row.playing ? "white" : root.accent; size: 24 }
                    }
                }
            }
        }

        // ---- альбомы и открытки: листаются вбок ----
        ListView {
            id: side
            readonly property bool summary: root.kind === "summary"
            readonly property bool albums: root.kind === "carousel"
            readonly property real tile: summary ? Math.min(root.width * 0.76, 380) : Math.min(root.width * 0.8, 420)
            visible: summary || albums
            opacity: root.shown(0)
            anchors.fill: parent
            anchors.topMargin: 84
            anchors.bottomMargin: 120
            orientation: ListView.Horizontal
            spacing: 14
            clip: false
            boundsBehavior: Flickable.DragOverBounds
            snapMode: ListView.SnapOneItem
            highlightRangeMode: ListView.StrictlyEnforceRange
            preferredHighlightBegin: (width - tile) / 2
            preferredHighlightEnd: preferredHighlightBegin + tile
            highlightMoveDuration: 320
            cacheBuffer: 800
            // у альбомов первая карточка — стопка: сколько их всего
            model: summary ? root.items.length : albums ? root.items.length + 1 : 0
            delegate: Item {
                id: tile
                required property int index
                readonly property var item: side.summary ? (root.items[index] ?? {}) : (root.items[index - 1] ?? {})
                width: side.tile
                height: side.height
                opacity: ListView.isCurrentItem ? 1 : 0.45
                Behavior on opacity { NumberAnimation { duration: 200 } }

                ColumnLayout {
                    visible: side.albums
                    anchors.centerIn: parent
                    width: parent.width
                    spacing: 10
                    Item {
                        id: stack
                        Layout.alignment: Qt.AlignHCenter
                        Layout.preferredWidth: Math.min(tile.width, side.height * 0.55)
                        Layout.preferredHeight: Layout.preferredWidth
                        Repeater {
                            model: !side.albums ? [] : tile.index === 0 ? root.items : [tile.item]
                            MorphImage {
                                required property var modelData
                                required property int index
                                anchors.fill: parent
                                anchors.margins: tile.index === 0 ? 12 : 0
                                z: -index
                                rotation: tile.index === 0 ? [0, -3, 2.5, -5, 4][index % 5] : 0
                                source: modelData.cover ?? ""
                                shape: "square"
                            }
                        }
                    }
                    Line { visible: tile.index > 0; text: tile.item.label ?? ""; type: "titleMedium" }
                    Line { text: tile.index === 0 ? (root.page.title ?? "") : (tile.item.title ?? ""); type: "headlineMedium"; weight: 800; maximumLineCount: 2; elide: Text.ElideRight }
                    Line { visible: tile.index > 0 && text !== ""; text: tile.item.subtitle ?? ""; type: "titleMedium" }
                    Line { visible: text !== ""; text: tile.index === 0 ? (root.page.text ?? "") : (tile.item.text ?? ""); type: "bodyLarge" }
                }

                // открытка для друзей
                ColumnLayout {
                    visible: side.summary
                    anchors.centerIn: parent
                    width: parent.width
                    spacing: 14
                    Line { text: tile.item.title ?? ""; type: "titleLarge"; weight: 700 }
                    Rectangle {
                        Layout.fillWidth: true
                        implicitHeight: lines.implicitHeight + 40
                        radius: 6
                        color: "#262626"
                        clip: true
                        ShaderEffect {
                            width: parent.width
                            height: parent.width * 0.68 + 30
                            property real time: 4 + tile.index * 9
                            property real style: [3, 0, 2][tile.index % 3]
                            property real aspect: width / Math.max(1, height)
                            property color low: root.glowColors[0]
                            property color mid: root.glowColors[1]
                            property color high: root.glowColors[2]
                            fragmentShader: "shaders/wrappedglow.frag.qsb"
                        }
                        ColumnLayout {
                            id: lines
                            anchors { left: parent.left; right: parent.right; top: parent.top; margins: 20 }
                            spacing: 18
                            Cover { Layout.preferredWidth: Math.min(tile.width * 0.68, side.height * 0.34); Layout.preferredHeight: Layout.preferredWidth; source: side.summary ? (tile.item.cover ?? "") : "" }
                            GridLayout {
                                Layout.fillWidth: true
                                columns: 2
                                columnSpacing: 14
                                rowSpacing: 14
                                Repeater {
                                    model: side.summary ? (tile.item.facts ?? []) : []
                                    ColumnLayout {
                                        id: group
                                        required property var modelData
                                        readonly property var rows: modelData.value.split("\n")
                                        Layout.fillWidth: true
                                        Layout.preferredWidth: 1
                                        Layout.alignment: Qt.AlignTop
                                        spacing: 0
                                        Label { Layout.fillWidth: true; text: group.modelData.name; type: "labelMedium"; color: root.accent; opacity: 0.85 }
                                        Repeater {
                                            model: group.rows
                                            Label { required property string modelData; required property int index; Layout.fillWidth: true; text: group.rows.length > 2 ? (index + 1) + " " + modelData : modelData; type: group.rows.length > 2 || index > 0 ? "titleSmall" : "titleLarge"; weight: 800; color: root.accent; wrapMode: group.rows.length > 2 ? Text.NoWrap : Text.WordWrap }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        Loader {
            id: cards
            anchors.fill: parent
            anchors.topMargin: 84
            anchors.bottomMargin: 84
            active: root.kind === "cards"
            sourceComponent: WrappedCards { page: root.page; instant: root.instant }
        }
    }

    property string _piece: root.kind === "list" ? (root.items[0]?.song?.url ?? "") : ""

    Loader { id: film; anchors.fill: parent; onStatusChanged: if (status === Loader.Error) root._told("failed") }
    Connections { target: film.item; ignoreUnknownSignals: true; function onTold(what) { root._told(what) } }
    LoadingIndicator { anchors.centerIn: parent; visible: root._videoAsked && film.status !== Loader.Ready }
    Label {
        anchors.centerIn: parent
        width: parent.width - 64
        visible: root.videoFailed
        horizontalAlignment: Text.AlignHCenter
        wrapMode: Text.WordWrap
        text: I18n.t("Couldn't play the video")
        type: "titleLarge"
        color: root.accent
    }

    // ---- низ ----
    Row {
        visible: side.visible && side.count > 1
        opacity: root.shown(600)
        anchors.horizontalCenter: parent.horizontalCenter
        anchors.bottom: parent.bottom
        anchors.bottomMargin: 96 + Theme.safeBottom
        spacing: 8
        Repeater { model: side.visible ? side.count : 0; Rectangle { required property int index; width: 7; height: 7; radius: 4; color: "white"; opacity: index === root.card ? 1 : 0.35 } }
    }
    Rectangle {
        id: track
        anchors { left: parent.left; right: parent.right; bottom: parent.bottom; leftMargin: 22; rightMargin: 22; bottomMargin: 44 + Theme.safeBottom }
        height: 4
        radius: 2
        color: "#40000000"
        visible: opacity > 0
        opacity: root.length > 0 && !root.settled ? 1 : 0
        Behavior on opacity { NumberAnimation { duration: 250 } }
        Rectangle { width: parent.width * Math.min(1, root.clock / Math.max(1, root.length)); height: parent.height; radius: 2; color: "white" }
    }
    Item {
        anchors { left: parent.left; right: parent.right; bottom: parent.bottom; margins: 16; bottomMargin: 20 + Theme.safeBottom }
        height: 56
        visible: opacity > 0
        opacity: root.settled && !root.locked && !(root.kind === "video" && !root.videoFailed) ? 1 : 0
        Behavior on opacity { NumberAnimation { duration: 300 } }
        Rectangle {
            anchors.verticalCenter: parent.verticalCenter
            width: 52
            height: 52
            radius: 26
            color: "#66000000"
            Label { anchors { horizontalCenter: parent.horizontalCenter; bottom: parent.top; bottomMargin: 6 } text: I18n.t("Next"); type: "labelSmall"; color: "white" }
            IconButton { anchors.centerIn: parent; icon: "arrow_downward"; iconColor: "white"; Accessible.name: I18n.t("Next"); onClicked: root.next() }
        }
        Rectangle {
            id: pill
            visible: root.kind !== "message" && root.kind !== "live" && root.kind !== "carousel" && root.kind !== "video"
            anchors.centerIn: parent
            width: pillText.implicitWidth + 48
            height: 48
            radius: 24
            color: "white"
            Label { id: pillText; anchors.centerIn: parent; text: I18n.t("Share"); type: "titleSmall"; weight: 700; color: "#121212" }
            StateLayer { anchors.fill: parent; radius: parent.radius; color: "#121212"; Accessible.role: Accessible.Button; Accessible.name: pillText.text; onClicked: root.shareAsked() }
        }
    }
}
