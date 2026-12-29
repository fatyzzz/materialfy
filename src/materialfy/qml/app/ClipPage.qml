import QtQuick
import QtWebEngine

// Страница клипа (sf-services/src/clip.html). Отдельный файл: QtWebEngine есть не в каждой сборке, и без него
// не должен ломаться ClipView.
WebEngineView {
    id: view
    signal done()

    backgroundColor: "black"
    settings.playbackRequiresUserGesture: false
    settings.showScrollBars: false
    onTitleChanged: if (title === "end") done()
    // страница не уходит никуда, кроме себя самой
    onNavigationRequested: request => { if (request.url.toString() !== view.url.toString() && request.isMainFrame) request.reject() }
    onContextMenuRequested: request => request.accepted = true
    onLoadingChanged: info => { if (info.status === WebEngineView.LoadSucceededStatus) forceActiveFocus() }
}
