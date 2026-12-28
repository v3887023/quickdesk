package com.quickdesk.androiddev.hud

import android.content.Context
import android.widget.HorizontalScrollView
import android.widget.LinearLayout
import android.widget.TextView
import com.quickdesk.androiddev.RdpBridge

/**
 * Floating sticky-modifier bar pairing with DirectImeView for native Android IME input.
 */
internal class KeyboardBarView(
    context: Context,
    private val metrics: UiMetrics,
    private val onHide: () -> Unit
) : LinearLayout(context) {

    private var stickyModCode = 0
    private val stickyButtons = mutableMapOf<Int, TextView>()

    init {
        orientation = VERTICAL
        setPadding(metrics.dp(10f), metrics.dp(8f), metrics.dp(10f), metrics.dp(8f))
        background = metrics.roundedDrawable(0xEE12161D.toInt(), 0x33FFFFFF, 14f)
        elevation = metrics.dpf(10f)

        val keyRowScroll = HorizontalScrollView(context).apply {
            isHorizontalScrollBarEnabled = false
        }
        val keyRow = LinearLayout(context).apply { orientation = HORIZONTAL }
        keyRowScroll.addView(keyRow)

        addStickyKey(keyRow, "Ctrl", 0x1d)
        addStickyKey(keyRow, "Alt", 0x38)
        addStickyKey(keyRow, "Win", 0xe05b)
        addStickyKey(keyRow, "Shift", 0x2a)
        addShortcutKey(keyRow, "Esc", 0x01, 0)
        addShortcutKey(keyRow, "Tab", 0x0f, 0)
        addShortcutKey(keyRow, "Enter", 0x1c, 0)
        addShortcutKey(keyRow, "Back", 0x0e, 0)
        addShortcutKey(keyRow, "↑", 0xe048, 0)
        addShortcutKey(keyRow, "↓", 0xe050, 0)
        addShortcutKey(keyRow, "←", 0xe04b, 0)
        addShortcutKey(keyRow, "→", 0xe04d, 0)
        addShortcutKey(keyRow, "Home", 0xe047, 0)
        addShortcutKey(keyRow, "End", 0xe04f, 0)
        addShortcutKey(keyRow, "Del", 0xe053, 0)
        addDirectComboKey(keyRow, "Ctrl+C", 0x1d, 0x2e)
        addDirectComboKey(keyRow, "Ctrl+V", 0x1d, 0x2f)
        addDirectComboKey(keyRow, "Ctrl+Z", 0x1d, 0x2c)
        addDirectComboKey(keyRow, "Ctrl+A", 0x1d, 0x1e)
        addDirectComboKey(keyRow, "Alt+Tab", 0x38, 0x0f)
        addDirectComboKey(keyRow, "Win+D", 0xe05b, 0x20)
        keyRow.addView(
            metrics.makeChipButton(context, "收起键盘", false) { onHide() }
                .withEndMargin(metrics.dp(4f))
        )

        addView(keyRowScroll, LayoutParams(-1, -2))
    }

    fun resetModifiers() {
        stickyModCode = 0
        stickyButtons.values.forEach { view ->
            view.background = metrics.roundedDrawable(0x18FFFFFF, 0x22FFFFFF, 8f)
        }
    }

    private fun addStickyKey(row: LinearLayout, label: String, scancode: Int) {
        val btn = metrics.makeChipButton(context, label, false) {
            stickyModCode = if (stickyModCode == scancode) 0 else scancode
            stickyButtons.forEach { (code, view) ->
                val active = code == stickyModCode
                view.background = metrics.roundedDrawable(
                    if (active) 0xFF3B82F6.toInt() else 0x18FFFFFF,
                    0x22FFFFFF,
                    8f
                )
            }
        }
        stickyButtons[scancode] = btn
        row.addView(btn.withEndMargin(metrics.dp(6f)))
    }

    private fun addShortcutKey(row: LinearLayout, label: String, first: Int, second: Int) {
        val btn = metrics.makeChipButton(context, label, false) {
            if (stickyModCode != 0) {
                RdpBridge.shortcut(stickyModCode, first)
                resetModifiers()
            } else {
                RdpBridge.shortcut(first, second)
            }
        }
        row.addView(btn.withEndMargin(metrics.dp(6f)))
    }

    private fun addDirectComboKey(row: LinearLayout, label: String, first: Int, second: Int) {
        val btn = metrics.makeChipButton(context, label, false) {
            RdpBridge.shortcut(first, second)
            resetModifiers()
        }
        row.addView(btn.withEndMargin(metrics.dp(6f)))
    }
}
