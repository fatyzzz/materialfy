import QtQuick
import QtQuick.Layouts
import Md3
import Materialfy.Core
import ".."

// «Друзья» на телефоне: Jam и активность друзей. На десктопе это вкладка правой панели, а здесь её нет.
Page {
    id: page
    title: I18n.t("Friends")
    pullToRefresh: Auth.state === "signedIn"
    refreshing: Social.friendsLoading === true
    onPullRefresh: Social.refreshFriends(true)

    // листает страница, панель стоит во весь рост
    FriendsPanel {
        Layout.fillWidth: true
        Layout.preferredHeight: contentHeight
        interactive: false
        clip: false
        shown: page.visible
    }
}
