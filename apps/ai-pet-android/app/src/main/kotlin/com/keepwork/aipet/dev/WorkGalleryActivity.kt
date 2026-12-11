package com.keepwork.aipet.dev

import android.annotation.SuppressLint
import android.app.Activity
import android.content.Context
import android.os.Bundle
import android.view.View
import android.webkit.WebView
import android.widget.Button
import android.widget.LinearLayout

/** Offline, bundled HTML and sprite strips. No platform bridge or network access. */
class WorkGalleryActivity : Activity() {
    private lateinit var gallery: WebView

    override fun attachBaseContext(base: Context) = super.attachBaseContext(DevLanguage.wrap(base))

    @SuppressLint("SetJavaScriptEnabled")
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val panel = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            fitsSystemWindows = true
        }
        panel.addView(Button(this).apply {
            setText(R.string.gallery_back)
            setOnClickListener { finish() }
        })
        gallery = WebView(this).apply {
            settings.javaScriptEnabled = true
            settings.allowFileAccess = false
            settings.allowContentAccess = false
            settings.blockNetworkLoads = true
            settings.useWideViewPort = true
            settings.loadWithOverviewMode = true
            loadUrl("file:///android_asset/docs/work-actions.html")
        }
        panel.addView(gallery, LinearLayout.LayoutParams(-1, 0, 1f))
        @Suppress("DEPRECATION")
        window.decorView.systemUiVisibility = View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR or View.SYSTEM_UI_FLAG_LIGHT_NAVIGATION_BAR
        setContentView(panel)
    }

    override fun onResume() { super.onResume(); gallery.onResume() }
    override fun onPause() { gallery.onPause(); super.onPause() }
    override fun onDestroy() {
        (gallery.parent as LinearLayout).removeView(gallery)
        gallery.destroy()
        super.onDestroy()
    }
}
