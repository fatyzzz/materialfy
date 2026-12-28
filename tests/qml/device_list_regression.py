"""Run the device menu regressions without a Spotify session."""

import unittest

import shiboken6
from PySide6.QtCore import QMetaObject, QObject
from PySide6.QtGui import QGuiApplication
from PySide6.QtTest import QTest

import shared_regression as shared

DEVICES = """
    property ListModel devices: ListModel {
        function find(role, value) {
            for (let i = 0; i < count; ++i)
                if (get(i)[role] === value) return i
            return -1
        }
        // ListElement does not allow a role named "id"
        Component.onCompleted: [
            { id: "pc", name: "Desk", type: "computer", isActive: true, isThisComputer: true, volume: 60, source: "api" },
            { id: "phone", name: "Phone", type: "smartphone", isActive: false, isThisComputer: false, volume: 50, source: "api" },
            { id: "tv", name: "Living room", type: "tv", isActive: false, isThisComputer: false, volume: -1, source: "zeroconf" }
        ].forEach(device => append(Object.assign({ isRestricted: false, supportsVolume: true }, device)))
    }
    property var active: devices.count > 0 ? devices.get(0) : ({})
    property bool loading: false
    property string transferringTo: ""
    property string errorText: ""
    property string thisDeviceId: "pc"
    property string thisDeviceName: "Desk"
    property var calls: []
    function refresh() { calls = calls.concat(["refresh"]) }
    function rescan() { calls = calls.concat(["rescan"]) }
    function transfer(id) { calls = calls.concat(["transfer " + id]) }
    function transferHere() { calls = calls.concat(["here"]) }
    function activateReceiver(id) { calls = calls.concat(["activate " + id]) }
"""

SINGLETONS = {
    "Devices": DEVICES,
    "Player": """
        property bool playing: true; property bool remote: false; property bool canSetVolume: true
        property real volume: 0.6; property string localState: "ready"
        property bool hasTrack: true; property bool isEpisode: false; property var track: ({})
    """,
    "Social": """
        property bool inJam: false; property bool jamBusy: false; property int started: 0
        function startJam() { started++ }
    """,
}


class DeviceListTests(shared.SharedQmlTests):
    def setUp(self):
        super().setUp()
        core = shared.Path(self.directory.name) / "Materialfy/Core"
        for name, body in SINGLETONS.items():
            (core / f"{name}.qml").write_text(
                "pragma Singleton\nimport QtQuick\nQtObject {\n" + body + "\n}", encoding="utf-8"
            )
        with (core / "qmldir").open("a", encoding="utf-8") as qmldir:
            qmldir.writelines(f"singleton {name} 1.0 {name}.qml\n" for name in SINGLETONS)
        self.replace(core / "Auth.qml", 'property string state: "signedIn"', """
            property string state: "signedIn"; property bool premium: true; property string playbackState: "ready"
            property string displayName: ""; property var account: ({})
        """)
        self.replace(core / "Settings.qml", "property string animations", """
            property var audioDevices: ["Headphones"]; property string audioDevice: ""; property int audioRefreshes: 0
            property string rightPanelTab: "devices"
            function refreshAudioDevices() { audioRefreshes++ }
            property string animations""")

    def tearDown(self):
        # the window must go before the singletons its bindings read
        for owned in (self.obj, self.component, self.engine):
            shiboken6.delete(owned)
        super().tearDown()

    @staticmethod
    def replace(path, old, new):
        text = path.read_text(encoding="utf-8")
        assert old in text
        path.write_text(text.replace(old, new), encoding="utf-8")

    def menu(self):
        return self.create("""
            import "../app" as App
            Window {
                width: 340; height: 620; visible: true; color: Theme.surfaceContainerLow
                property alias live: list.live
                readonly property var calls: Devices.calls
                readonly property int jams: Social.started
                readonly property string tab: Settings.rightPanelTab
                readonly property int audioRefreshes: Settings.audioRefreshes
                App.DeviceList { id: list; objectName: "list"; x: 8; width: 324 }
            }
        """)

    def rows(self, item):
        """Repeater delegates are visual children only, so findChildren does not see them."""
        found = [item] if item.metaObject().className().startswith("DeviceRow") and item.isVisible() else []
        return found + [row for child in item.childItems() for row in self.rows(child)]

    def test_a_network_receiver_is_activated_by_id_and_a_listed_device_is_transferred(self):
        window = self.menu()
        QTest.qWait(50)
        rows = self.rows(window.contentItem())
        self.assertEqual([row.property("title") for row in rows], ["Phone", "Living room"])
        self.assertEqual(rows[1].property("subtitle"), "TV · on your network")
        for row in rows:
            QMetaObject.invokeMethod(row, "activated")
        self.assertEqual(window.property("calls").toVariant(), ["transfer phone", "activate tv"])
        window.close()

    def test_the_network_is_searched_again_only_while_the_menu_is_shown(self):
        window = self.menu()
        timer = next(t for t in window.findChildren(QObject) if t.metaObject().className().startswith("QQmlTimer") and t.property("interval") == 10000)
        self.assertFalse(timer.property("running"))
        self.assertEqual(window.property("audioRefreshes"), 0)
        window.setProperty("live", True)
        window.requestActivate()
        QTest.qWait(50)
        self.assertTrue(timer.property("running"))
        self.assertEqual(window.property("audioRefreshes"), 1)
        window.setProperty("live", False)
        self.assertFalse(timer.property("running"))
        window.close()


# the shared cases run in shared_regression.py
for name in dir(shared.SharedQmlTests):
    if name.startswith("test_"):
        setattr(DeviceListTests, name, None)


if __name__ == "__main__":
    app = QGuiApplication([])
    unittest.main(verbosity=2)
