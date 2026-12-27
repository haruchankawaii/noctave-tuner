package com.noctave.tuner

import android.app.NativeActivity
import android.os.Build
import android.os.Bundle
import android.view.WindowManager

/**
 * Thin Android shell around the Rust/Slint NativeActivity (`libnoctave_app.so`).
 * Enables edge-to-edge drawing, Android 12+ dark window chrome, and clean
 * Android App Bundle (.aab) packaging targeting API 36.
 */
class NoctaveActivity : NativeActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            window.attributes = window.attributes.apply {
                layoutInDisplayCutoutMode =
                    WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES
            }
        }
    }
}
