"""Run the video button regressions without a Spotify session."""

import unittest

import shiboken6
from PySide6.QtCore import Q_ARG, QMetaObject
from PySide6.QtGui import QGuiApplication

import shared_regression as shared

SINGLETONS = {
    "Devices": """
        property ListModel devices: ListModel {
            // ListElement does not allow a role named "id"
            Component.onCompleted: [
                { id: "pc", name: "Desk", type: "computer", isThisComputer: true, source: "api" },
                { id: "phone", name: "Phone", type: "smartphone", isThisComputer: false, source: "api" },
                { id: "tv", name: "Living room", type: "tv", isThisComputer: false, source: "zeroconf" }
            ].forEach(device => append(Object.assign({ isRestricted: false }, device)))
        }
        function refresh() {}
    """,
    "Player": """
        property bool playing: true; property bool remote: false; property bool hasTrack: true
        property bool isEpisode: false; property string trackId: "song"; property string videoMode: ""; property string title: "Song"
        property var calls: []
        signal trackChanged()
        function setVideo(on) { calls = calls.concat(["video " + on]) }
        function playVideoOn(id) { calls = calls.concat(["on " + id]) }
        function togglePlay() { calls = calls.concat(["toggle"]) }
    """,
    "Catalog": """
        property var asked: []
        signal videoReady(string trackId, string url)
        function requestVideo(id) { asked = asked.concat([id]) }
    """,
}


class VideoButtonTests(shared.SharedQmlTests):
    def setUp(self):
        super().setUp()
        core = shared.Path(self.directory.name) / "Materialfy/Core"
        for name, body in SINGLETONS.items():
            (core / f"{name}.qml").write_text(
                "pragma Singleton\nimport QtQuick\nQtObject {\n" + body + "\n}", encoding="utf-8"
            )
        with (core / "qmldir").open("a", encoding="utf-8") as qmldir:
            qmldir.writelines(f"singleton {name} 1.0 {name}.qml\n" for name in SINGLETONS if name != "Catalog")

    def tearDown(self):
        # the window must go before the singletons its bindings read
        for owned in (self.obj, self.component, self.engine):
            shiboken6.delete(owned)
        super().tearDown()

    def test_the_video_button_offers_official_devices_and_follows_the_playing_one(self):
        window = self.create("""
            import "../app" as App
            Window {
                width: 340; height: 200; visible: true
                property alias shown: video.shown
                property alias label: video.label
                property alias live: video.live
                readonly property var asked: Catalog.asked
                readonly property var calls: Player.calls
                readonly property string offered: menu.items.map(item => item.id ?? "-").join()
                function answer(id, url) { Catalog.videoReady(id, url) }
                function remote(mode) { Player.remote = true; Player.videoMode = mode }
                function pick(id) { menu.triggered(id, null) }
                function press() { video.activate() }
                readonly property var watched: clip.watched
                QtObject {
                    id: menu
                    property var items: []
                    signal triggered(string id, var item)
                    function open(list, point, size) { items = list }
                }
                QtObject { id: clip; property var watched: []; function watch(url, title) { watched = watched.concat([url]) } }
                App.VideoButton { id: video; menu: menu; clip: clip }
            }
        """)
        call = lambda name, *args: QMetaObject.invokeMethod(window, name, *(Q_ARG("QVariant", arg) for arg in args))
        self.assertEqual(window.property("asked").toVariant(), [])
        window.setProperty("live", True)
        self.assertEqual(window.property("asked").toVariant(), ["song"])
        self.assertFalse(window.property("shown"))
        call("answer", "another", "https://open.spotify.com/track/x")
        self.assertFalse(window.property("shown"))
        call("answer", "song", "https://open.spotify.com/track/x")
        self.assertTrue(window.property("shown"))
        call("press")
        # a receiver found on the network cannot show the video
        self.assertEqual(window.property("offered"), "here,device:phone,-,browser")
        call("pick", "here")
        self.assertEqual(window.property("watched").toVariant(), ["https://open.spotify.com/track/x"])
        call("pick", "device:phone")
        call("remote", "")
        self.assertFalse(window.property("shown"))
        for mode, label in (("audio", "Video"), ("video", "Audio")):
            call("remote", mode)
            self.assertEqual((window.property("shown"), window.property("label")), (True, label))
            call("press")
        self.assertEqual(window.property("calls").toVariant(), ["on phone", "video true", "video false"])
        window.close()


# the shared cases run in shared_regression.py
for name in dir(shared.SharedQmlTests):
    if name.startswith("test_"):
        setattr(VideoButtonTests, name, None)


if __name__ == "__main__":
    app = QGuiApplication([])
    unittest.main(verbosity=2)
