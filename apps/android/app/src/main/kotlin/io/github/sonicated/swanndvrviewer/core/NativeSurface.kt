package io.github.sonicated.swanndvrviewer.core

import android.view.Surface

object NativeSurface {
    init {
        System.loadLibrary("mobile_ffi")
    }

    @JvmStatic
    external fun acquire(surface: Surface): Long
}
