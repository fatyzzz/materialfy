import QtQuick
import QtQuick.Layouts
import Md3
import Materialfy.Core

// Spotify Soloist backend selector and setup controls (desktop only).
// Shared between SettingsPage (Playback card) and PlaybackSetupPage.
ColumnLayout {
    id: root

    property bool compact: false
    readonly property bool supported: Settings.soloistSupported === true && !Theme.mobile
    readonly property bool active: supported && Settings.playbackBackend === "soloist"
    readonly property string st: Settings.soloistState ?? "stopped"
    readonly property bool busy: st === "downloading" || st === "starting"

    Layout.fillWidth: true
    spacing: 14

    function _statusDescription() {
        const ver = (Settings.soloistVersion ?? "") !== "" ? ("v" + Settings.soloistVersion) : ""
        if (st === "downloading")
            return I18n.t("Downloading official Spotify Soloist binary…")
        if (!Settings.soloistInstalled)
            return I18n.t("Download the official Spotify Soloist headless player to play audio on this computer.")
        if (st === "needsApiKey")
            return ver !== "" ? I18n.t("Installed ({0}) · Enter your Soloist API key below", ver)
                              : I18n.t("Installed · Enter your Soloist API key below")
        if (st === "starting")
            return ver !== "" ? I18n.t("Starting Spotify Soloist ({0})…", ver) : I18n.t("Starting Spotify Soloist…")
        if (st === "pairing")
            return ver !== "" ? I18n.t("Waiting to pair ({0}) · Select this computer in Spotify", ver)
                              : I18n.t("Waiting to pair · Select this computer in Spotify")
        if (st === "ready")
            return ver !== "" ? I18n.t("Connected ({0}) · Lossless up to 24-bit/44.1 kHz", ver)
                              : I18n.t("Connected · Lossless up to 24-bit/44.1 kHz")
        if (st === "expired")
            return I18n.t("Soloist builds expire after 90 days. Download the latest build.")
        return ver !== "" ? I18n.t("Installed ({0})", ver) : I18n.t("Installed")
    }

    // One-click recovery when Spotify refuses librespot audio keys (librespot#1649 / issue #32)
    SettingsBanner {
        kind: "error"
        icon: "block"
        shown: root.supported && !root.active && Player.audioKeyRefused === true
        title: I18n.t("Built-in playback is blocked for this account")
        text: I18n.t("Spotify doesn’t issue librespot audio keys to newer accounts. Switch to Spotify Soloist (official headless client) to play music on this computer, including lossless audio.")
        actionText: I18n.t("Switch to Soloist")
        actionIcon: "graphic_eq"
        onAction: Settings.useSoloist()
    }

    // Engine selector: built-in librespot vs official Spotify Soloist
    SettingRow {
        visible: root.supported
        title: I18n.t("Playback engine")
        description: root.active
            ? I18n.t("Official Spotify headless client. Supports lossless audio and accounts blocked by librespot.")
            : I18n.t("Built-in librespot player. Switch to Spotify Soloist if Spotify refuses audio keys for your account.")
        ButtonGroup {
            model: [I18n.t("Built-in"), "Spotify Soloist"]
            autoSelect: false
            size: root.compact ? "xs" : "s"
            currentIndex: root.active ? 1 : 0
            onActivated: i => Settings.playbackBackend = i === 1 ? "soloist" : "librespot"
        }
    }

    // Soloist pairing guidance
    SettingsBanner {
        kind: "info"
        icon: "devices"
        shown: root.active && root.st === "pairing"
        busy: false
        title: I18n.t("Pair Spotify Soloist once")
        text: I18n.t("Open the official Spotify app on this computer (or on your phone if your firewall allows local connections) and select “{0}” in the Devices picker. Materialfy will start playing here as soon as it connects.", Settings.soloistDeviceName || "Materialfy")
    }

    // Soloist expired / error banner
    SettingsBanner {
        kind: "error"
        icon: root.st === "expired" ? "download" : "error"
        shown: root.active && (root.st === "expired" || (root.st === "error" && (Settings.soloistError ?? "") !== ""))
        busy: root.st === "downloading"
        title: root.st === "expired" ? I18n.t("Spotify Soloist build expired") : I18n.t("Spotify Soloist error")
        text: Settings.soloistError ?? ""
        actionText: root.st === "expired" ? I18n.t("Update") : I18n.t("Retry")
        actionIcon: root.st === "expired" ? "download" : "refresh"
        onAction: {
            if (root.st === "expired")
                Settings.downloadSoloist()
            else
                Settings.applyEngineSettings()
        }
    }

    // Binary download / update row
    SettingRow {
        visible: root.active
        title: "Spotify Soloist"
        description: root._statusDescription()
        Row {
            spacing: 8
            LoadingIndicator {
                anchors.verticalCenter: parent.verticalCenter
                visible: root.busy
                running: !Theme.calm
                size: 26
            }
            Button {
                anchors.verticalCenter: parent.verticalCenter
                enabled: !root.busy
                text: Settings.soloistInstalled ? I18n.t("Update") : I18n.t("Download")
                icon: "download"
                style: Settings.soloistInstalled ? "tonal" : "filled"
                size: "xs"
                onClicked: Settings.downloadSoloist()
            }
        }
    }

    // Personal Soloist API key row (stored in OS keyring, never shown back in QML)
    SettingRow {
        visible: root.active
        title: I18n.t("Soloist API key")
        description: I18n.t("Personal key from Spotify for Developers. Stored securely in your system credential store.")
        Row {
            spacing: 8
            TextField {
                id: apiKeyField
                anchors.verticalCenter: parent.verticalCenter
                width: root.compact ? 170 : 220
                placeholderText: Settings.soloistKeySet ? "••••••••" : I18n.t("Paste API key")
                echoMode: TextInput.Password
                function commit() {
                    const k = text.trim()
                    if (k !== "")
                        Settings.setSoloistApiKey(k)
                    text = ""
                }
                onAccepted: commit()
                Connections {
                    target: apiKeyField.inputItem
                    function onActiveFocusChanged() {
                        if (!apiKeyField.inputItem.activeFocus)
                            apiKeyField.commit()
                    }
                }
            }
            Button {
                anchors.verticalCenter: parent.verticalCenter
                visible: Settings.soloistKeySet
                text: I18n.t("Remove")
                style: "outlined"
                size: "xs"
                onClicked: Settings.setSoloistApiKey("")
            }
            Button {
                anchors.verticalCenter: parent.verticalCenter
                text: I18n.t("Get key")
                icon: "open_in_new"
                style: "text"
                size: "xs"
                onClicked: Settings.openSoloistDocs()
            }
        }
    }

    // Optional custom binary path override
    SettingRow {
        visible: root.active
        title: I18n.t("Custom Soloist path")
        description: (Settings.soloistBinaryPath ?? "") !== ""
            ? I18n.t("Using: {0}", Settings.soloistBinaryPath)
            : I18n.t("Optional path to an existing soloist binary (leave blank for managed download or PATH)")
        TextField {
            id: pathField
            implicitWidth: root.compact ? 200 : 260
            text: Settings.soloistPath ?? ""
            placeholderText: I18n.t("Automatic")
            leadingIcon: "folder_open"
            function commit() {
                const v = text.trim()
                if (v !== (Settings.soloistPath ?? ""))
                    Settings.soloistPath = v
            }
            onAccepted: commit()
            Connections {
                target: pathField.inputItem
                function onActiveFocusChanged() {
                    if (!pathField.inputItem.activeFocus)
                        pathField.commit()
                }
            }
        }
    }
}
