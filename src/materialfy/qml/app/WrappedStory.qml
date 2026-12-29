import QtCore
import QtQuick
import QtQuick.Layouts
import Md3
import Materialfy.Core

// «Итоги года» Spotify во весь экран, как в приложении телефона: истории по порядку, у каждой свой цвет, фон и
// отрывок песни. Тексты, числа и порядок — от Spotify (Social.wrapped), фон рисует wrappedglow.frag.
Item {
    id: root

    readonly property var pages: Social.wrapped ?? []
    property bool open: false
    property int index: 0
    property int card: 0                    // карточка внутри карусели
    property bool muted: false
    property bool _resume: false
    readonly property var page: pages[index] ?? {}
    readonly property var items: page.items ?? []
    readonly property var item: items[card] ?? {}
    readonly property bool cards: page.kind === "carousel" || page.kind === "summary"
    readonly property var song: (cards && (item.song?.url ?? "") !== "") ? item.song : (page.song ?? {})
    readonly property color accent: page.accent || "#A1A2F7"
    readonly property bool narrow: width < 720
    readonly property bool instant: Theme.reducedMotion === true
    // заставки идут сами, на итогах решает человек
    readonly property bool passing: page.kind === "message" && items.length === 0 && (page.big ?? "") === ""

    function show(from) {
        index = from ?? 0
        card = 0
        _resume = Player.playing
        if (_resume)
            Player.togglePlay()
        open = true
        forceActiveFocus()
        _enter()
    }
    function close() {
        open = false
        timer.stop()
        Social.playPreview("")
        if (_resume && !Player.playing)
            Player.togglePlay()
        _resume = false
    }
    function step(by) {
        const next = card + by
        if (cards && next >= 0 && next < items.length) {
            card = next
        } else {
            const to = index + by
            if (to < 0)
                return
            if (to >= pages.length)
                return close()
            index = to
            const kind = pages[to].kind
            card = by < 0 && (kind === "carousel" || kind === "summary") ? Math.max(0, (pages[to].items ?? []).length - 1) : 0
        }
        _enter()
    }
    // не binding на running: restart() его стирает, и тогда уходят сами и те истории, что читают
    function _wait() {
        if (open && passing && !hold.pressed)
            timer.restart()
        else
            timer.stop()
    }
    function _enter() {
        _wait()
        appear.restart()
        counter.stop()
        if (page.kind === "count") {
            body.counted = instant ? page.count : 0
            if (!instant)
                counter.restart()
        }
        Social.playPreview(open && !muted ? (song.url ?? "") : "")
    }
    onMutedChanged: Social.playPreview(open && !muted ? (song.url ?? "") : "")

    // дуги, волны, кольца, лепестки, дымка, планета, полёт — см. шейдер
    readonly property int glow: {
        const id = page.id ?? ""
        if (id.startsWith("minutes")) return 1
        if (id.startsWith("top-genre") || id.startsWith("top-playlists")) return 2
        if (id.startsWith("top-song") || id.startsWith("intro-track") || id.startsWith("summary")) return 3
        if (id.startsWith("artist") || id.startsWith("top-artist") || id.startsWith("relationship") || id.startsWith("wrapped-places")) return 4
        if (id.startsWith("wrapped-twin")) return 5
        if (id.startsWith("time-machine")) return 6
        return 0
    }
    readonly property var glowColors: accent.r > accent.b && accent.r > accent.g ? ["#8A2A22", "#FF6A55", "#5FC8F0"]
                                 : accent.g > accent.b ? ["#2C6B12", "#FF6B4A", "#8FE3EE"] : ["#3A2AA0", "#7D78F2", "#A9C64A"]

    visible: opacity > 0
    opacity: open ? 1 : 0
    Behavior on opacity { NumberAnimation { duration: root.instant ? 0 : 200 } }
    focus: open
    Keys.onPressed: event => {
        if (event.key === Qt.Key_Escape || event.key === Qt.Key_Back) close()
        else if (event.key === Qt.Key_Right || event.key === Qt.Key_Down || event.key === Qt.Key_Space || event.key === Qt.Key_Return) step(1)
        else if (event.key === Qt.Key_Left || event.key === Qt.Key_Up) step(-1)
        else if (event.key === Qt.Key_M) muted = !muted
        else return
        event.accepted = true
    }

    Timer {
        id: timer
        interval: 5500
        onTriggered: root.step(1)
    }
    NumberAnimation { id: appear; target: body; property: "entered"; from: root.instant ? 1 : 0; to: 1; duration: 520; easing.type: Easing.OutCubic }
    NumberAnimation { id: counter; target: body; property: "counted"; from: 0; to: root.page.count ?? 0; duration: 2600; easing.type: Easing.InOutQuart }

    Item {
        id: canvas
        anchors.fill: parent

        ShaderEffect {
            id: backdrop
            anchors.fill: parent
            property real time: 0
            property real style: root.glow
            property real aspect: width / Math.max(1, height)
            property color low: root.glowColors[0]
            property color mid: root.glowColors[1]
            property color high: root.glowColors[2]
            fragmentShader: "shaders/wrappedglow.frag.qsb"
            Behavior on low { ColorAnimation { duration: 500 } }
            Behavior on mid { ColorAnimation { duration: 500 } }
            Behavior on high { ColorAnimation { duration: 500 } }
            // медленному свечению хватает 30 кадров, батарее легче
            Timer { interval: 33; repeat: true; running: root.visible && !root.instant; onTriggered: backdrop.time += 0.033 }
        }

        MouseArea {
            id: hold
            anchors.fill: parent
            property real from: 0
            onPressedChanged: root._wait()
            onPressed: mouse => from = mouse.x
            onReleased: mouse => {
                const moved = mouse.x - from
                if (Math.abs(moved) > 48) root.step(moved < 0 ? 1 : -1)
                else root.step(mouse.x < width * 0.3 ? -1 : 1)
            }
            onWheel: wheel => wheel.accepted = true
        }

        ColumnLayout {
            id: body
            property real entered: 1
            property real counted: 0
            readonly property bool wide: root.width > root.height * 1.15
            readonly property real side: Math.min(root.width - 48, wide ? root.height * 0.5 : root.height * 0.4, 460)
            anchors.centerIn: parent
            anchors.verticalCenterOffset: (1 - entered) * 28
            width: Math.min(root.width - 48, 760)
            opacity: entered
            spacing: 14

            component Line: Label {
                Layout.fillWidth: true
                visible: text !== ""
                horizontalAlignment: Text.AlignHCenter
                wrapMode: Text.WordWrap
                elide: Text.ElideNone
                color: root.accent
            }

            Line { text: root.page.title ?? ""; visible: text !== "" && root.page.kind !== "summary"; type: root.page.big || root.items.length > 0 ? "titleLarge" : "headlineLarge"; weight: 700 }
            Line { visible: root.page.kind === "carousel" && text !== "" && root.card === root.items.length - 1; text: root.page.text ?? ""; type: "bodyLarge" }

            // число добегает до своего
            Line {
                visible: root.page.kind === "count"
                text: counter.running ? Math.round(body.counted).toLocaleString(Qt.locale(), "f", 0) : (root.page.big ?? "")
                type: "displayLarge"
                font.pixelSize: Math.min(root.width * 0.2, 150)
                weight: 900
            }

            MorphImage {
                visible: root.page.kind === "hero" && (root.page.cover ?? "") !== ""
                Layout.alignment: Qt.AlignHCenter
                Layout.preferredWidth: body.side
                Layout.preferredHeight: body.side
                source: root.page.cover ?? ""
                shape: (root.page.id ?? "").startsWith("time-machine") ? "circle" : "softSquare"
            }
            Line { visible: root.page.kind !== "count" && text !== ""; text: root.page.big ?? ""; type: root.narrow ? "headlineLarge" : "displaySmall"; weight: 800 }
            Line { visible: root.page.kind !== "carousel" && !counter.running && text !== ""; text: root.page.text ?? ""; type: "bodyLarge" }

            // «Другой вы»: приметы парами
            GridLayout {
                visible: root.page.kind === "facts"
                Layout.alignment: Qt.AlignHCenter
                Layout.fillWidth: true
                Layout.maximumWidth: 560
                columns: 2
                columnSpacing: 16
                rowSpacing: 18
                Repeater {
                    model: root.page.kind === "facts" ? root.page.facts : []
                    ColumnLayout {
                        id: fact
                        required property var modelData
                        Layout.fillWidth: true
                        Layout.preferredWidth: 1
                        Line { text: fact.modelData.name; type: "bodyLarge" }
                        Line { text: fact.modelData.value; type: root.narrow ? "titleMedium" : "titleLarge"; weight: 700 }
                    }
                }
            }
            Row {
                visible: root.page.kind === "message" && root.items.length > 0
                Layout.alignment: Qt.AlignHCenter
                spacing: -18
                Repeater {
                    model: root.page.kind === "message" ? root.items : []
                    MorphImage { required property var modelData; width: 128; height: 128; source: modelData.cover; shape: "circle" }
                }
            }

            // пятёрки: жанры, песни, альбомы, плейлисты, исполнители
            Repeater {
                model: root.page.kind === "list" ? root.items : []
                Item {
                    id: row
                    required property var modelData
                    required property int index
                    Layout.fillWidth: true
                    implicitHeight: root.height < 620 ? 48 : 64
                    opacity: Math.max(0, Math.min(1, body.entered * 2.4 - index * 0.28))
                    StateLayer {
                        anchors.fill: parent
                        radius: Theme.shape.medium
                        onClicked: Social.playPreview((row.modelData.song?.url ?? "") !== "" ? row.modelData.song.url : (root.song.url ?? ""))
                    }
                    RowLayout {
                        anchors.fill: parent
                        anchors.leftMargin: 8
                        anchors.rightMargin: 8
                        spacing: 14
                        Label { Layout.preferredWidth: 24; horizontalAlignment: Text.AlignHCenter; text: row.index + 1; type: "titleLarge"; color: root.accent }
                        MorphImage {
                            visible: row.modelData.cover !== ""
                            Layout.preferredWidth: parent.height - 8
                            Layout.preferredHeight: parent.height - 8
                            source: row.modelData.cover
                            shape: (root.page.id ?? "").startsWith("artist") ? "circle" : "softSquare"
                        }
                        ColumnLayout {
                            Layout.fillWidth: true
                            spacing: 0
                            Label { Layout.fillWidth: true; text: row.modelData.title; type: row.modelData.cover === "" ? "headlineSmall" : "titleMedium"; weight: 700; color: root.accent }
                            Label { Layout.fillWidth: true; visible: text !== ""; text: row.modelData.subtitle; type: "bodySmall"; color: root.accent; opacity: 0.8 }
                        }
                    }
                }
            }

            // карусель: альбомы и карточки исполнителей
            Rectangle {
                visible: root.page.kind === "carousel"
                Layout.alignment: Qt.AlignHCenter
                Layout.preferredWidth: Math.min(body.width, 420)
                Layout.preferredHeight: inside.implicitHeight + 40
                radius: 36
                gradient: Gradient {
                    GradientStop { position: 0; color: "#F2CC7A" }
                    GradientStop { position: 0.35; color: "#8FB8F2" }
                    GradientStop { position: 0.62; color: "#4B3AAE" }
                    GradientStop { position: 1; color: "#6E9C84" }
                }
                ColumnLayout {
                    id: inside
                    anchors.left: parent.left
                    anchors.right: parent.right
                    anchors.top: parent.top
                    anchors.margins: 20
                    spacing: 8
                    MorphImage {
                        Layout.alignment: Qt.AlignHCenter
                        Layout.preferredWidth: Math.min(parent.width, root.height * 0.32)
                        Layout.preferredHeight: Layout.preferredWidth
                        source: root.item.cover ?? ""
                        shape: (root.item.facts ?? []).length > 0 ? "circle" : "softSquare"
                    }
                    Label { Layout.fillWidth: true; text: root.item.label ?? ""; type: "labelLarge"; color: "white"; wrapMode: Text.WordWrap }
                    Label { Layout.fillWidth: true; text: root.item.title ?? ""; type: "headlineMedium"; weight: 800; color: "white"; wrapMode: Text.WordWrap; maximumLineCount: 2 }
                    Label { Layout.fillWidth: true; visible: text !== ""; text: root.item.subtitle ?? ""; type: "titleMedium"; color: "white" }
                    Label { Layout.fillWidth: true; visible: text !== ""; text: root.item.text ?? ""; type: "bodyMedium"; color: "white"; wrapMode: Text.WordWrap }
                    GridLayout {
                        visible: (root.item.facts ?? []).length > 0
                        Layout.fillWidth: true
                        columns: 2
                        columnSpacing: 16
                        rowSpacing: 6
                        Repeater {
                            model: root.page.kind === "carousel" ? (root.item.facts ?? []) : []
                            ColumnLayout {
                                id: stat
                                required property var modelData
                                Layout.fillWidth: true
                                Layout.preferredWidth: 1
                                spacing: 0
                                Label { Layout.fillWidth: true; text: stat.modelData.name; type: "labelSmall"; color: "white"; opacity: 0.85 }
                                Label { Layout.fillWidth: true; text: stat.modelData.value; type: "titleMedium"; weight: 700; color: "white" }
                            }
                        }
                    }
                }
            }

            // открытки для друзей
            Rectangle {
                id: postcard
                visible: root.page.kind === "summary"
                Layout.alignment: Qt.AlignHCenter
                Layout.preferredWidth: Math.min(body.width, 400)
                Layout.preferredHeight: lines.implicitHeight + 40
                radius: 24
                color: "#1F1F1F"
                ColumnLayout {
                    id: lines
                    anchors.left: parent.left
                    anchors.right: parent.right
                    anchors.top: parent.top
                    anchors.margins: 20
                    spacing: 14
                    Line { text: root.item.title ?? ""; type: "titleLarge"; weight: 700 }
                    MorphImage { Layout.alignment: Qt.AlignHCenter; Layout.preferredWidth: Math.min(200, root.height * 0.26); Layout.preferredHeight: Layout.preferredWidth; source: root.item.cover ?? ""; shape: "softSquare" }
                    GridLayout {
                        Layout.fillWidth: true
                        columns: 2
                        columnSpacing: 16
                        rowSpacing: 12
                        Repeater {
                            model: root.page.kind === "summary" ? (root.item.facts ?? []) : []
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
                                    Label { required property string modelData; required property int index; Layout.fillWidth: true; text: group.rows.length > 2 ? (index + 1) + " " + modelData : modelData; type: group.rows.length > 2 ? "titleSmall" : "titleLarge"; weight: 700; color: root.accent; wrapMode: group.rows.length > 2 ? Text.NoWrap : Text.WordWrap }
                                }
                            }
                        }
                    }
                }
            }
            Button {
                visible: root.page.kind === "video"
                Layout.alignment: Qt.AlignHCenter
                text: I18n.t("Watch here")
                icon: "play_arrow"
                onClicked: { Social.playPreview(""); clip.watchManifest(root.page.video, root.page.title) }
            }
        }
    }

    Rectangle {
        width: parent.width
        height: 110 + Theme.safeTop
        gradient: Gradient {
            GradientStop { position: 0; color: "#B0000000" }
            GradientStop { position: 1; color: "transparent" }
        }
    }
    // шапка: где мы, что звучит, звук, закрыть
    ColumnLayout {
        anchors.left: parent.left
        anchors.right: parent.right
        anchors.top: parent.top
        anchors.margins: 16
        anchors.topMargin: 16 + Theme.safeTop
        spacing: 10
        Row {
            id: bars
            Layout.fillWidth: true
            spacing: 3
            Repeater {
                model: root.pages.length
                Rectangle {
                    required property int index
                    width: (bars.width - bars.spacing * (root.pages.length - 1)) / Math.max(1, root.pages.length)
                    height: 4
                    radius: 2
                    color: "white"
                    opacity: index <= root.index ? 0.95 : 0.25
                }
            }
        }
        RowLayout {
            Layout.fillWidth: true
            spacing: 8
            Label { Layout.fillWidth: true; text: (root.song.title ?? "") !== "" ? "♪ " + root.song.title + " · " + root.song.artist : ""; type: "labelLarge"; color: "white" }
            IconButton { icon: root.muted ? "volume_off" : "volume_up"; style: "standard"; iconColor: "white"; Accessible.name: root.muted ? I18n.t("Unmute") : I18n.t("Mute"); onClicked: root.muted = !root.muted }
            IconButton { icon: "close"; style: "standard"; iconColor: "white"; Accessible.name: I18n.t("Close"); onClicked: root.close() }
        }
    }
    RowLayout {
        id: footer
        anchors.left: parent.left
        anchors.right: parent.right
        anchors.bottom: parent.bottom
        anchors.margins: 16
        anchors.bottomMargin: 16 + Theme.safeBottom
        IconButton { icon: "chevron_left"; style: "standard"; iconColor: "white"; enabled: root.index > 0 || root.card > 0; Accessible.name: I18n.t("Previous"); onClicked: root.step(-1) }
        Item { Layout.fillWidth: true }
        Button {
            visible: !root.passing && root.page.kind !== "video"
            text: I18n.t("Share")
            icon: "share"
            onClicked: root.share()
        }
        Item { Layout.fillWidth: true }
        IconButton { icon: "chevron_right"; style: "standard"; iconColor: "white"; Accessible.name: I18n.t("Next"); onClicked: root.step(1) }
    }

    // снимок самой истории, без кнопок
    function share() {
        const folder = StandardPaths.writableLocation(Theme.mobile ? StandardPaths.CacheLocation : StandardPaths.PicturesLocation)
        const path = decodeURIComponent(folder.toString().replace(/^file:\/\/(\/(?=[A-Za-z]:))?/, "")) + "/materialfy-" + (page.id || "wrapped") + (cards ? "-" + (card + 1) : "") + ".png"
        canvas.grabToImage(result => {
            if (!result.saveToFile(path))
                notice.show(I18n.t("Couldn't save the picture"))
            else if (Theme.mobile)
                MobileShell.shareImage(path)
            else
                notice.show(I18n.t("Saved to {0}", path))
        })
    }
    ClipView { id: clip; anchors.fill: parent; z: 5; onFailed: text => notice.show(text) }
    Snackbar { id: notice; anchors.fill: parent; z: 6 }
}
