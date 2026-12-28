package com.quickdesk.androiddev.hud

import android.content.Context
import android.graphics.Color
import android.graphics.drawable.GradientDrawable
import android.os.SystemClock
import android.view.Gravity
import android.view.HapticFeedbackConstants
import android.view.View
import android.widget.FrameLayout
import android.widget.HorizontalScrollView
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.TextView
import com.quickdesk.androiddev.RdpBridge
import com.quickdesk.androiddev.home.QdIcon
import com.quickdesk.androiddev.home.qdIcon

/**
 * UU-style bottom 3-mode dock (`输入法` | `快捷键` | `电脑键盘` + `×`)
 * pairing with DirectImeView for native Android IME, quick combos, and full PC keyboard.
 */
internal class KeyboardBarView(
    context: Context,
    private val metrics: UiMetrics,
    private val onRequestIme: (show: Boolean) -> Unit,
    private val onHeightChanged: (heightPx: Int) -> Unit,
    private val onHide: () -> Unit
) : LinearLayout(context) {

    enum class Mode { IME, SHORTCUTS, PC_KEYBOARD }
    private enum class ModState { OFF, ONE_SHOT, LOCKED }

    private data class DynamicKeyLabel(
        val view: TextView,
        val normal: String,
        val shifted: String,
        val isLetter: Boolean
    )

    private var activeMode: Mode = Mode.IME
    private val modStates = mutableMapOf<Int, ModState>()
    private val modLastTapMs = mutableMapOf<Int, Long>()
    private val modViews = mutableMapOf<Int, MutableList<View>>()
    private val dynamicLabels = mutableListOf<DynamicKeyLabel>()
    private var capsActive = false
    private var capsKeyView: TextView? = null

    private val shortcutsPanel: LinearLayout
    private val pcKeyboardPanel: LinearLayout
    private val tabViews = mutableMapOf<Mode, Pair<TextView, View>>()

    init {
        orientation = VERTICAL
        isClickable = true
        isFocusable = true
        setBackgroundColor(0xF212161E.toInt())
        elevation = metrics.dpf(12f)

        // Subtle top hairline divider
        addView(View(context).apply { setBackgroundColor(0x28FFFFFF) }, LayoutParams(-1, metrics.dp(1f)))

        shortcutsPanel = buildShortcutsPanel().apply { visibility = View.GONE }
        pcKeyboardPanel = buildPcKeyboardPanel().apply { visibility = View.GONE }
        addView(shortcutsPanel, LayoutParams(-1, -2))
        addView(pcKeyboardPanel, LayoutParams(-1, -2))
        addView(buildTabBar(), LayoutParams(-1, metrics.dp(44f)))

        addOnLayoutChangeListener { _, _, _, _, _, _, _, _, _ ->
            onHeightChanged(if (visibility == View.VISIBLE) height else 0)
        }
        applyMode(Mode.IME, notifyIme = false)
    }

    fun openInMode(mode: Mode = Mode.IME) {
        applyMode(mode, notifyIme = true)
    }

    fun resetModifiers() {
        modStates.clear()
        modLastTapMs.clear()
        capsActive = false
        refreshModifierVisuals()
    }

    private fun applyMode(mode: Mode, notifyIme: Boolean) {
        activeMode = mode
        shortcutsPanel.visibility = if (mode == Mode.SHORTCUTS) View.VISIBLE else View.GONE
        pcKeyboardPanel.visibility = if (mode == Mode.PC_KEYBOARD) View.VISIBLE else View.GONE
        tabViews.forEach { (m, pair) ->
            val selected = m == mode
            pair.first.setTextColor(if (selected) 0xFFFFFFFF.toInt() else 0xFF94A3B8.toInt())
            pair.second.visibility = if (selected) View.VISIBLE else View.INVISIBLE
        }
        if (notifyIme) {
            onRequestIme(mode == Mode.IME)
        }
        post {
            onHeightChanged(if (visibility == View.VISIBLE) height else 0)
        }
    }

    private fun buildTabBar(): LinearLayout {
        val bar = LinearLayout(context).apply {
            orientation = HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(metrics.dp(8f), 0, metrics.dp(8f), 0)
        }
        val tabs = listOf(
            Mode.IME to "输入法",
            Mode.SHORTCUTS to "快捷键",
            Mode.PC_KEYBOARD to "电脑键盘"
        )
        tabs.forEach { (mode, title) ->
            val tabBox = FrameLayout(context).apply {
                isClickable = true
                isFocusable = true
                background = metrics.darkRipple(null, 8f)
                setOnClickListener {
                    it.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
                    applyMode(mode, notifyIme = true)
                }
            }
            val label = TextView(context).apply {
                text = title
                textSize = 13.5f
                gravity = Gravity.CENTER
                setTextColor(if (mode == Mode.IME) 0xFFFFFFFF.toInt() else 0xFF94A3B8.toInt())
            }
            val indicator = View(context).apply {
                background = GradientDrawable().apply {
                    setColor(0xFF3B82F6.toInt())
                    cornerRadius = metrics.dpf(2f)
                }
                visibility = if (mode == Mode.IME) View.VISIBLE else View.INVISIBLE
            }
            tabBox.addView(label, FrameLayout.LayoutParams(-2, -2).apply { gravity = Gravity.CENTER })
            tabBox.addView(
                indicator,
                FrameLayout.LayoutParams(metrics.dp(42f), metrics.dp(2.5f)).apply {
                    gravity = Gravity.BOTTOM or Gravity.CENTER_HORIZONTAL
                    bottomMargin = metrics.dp(2f)
                }
            )
            tabViews[mode] = label to indicator
            bar.addView(tabBox, LayoutParams(0, LayoutParams.MATCH_PARENT, 1f))
        }

        val closeBtn = FrameLayout(context).apply {
            isClickable = true
            isFocusable = true
            val inner = FrameLayout(context).apply {
                background = metrics.darkRipple(metrics.circleDrawable(0xFFE2E8F0.toInt(), 0), 999f)
                addView(
                    ImageView(context).apply {
                        setImageDrawable(qdIcon(context, QdIcon.CLOSE, 0xFF111827.toInt()))
                    },
                    FrameLayout.LayoutParams(metrics.dp(15f), metrics.dp(15f)).apply {
                        gravity = Gravity.CENTER
                    }
                )
            }
            addView(
                inner,
                FrameLayout.LayoutParams(metrics.dp(28f), metrics.dp(28f)).apply {
                    gravity = Gravity.CENTER
                }
            )
            setOnClickListener {
                it.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
                resetModifiers()
                onHide()
            }
        }
        bar.addView(closeBtn, LayoutParams(metrics.dp(44f), metrics.dp(44f)))
        return bar
    }

    private fun buildShortcutsPanel(): LinearLayout {
        val panel = LinearLayout(context).apply {
            orientation = VERTICAL
            setPadding(metrics.dp(10f), metrics.dp(8f), metrics.dp(10f), metrics.dp(6f))
        }
        val gap = metrics.dp(5f)

        // Row 1: Modifiers + essential keys
        val row1 = LinearLayout(context).apply { orientation = HORIZONTAL }
        row1.addView(makeModTextKey("Ctrl", 0x1d), weightedKeyLp(1f, gap))
        row1.addView(makeModTextKey("Alt", 0x38), weightedKeyLp(1f, gap))
        row1.addView(makeModTextKey("Shift", 0x2a), weightedKeyLp(1f, gap))
        row1.addView(makeModIconKey(QdIcon.WINDOWS, 0xe05b), weightedKeyLp(1f, gap))
        row1.addView(makeSimpleKey("Esc", 0x01), weightedKeyLp(1f, gap))
        row1.addView(makeSimpleKey("Tab", 0x0f), weightedKeyLp(1f, gap))
        row1.addView(makeSimpleKey("Del", 0xe053), weightedKeyLp(1f, gap))
        row1.addView(makeSimpleKey("PrtSc", 0xe037), weightedKeyLp(1f, 0))
        panel.addView(row1, LayoutParams(-1, metrics.dp(34f)))

        // Row 2: Editing combos
        val row2 = LinearLayout(context).apply { orientation = HORIZONTAL }
        row2.addView(makeComboKey("复制", 0x1d, 0x2e), weightedKeyLp(1f, gap))
        row2.addView(makeComboKey("粘贴", 0x1d, 0x2f), weightedKeyLp(1f, gap))
        row2.addView(makeComboKey("剪切", 0x1d, 0x2d), weightedKeyLp(1f, gap))
        row2.addView(makeComboKey("撤销", 0x1d, 0x2c), weightedKeyLp(1f, gap))
        row2.addView(makeComboKey("全选", 0x1d, 0x1e), weightedKeyLp(1f, gap))
        row2.addView(makeComboKey("保存", 0x1d, 0x1f), weightedKeyLp(1f, 0))
        panel.addView(row2, LayoutParams(-1, metrics.dp(34f)).apply { topMargin = gap })

        // Row 3: System & window combos
        val row3 = LinearLayout(context).apply { orientation = HORIZONTAL }
        row3.addView(makeComboKey("切窗", 0x38, 0x0f), weightedKeyLp(1f, gap))
        row3.addView(makeComboKey("桌面", 0xe05b, 0x20), weightedKeyLp(1f, gap))
        row3.addView(makeComboKey("文件", 0xe05b, 0x12), weightedKeyLp(1f, gap))
        row3.addView(makeComboKey("查找", 0x1d, 0x21), weightedKeyLp(1f, gap))
        row3.addView(makeComboKey("关闭", 0x1d, 0x11), weightedKeyLp(1f, gap))
        row3.addView(makeComboKey("任务管理", 0x1d, 0x2a, 0x01), weightedKeyLp(1.25f, 0))
        panel.addView(row3, LayoutParams(-1, metrics.dp(34f)).apply { topMargin = gap })

        // Row 4: Navigation & arrows
        val row4 = LinearLayout(context).apply { orientation = HORIZONTAL }
        row4.addView(makeSimpleKey("Home", 0xe047), weightedKeyLp(1f, gap))
        row4.addView(makeSimpleKey("End", 0xe04f), weightedKeyLp(1f, gap))
        row4.addView(makeSimpleKey("PgUp", 0xe049), weightedKeyLp(1f, gap))
        row4.addView(makeSimpleKey("PgDn", 0xe051), weightedKeyLp(1f, gap))
        row4.addView(makeIconKey(QdIcon.ARROW_LEFT, 0xe04b), weightedKeyLp(0.9f, gap))
        row4.addView(makeIconKey(QdIcon.ARROW_UP, 0xe048), weightedKeyLp(0.9f, gap))
        row4.addView(makeIconKey(QdIcon.ARROW_DOWN, 0xe050), weightedKeyLp(0.9f, gap))
        row4.addView(makeIconKey(QdIcon.ARROW_RIGHT, 0xe04d), weightedKeyLp(0.9f, 0))
        panel.addView(row4, LayoutParams(-1, metrics.dp(34f)).apply { topMargin = gap })

        return panel
    }

    private fun buildPcKeyboardPanel(): LinearLayout {
        val panel = LinearLayout(context).apply {
            orientation = VERTICAL
            setPadding(metrics.dp(6f), metrics.dp(6f), metrics.dp(6f), metrics.dp(4f))
        }
        val gap = metrics.dp(3.5f)
        val rowH = metrics.dp(33f)

        // Row 0: Function & navigation strip (horizontal scroll)
        val fnScroll = HorizontalScrollView(context).apply { isHorizontalScrollBarEnabled = false }
        val fnRow = LinearLayout(context).apply { orientation = HORIZONTAL }
        val fnKeys = listOf(
            "Esc" to 0x01, "F1" to 0x3b, "F2" to 0x3c, "F3" to 0x3d, "F4" to 0x3e,
            "F5" to 0x3f, "F6" to 0x40, "F7" to 0x41, "F8" to 0x42, "F9" to 0x43,
            "F10" to 0x44, "F11" to 0x57, "F12" to 0x58, "PrtSc" to 0xe037,
            "Ins" to 0xe052, "Del" to 0xe053, "Home" to 0xe047, "End" to 0xe04f,
            "PgUp" to 0xe049, "PgDn" to 0xe051
        )
        fnKeys.forEachIndexed { idx, (label, code) ->
            val v = makeSimpleKey(label, code, textSizeSp = 11f)
            fnRow.addView(
                v,
                LayoutParams(metrics.dp(42f), metrics.dp(29f)).apply {
                    if (idx < fnKeys.lastIndex) marginEnd = gap
                }
            )
        }
        fnScroll.addView(fnRow)
        panel.addView(fnScroll, LayoutParams(-1, metrics.dp(30f)))

        // Row 1: ` 1-0 - = Backspace
        val row1 = LinearLayout(context).apply { orientation = HORIZONTAL }
        val numKeys = listOf(
            Triple("`", "~", 0x29), Triple("1", "!", 0x02), Triple("2", "@", 0x03),
            Triple("3", "#", 0x04), Triple("4", "$", 0x05), Triple("5", "%", 0x06),
            Triple("6", "^", 0x07), Triple("7", "&", 0x08), Triple("8", "*", 0x09),
            Triple("9", "(", 0x0a), Triple("0", ")", 0x0b), Triple("-", "_", 0x0c),
            Triple("=", "+", 0x0d)
        )
        numKeys.forEach { (normal, shifted, code) ->
            row1.addView(makeDynamicKey(normal, shifted, isLetter = false, scancode = code), weightedKeyLp(1f, gap))
        }
        row1.addView(makeIconKey(QdIcon.BACKSPACE, 0x0e, iconDp = 15f), weightedKeyLp(1.45f, 0))
        panel.addView(row1, LayoutParams(-1, rowH).apply { topMargin = gap })

        // Row 2: Tab Q-P [ ] \
        val row2 = LinearLayout(context).apply { orientation = HORIZONTAL }
        row2.addView(makeSimpleKey("Tab", 0x0f, textSizeSp = 11f), weightedKeyLp(1.3f, gap))
        val qRow = listOf(
            "q" to 0x10, "w" to 0x11, "e" to 0x12, "r" to 0x13, "t" to 0x14,
            "y" to 0x15, "u" to 0x16, "i" to 0x17, "o" to 0x18, "p" to 0x19
        )
        qRow.forEach { (ch, code) ->
            row2.addView(makeDynamicKey(ch, ch.uppercase(), isLetter = true, scancode = code), weightedKeyLp(1f, gap))
        }
        row2.addView(makeDynamicKey("[", "{", isLetter = false, scancode = 0x1a), weightedKeyLp(1f, gap))
        row2.addView(makeDynamicKey("]", "}", isLetter = false, scancode = 0x1b), weightedKeyLp(1f, gap))
        row2.addView(makeDynamicKey("\\", "|", isLetter = false, scancode = 0x2b), weightedKeyLp(1f, 0))
        panel.addView(row2, LayoutParams(-1, rowH).apply { topMargin = gap })

        // Row 3: Caps A-L ; ' Enter
        val row3 = LinearLayout(context).apply { orientation = HORIZONTAL }
        val capsBtn = makeTextKeyBase("Caps", 11f).apply {
            setOnClickListener {
                it.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
                capsActive = !capsActive
                sendKeyWithModifiers(0x3a)
                refreshModifierVisuals()
            }
        }
        capsKeyView = capsBtn
        row3.addView(capsBtn, weightedKeyLp(1.5f, gap))
        val aRow = listOf(
            "a" to 0x1e, "s" to 0x1f, "d" to 0x20, "f" to 0x21, "g" to 0x22,
            "h" to 0x23, "j" to 0x24, "k" to 0x25, "l" to 0x26
        )
        aRow.forEach { (ch, code) ->
            row3.addView(makeDynamicKey(ch, ch.uppercase(), isLetter = true, scancode = code), weightedKeyLp(1f, gap))
        }
        row3.addView(makeDynamicKey(";", ":", isLetter = false, scancode = 0x27), weightedKeyLp(1f, gap))
        row3.addView(makeDynamicKey("'", "\"", isLetter = false, scancode = 0x28), weightedKeyLp(1f, gap))
        row3.addView(makeIconKey(QdIcon.RETURN, 0x1c, iconDp = 15f), weightedKeyLp(1.65f, 0))
        panel.addView(row3, LayoutParams(-1, rowH).apply { topMargin = gap })

        // Row 4: Shift Z-M , . / Up Shift
        val row4 = LinearLayout(context).apply { orientation = HORIZONTAL }
        row4.addView(makeModTextKey("Shift", 0x2a, textSizeSp = 11f), weightedKeyLp(1.6f, gap))
        val zRow = listOf(
            "z" to 0x2c, "x" to 0x2d, "c" to 0x2e, "v" to 0x2f,
            "b" to 0x30, "n" to 0x31, "m" to 0x32
        )
        zRow.forEach { (ch, code) ->
            row4.addView(makeDynamicKey(ch, ch.uppercase(), isLetter = true, scancode = code), weightedKeyLp(1f, gap))
        }
        row4.addView(makeDynamicKey(",", "<", isLetter = false, scancode = 0x33), weightedKeyLp(1f, gap))
        row4.addView(makeDynamicKey(".", ">", isLetter = false, scancode = 0x34), weightedKeyLp(1f, gap))
        row4.addView(makeDynamicKey("/", "?", isLetter = false, scancode = 0x35), weightedKeyLp(1f, gap))
        row4.addView(makeIconKey(QdIcon.ARROW_UP, 0xe048, iconDp = 14f), weightedKeyLp(1f, gap))
        row4.addView(makeModTextKey("Shift", 0x36, textSizeSp = 11f), weightedKeyLp(1.2f, 0))
        panel.addView(row4, LayoutParams(-1, rowH).apply { topMargin = gap })

        // Row 5: Ctrl Win Alt Space Left Down Right
        val row5 = LinearLayout(context).apply { orientation = HORIZONTAL }
        row5.addView(makeModTextKey("Ctrl", 0x1d, textSizeSp = 11f), weightedKeyLp(1.3f, gap))
        row5.addView(makeModIconKey(QdIcon.WINDOWS, 0xe05b), weightedKeyLp(1.1f, gap))
        row5.addView(makeModTextKey("Alt", 0x38, textSizeSp = 11f), weightedKeyLp(1.1f, gap))
        row5.addView(makeSimpleKey("Space", 0x39, textSizeSp = 11f), weightedKeyLp(4.2f, gap))
        row5.addView(makeIconKey(QdIcon.ARROW_LEFT, 0xe04b, iconDp = 14f), weightedKeyLp(1f, gap))
        row5.addView(makeIconKey(QdIcon.ARROW_DOWN, 0xe050, iconDp = 14f), weightedKeyLp(1f, gap))
        row5.addView(makeIconKey(QdIcon.ARROW_RIGHT, 0xe04d, iconDp = 14f), weightedKeyLp(1f, 0))
        panel.addView(row5, LayoutParams(-1, rowH).apply { topMargin = gap })

        return panel
    }

    private fun weightedKeyLp(weight: Float, marginEndPx: Int): LayoutParams =
        LayoutParams(0, LayoutParams.MATCH_PARENT, weight).apply {
            if (marginEndPx > 0) marginEnd = marginEndPx
        }

    private fun keyBackground(fill: Int, stroke: Int = 0x20FFFFFF, strokeDp: Float = 1f) =
        metrics.darkRipple(
            GradientDrawable().apply {
                setColor(fill)
                cornerRadius = metrics.dpf(6f)
                setStroke(metrics.dp(strokeDp), stroke)
            },
            6f
        )

    private fun makeTextKeyBase(label: String, textSizeSp: Float = 12f): TextView =
        TextView(context).apply {
            text = label
            textSize = textSizeSp
            gravity = Gravity.CENTER
            isSingleLine = true
            isClickable = true
            isFocusable = true
            setTextColor(0xFFF1F5F9.toInt())
            background = keyBackground(0xFF222938.toInt())
        }

    private fun makeSimpleKey(label: String, scancode: Int, textSizeSp: Float = 11.5f): TextView =
        makeTextKeyBase(label, textSizeSp).apply {
            setOnClickListener {
                it.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
                sendKeyWithModifiers(scancode)
            }
        }

    private fun makeDynamicKey(normal: String, shifted: String, isLetter: Boolean, scancode: Int): TextView =
        makeTextKeyBase(normal, 12.5f).apply {
            dynamicLabels += DynamicKeyLabel(this, normal, shifted, isLetter)
            setOnClickListener {
                it.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
                sendKeyWithModifiers(scancode)
            }
        }

    private fun makeIconKey(icon: QdIcon, scancode: Int, iconDp: Float = 15f): FrameLayout =
        FrameLayout(context).apply {
            isClickable = true
            isFocusable = true
            background = keyBackground(0xFF222938.toInt())
            addView(
                ImageView(context).apply {
                    setImageDrawable(qdIcon(context, icon, 0xFFF1F5F9.toInt()))
                },
                FrameLayout.LayoutParams(metrics.dp(iconDp), metrics.dp(iconDp)).apply {
                    gravity = Gravity.CENTER
                }
            )
            setOnClickListener {
                it.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
                sendKeyWithModifiers(scancode)
            }
        }

    private fun makeComboKey(label: String, vararg codes: Int): TextView =
        makeTextKeyBase(label, 11.5f).apply {
            setOnClickListener {
                it.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
                sendCombo(*codes)
            }
        }

    private fun makeModTextKey(label: String, scancode: Int, textSizeSp: Float = 11.5f): TextView =
        makeTextKeyBase(label, textSizeSp).apply {
            modViews.getOrPut(scancode) { mutableListOf() }.add(this)
            setOnClickListener {
                it.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
                toggleModifier(scancode)
            }
        }

    private fun makeModIconKey(icon: QdIcon, scancode: Int): FrameLayout =
        FrameLayout(context).apply {
            isClickable = true
            isFocusable = true
            background = keyBackground(0xFF222938.toInt())
            addView(
                ImageView(context).apply {
                    setImageDrawable(qdIcon(context, icon, 0xFFF1F5F9.toInt()))
                },
                FrameLayout.LayoutParams(metrics.dp(14f), metrics.dp(14f)).apply {
                    gravity = Gravity.CENTER
                }
            )
            modViews.getOrPut(scancode) { mutableListOf() }.add(this)
            setOnClickListener {
                it.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
                toggleModifier(scancode)
            }
        }

    private fun toggleModifier(scancode: Int) {
        val now = SystemClock.uptimeMillis()
        val prev = modStates[scancode] ?: ModState.OFF
        val lastTap = modLastTapMs[scancode] ?: 0L
        modLastTapMs[scancode] = now
        val next = when (prev) {
            ModState.OFF -> ModState.ONE_SHOT
            ModState.ONE_SHOT -> if (now - lastTap <= 350L) ModState.LOCKED else ModState.OFF
            ModState.LOCKED -> ModState.OFF
        }
        if (next == ModState.OFF) {
            modStates.remove(scancode)
        } else {
            modStates[scancode] = next
        }
        refreshModifierVisuals()
    }

    private fun refreshModifierVisuals() {
        modViews.forEach { (scancode, views) ->
            val state = modStates[scancode] ?: ModState.OFF
            val bg = when (state) {
                ModState.OFF -> keyBackground(0xFF222938.toInt())
                ModState.ONE_SHOT -> keyBackground(0xFF3B82F6.toInt(), 0x55FFFFFF, 1f)
                ModState.LOCKED -> keyBackground(0xFF2563EB.toInt(), 0xFF93C5FD.toInt(), 1.5f)
            }
            views.forEach { it.background = bg }
        }
        capsKeyView?.background = if (capsActive) {
            keyBackground(0xFF2563EB.toInt(), 0xFF93C5FD.toInt(), 1.5f)
        } else {
            keyBackground(0xFF222938.toInt())
        }
        val shiftOn = modStates.containsKey(0x2a) || modStates.containsKey(0x36)
        dynamicLabels.forEach { item ->
            val useUpper = if (item.isLetter) (shiftOn xor capsActive) else shiftOn
            item.view.text = if (useUpper) item.shifted else item.normal
        }
    }

    private fun sendKeyWithModifiers(scancode: Int) {
        val activeMods = modStates.keys.toList()
        activeMods.forEach { RdpBridge.key(it, true) }
        RdpBridge.key(scancode, true)
        RdpBridge.key(scancode, false)
        activeMods.asReversed().forEach { RdpBridge.key(it, false) }
        clearOneShotModifiers()
    }

    private fun sendCombo(vararg codes: Int) {
        codes.forEach { RdpBridge.key(it, true) }
        codes.reversed().forEach { RdpBridge.key(it, false) }
        clearOneShotModifiers()
    }

    private fun clearOneShotModifiers() {
        var changed = false
        val it = modStates.entries.iterator()
        while (it.hasNext()) {
            if (it.next().value == ModState.ONE_SHOT) {
                it.remove()
                changed = true
            }
        }
        if (changed) {
            refreshModifierVisuals()
        }
    }
}
