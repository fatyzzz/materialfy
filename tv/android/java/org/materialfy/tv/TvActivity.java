package org.materialfy.tv;

import android.content.Context;
import android.net.wifi.WifiManager;
import android.os.Bundle;
import org.libsdl.app.SDLActivity;

/** SDL's window, with multicast on so the TV shows up in the phone's device list. */
public class TvActivity extends SDLActivity {
    private WifiManager.MulticastLock multicast;

    @Override
    protected String[] getLibraries() {
        return new String[] {"SDL2", "main"};
    }

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        WifiManager wifi = (WifiManager) getApplicationContext().getSystemService(Context.WIFI_SERVICE);
        // a wired-only TV box may have no Wi-Fi
        if (wifi != null) {
            multicast = wifi.createMulticastLock("materialfy-tv");
            multicast.setReferenceCounted(false);
            multicast.acquire();
        }
    }

    @Override
    protected void onDestroy() {
        if (multicast != null) {
            multicast.release();
        }
        super.onDestroy();
    }
}
