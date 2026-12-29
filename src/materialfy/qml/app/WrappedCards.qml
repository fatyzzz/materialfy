import QtQuick
import QtQuick.Layouts
import Md3

// Пачка с карточками исполнителей: пачку рвут, карточки листают от пятой к первой, касание переворачивает.
Item {
    id: root

    required property var page
    property bool instant: false
    readonly property var items: page.items ?? []
    readonly property var hints: page.hints ?? []
    property int index: -1                              // -1 — пачка ещё закрыта
    readonly property bool done: index >= items.length - 1
    readonly property var item: items[Math.max(0, index)] ?? {}
    property bool flipped: false
    readonly property real cardWidth: Math.min(width * 0.8, height * 0.46, 400)

    // false — листать больше нечего, дальше следующая история
    function advance() {
        if (done || tear.running || leave.running)
            return !done
        flipped = false
        if (index < 0) tear.start()
        else leave.start()
        return true
    }

    SequentialAnimation {
        id: tear
        NumberAnimation { target: strip; property: "away"; from: 0; to: 1; duration: root.instant ? 0 : 420; easing.type: Easing.OutCubic }
        PauseAnimation { duration: root.instant ? 0 : 450 }
        ScriptAction { script: root.index = 0 }
        NumberAnimation { target: pack; property: "fall"; from: 0; to: 1; duration: root.instant ? 0 : 480; easing.type: Easing.InCubic }
    }
    SequentialAnimation {
        id: leave
        NumberAnimation { target: card; property: "away"; from: 0; to: 1; duration: root.instant ? 0 : 320; easing.type: Easing.InCubic }
        ScriptAction { script: { root.index += 1; card.away = 0; if (root.done && !root.instant) reveal.restart() } }
    }
    // первое место выходит с оборотом
    NumberAnimation { id: reveal; target: card; property: "spin"; from: -540; to: 0; duration: 1300; easing.type: Easing.OutCubic }

    MouseArea {
        anchors.fill: parent
        property point from
        onPressed: mouse => from = Qt.point(mouse.x, mouse.y)
        onReleased: mouse => {
            if (Math.hypot(mouse.x - from.x, mouse.y - from.y) > 48) root.advance()
            else if (root.index < 0) root.advance()
            else root.flipped = !root.flipped
        }
    }

    ColumnLayout {
        anchors.centerIn: parent
        width: parent.width
        spacing: 18

        Label {
            Layout.fillWidth: true
            Layout.minimumHeight: 40
            horizontalAlignment: Text.AlignHCenter
            wrapMode: Text.WordWrap
            text: root.index < 0 ? "" : root.done ? (root.page.title ?? "") : (root.item.subtitle ?? "")
            type: "headlineMedium"
            weight: 800
            color: root.page.accent
        }
        Label {
            Layout.fillWidth: true
            Layout.leftMargin: 24
            Layout.rightMargin: 24
            visible: root.done
            horizontalAlignment: Text.AlignHCenter
            wrapMode: Text.WordWrap
            text: root.page.text ?? ""
            type: "bodyLarge"
            color: root.page.accent
        }

        Item {
            Layout.alignment: Qt.AlignHCenter
            Layout.preferredWidth: root.cardWidth
            Layout.preferredHeight: root.cardWidth * 1.36

            // остальные карточки под верхней
            Repeater {
                model: root.index < 0 ? 0 : Math.min(3, root.items.length - 1 - root.index)
                Rectangle {
                    required property int index
                    z: -index - 1
                    width: root.cardWidth
                    height: root.cardWidth * 1.36
                    x: (index + 1) * 6
                    y: (index + 1) * 6
                    radius: 28
                    topLeftRadius: width * 0.4
                    color: Qt.darker("#8FB59E", 1.15 + index * 0.35)
                }
            }

            Item {
                id: card
                property real away: 0
                property real spin: 0
                property real turn: root.flipped ? 180 : 0
                readonly property real angle: turn + spin
                readonly property bool back: Math.cos(angle * Math.PI / 180) < 0
                Behavior on turn { NumberAnimation { duration: root.instant ? 0 : 420; easing.type: Easing.InOutCubic } }
                visible: root.index >= 0
                width: parent.width
                height: parent.height
                x: away * root.width
                rotation: away * 14
                transform: Rotation { origin.x: card.width / 2; origin.y: card.height / 2; axis { x: 0; y: 1; z: 0 } angle: card.angle }

                Rectangle {
                    anchors.fill: parent
                    radius: 28
                    topLeftRadius: width * 0.4
                    gradient: Gradient {
                        GradientStop { position: 0; color: "#F2CC7A" }
                        GradientStop { position: 0.3; color: "#A9CDF5" }
                        GradientStop { position: 0.62; color: "#4B3AAE" }
                        GradientStop { position: 1; color: "#6E9C84" }
                    }
                }
                // лицо
                Item {
                    visible: !card.back
                    anchors.fill: parent
                    MorphImage {
                        x: parent.width * 0.05
                        y: parent.width * 0.05
                        width: parent.width * 0.68
                        height: width
                        eager: true
                        source: root.item.cover ?? ""
                        shape: "circle"
                    }
                    Rectangle { x: parent.width * 0.83; width: parent.width * 0.17; height: parent.height; color: "#22FFFFFF"; topRightRadius: 28; bottomRightRadius: 28 }
                    Label {
                        x: parent.width * 0.915 - width / 2
                        y: parent.height / 2 - height / 2
                        width: parent.height * 0.86
                        rotation: 90
                        text: root.item.label ?? ""
                        type: "labelMedium"
                        weight: 700
                        color: "#14102E"
                    }
                    ColumnLayout {
                        anchors { left: parent.left; bottom: parent.bottom; margins: 18 }
                        width: parent.width * 0.83 - 32
                        spacing: 8
                        Label { Layout.fillWidth: true; text: root.item.title ?? ""; type: "headlineLarge"; weight: 800; color: "white"; wrapMode: Text.WordWrap; maximumLineCount: 2 }
                        Rectangle { Layout.fillWidth: true; implicitHeight: 1; color: "#66FFFFFF" }
                        Facts { from: 0; to: 2 }
                    }
                }
                // оборот: остальные числа
                Item {
                    visible: card.back
                    anchors.fill: parent
                    transform: Scale { origin.x: card.width / 2; xScale: -1 }
                    ColumnLayout {
                        anchors { left: parent.left; right: parent.right; bottom: parent.bottom; margins: 22 }
                        spacing: 14
                        Label { Layout.fillWidth: true; text: root.item.title ?? ""; type: "headlineSmall"; weight: 800; color: "white" }
                        Facts { from: 2; to: 9 }
                    }
                }
            }

            // пачка: корпус и отрывная полоса, обе рисованные
            Item {
                id: pack
                property real fall: 0
                visible: fall < 1
                z: 2
                width: parent.width
                height: parent.height
                y: fall * root.height
                rotation: strip.away * 3
                Rectangle {
                    y: 26
                    width: parent.width
                    height: parent.height - 26
                    gradient: Foil {}
                    Label {
                        anchors { left: parent.left; right: parent.right; top: parent.top; margins: 22 }
                        text: root.page.big ?? ""
                        type: "displayMedium"
                        weight: 900
                        color: "#101010"
                        wrapMode: Text.WordWrap
                        elide: Text.ElideNone
                    }
                    RowLayout {
                        anchors { left: parent.left; right: parent.right; bottom: parent.bottom; margins: 22 }
                        Label { Layout.fillWidth: true; text: root.hints[3] ?? ""; type: "labelLarge"; weight: 800; color: "#101010" }
                        Label { text: root.hints[4] ?? ""; type: "labelMedium"; weight: 700; color: "#101010" }
                    }
                }
                Rectangle {
                    id: strip
                    property real away: 0
                    width: parent.width
                    height: 27
                    y: -away * 46
                    rotation: -away * 7
                    opacity: 1 - pack.fall
                    gradient: Foil {}
                    // насечка края
                    Row {
                        anchors.bottom: parent.bottom
                        anchors.bottomMargin: 5
                        anchors.horizontalCenter: parent.horizontalCenter
                        spacing: 5
                        Repeater { model: Math.floor(strip.width / 9) - 2; Rectangle { width: 4; height: 1; color: "#55000000" } }
                    }
                }
            }
        }

        Label {
            Layout.fillWidth: true
            Layout.minimumHeight: 48
            opacity: root.done ? 0 : 1
            horizontalAlignment: Text.AlignHCenter
            wrapMode: Text.WordWrap
            elide: Text.ElideNone
            text: root.index < 0 ? (root.hints[0] ?? "") : (root.hints[1] ?? "") + "\n" + (root.hints[2] ?? "")
            type: "bodyMedium"
            color: "white"
        }
    }

    component Foil: Gradient {
        orientation: Gradient.Horizontal
        GradientStop { position: 0; color: "#C9F7EF" }
        GradientStop { position: 0.28; color: "#F4F4FF" }
        GradientStop { position: 0.5; color: "#D9B8F2" }
        GradientStop { position: 0.72; color: "#EDFBFF" }
        GradientStop { position: 1; color: "#A8ECE2" }
    }
    component Facts: GridLayout {
        id: facts
        property int from
        property int to
        Layout.fillWidth: true
        columns: 2
        columnSpacing: 12
        rowSpacing: 10
        Repeater {
            model: (root.item.facts ?? []).slice(facts.from, facts.to)
            ColumnLayout {
                id: fact
                required property var modelData
                Layout.fillWidth: true
                Layout.preferredWidth: 1
                spacing: 0
                Label { Layout.fillWidth: true; text: fact.modelData.name; type: "labelSmall"; color: "white"; opacity: 0.85 }
                Label { Layout.fillWidth: true; text: fact.modelData.value; type: "titleLarge"; weight: 700; color: "white" }
            }
        }
    }
}
