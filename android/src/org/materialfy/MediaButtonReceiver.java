// Кнопка гарнитуры, когда процесса уже нет: система шлёт её сюда (setMediaButtonBroadcastReceiver). Пока процесс жив,
// кнопки приходят прямо в медиасессию.
package org.materialfy;

import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.view.KeyEvent;

public class MediaButtonReceiver extends BroadcastReceiver
{
    @Override
    public void onReceive(Context context, Intent intent)
    {
        if (!Intent.ACTION_MEDIA_BUTTON.equals(intent.getAction()))
            return;
        KeyEvent key = intent.getParcelableExtra(Intent.EXTRA_KEY_EVENT);
        if (key == null || key.getAction() != KeyEvent.ACTION_DOWN)
            return;
        PlayerSession.get(context);
        switch (key.getKeyCode()) {
        case KeyEvent.KEYCODE_MEDIA_PLAY:
            MobileBridge.send("play", 0);
            break;
        case KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE:
        case KeyEvent.KEYCODE_HEADSETHOOK:
            MobileBridge.send("toggle", 0);
            break;
        default:
            break;
        }
    }
}
