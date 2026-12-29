// Social — mirror of SocialService: friend activity (friends: FriendActivity keys), messages (chats: Chat keys,
// messages: ChatMessage keys of the open chatId), Spotify Wrapped (wrapped: WrappedPage keys) and the Jam the account is in
// (jam: Jam keys with members; {} — none).
use std::pin::Pin;
use std::sync::Arc;

use cxx_qt::{CxxQtType, Threading};
use cxx_qt_lib::QString;
use sf_services::SocialSnapshot;

use super::{forward_watch, to_qlist, to_qmap};
use crate::context::ctx;
use crate::qt::{QVariantList, QVariantMap};

#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
        include!("cxx-qt-lib/qlist.h");
        type QList_QVariant = cxx_qt_lib::QList<cxx_qt_lib::QVariant>;
        include!("cxx-qt-lib/qmap.h");
        type QMap_QString_QVariant = cxx_qt_lib::QMap<cxx_qt_lib::QMapPair_QString_QVariant>;
    }

    unsafe extern "RustQt" {
        #[qobject]
        #[qproperty(QList_QVariant, friends, READ, NOTIFY = friends_changed)]
        #[qproperty(bool, friends_loaded, cxx_name = "friendsLoaded", READ, NOTIFY = friends_state_changed)]
        #[qproperty(bool, friends_loading, cxx_name = "friendsLoading", READ, NOTIFY = friends_state_changed)]
        #[qproperty(QString, friends_error, cxx_name = "friendsError", READ, NOTIFY = friends_state_changed)]
        #[qproperty(QList_QVariant, chats, READ, NOTIFY = chats_changed)]
        #[qproperty(bool, chats_loaded, cxx_name = "chatsLoaded", READ, NOTIFY = chats_changed)]
        #[qproperty(QString, chats_error, cxx_name = "chatsError", READ, NOTIFY = chats_changed)]
        #[qproperty(QString, chat_id, cxx_name = "chatId", READ, NOTIFY = chat_changed)]
        #[qproperty(QList_QVariant, messages, READ, NOTIFY = chat_changed)]
        #[qproperty(bool, chat_busy, cxx_name = "chatBusy", READ, NOTIFY = chat_changed)]
        #[qproperty(QString, chat_error, cxx_name = "chatError", READ, NOTIFY = chat_changed)]
        #[qproperty(QList_QVariant, wrapped, READ, NOTIFY = wrapped_changed)]
        #[qproperty(bool, wrapped_loading, cxx_name = "wrappedLoading", READ, NOTIFY = wrapped_changed)]
        #[qproperty(QString, wrapped_error, cxx_name = "wrappedError", READ, NOTIFY = wrapped_changed)]
        #[qproperty(QMap_QString_QVariant, jam, READ, NOTIFY = jam_changed)]
        #[qproperty(bool, in_jam, cxx_name = "inJam", READ, NOTIFY = jam_changed)]
        #[qproperty(bool, jam_checked, cxx_name = "jamChecked", READ, NOTIFY = jam_state_changed)]
        #[qproperty(bool, jam_busy, cxx_name = "jamBusy", READ, NOTIFY = jam_state_changed)]
        #[qproperty(QString, jam_error, cxx_name = "jamError", READ, NOTIFY = jam_state_changed)]
        type Social = super::SocialRust;

        #[qsignal]
        #[cxx_name = "friendsChanged"]
        fn friends_changed(self: Pin<&mut Social>);
        #[qsignal]
        #[cxx_name = "friendsStateChanged"]
        fn friends_state_changed(self: Pin<&mut Social>);
        #[qsignal]
        #[cxx_name = "chatsChanged"]
        fn chats_changed(self: Pin<&mut Social>);
        #[qsignal]
        #[cxx_name = "chatChanged"]
        fn chat_changed(self: Pin<&mut Social>);
        #[qsignal]
        #[cxx_name = "wrappedChanged"]
        fn wrapped_changed(self: Pin<&mut Social>);
        #[qsignal]
        #[cxx_name = "jamChanged"]
        fn jam_changed(self: Pin<&mut Social>);
        #[qsignal]
        #[cxx_name = "jamStateChanged"]
        fn jam_state_changed(self: Pin<&mut Social>);

        /// Re-read friend activity (force — even if read moments ago).
        #[qinvokable]
        #[cxx_name = "refreshFriends"]
        fn refresh_friends(self: &Social, force: bool);
        /// Re-read the chat list and the open chat.
        #[qinvokable]
        #[cxx_name = "refreshChats"]
        fn refresh_chats(self: &Social);
        /// Open a chat; "" closes it.
        #[qinvokable]
        #[cxx_name = "openChat"]
        fn open_chat(self: &Social, id: &QString);
        /// Send a text, or a spotify: URI as a card, to the open chat.
        #[qinvokable]
        #[cxx_name = "sendMessage"]
        fn send_message(self: &Social, content: &QString);
        #[qinvokable]
        #[cxx_name = "loadWrapped"]
        fn load_wrapped(self: &Social);
        /// Ask again how many people have opened their Wrapped.
        #[qinvokable]
        #[cxx_name = "refreshWrappedCounter"]
        fn refresh_wrapped_counter(self: &Social);
        /// Loop a 30-second piece behind a Wrapped story; "" stops it.
        #[qinvokable]
        #[cxx_name = "playPreview"]
        fn play_preview(self: &Social, url: &QString);
        #[qinvokable]
        #[cxx_name = "refreshJam"]
        fn refresh_jam(self: &Social);
        /// Start a Jam hosted by this computer.
        #[qinvokable]
        #[cxx_name = "startJam"]
        fn start_jam(self: &Social);
        /// Join by an invite link or code.
        #[qinvokable]
        #[cxx_name = "joinJam"]
        fn join_jam(self: &Social, link: &QString);
        /// Leave the Jam (the host ends it).
        #[qinvokable]
        #[cxx_name = "leaveJam"]
        fn leave_jam(self: &Social);
        /// Copy the invite link; false — no Jam.
        #[qinvokable]
        #[cxx_name = "copyJamLink"]
        fn copy_jam_link(self: &Social) -> bool;
    }

    impl cxx_qt::Threading for Social {}
    impl cxx_qt::Initialize for Social {}
}

#[derive(Default)]
pub struct SocialRust {
    snapshot: SocialSnapshot,
    friends: QVariantList,
    friends_loaded: bool,
    friends_loading: bool,
    friends_error: QString,
    chats: QVariantList,
    chats_loaded: bool,
    chats_error: QString,
    chat_id: QString,
    messages: QVariantList,
    chat_busy: bool,
    chat_error: QString,
    wrapped: QVariantList,
    wrapped_loading: bool,
    wrapped_error: QString,
    jam: QVariantMap,
    in_jam: bool,
    jam_checked: bool,
    jam_busy: bool,
    jam_error: QString,
}

impl qobject::Social {
    fn refresh_friends(&self, force: bool) {
        ctx().services.social.refresh_friends(force);
    }

    fn refresh_chats(&self) {
        ctx().services.social.refresh_chats();
    }

    fn open_chat(&self, id: &QString) {
        ctx().services.social.open_chat(&id.to_string());
    }

    fn send_message(&self, content: &QString) {
        ctx().services.social.send_message(&content.to_string());
    }

    fn load_wrapped(&self) {
        ctx().services.social.load_wrapped();
    }

    fn refresh_wrapped_counter(&self) {
        ctx().services.social.refresh_wrapped_counter();
    }

    fn play_preview(&self, url: &QString) {
        ctx().services.social.play_preview(&url.to_string());
    }

    fn refresh_jam(&self) {
        ctx().services.social.refresh_jam();
    }

    fn start_jam(&self) {
        ctx().services.social.start_jam();
    }

    fn join_jam(&self, link: &QString) {
        ctx().services.social.join_jam(&link.to_string());
    }

    fn leave_jam(&self) {
        ctx().services.social.leave_jam();
    }

    fn copy_jam_link(&self) -> bool {
        let link = self.rust().snapshot.jam.as_ref().map(|jam| jam.share_url.clone()).unwrap_or_default();
        if link.is_empty() {
            return false;
        }
        crate::qt::copy_to_clipboard(&link);
        true
    }

    fn apply(mut self: Pin<&mut Self>, next: SocialSnapshot) {
        let prev = std::mem::replace(&mut self.as_mut().rust_mut().snapshot, next.clone());
        if prev == next {
            return;
        }
        let friends = !Arc::ptr_eq(&prev.friends, &next.friends) && prev.friends != next.friends;
        let friends_state = prev.friends_loaded != next.friends_loaded
            || prev.friends_loading != next.friends_loading
            || prev.friends_error != next.friends_error;
        let chat_list = !Arc::ptr_eq(&prev.chats, &next.chats);
        let chats = chat_list || prev.chats_loaded != next.chats_loaded || prev.chats_error != next.chats_error;
        let messages = !Arc::ptr_eq(&prev.messages, &next.messages);
        let chat = messages || prev.chat_id != next.chat_id || prev.chat_busy != next.chat_busy || prev.chat_error != next.chat_error;
        let pages = !Arc::ptr_eq(&prev.wrapped, &next.wrapped);
        let wrapped = pages || prev.wrapped_loading != next.wrapped_loading || prev.wrapped_error != next.wrapped_error;
        let jam = prev.jam != next.jam;
        let jam_state =
            prev.jam_checked != next.jam_checked || prev.jam_busy != next.jam_busy || prev.jam_error != next.jam_error;
        let mut this = self.as_mut().rust_mut();
        if friends {
            this.friends = to_qlist(&next.friends);
        }
        if chat_list {
            this.chats = to_qlist(&next.chats);
        }
        if messages {
            this.messages = to_qlist(&next.messages);
        }
        if pages {
            this.wrapped = to_qlist(&next.wrapped);
        }
        if jam {
            this.jam = next.jam.as_ref().map(to_qmap).unwrap_or_default();
            this.in_jam = next.jam.is_some();
        }
        Self::copy_state(&mut this, &next);
        if friends {
            self.as_mut().friends_changed();
        }
        if friends_state {
            self.as_mut().friends_state_changed();
        }
        if chats {
            self.as_mut().chats_changed();
        }
        if chat {
            self.as_mut().chat_changed();
        }
        if wrapped {
            self.as_mut().wrapped_changed();
        }
        if jam {
            self.as_mut().jam_changed();
        }
        if jam_state {
            self.as_mut().jam_state_changed();
        }
    }

    fn copy_state(this: &mut SocialRust, snapshot: &SocialSnapshot) {
        this.friends_loaded = snapshot.friends_loaded;
        this.friends_loading = snapshot.friends_loading;
        this.friends_error = QString::from(snapshot.friends_error.as_str());
        this.chats_loaded = snapshot.chats_loaded;
        this.chats_error = QString::from(snapshot.chats_error.as_str());
        this.chat_id = QString::from(snapshot.chat_id.as_str());
        this.chat_busy = snapshot.chat_busy;
        this.chat_error = QString::from(snapshot.chat_error.as_str());
        this.wrapped_loading = snapshot.wrapped_loading;
        this.wrapped_error = QString::from(snapshot.wrapped_error.as_str());
        this.jam_checked = snapshot.jam_checked;
        this.jam_busy = snapshot.jam_busy;
        this.jam_error = QString::from(snapshot.jam_error.as_str());
    }
}

impl cxx_qt::Initialize for qobject::Social {
    fn initialize(mut self: Pin<&mut Self>) {
        let mut watch = ctx().services.social.watch();
        let snapshot = watch.borrow_and_update().clone();
        let mut this = self.as_mut().rust_mut();
        this.friends = to_qlist(&snapshot.friends);
        this.chats = to_qlist(&snapshot.chats);
        this.messages = to_qlist(&snapshot.messages);
        this.wrapped = to_qlist(&snapshot.wrapped);
        this.jam = snapshot.jam.as_ref().map(to_qmap).unwrap_or_default();
        this.in_jam = snapshot.jam.is_some();
        Self::copy_state(&mut this, &snapshot);
        this.snapshot = snapshot;
        forward_watch(self.qt_thread(), watch, Self::apply);
    }
}
