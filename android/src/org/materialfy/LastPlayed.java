// Последний трек и «продолжить после запуска» — между процессами. По ним карточка плеера системы предлагает
// продолжить, когда процесса уже нет, а новый процесс знает, что музыка должна играть.
package org.materialfy;

import android.content.Context;
import android.content.SharedPreferences;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;

import java.io.File;
import java.io.FileOutputStream;
import java.io.OutputStream;

final class LastPlayed
{
    // просьба старше этого — не от этого запуска (процесс не поднялся, телефон перезагрузили)
    private static final long RESUME_VALID_MS = 60 * 1000;

    private LastPlayed() {}

    private static SharedPreferences prefs(Context context)
    {
        return context.getSharedPreferences("last-played", Context.MODE_PRIVATE);
    }

    static void save(Context context, PlaybackService.State s)
    {
        prefs(context).edit().putString("title", s.title).putString("artist", s.artist).putString("album", s.album)
            .putString("cover", s.coverUrl).putLong("duration", s.durationMs).putLong("position", s.positionNow()).apply();
    }

    // null — продолжать нечего
    static PlaybackService.State load(Context context)
    {
        SharedPreferences p = prefs(context);
        String title = p.getString("title", "");
        if (title.isEmpty())
            return null;
        PlaybackService.State s = new PlaybackService.State();
        s.title = title;
        s.artist = p.getString("artist", "");
        s.album = p.getString("album", "");
        s.coverUrl = p.getString("cover", "");
        s.durationMs = p.getLong("duration", 0);
        s.positionMs = p.getLong("position", 0);
        s.hasTrack = true;
        return s;
    }

    // вышли из аккаунта или очередь пуста
    static void clear(Context context)
    {
        prefs(context).edit().clear().apply();
        coverFile(context).delete();
    }

    // positionMs — где была музыка; 0 — плеер знает сам (сохранённая сессия, пишется раз в 30 с)
    static void askResume(Context context, long positionMs)
    {
        // commit: процесс может завершиться сразу после вызова
        prefs(context).edit().putLong("resumeAt", System.currentTimeMillis()).putLong("resumePosition", positionMs).commit();
    }

    // -1 — продолжать не просили
    static long takeResume(Context context)
    {
        SharedPreferences p = prefs(context);
        long age = System.currentTimeMillis() - p.getLong("resumeAt", 0);
        p.edit().remove("resumeAt").apply();
        return age >= 0 && age < RESUME_VALID_MS ? p.getLong("resumePosition", 0) : -1;
    }

    private static File coverFile(Context context) { return new File(context.getCacheDir(), "last-cover.png"); }

    static void saveCover(Context context, Bitmap cover)
    {
        try (OutputStream out = new FileOutputStream(coverFile(context))) {
            cover.compress(Bitmap.CompressFormat.PNG, 100, out);
        } catch (java.io.IOException e) {
            android.util.Log.w("materialfy", "last cover: " + e);
        }
    }

    static Bitmap cover(Context context) { return BitmapFactory.decodeFile(coverFile(context).getPath()); }
}
