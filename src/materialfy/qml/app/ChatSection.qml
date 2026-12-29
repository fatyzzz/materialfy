import QtQuick
import QtQuick.Layouts
import Md3
import Materialfy.Core

// Сообщения Spotify во вкладке «Друзья»: список чатов, а поверх него — открытый чат (Social.chatId).
ColumnLayout {
    id: root

    property real now: Date.now()
    readonly property var chats: Social.chats ?? []
    readonly property var chat: chats.find(c => c.id === Social.chatId) ?? {}
    readonly property bool open: (Social.chatId ?? "") !== ""

    spacing: 8

    // чем сообщение видно в списке: текст, название песни или что это было
    function preview(m) {
        if (!m)
            return ""
        const text = m.kind === "text" ? m.text
            : m.kind === "share" ? [m.title, m.subtitle].filter(t => t).join(", ") || I18n.t("Shared from Spotify")
            : m.kind === "jam" ? I18n.t("Invited to a Jam")
            : m.kind === "sticker" ? I18n.t("Sticker")
            : I18n.t("Taste match")
        return m.mine ? I18n.t("You: {0}", text) : text
    }
    function send(content) {
        Social.sendMessage(content)
        field.text = ""
    }

    RowLayout {
        Layout.fillWidth: true
        Layout.leftMargin: root.open ? 0 : 8
        Layout.topMargin: 8
        Layout.preferredHeight: 44
        spacing: 8
        IconButton {
            visible: root.open
            icon: "arrow_back"
            Accessible.name: I18n.t("Back")
            onClicked: Social.openChat("")
        }
        Avatar {
            visible: root.open
            size: 32
            name: root.chat.name ?? ""
            source: root.chat.avatar ?? ""
        }
        Label {
            Layout.fillWidth: true
            text: root.open ? (root.chat.name ?? "") : I18n.t("Messages")
            type: "titleSmall"
        }
        LoadingIndicator {
            visible: Social.chatBusy === true
            running: visible && !Theme.calm
            size: 28
        }
    }

    Label {
        visible: text !== ""
        Layout.fillWidth: true
        Layout.leftMargin: 8
        text: (root.open ? Social.chatError : Social.chatsError) ?? ""
        type: "bodySmall"
        color: Theme.error
        wrapMode: Text.WordWrap
        elide: Text.ElideNone
    }
    Label {
        visible: !root.open && Social.chatsLoaded === true && root.chats.length === 0
        Layout.fillWidth: true
        Layout.leftMargin: 8
        text: I18n.t("No messages yet. Start a chat in the Spotify app on your phone")
        type: "bodyMedium"
        color: Theme.fgSurfaceVariant
        wrapMode: Text.WordWrap
        elide: Text.ElideNone
    }

    Repeater {
        model: root.open ? [] : root.chats
        Item {
            id: row
            required property var modelData
            readonly property var last: (modelData.messages ?? []).slice(-1)[0]
            Layout.fillWidth: true
            implicitHeight: 60
            StateLayer {
                anchors.fill: parent
                radius: Theme.shape.medium
                onClicked: Social.openChat(row.modelData.id)
            }
            RowLayout {
                anchors.fill: parent
                anchors.leftMargin: 8
                anchors.rightMargin: 8
                spacing: 12
                Avatar { size: 44; name: row.modelData.name ?? ""; source: row.modelData.avatar ?? "" }
                ColumnLayout {
                    Layout.fillWidth: true
                    spacing: 1
                    RowLayout {
                        Layout.fillWidth: true
                        spacing: 6
                        Label { Layout.fillWidth: true; text: row.modelData.name ?? ""; type: "titleSmall" }
                        Label {
                            text: { void root.now; return row.last ? I18n.relative(row.last.timestamp) : "" }
                            type: "labelSmall"
                            color: Theme.fgSurfaceVariant
                        }
                    }
                    Label {
                        Layout.fillWidth: true
                        text: root.preview(row.last)
                        type: "bodyMedium"
                        color: Theme.fgSurfaceVariant
                    }
                }
            }
        }
    }

    Repeater {
        model: root.open ? (Social.messages ?? []) : []
        Item {
            id: line
            required property var modelData
            required property int index
            readonly property bool mine: modelData.mine === true
            readonly property bool share: modelData.kind === "share"
            // в группе подпись автора — только когда он сменился
            readonly property bool named: !mine && (root.chat.name ?? "").includes(", ")
                && (index === 0 || Social.messages[index - 1].author !== modelData.author)
            Layout.fillWidth: true
            implicitHeight: bubble.height + (named ? who.implicitHeight + 2 : 0)

            Label {
                id: who
                visible: line.named
                x: 12
                text: line.modelData.author ?? ""
                type: "labelSmall"
                color: Theme.fgSurfaceVariant
            }
            Rectangle {
                id: bubble
                readonly property real limit: line.width * 0.86
                anchors.bottom: parent.bottom
                x: line.mine ? line.width - width : 0
                width: line.share ? limit : Math.min(limit, words.implicitWidth + 28)
                height: line.share ? 64 : words.height + (join.visible ? join.height + 8 : 0) + 20
                radius: Theme.shape.large
                color: line.mine ? Theme.primaryContainer : Theme.surfaceContainerHigh

                StateLayer {
                    anchors.fill: parent
                    visible: line.share
                    radius: parent.radius
                    onClicked: {
                        const uri = line.modelData.uri
                        if (uri.startsWith("spotify:track:"))
                            Player.playUris([uri], 0)
                        else
                            Catalog.openUri(uri)
                    }
                }
                RowLayout {
                    visible: line.share
                    anchors.fill: parent
                    anchors.margins: 8
                    spacing: 12
                    MorphImage {
                        Layout.preferredWidth: 48
                        Layout.preferredHeight: 48
                        source: line.modelData.cover ?? ""
                        shape: "softSquare"
                    }
                    ColumnLayout {
                        Layout.fillWidth: true
                        spacing: 0
                        Label {
                            Layout.fillWidth: true
                            text: line.modelData.title || I18n.t("Shared from Spotify")
                            type: "titleSmall"
                            color: line.mine ? Theme.fgPrimaryContainer : Theme.fgSurface
                        }
                        Label {
                            Layout.fillWidth: true
                            visible: text !== ""
                            text: line.modelData.subtitle ?? ""
                            type: "bodySmall"
                            color: line.mine ? Theme.fgPrimaryContainer : Theme.fgSurfaceVariant
                        }
                    }
                }
                Label {
                    id: words
                    visible: !line.share
                    x: 14
                    y: 10
                    width: Math.min(implicitWidth, bubble.limit - 28)
                    text: line.modelData.kind === "text" ? line.modelData.text : root.preview({ kind: line.modelData.kind })
                    textFormat: Text.PlainText
                    type: "bodyMedium"
                    color: line.mine ? Theme.fgPrimaryContainer : Theme.fgSurface
                    wrapMode: Text.Wrap
                    elide: Text.ElideNone
                }
                Button {
                    id: join
                    visible: line.modelData.kind === "jam" && !line.mine
                    x: 14
                    anchors.top: words.bottom
                    anchors.topMargin: 8
                    size: "xs"
                    style: "tonal"
                    text: I18n.t("Join")
                    onClicked: Social.joinJam(line.modelData.uri)
                }
            }
        }
    }

    RowLayout {
        visible: root.open
        Layout.fillWidth: true
        Layout.topMargin: 4
        spacing: 4
        TextField {
            id: field
            Layout.fillWidth: true
            placeholderText: I18n.t("Message")
            maximumLength: 2000
            onAccepted: if (text.trim() !== "" && Social.chatBusy !== true) root.send(text)
        }
        IconButton {
            icon: "music_note"
            // у файла с диска нет страницы в Spotify
            enabled: /^[A-Za-z0-9]{22}$/.test(Player.trackId) && Social.chatBusy !== true
            Accessible.name: I18n.t("Send the song that is playing")
            onClicked: Social.sendMessage((Player.isEpisode ? "spotify:episode:" : "spotify:track:") + Player.trackId)
        }
        IconButton {
            icon: "arrow_upward"
            style: "filled"
            enabled: field.text.trim() !== "" && Social.chatBusy !== true
            Accessible.name: I18n.t("Send")
            onClicked: root.send(field.text)
        }
    }
}
