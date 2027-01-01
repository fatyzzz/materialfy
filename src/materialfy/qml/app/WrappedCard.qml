import QtQuick
import QtQuick.Layouts
import Md3
import Materialfy.Core

// Вход в «Итоги года» Spotify: сами истории — WrappedStory поверх окна.
ColumnLayout {
    id: root

    property bool narrow: false
    readonly property var pages: Social.wrapped ?? []
    readonly property var _minutes: pages.find(page => page.kind === "count" && page.id.startsWith("minutes"))

    visible: pages.length > 0 || (Social.wrappedError ?? "") !== ""
    spacing: 12
    Component.onCompleted: Social.loadWrapped()
    Connections {
        target: Auth
        function onPlaybackChanged() { if (Auth.playbackState === "ready") Social.loadWrapped() }
    }

    SectionHeader {
        text: I18n.t("Spotify Wrapped")
        actionText: root.pages.length === 0 ? I18n.t("Retry") : ""
        onAction: Social.loadWrapped()
    }
    Label {
        visible: root.pages.length === 0
        Layout.fillWidth: true
        text: Social.wrappedError ?? ""
        type: "bodyMedium"
        color: Theme.fgSurfaceVariant
        wrapMode: Text.WordWrap
    }
    Rectangle {
        visible: root.pages.length > 0
        Layout.fillWidth: true
        implicitHeight: line.implicitHeight + 40
        radius: Theme.shape.extraLarge
        color: Theme.surfaceContainerHigh
        RowLayout {
            id: line
            anchors.left: parent.left
            anchors.right: parent.right
            anchors.verticalCenter: parent.verticalCenter
            anchors.margins: 24
            spacing: 16
            ColumnLayout {
                Layout.fillWidth: true
                spacing: 0
                Label { Layout.fillWidth: true; visible: text !== ""; text: root._minutes?.big ?? ""; type: root.narrow ? "displaySmall" : "displayLarge"; weight: 800; color: Theme.primary }
                Label { Layout.fillWidth: true; text: root._minutes?.title ?? root.pages[0]?.title ?? ""; type: "titleMedium"; color: Theme.fgSurface; wrapMode: Text.WordWrap }
            }
            Button { text: I18n.t("Watch here"); icon: "play_arrow"; onClicked: story.item.show(0) }
        }
        StateLayer { anchors.fill: parent; z: -1; radius: parent.radius; onClicked: story.item.show(0) }
    }
    Loader {
        id: story
        active: root.pages.length > 0
        parent: root.Window.window?.contentItem ?? root
        anchors.fill: parent
        z: 200
        sourceComponent: WrappedStory {}
    }
}
