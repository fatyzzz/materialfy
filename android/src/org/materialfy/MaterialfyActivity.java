// Главная активность: QtActivity + edge-to-edge, разрешение на уведомления (Android 13+), «Назад» системы → QML.
package org.materialfy;

import android.Manifest;
import android.content.pm.PackageManager;
import android.content.res.Configuration;
import android.graphics.Color;
import android.os.Build;
import android.os.Bundle;
import android.view.KeyEvent;
import android.view.Window;
import android.window.OnBackInvokedCallback;
import android.window.OnBackInvokedDispatcher;

import org.qtproject.qt.android.bindings.QtActivity;

public class MaterialfyActivity extends QtActivity
{
    private static final int REQUEST_NOTIFICATIONS = 4101;
    private float lastFontScale;

    @Override
    public void onCreate(Bundle savedInstanceState)
    {
        // Музыка играла без экрана (смахнули из недавних, EngineService): Qt не умеет цеплять новую активность к
        // работающему приложению и перезапускает процесс — новый должен продолжить трек
        if (MobileBridge.engineStarted && PlaybackService.playsHere())
            LastPlayed.askResume(this, PlaybackService.position());
        super.onCreate(savedInstanceState);
        MobileBridge.engineStarted = true;
        lastFontScale = getResources().getConfiguration().fontScale;
        Window window = getWindow();
        // Интерфейс рисуется под системными панелями (отступы — SafeArea в QML)
        window.setStatusBarColor(Color.TRANSPARENT);
        window.setNavigationBarColor(Color.TRANSPARENT);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            window.setNavigationBarContrastEnforced(false);
            window.setStatusBarContrastEnforced(false);
        }
        MobileBridge.attach(this);
        // Без разрешения уведомление плеера (и кнопки на экране блокировки) не показывается
        if (Build.VERSION.SDK_INT >= 33
            && checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
            requestPermissions(new String[] { Manifest.permission.POST_NOTIFICATIONS }, REQUEST_NOTIFICATIONS);
        }
    }

    private Object backCallback;

    @Override
    public void onConfigurationChanged(Configuration config)
    {
        super.onConfigurationChanged(config);
        if (Float.compare(lastFontScale, config.fontScale) != 0) {
            lastFontScale = config.fontScale;
            MobileBridge.send("fontScaleChanged", 0);
        }
    }

    // Android 13+: «Назад» (кнопка и жест) приходит в OnBackInvokedCallback, KEYCODE_BACK система больше не шлёт.
    // Qt регистрирует свой колбэк в onResume, а срабатывает последний зарегистрированный — поэтому свой ставим
    // здесь же, после Qt, и снимаем в onPause. Решает QML (MobileMain.goBack): клавиатура, меню, плеер, стек.
    @Override
    protected void onResume()
    {
        super.onResume();
        if (Build.VERSION.SDK_INT >= 33) {
            OnBackInvokedCallback callback = MaterialfyActivity::sendBack;
            backCallback = callback;
            getOnBackInvokedDispatcher().registerOnBackInvokedCallback(OnBackInvokedDispatcher.PRIORITY_DEFAULT,
                                                                       callback);
        }
    }

    @Override
    protected void onPause()
    {
        unregisterBack();
        super.onPause();
    }

    private void unregisterBack()
    {
        if (Build.VERSION.SDK_INT >= 33 && backCallback != null) {
            getOnBackInvokedDispatcher().unregisterOnBackInvokedCallback((OnBackInvokedCallback) backCallback);
            backCallback = null;
        }
    }

    private static void sendBack()
    {
        try {
            MobileBridge.onMediaCommand("back", 0);
        } catch (UnsatisfiedLinkError e) {
            // нативная часть ещё не загружена — нажатие теряется, как и раньше
        }
    }

    // Android 12 и старше: клавиша «Назад» — тоже в QML, а не в обработчик QtActivity (тот закрыл бы окно)
    @Override
    public boolean dispatchKeyEvent(KeyEvent event)
    {
        if (event.getKeyCode() == KeyEvent.KEYCODE_BACK) {
            if (event.getAction() == KeyEvent.ACTION_UP && !event.isCanceled())
                sendBack();
            return true;
        }
        // Кнопки проводной гарнитуры: Qt съел бы их молча, а необработанные окно само отдаёт медиасессии
        if (Build.VERSION.SDK_INT >= 31 && KeyEvent.isMediaSessionKey(event.getKeyCode()))
            return false;
        return super.dispatchKeyEvent(event);
    }

    @Override
    protected void onDestroy()
    {
        unregisterBack();
        // Смахнули из недавних, а музыка играет: QtActivityBase.onDestroy завершает процесс, если активность не
        // пересоздаётся. Этот вызов — его собственный признак пересоздания: процесс и плеер остаются жить в сервисе
        if (PlaybackService.playsHere())
            onRetainNonConfigurationInstance();
        // Активность закрыта, а процесс живёт (музыка играет в сервисе) — ссылку отпускаем
        MobileBridge.detach(this);
        super.onDestroy();
    }
}
