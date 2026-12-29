import QtQuick
import Md3
import Materialfy.Core

// Клип поверх экрана плеера: песня на паузе, после клипа она играет дальше с того же места.
// На телефоне клип показывает свой экран Android (ClipActivity).
Item {
    id: root

    readonly property bool open: page.source.toString() !== "" || _asked
    property bool _asked: false
    property bool _resume: false
    property string _url: ""
    signal failed(string text)

    function watch(url, title) {
        _url = url
        _asked = true
        _resume = Player.playing
        if (_resume)
            Player.togglePlay()
        Catalog.openClip(url, title)
    }
    // видео без своей песни (привет от исполнителя в итогах года); запасного адреса в браузере у него нет
    function watchManifest(id, title) {
        _url = ""
        _asked = true
        Catalog.openClip("manifest:" + id, title)
    }
    function close() {
        _asked = false
        page.setSource("")
        if (_resume && !Player.playing)
            Player.togglePlay()
        _resume = false
    }
    // без QtWebEngine или Widevine остаётся браузер
    function _browser() {
        _resume = false
        close()
        if (_url !== "")
            Qt.openUrlExternally(_url)
        else
            failed(I18n.t("Couldn't play the video"))
    }

    Connections {
        target: Catalog
        function onClipReady(address, error) {
            if (!root._asked)
                return
            if (address === "") {
                root.close()
                root.failed(error)
            } else if (Theme.mobile) {
                MobileShell.openClip(address, root._resume)
                root._resume = false
                root.close()
            } else {
                page.setSource("ClipPage.qml", { url: address })
            }
        }
    }

    visible: open
    Rectangle {
        anchors.fill: parent
        color: "black"
        MouseArea { anchors.fill: parent; hoverEnabled: true; preventStealing: true; onWheel: wheel => wheel.accepted = true }
    }
    LoadingIndicator { anchors.centerIn: parent; visible: root._asked && page.status !== Loader.Ready }
    Loader {
        id: page
        anchors.fill: parent
        onStatusChanged: if (status === Loader.Error) root._browser()
    }
    Connections {
        target: page.item
        ignoreUnknownSignals: true
        function onDone() { root.close() }
    }
}
