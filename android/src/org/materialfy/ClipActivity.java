// Клип Spotify: страница с 127.0.0.1 (sf-services/src/clip.html) в WebView, расшифровывает его Widevine телефона.
package org.materialfy;

import android.app.Activity;
import android.graphics.Color;
import android.os.Bundle;
import android.view.View;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import android.view.WindowManager;
import android.webkit.PermissionRequest;
import android.webkit.WebChromeClient;
import android.webkit.WebResourceRequest;
import android.webkit.WebView;
import android.webkit.WebViewClient;

public final class ClipActivity extends Activity
{
    static final String PAGE = "page";
    static final String RESUME = "resume";
    private static final long CLOSE_WAIT_MS = 1500;
    private WebView web;

    /** WebView, который открывает только эту страницу и пускает к ней только Widevine. Заголовок страницы — её слова нам. */
    static WebView player(Activity activity, String page, java.util.function.Consumer<String> titles)
    {
        WebView web = new WebView(activity);
        web.setBackgroundColor(Color.BLACK);
        web.getSettings().setJavaScriptEnabled(true);
        web.getSettings().setMediaPlaybackRequiresUserGesture(false);
        web.getSettings().setAllowFileAccess(false);
        web.setWebViewClient(new WebViewClient() {
            @Override
            public boolean shouldOverrideUrlLoading(WebView view, WebResourceRequest request)
            {
                return !request.getUrl().toString().startsWith(page);
            }
        });
        web.setWebChromeClient(new WebChromeClient() {
            // без этого до первого кадра видна серая кнопка WebView
            @Override
            public android.graphics.Bitmap getDefaultVideoPoster()
            {
                return android.graphics.Bitmap.createBitmap(1, 1, android.graphics.Bitmap.Config.ARGB_8888);
            }

            @Override
            public void onReceivedTitle(WebView view, String title)
            {
                titles.accept(title);
            }

            @Override
            public void onPermissionRequest(PermissionRequest request)
            {
                // Widevine, и больше ничего
                for (String resource : request.getResources())
                    if (PermissionRequest.RESOURCE_PROTECTED_MEDIA_ID.equals(resource)) {
                        request.grant(new String[] {resource});
                        return;
                    }
                request.deny();
            }
        });
        return web;
    }

    @Override
    protected void onCreate(Bundle state)
    {
        super.onCreate(state);
        final String page = getIntent().getStringExtra(PAGE);
        if (page == null || !page.startsWith("http://127.0.0.1:")) {
            finish();
            return;
        }
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        web = player(this, page, title -> {
            if ("end".equals(title))
                finish();
            else if ("tall".equals(title))
                setRequestedOrientation(android.content.pm.ActivityInfo.SCREEN_ORIENTATION_SENSOR_PORTRAIT);
        });
        setContentView(web);
        if (android.os.Build.VERSION.SDK_INT >= 30) {
            WindowInsetsController bars = getWindow().getInsetsController();
            if (bars != null) {
                bars.setSystemBarsBehavior(WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
                bars.hide(WindowInsets.Type.systemBars());
            }
        } else {
            web.setSystemUiVisibility(View.SYSTEM_UI_FLAG_FULLSCREEN | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION | View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY);
        }
        web.loadUrl(page);
    }

    // Страница сначала сообщает, сколько посмотрели, и сама просит закрыться
    @Override
    public void onBackPressed()
    {
        web.evaluateJavascript("leave()", null);
        web.postDelayed(this::finish, CLOSE_WAIT_MS);
    }

    @Override
    protected void onPause()
    {
        super.onPause();
        if (web != null && !isFinishing())
            web.evaluateJavascript("v.pause()", null);
    }

    @Override
    protected void onDestroy()
    {
        if (web != null)
            web.destroy();
        if (isFinishing() && getIntent().getBooleanExtra(RESUME, false))
            MobileBridge.send("play", 0);
        super.onDestroy();
    }
}
