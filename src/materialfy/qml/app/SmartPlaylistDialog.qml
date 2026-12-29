import QtQuick
import QtQuick.Layouts
import Md3
import Materialfy.Core

// Правила умного плейлиста: новый (open()) или правка (open(list)) → SmartPlaylists.save.
Item {
    id: root

    property var list: null
    property bool opened: false
    property bool failed: false
    onVisibleChanged: visible ? BackStack.push(root) : BackStack.pop(root)
    Component.onDestruction: BackStack.pop(root)

    readonly property var days: [
        { id: 0, text: I18n.t("Any time") },
        { id: 7, text: I18n.n(7, "{0} day", "{0} days") },
        { id: 30, text: I18n.n(30, "{0} day", "{0} days") },
        { id: 90, text: I18n.n(90, "{0} day", "{0} days") },
        { id: 365, text: I18n.n(365, "{0} day", "{0} days") }
    ]

    function open(l) {
        list = l ?? null
        failed = false
        name.text = list?.name ?? ""
        artist.text = list?.artist ?? ""
        words.text = list?.text ?? ""
        added.currentValue = list?.addedDays ?? 0
        unplayed.currentValue = list?.unplayedDays ?? 0
        sort.currentValue = list?.sort ?? "newest"
        limit.currentValue = list?.limit ?? 0
        opened = true
        name.inputItem.forceActiveFocus()
    }
    function close() { opened = false }
    function submit() {
        if (name.text.trim() === "")
            return
        failed = !SmartPlaylists.save({
            id: list?.id ?? "", name: name.text.trim(), artist: artist.text.trim(), text: words.text.trim(),
            addedDays: added.currentValue, unplayedDays: unplayed.currentValue,
            sort: sort.currentValue, limit: limit.currentValue
        })
        if (!failed)
            close()
    }

    anchors.fill: parent
    visible: opened || scrim.opacity > 0

    Rectangle {
        id: scrim
        anchors.fill: parent
        color: Qt.alpha(Theme.scrim, 0.32)
        opacity: root.opened ? 1 : 0
        Behavior on opacity { NumberAnimation { duration: Theme.motion.effectsFast } }
        MouseArea {
            anchors.fill: parent
            acceptedButtons: Qt.AllButtons
            onClicked: root.close()
            onWheel: wheel => {}
        }
    }

    Rectangle {
        id: card
        anchors.centerIn: parent
        width: Math.min(520, parent.width - 32)
        height: Math.min(content.implicitHeight + 48, parent.height - 32)
        radius: Theme.shape.extraLarge
        color: Theme.surfaceContainerHigh
        opacity: root.opened ? 1 : 0
        Behavior on opacity { NumberAnimation { duration: Theme.motion.effectsFast } }
        Keys.onEscapePressed: root.close()

        Elevation { target: card; level: 3 }
        MouseArea { anchors.fill: parent; acceptedButtons: Qt.AllButtons }

        Flickable {
            anchors.fill: parent
            anchors.margins: 24
            contentHeight: content.implicitHeight
            clip: true
            boundsBehavior: Flickable.StopAtBounds

            ColumnLayout {
                id: content
                width: parent.width
                spacing: 14

                Label { text: root.list ? I18n.t("Edit smart playlist") : I18n.t("New smart playlist"); type: "headlineSmall" }
                Label {
                    Layout.fillWidth: true
                    text: I18n.t("Picks from your Liked Songs and updates itself. It lives in this app only")
                    color: Theme.fgSurfaceVariant
                    wrapMode: Text.Wrap
                }
                SearchField { id: name; Layout.fillWidth: true; placeholder: I18n.t("Name"); leadingIcon: "auto_awesome"; onAccepted: root.submit() }
                SearchField { id: artist; Layout.fillWidth: true; placeholder: I18n.t("Artist contains"); leadingIcon: "person"; onAccepted: root.submit() }
                SearchField { id: words; Layout.fillWidth: true; placeholder: I18n.t("Title or album contains"); leadingIcon: "music_note"; onAccepted: root.submit() }
                GridLayout {
                    Layout.fillWidth: true
                    columns: card.width > 440 ? 2 : 1
                    columnSpacing: 16
                    rowSpacing: 14
                    MenuField { id: added; Layout.fillWidth: true; label: I18n.t("Liked in the last"); model: root.days; onActivated: v => currentValue = v }
                    MenuField { id: unplayed; Layout.fillWidth: true; label: I18n.t("Not played here for"); model: root.days; onActivated: v => currentValue = v }
                    MenuField {
                        id: sort
                        Layout.fillWidth: true
                        label: I18n.t("Order")
                        model: [
                            { id: "newest", text: I18n.t("Recently liked") },
                            { id: "mostPlayed", text: I18n.t("Most played here") },
                            { id: "leastPlayed", text: I18n.t("Least played here") },
                            { id: "random", text: I18n.t("Random") }
                        ]
                        onActivated: v => currentValue = v
                    }
                    MenuField {
                        id: limit
                        Layout.fillWidth: true
                        label: I18n.t("Size")
                        model: [{ id: 0, text: I18n.t("All tracks") }].concat([25, 50, 100].map(n => ({ id: n, text: I18n.n(n, "{0} track", "{0} tracks") })))
                        onActivated: v => currentValue = v
                    }
                }
                Label {
                    visible: root.failed
                    Layout.fillWidth: true
                    text: I18n.t("Couldn’t save the smart playlist")
                    color: Theme.error
                    wrapMode: Text.Wrap
                }
                RowLayout {
                    Layout.alignment: Qt.AlignRight
                    spacing: 8
                    Button { text: I18n.t("Cancel"); style: "text"; onClicked: root.close() }
                    Button { text: I18n.t("Save"); enabled: name.text.trim() !== ""; onClicked: root.submit() }
                }
            }
        }
    }
}
