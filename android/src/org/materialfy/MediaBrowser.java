// Медиабраузер: отдаёт системе медиасессию приложения (PlayerSession). По нему системные плееры (Origin Player vivo,
// карточка медиа Android) находят приложение и подключаются к сессии: название, обложку, позицию и кнопки они
// берут из неё. Подключение принимается всегда — сессия создаётся при первом запросе, а трек в ней появится, как
// только приложение начнёт играть. Каталога нет — список пуст, кроме запроса «последнее» (EXTRA_RECENT): по нему
// карточка предлагает продолжить, когда приложение уже закрыто.
package org.materialfy;

import android.media.MediaDescription;
import android.media.browse.MediaBrowser.MediaItem;
import android.os.Bundle;
import android.service.media.MediaBrowserService;

import java.util.ArrayList;
import java.util.List;

public class MediaBrowser extends MediaBrowserService
{
    private static final String ROOT = "materialfy";
    private static final String RECENT = "recent";

    @Override
    public void onCreate()
    {
        super.onCreate();
        setSessionToken(PlayerSession.get(this).getSessionToken());
    }

    @Override
    public BrowserRoot onGetRoot(String clientPackageName, int clientUid, Bundle rootHints)
    {
        if (rootHints != null && rootHints.getBoolean(BrowserRoot.EXTRA_RECENT)) {
            if (LastPlayed.load(this) == null)
                return null;
            Bundle extras = new Bundle();
            extras.putBoolean(BrowserRoot.EXTRA_RECENT, true);
            return new BrowserRoot(RECENT, extras);
        }
        return new BrowserRoot(ROOT, null);
    }

    @Override
    public void onLoadChildren(String parentId, Result<List<MediaItem>> result)
    {
        List<MediaItem> items = new ArrayList<>();
        PlaybackService.State last = RECENT.equals(parentId) ? LastPlayed.load(this) : null;
        if (last != null) {
            MediaDescription.Builder about = new MediaDescription.Builder()
                                                 .setMediaId(RECENT)
                                                 .setTitle(last.title)
                                                 .setSubtitle(last.artist)
                                                 .setIconBitmap(LastPlayed.cover(this));
            items.add(new MediaItem(about.build(), MediaItem.FLAG_PLAYABLE));
        }
        result.sendResult(items);
    }
}
