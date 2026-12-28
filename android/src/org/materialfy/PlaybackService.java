// Фоновое воспроизведение: foreground-сервис с MediaSession и уведомлением плеера (кнопки, обложка, экран
// блокировки, гарнитура), аудиофокус, «звук стал шумным» (выдернули наушники), блокировки сна и Wi-Fi.
// Состояние приходит из QML (MobileShell.updateMedia → MobileBridge.updateMedia → publish).
package org.materialfy;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.pm.ServiceInfo;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.RectF;
import android.media.AudioAttributes;
import android.media.AudioFocusRequest;
import android.media.AudioManager;
import android.media.MediaMetadata;
import android.media.MediaMetadataRetriever;
import android.media.VolumeProvider;
import android.media.session.MediaSession;
import android.media.session.PlaybackState;
import android.net.wifi.WifiManager;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.os.PowerManager;
import android.os.SystemClock;

import java.io.File;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.util.LinkedHashMap;
import java.util.Map;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

public class PlaybackService extends Service
{
    static final class State
    {
        String title = "";
        String artist = "";
        String album = "";
        String coverUrl = "";
        long durationMs;
        long positionMs;
        boolean playing;
        boolean clockRunning;
        boolean hasTrack;
        boolean canPrevious;
        boolean canNext;
        boolean local = true;
        boolean liked;          // трек в любимых — кнопка-сердце в карточке плеера системы
        // когда пришло (позиция между обновлениями — по времени)
        long at = SystemClock.elapsedRealtime();

        long positionNow()
        {
            long pos = positionMs + (clockRunning ? SystemClock.elapsedRealtime() - at : 0);
            return durationMs > 0 ? Math.min(pos, durationMs) : pos;
        }
    }

    private static final String CHANNEL = "playback";
    private static final int NOTIFICATION_ID = 1;
    private static final String ACTION_COMMAND = "org.materialfy.COMMAND";
    private static final String EXTRA_COMMAND = "command";

    private static final Handler MAIN = new Handler(Looper.getMainLooper());
    private static State latest = new State();
    private static PlaybackService running;
    private static boolean starting;
    // движок поднимается, чтобы продолжить последний трек: пока он не заиграл, сервис остаётся на переднем плане
    // (из фона вернуть его туда Android уже не даст)
    private static boolean resuming;
    private static final long RESUME_START_MS = 45 * 1000;
    private static final Runnable RESUME_TIMEOUT = () -> {
        resuming = false;
        latest.playing = false;
        if (running != null)
            running.apply();
    };
    // ссылка на Canvas текущего трека (MobileMain спрашивает её, только когда фон уведомления по Canvas)
    private static String latestCanvas = "";
    private static int remotePercent = -1;
    private static boolean remoteAdjustable;
    // шаг кнопки громкости: 5 %, как 20 делений шкалы
    private static final int VOLUME_STEPS = 20;
    private VolumeProvider remoteVolume;

    private MediaSession session;
    private NotificationManager notifications;
    private AudioManager audio;
    private AudioFocusRequest focusRequest;
    private boolean hasFocus;
    private boolean resumeOnFocusGain;
    // пауза из-за фокуса уже дошла до плеера: если он снова играет, продолжил сам пользователь
    private boolean pausedForFocus;
    private boolean foreground;
    private boolean noisyRegistered;
    private PowerManager.WakeLock wakeLock;
    private WifiManager.WifiLock wifiLock;

    private final ExecutorService loader = Executors.newSingleThreadExecutor();
    // Canvas качается отдельно: видео в несколько мегабайт не должно задерживать обложку следующего трека
    private final ExecutorService canvasLoader = Executors.newSingleThreadExecutor();
    private final IslandNotification island = new IslandNotification();
    // прогресс в острове системы: раз в секунду на включённом экране, иначе раз в 10 с (см. IslandNotification.tickMs)
    private final Runnable islandTick = new Runnable() {
        @Override
        public void run()
        {
            updateIsland();
            if (latest.playing && latest.hasTrack)
                MAIN.postDelayed(this, IslandNotification.tickMs(PlaybackService.this));
        }
    };
    private String coverUrl = "";
    private Bitmap cover;
    // уменьшенная копия для уведомлений: остров обновляется раз в секунду, и полная обложка (640 px, 1,6 МБ)
    // каждый раз шла бы через Binder
    private Bitmap thumb;
    // ползунок полоски острова: рисуется под цвет акцента, перерисовывается, только когда цвет сменился
    private Bitmap handle;
    private int handleColor;
    // фон «Canvas»: кадр видео вместо обложки в карточке плеера (видео уведомление не проигрывает)
    private String canvasUrl = "";
    private Bitmap canvasFrame;
    private final Map<String, Bitmap> canvasFrames = new LinkedHashMap<String, Bitmap>(8, 0.75f, true) {
        @Override
        protected boolean removeEldestEntry(Map.Entry<String, Bitmap> eldest) { return size() > 6; }
    };

    private final BroadcastReceiver noisy = new BroadcastReceiver() {
        @Override
        public void onReceive(Context context, Intent intent)
        {
            if (AudioManager.ACTION_AUDIO_BECOMING_NOISY.equals(intent.getAction()) && latest.playing && latest.local)
                MobileBridge.send("pause", 0);
        }
    };

    // сколько ждём возврата фокуса, прежде чем считать паузу обычной
    private static final long RESUME_WAIT_MS = 5 * 60 * 1000;
    private final Runnable giveUpResume = () -> {
        resumeOnFocusGain = false;
        pausedForFocus = false;
        apply();
    };

    private final AudioManager.OnAudioFocusChangeListener focusListener = change -> {
        switch (change) {
        case AudioManager.AUDIOFOCUS_GAIN:
            hasFocus = true;
            if (resumeOnFocusGain) {
                resumeOnFocusGain = false;
                pausedForFocus = false;
                MobileBridge.send("play", 0);
            }
            break;
        case AudioManager.AUDIOFOCUS_LOSS_TRANSIENT:
            // звонок, навигатор: пауза и продолжение, когда фокус вернут
            hasFocus = false;
            if (latest.playing && latest.local) {
                resumeOnFocusGain = true;
                MobileBridge.send("pause", 0);
            }
            break;
        case AudioManager.AUDIOFOCUS_LOSS:
            hasFocus = false;
            boolean waited = resumeOnFocusGain;
            resumeOnFocusGain = false;
            pausedForFocus = false;
            if (latest.playing && latest.local)
                MobileBridge.send("pause", 0);
            else if (waited)
                apply();   // ждали возврата фокуса, а его забрали насовсем: отпустить сервис и блокировки
            break;
        default:
            break;
        }
    };

    // ---- из MobileBridge (любой поток) ----

    // Сердце в карточке плеера: трек сохранён / нет (Library.isSaved). Состояние живёт до следующего updateMedia
    static void setLiked(boolean liked)
    {
        MAIN.post(() -> {
            if (latest.liked == liked)
                return;
            latest.liked = liked;
            if (running != null)
                running.apply();
        });
    }

    // Играет другое устройство (Connect): кнопки громкости телефона меняют его громкость, а не свою.
    // percent < 0 — играет этот телефон; adjustable=false — устройство не даёт менять громкость
    static void setRemoteVolume(int percent, boolean adjustable)
    {
        MAIN.post(() -> {
            remotePercent = percent;
            remoteAdjustable = adjustable;
            if (running != null)
                running.applyVolume();
        });
    }

    // Canvas текущего трека для фона уведомления (пустая строка: нет или ещё не пришёл)
    static void setCanvas(String url)
    {
        MAIN.post(() -> {
            latestCanvas = url == null ? "" : url;
            if (running != null)
                running.apply();
        });
    }

    // Настройки уведомления и острова: применить сразу (apply заново ставит и таймер острова)
    static void refresh()
    {
        MAIN.post(() -> {
            if (running != null)
                running.apply();
        });
    }

    // Играет этот телефон (или ждёт конца звонка): процесс должен пережить закрытие активности. Пока трек
    // загружается, плеер ещё не считает устройство своим (local=false), поэтому спрашиваем, не играет ли другое
    static boolean playsHere()
    {
        return running != null && remotePercent < 0 && (latest.playing || running.resumeOnFocusGain);
    }

    static long position() { return latest.positionNow(); }

    // Пауза, пока движок ещё поднимается
    static void cancelResume()
    {
        MAIN.post(() -> {
            if (!resuming)
                return;
            MAIN.removeCallbacks(RESUME_TIMEOUT);
            if (running != null)
                LastPlayed.takeResume(running);
            RESUME_TIMEOUT.run();
        });
    }

    // «Играть» из карточки плеера или с гарнитуры, а приложение не запущено: сервис с последним треком и движок без экрана
    static void resumeWithoutScreen(Context context)
    {
        MAIN.post(() -> {
            State last = context == null || MobileBridge.engineStarted || resuming ? null : LastPlayed.load(context);
            if (last == null)
                return;
            last.playing = true;
            latest = last;
            resuming = true;
            LastPlayed.askResume(context, 0);
            MAIN.postDelayed(RESUME_TIMEOUT, RESUME_START_MS);
            try {
                context.startForegroundService(new Intent(context, PlaybackService.class));
            } catch (RuntimeException e) {
                android.util.Log.w("materialfy", "resume: " + e);
                MAIN.removeCallbacks(RESUME_TIMEOUT);
                resuming = false;
                latest = new State();
            }
        });
    }

    static void publish(Context context, State state)
    {
        MAIN.post(() -> {
            if (resuming) {
                // плеер ещё без трека или показывает его на паузе — карточка остаётся как есть
                if (!state.playing)
                    return;
                resuming = false;
                MAIN.removeCallbacks(RESUME_TIMEOUT);
            }
            if (state.hasTrack)
                LastPlayed.save(context, state);
            else if (latest.hasTrack)
                LastPlayed.clear(context);
            state.liked = latest.liked;   // сердце приходит отдельно (setLiked)
            latest = state;
            if (running != null) {
                running.apply();
                return;
            }
            if (!state.hasTrack || !state.playing || starting)
                return;
            starting = true;
            try {
                Intent intent = new Intent(context, PlaybackService.class);
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O)
                    context.startForegroundService(intent);
                else
                    context.startService(intent);
            } catch (RuntimeException e) {
                // Android 12+: из фона foreground-сервис не запустить — попробуем при следующем обновлении
                starting = false;
            }
        });
    }

    // ---- жизненный цикл ----

    @Override
    public void onCreate()
    {
        super.onCreate();
        running = this;
        starting = false;
        notifications = (NotificationManager) getSystemService(NOTIFICATION_SERVICE);
        audio = (AudioManager) getSystemService(AUDIO_SERVICE);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            NotificationChannel channel =
                new NotificationChannel(CHANNEL, getString(R.string.playback_channel), NotificationManager.IMPORTANCE_LOW);
            channel.setShowBadge(false);
            channel.setLockscreenVisibility(Notification.VISIBILITY_PUBLIC);
            notifications.createNotificationChannel(channel);
        }
        // общая сессия процесса: к ней же подключаются плееры системы через MediaBrowser
        session = PlayerSession.get(this);
        session.setActive(true);

        PowerManager power = (PowerManager) getSystemService(POWER_SERVICE);
        wakeLock = power.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "materialfy:playback");
        wakeLock.setReferenceCounted(false);
        WifiManager wifi = (WifiManager) getApplicationContext().getSystemService(WIFI_SERVICE);
        if (wifi != null) {
            int mode = Build.VERSION.SDK_INT >= 29 ? WifiManager.WIFI_MODE_FULL_HIGH_PERF : WifiManager.WIFI_MODE_FULL;
            wifiLock = wifi.createWifiLock(mode, "materialfy:playback");
            wifiLock.setReferenceCounted(false);
        }
        // startForegroundService требует startForeground в течение нескольких секунд — сразу
        goForeground(buildNotification());
        applyVolume();
        apply();
        if (resuming && !MobileBridge.engineStarted)
            startService(new Intent(this, EngineService.class));
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId)
    {
        if (intent != null && ACTION_COMMAND.equals(intent.getAction())) {
            String command = intent.getStringExtra(EXTRA_COMMAND);
            if (command != null)
                MobileBridge.send(command, 0);
        }
        return START_NOT_STICKY;
    }

    @Override
    public void onTaskRemoved(Intent rootIntent)
    {
        // Приложение смахнули из недавних. Играет здесь — музыка продолжается (MaterialfyActivity.onDestroy оставляет
        // процесс); иначе процесс Qt завершается вместе с активностью — уведомление не оставляем
        if (!playsHere())
            shutdown();
        super.onTaskRemoved(rootIntent);
    }

    @Override
    public void onDestroy()
    {
        shutdown();
        loader.shutdownNow();
        canvasLoader.shutdownNow();
        super.onDestroy();
    }

    @Override
    public IBinder onBind(Intent intent) { return null; }

    private void shutdown()
    {
        if (running == this)
            running = null;
        MAIN.removeCallbacks(islandTick);
        MAIN.removeCallbacks(giveUpResume);
        if (notifications != null)
            island.clear(notifications);
        abandonFocus();
        setNoisy(false);
        releaseLocks();
        // сессию не освобождаем — она общая с MediaBrowser; плеерам системы — «остановлено»
        if (session != null) {
            if (remoteVolume != null)
                session.setPlaybackToLocal(new AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_MEDIA).build());
            session.setPlaybackState(new PlaybackState.Builder()
                                         .setState(PlaybackState.STATE_STOPPED, 0, 0f, SystemClock.elapsedRealtime())
                                         .build());
            session = null;
        }
        stopForegroundCompat(true);
        if (notifications != null)
            notifications.cancel(NOTIFICATION_ID);
    }

    // ---- состояние → сессия, уведомление, фокус ----

    private void apply()
    {
        State s = latest;
        if (session == null)
            return;
        if (!s.hasTrack) {
            stopSelf();
            shutdown();
            return;
        }
        if (!s.coverUrl.equals(coverUrl)) {
            coverUrl = s.coverUrl;
            cover = null;
            thumb = null;
            loadCover(coverUrl);
        }
        String wantCanvas = "canvas".equals(IslandNotification.choice(this, IslandNotification.KEY_BACKGROUND))
                                ? latestCanvas : "";
        if (!wantCanvas.equals(canvasUrl)) {
            canvasUrl = wantCanvas;
            canvasFrame = canvasFrames.get(wantCanvas);
            if (canvasFrame == null && !wantCanvas.isEmpty())
                loadCanvas(wantCanvas);
        }
        // нет Canvas или кадр не достался: фон по обложке, как обычно
        Bitmap art = canvasFrame != null ? canvasFrame : cover;
        MediaMetadata.Builder meta = new MediaMetadata.Builder()
            .putString(MediaMetadata.METADATA_KEY_TITLE, s.title)
            .putString(MediaMetadata.METADATA_KEY_ARTIST, s.artist)
            .putString(MediaMetadata.METADATA_KEY_ALBUM, s.album)
            .putLong(MediaMetadata.METADATA_KEY_DURATION, s.durationMs);
        if (art != null)
            meta.putBitmap(MediaMetadata.METADATA_KEY_ALBUM_ART, art);
        session.setMetadata(meta.build());

        long actions = PlaybackState.ACTION_PLAY | PlaybackState.ACTION_PAUSE | PlaybackState.ACTION_PLAY_PAUSE
                     | PlaybackState.ACTION_SEEK_TO | PlaybackState.ACTION_STOP;
        if (s.canNext)
            actions |= PlaybackState.ACTION_SKIP_TO_NEXT;
        if (s.canPrevious)
            actions |= PlaybackState.ACTION_SKIP_TO_PREVIOUS;
        PlaybackState.Builder state = new PlaybackState.Builder();
        if (s.hasTrack && IslandNotification.option(this, IslandNotification.KEY_LIKE))
            state.addCustomAction(new PlaybackState.CustomAction.Builder(
                                      PlayerSession.ACTION_LIKE, getString(s.liked ? R.string.unlike : R.string.like),
                                      s.liked ? R.drawable.ic_liked : R.drawable.ic_like).build());
        session.setPlaybackState(state
                                     .setActions(actions)
                                     .setState(s.playing ? PlaybackState.STATE_PLAYING : PlaybackState.STATE_PAUSED,
                                               s.positionNow(), s.clockRunning ? 1f : 0f, SystemClock.elapsedRealtime())
                                     .build());

        if (resumeOnFocusGain && s.playing == pausedForFocus) {
            // пауза дошла до плеера; а если он снова играет, пользователь не стал ждать конца звонка
            resumeOnFocusGain = !s.playing;
            pausedForFocus = !s.playing;
        }
        // pausa por foco temporário (уведомление, звонок): мы сами продолжим, так что сервис и блокировки не отпускаем,
        // иначе Xiaomi убивает процесс на паузе с погашенным экраном и музыка не возвращается
        boolean waitingFocus = resumeOnFocusGain && !s.playing;
        MAIN.removeCallbacks(giveUpResume);
        if (waitingFocus)
            MAIN.postDelayed(giveUpResume, RESUME_WAIT_MS);
        if (s.playing && s.local) {
            // пока пауза из-за фокуса ещё в пути к плееру, фокус обратно не отбираем
            if (!resumeOnFocusGain && !requestFocus())
                MobileBridge.send("pause", 0);   // идёт звонок: система не даёт фокус, музыка не должна играть поверх
            setNoisy(true);
            acquireLocks();
        } else if (waitingFocus) {
            acquireLocks();
        } else {
            setNoisy(false);
            releaseLocks();
        }

        MAIN.removeCallbacks(islandTick);
        updateIsland();
        // без острова таймер не нужен: секундный тик зря будил бы главный поток
        if (s.playing && IslandNotification.supported() && IslandNotification.enabled(this))
            MAIN.postDelayed(islandTick, IslandNotification.tickMs(this));

        Notification notification = buildNotification();
        if (s.playing || waitingFocus) {
            goForeground(notification);
        } else {
            // на паузе уведомление можно смахнуть, а система может остановить сервис
            stopForegroundCompat(false);
            notifications.notify(NOTIFICATION_ID, notification);
        }
    }

    private void applyVolume()
    {
        if (session == null)
            return;
        if (remotePercent < 0) {
            if (remoteVolume != null) {
                remoteVolume = null;
                session.setPlaybackToLocal(new AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_MEDIA).build());
            }
            return;
        }
        int control = remoteAdjustable ? VolumeProvider.VOLUME_CONTROL_ABSOLUTE : VolumeProvider.VOLUME_CONTROL_FIXED;
        int steps = Math.round(remotePercent * VOLUME_STEPS / 100f);
        if (remoteVolume != null && remoteVolume.getVolumeControl() == control) {
            if (remoteVolume.getCurrentVolume() != steps)
                remoteVolume.setCurrentVolume(steps);
            return;
        }
        remoteVolume = new VolumeProvider(control, VOLUME_STEPS, steps) {
            @Override
            public void onSetVolumeTo(int volume) { change(volume); }

            @Override
            public void onAdjustVolume(int direction) { change(getCurrentVolume() + direction); }

            private void change(int volume)
            {
                int next = Math.max(0, Math.min(VOLUME_STEPS, volume));
                setCurrentVolume(next);
                MobileBridge.send("volume", next * 100L / VOLUME_STEPS);
            }
        };
        session.setPlaybackToRemote(remoteVolume);
    }

    private void updateIsland()
    {
        State s = latest;
        State now = new State();
        now.title = s.title;
        now.artist = s.artist;
        now.album = s.album;
        now.durationMs = s.durationMs;
        now.positionMs = s.positionNow();
        now.playing = s.playing;
        now.clockRunning = s.clockRunning;
        now.hasTrack = s.hasTrack;
        PendingIntent open = session != null ? session.getController().getSessionActivity() : null;
        int accent = IslandNotification.accent(tint(), 0xFF3A3A5C);
        if (handle == null || handleColor != accent) {
            handleColor = accent;
            handle = handleBitmap(accent);
        }
        island.update(this, now, thumb, accent, handle, open,
                      s.canPrevious ? action(R.drawable.ic_skip_previous, R.string.previous, "previous") : null,
                      playPause(s.playing), s.canNext ? action(R.drawable.ic_skip_next, R.string.next, "next") : null);
    }

    // откуда цвет уведомления: кадр Canvas, если он фон, иначе обложка
    private Bitmap tint()
    {
        return canvasFrame != null ? canvasFrame : thumb;
    }

    private Notification.Action playPause(boolean playing)
    {
        return playing ? action(R.drawable.ic_pause, R.string.pause, "pause") : action(R.drawable.ic_play, R.string.play, "play");
    }

    private Notification buildNotification()
    {
        State s = latest;
        Notification.Builder b = Build.VERSION.SDK_INT >= Build.VERSION_CODES.O
                                     ? new Notification.Builder(this, CHANNEL)
                                     : new Notification.Builder(this);
        b.setSmallIcon(R.drawable.ic_notification)
            .setContentTitle(s.title)
            .setContentText(s.artist)
            .setSubText(s.album)
            .setShowWhen(false)
            .setOnlyAlertOnce(true)
            .setVisibility(Notification.VISIBILITY_PUBLIC)
            .setCategory(Notification.CATEGORY_TRANSPORT)
            .setOngoing(s.playing)
            .setContentIntent(session != null ? session.getController().getSessionActivity() : null);
        if (thumb != null) {
            b.setLargeIcon(thumb);
            // карточка в цвет обложки, как плавающий остров на ПК (можно выключить в настройках)
            b.setColor(IslandNotification.accent(tint(), 0xFF3A3A5C))
                .setColorized(IslandNotification.option(this, IslandNotification.KEY_COLORIZE));
        }
        b.addAction(action(R.drawable.ic_skip_previous, R.string.previous, "previous"));
        b.addAction(playPause(s.playing));
        b.addAction(action(R.drawable.ic_skip_next, R.string.next, "next"));
        // до Android 13 карточка плеера берёт кнопки из уведомления, а не из медиасессии: сердце ставим последним,
        // чтобы индексы компактного вида (0, 1, 2) остались за «назад / пауза / вперёд»
        if (s.hasTrack && IslandNotification.option(this, IslandNotification.KEY_LIKE))
            b.addAction(action(s.liked ? R.drawable.ic_liked : R.drawable.ic_like, s.liked ? R.string.unlike : R.string.like,
                               "like"));
        Notification.MediaStyle style = new Notification.MediaStyle().setShowActionsInCompactView(0, 1, 2);
        if (session != null)
            style.setMediaSession(session.getSessionToken());
        b.setStyle(style);
        return b.build();
    }

    private Notification.Action action(int icon, int title, String command)
    {
        Intent intent = new Intent(this, PlaybackService.class).setAction(ACTION_COMMAND).putExtra(EXTRA_COMMAND, command);
        PendingIntent pending = PendingIntent.getService(this, command.hashCode(), intent,
                                                         PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        return new Notification.Action.Builder(android.graphics.drawable.Icon.createWithResource(this, icon),
                                               getString(title), pending).build();
    }

    private void goForeground(Notification notification)
    {
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q)
                startForeground(NOTIFICATION_ID, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK);
            else
                startForeground(NOTIFICATION_ID, notification);
            foreground = true;
        } catch (RuntimeException e) {
            notifications.notify(NOTIFICATION_ID, notification);
        }
    }

    private void stopForegroundCompat(boolean remove)
    {
        if (!foreground)
            return;
        foreground = false;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N)
            stopForeground(remove ? STOP_FOREGROUND_REMOVE : STOP_FOREGROUND_DETACH);
        else
            stopForeground(remove);
    }

    private boolean requestFocus()
    {
        if (hasFocus)
            return true;
        int result;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            if (focusRequest == null) {
                AudioAttributes attributes = new AudioAttributes.Builder()
                                                 .setUsage(AudioAttributes.USAGE_MEDIA)
                                                 .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
                                                 .build();
                focusRequest = new AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN)
                                   .setAudioAttributes(attributes)
                                   .setWillPauseWhenDucked(false)
                                   .setOnAudioFocusChangeListener(focusListener, MAIN)
                                   .build();
            }
            result = audio.requestAudioFocus(focusRequest);
        } else {
            result = audio.requestAudioFocus(focusListener, AudioManager.STREAM_MUSIC, AudioManager.AUDIOFOCUS_GAIN);
        }
        hasFocus = result == AudioManager.AUDIOFOCUS_REQUEST_GRANTED;
        return hasFocus;
    }

    private void abandonFocus()
    {
        // и без фокуса: после временной потери запрос ещё стоит в очереди системы и вернул бы его закрытому плееру
        if (audio == null)
            return;
        hasFocus = false;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && focusRequest != null)
            audio.abandonAudioFocusRequest(focusRequest);
        else
            audio.abandonAudioFocus(focusListener);
    }

    private void setNoisy(boolean on)
    {
        if (on == noisyRegistered)
            return;
        noisyRegistered = on;
        if (on) {
            IntentFilter filter = new IntentFilter(AudioManager.ACTION_AUDIO_BECOMING_NOISY);
            if (Build.VERSION.SDK_INT >= 33)
                registerReceiver(noisy, filter, Context.RECEIVER_NOT_EXPORTED);
            else
                registerReceiver(noisy, filter);
        } else {
            unregisterReceiver(noisy);
        }
    }

    private void acquireLocks()
    {
        if (wakeLock != null && !wakeLock.isHeld())
            wakeLock.acquire();
        if (wifiLock != null && !wifiLock.isHeld())
            wifiLock.acquire();
    }

    private void releaseLocks()
    {
        if (wakeLock != null && wakeLock.isHeld())
            wakeLock.release();
        if (wifiLock != null && wifiLock.isHeld())
            wifiLock.release();
    }

    private void loadCover(String url)
    {
        if (url == null || url.isEmpty())
            return;
        loader.execute(() -> {
            Bitmap bitmap = null;
            try {
                if (url.startsWith("file:") || url.startsWith("/")) {
                    bitmap = BitmapFactory.decodeFile(url.startsWith("file:") ? new URL(url).getPath() : url);
                } else {
                    HttpURLConnection connection = (HttpURLConnection) new URL(url).openConnection();
                    connection.setConnectTimeout(10000);
                    connection.setReadTimeout(15000);
                    try (InputStream in = connection.getInputStream()) {
                        bitmap = BitmapFactory.decodeStream(in);
                    } finally {
                        connection.disconnect();
                    }
                }
            } catch (Exception e) {
                bitmap = null;
            }
            if (bitmap == null)
                return;
            final Bitmap full = scaled(bitmap, 640);
            final Bitmap small = scaled(full, 256);
            LastPlayed.saveCover(this, small);
            MAIN.post(() -> {
                if (!url.equals(coverUrl))
                    return;
                cover = full;
                thumb = small;
                apply();
            });
        });
    }

    private static Bitmap scaled(Bitmap src, int max)
    {
        int w = src.getWidth(), h = src.getHeight();
        if (w <= max && h <= max)
            return src;
        float k = (float) max / Math.max(w, h);
        return Bitmap.createScaledBitmap(src, Math.max(1, Math.round(w * k)), Math.max(1, Math.round(h * k)), true);
    }

    // Ползунок как у Md3/Slider: вертикальная скруглённая «таблетка» цвета акцента. Квадратный холст: система
    // вписывает значок в квадрат, и узкая картинка иначе растянулась бы
    private static Bitmap handleBitmap(int color)
    {
        int size = 96;
        Bitmap out = Bitmap.createBitmap(size, size, Bitmap.Config.ARGB_8888);
        Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
        paint.setColor(color);
        float w = 22, h = 88;
        new Canvas(out).drawRoundRect(new RectF((size - w) / 2f, (size - h) / 2f, (size + w) / 2f, (size + h) / 2f),
                                      w / 2f, w / 2f, paint);
        return out;
    }

    // Кадр Canvas: видео скачивается во временный файл (у MediaMetadataRetriever со ссылкой нет таймаутов,
    // поток мог бы повиснуть), берётся кадр на первой секунде. При любой ошибке фон остаётся по обложке
    private void loadCanvas(String url)
    {
        canvasLoader.execute(() -> {
            Bitmap frame = null;
            File file = new File(getCacheDir(), "canvas-frame.mp4");
            MediaMetadataRetriever retriever = new MediaMetadataRetriever();
            try {
                HttpURLConnection connection = (HttpURLConnection) new URL(url).openConnection();
                connection.setConnectTimeout(10000);
                connection.setReadTimeout(15000);
                try (InputStream in = connection.getInputStream(); OutputStream out = new FileOutputStream(file)) {
                    byte[] buffer = new byte[64 * 1024];
                    long total = 0;
                    for (int n; (n = in.read(buffer)) > 0;) {
                        total += n;
                        // Canvas это несколько секунд видео, обычно до 5 МБ; что больше, то не он
                        if (total > 20L * 1024 * 1024)
                            throw new java.io.IOException("canvas too large");
                        out.write(buffer, 0, n);
                    }
                } finally {
                    connection.disconnect();
                }
                retriever.setDataSource(file.getPath());
                Bitmap raw = retriever.getFrameAtTime(1_000_000, MediaMetadataRetriever.OPTION_CLOSEST_SYNC);
                if (raw != null)
                    frame = scaled(raw, 640);
            } catch (Exception e) {
                android.util.Log.w("materialfy", "canvas frame: " + e);
            } finally {
                try {
                    retriever.release();
                } catch (Exception e) {
                    // освобождение не удалось: на кадр это уже не влияет
                }
                file.delete();
            }
            final Bitmap result = frame;
            MAIN.post(() -> {
                if (result != null)
                    canvasFrames.put(url, result);
                if (!url.equals(canvasUrl) || result == null)
                    return;
                canvasFrame = result;
                apply();
            });
        });
    }
}
