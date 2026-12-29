import QtQuick
import QtWebEngine

// Страница клипа (sf-services/src/clip.html). Отдельный файл: QtWebEngine есть не в каждой сборке, и без него
// не должен ломаться ClipView.
WebEngineView {
    id: view
    signal done()
    // история «Итогов года»: страница говорит, что делать дальше
    property bool story: false
    property bool muted: false
    signal told(string what)
    function mute(on) { runJavaScript("mute(" + on + ")") }

    backgroundColor: "black"
    settings.playbackRequiresUserGesture: false
    settings.showScrollBars: false
    onTitleChanged: {
        if (title === "end") done()
        else if (title.startsWith("story:")) {
            const what = title.split(":")[1]
            if (what === "ready") mute(muted)
            else told(what)
        }
    }
    // страница не уходит никуда, кроме себя самой
    onNavigationRequested: request => { if (request.url.toString() !== view.url.toString() && request.isMainFrame) request.reject() }
    onContextMenuRequested: request => request.accepted = true
    onLoadingChanged: info => { if (info.status === WebEngineView.LoadSucceededStatus) forceActiveFocus() }
}
