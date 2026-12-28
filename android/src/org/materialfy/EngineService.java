// Движок без экрана: процесс умер, а «играть» нажали в карточке плеера системы или на гарнитуре. QtService поднимает
// ту же библиотеку, что и активность, с ключом --headless (Headless.qml вместо окна). Уведомление и foreground
// держит PlaybackService. Когда система остановит этот сервис, Qt завершит процесс — это и нужно.
package org.materialfy;

import android.content.Intent;

import org.qtproject.qt.android.bindings.QtService;

public class EngineService extends QtService
{
    @Override
    public void onCreate()
    {
        super.onCreate();
        MobileBridge.engineStarted = true;
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) { return START_NOT_STICKY; }
}
