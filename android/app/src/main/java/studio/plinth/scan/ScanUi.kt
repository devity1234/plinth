package studio.plinth.scan

import android.app.Activity
import android.content.res.ColorStateList
import android.view.View
import android.widget.TextView
import androidx.annotation.ColorRes
import androidx.annotation.LayoutRes
import androidx.core.content.ContextCompat
import androidx.core.widget.TextViewCompat
import com.google.android.material.bottomsheet.BottomSheetBehavior
import com.google.android.material.bottomsheet.BottomSheetDialog
import studio.plinth.R

/** One stage of the scanner. The activity swaps them and rebuilds them when the phone turns. */
internal interface ScanScreen {
    /** Inflates the stage into [ScanActivity.stageHolder], again after a rotation. */
    fun build()
    fun back()
    fun targetChanged() {}
    fun resume() {}
    fun pause() {}
    fun close() {}
}

internal fun View.showIf(visible: Boolean) {
    val next = if (visible) View.VISIBLE else View.GONE
    if (visibility != next) visibility = next
}

/** Live readouts arrive thirty times a second; only a change is worth a new layout pass. */
internal fun TextView.say(value: CharSequence) {
    if (text.toString() != value.toString()) text = value
}

/** The small colored lamp in front of a status chip. */
internal fun TextView.lamp(@ColorRes color: Int) {
    if (tag == color) return
    tag = color
    if (compoundDrawablesRelative[0] == null) setCompoundDrawablesRelativeWithIntrinsicBounds(R.drawable.scan_dot, 0, 0, 0)
    TextViewCompat.setCompoundDrawableTintList(this, ColorStateList.valueOf(ContextCompat.getColor(context, color)))
}

internal fun Activity.sheet(@LayoutRes layout: Int): Pair<BottomSheetDialog, View> {
    val dialog = BottomSheetDialog(this, R.style.ThemeOverlay_Plinth_ScanSheet)
    val view = layoutInflater.inflate(layout, null)
    dialog.setContentView(view)
    dialog.behavior.state = BottomSheetBehavior.STATE_EXPANDED
    dialog.behavior.skipCollapsed = true
    return dialog to view
}
