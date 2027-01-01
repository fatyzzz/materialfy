import QtQuick
import Md3
import Materialfy.Core

// Куда идёт звук этого компьютера. Выбранное, но отключённое устройство остаётся в списке:
// звук вернётся на него сам, когда оно появится.
MenuField {
    readonly property var devices: Settings.audioDevices ?? []
    leadingIcon: "speaker"
    model: [{ id: "", text: I18n.t("System default") }]
        .concat(devices.map(d => ({ id: d, text: d })))
        .concat(Settings.audioDevice !== "" && !devices.includes(Settings.audioDevice)
            ? [{ id: Settings.audioDevice, text: I18n.t("{0} (disconnected)", Settings.audioDevice) }] : [])
    currentValue: Settings.audioDevice
    onActivated: v => Settings.audioDevice = v
}
