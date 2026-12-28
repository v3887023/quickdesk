package com.quickdesk.androiddev.home

import android.content.Context
import android.content.res.ColorStateList
import android.content.res.Configuration
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.ColorFilter
import android.graphics.LinearGradient
import android.graphics.Paint
import android.graphics.Path
import android.graphics.PixelFormat
import android.graphics.RectF
import android.graphics.Shader
import android.graphics.drawable.Drawable
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.RippleDrawable
import androidx.core.content.ContextCompat
import androidx.core.graphics.drawable.DrawableCompat
import com.quickdesk.androiddev.R
import com.quickdesk.androiddev.hud.UiMetrics
import com.quickdesk.androiddev.session.DisplayPreferences
import kotlin.math.abs

/**
 * Exact design tokens mirrored from QuickDesk Desktop (`ui/src/styles/base.css`).
 */
internal data class QdTheme(
    val isDark: Boolean,
    val bgCanvas: Int,
    val bgSurface: Int,
    val bgSubtle: Int,
    val bgHover: Int,
    val bgInput: Int,
    val borderHairline: Int,
    val borderStrong: Int,
    val textPrimary: Int,
    val textSecondary: Int,
    val textMuted: Int,
    val btnPrimaryTop: Int,
    val btnPrimaryBottom: Int,
    val btnPrimaryFg: Int,
    val segTrackBg: Int,
    val segTrackBorder: Int,
    val segActiveBg: Int,
    val pillGreenBg: Int,
    val pillGreenFg: Int,
    val pillIndigoBg: Int,
    val pillIndigoFg: Int,
    val pillAmberBg: Int,
    val pillAmberFg: Int,
    val pillRoseBg: Int,
    val pillRoseFg: Int,
    val pillGrayBg: Int,
    val pillGrayFg: Int
) {
    companion object {
        val Light = QdTheme(
            isDark = false,
            bgCanvas = 0xFFF7F7F9.toInt(),
            bgSurface = 0xFFFFFFFF.toInt(),
            bgSubtle = 0xFFF2F3F6.toInt(),
            bgHover = 0xFFF5F6F8.toInt(),
            bgInput = 0xFFF8F9FB.toInt(),
            borderHairline = 0xFFECECEF.toInt(),
            borderStrong = 0xFFD5D8E0.toInt(),
            textPrimary = 0xFF111318.toInt(),
            textSecondary = 0xFF525866.toInt(),
            textMuted = 0xFF868C98.toInt(),
            btnPrimaryTop = 0xFF272930.toInt(),
            btnPrimaryBottom = 0xFF141519.toInt(),
            btnPrimaryFg = 0xFFFFFFFF.toInt(),
            segTrackBg = 0xFFEBECF0.toInt(),
            segTrackBorder = 0xFFE2E4EA.toInt(),
            segActiveBg = 0xFFFFFFFF.toInt(),
            pillGreenBg = 0xFFEAFAF1.toInt(),
            pillGreenFg = 0xFF138A4B.toInt(),
            pillIndigoBg = 0xFFEEF2FF.toInt(),
            pillIndigoFg = 0xFF4338CA.toInt(),
            pillAmberBg = 0xFFFEF5E7.toInt(),
            pillAmberFg = 0xFFB45309.toInt(),
            pillRoseBg = 0xFFFEF2F2.toInt(),
            pillRoseFg = 0xFFDC2626.toInt(),
            pillGrayBg = 0xFFF2F3F6.toInt(),
            pillGrayFg = 0xFF6B7280.toInt()
        )

        val Dark = QdTheme(
            isDark = true,
            bgCanvas = 0xFF141415.toInt(),
            bgSurface = 0xFF1E1E20.toInt(),
            bgSubtle = 0xFF262629.toInt(),
            bgHover = 0xFF242427.toInt(),
            bgInput = 0xFF161618.toInt(),
            borderHairline = 0xFF2B2B2F.toInt(),
            borderStrong = 0xFF3A3A40.toInt(),
            textPrimary = 0xFFF2F2F3.toInt(),
            textSecondary = 0xFFA1A1A8.toInt(),
            textMuted = 0xFF717178.toInt(),
            btnPrimaryTop = 0xFFFFFFFF.toInt(),
            btnPrimaryBottom = 0xFFE4E4E7.toInt(),
            btnPrimaryFg = 0xFF141415.toInt(),
            segTrackBg = 0xFF141416.toInt(),
            segTrackBorder = 0xFF2E2E33.toInt(),
            segActiveBg = 0xFF35353B.toInt(),
            pillGreenBg = 0x2422C55E,
            pillGreenFg = 0xFF4ADE80.toInt(),
            pillIndigoBg = 0x2E6366F1,
            pillIndigoFg = 0xFFA5B4FC.toInt(),
            pillAmberBg = 0x29F59E0B,
            pillAmberFg = 0xFFFBBF24.toInt(),
            pillRoseBg = 0x29EF4444,
            pillRoseFg = 0xFFF87171.toInt(),
            pillGrayBg = 0xFF27272A.toInt(),
            pillGrayFg = 0xFFA1A1AA.toInt()
        )

        fun resolve(context: Context, mode: String): QdTheme = when (mode) {
            DisplayPreferences.THEME_DARK -> Dark
            DisplayPreferences.THEME_LIGHT -> Light
            else -> {
                val night = context.resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK
                if (night == Configuration.UI_MODE_NIGHT_YES) Dark else Light
            }
        }
    }
}

internal enum class QdIcon {
    MONITOR,
    LINK,
    SETTINGS,
    PLUS,
    REFRESH,
    MORE_HORIZONTAL,
    CLOSE,
    CLIPBOARD_PASTE,
    SERVER,
    WINDOWS,
    EDIT,
    SHIELD,
    TRASH,
    IMPORT_FILE,
    LAN,
    CHEVRON_RIGHT,
    SLIDERS,
    MOUSE,
    POWER,
    ROTATE_CW,
    EYE,
    SCAN,
    KEYBOARD,
    APP_WINDOW,
    CHEVRON_LEFT,
    CHEVRON_UP,
    CHEVRON_DOWN,
    GRIP,
    BACKSPACE,
    RETURN,
    ARROW_UP,
    ARROW_DOWN,
    ARROW_LEFT,
    ARROW_RIGHT
}

internal fun qdRounded(
    fillColor: Int,
    strokeColor: Int = 0,
    strokeWidthPx: Int = 0,
    radiusPx: Float
): GradientDrawable = GradientDrawable().apply {
    setColor(fillColor)
    if (strokeColor != 0 && strokeWidthPx > 0) {
        setStroke(strokeWidthPx, strokeColor)
    }
    cornerRadius = radiusPx
}

internal fun qdSurfaceCard(theme: QdTheme, metrics: UiMetrics, radiusDp: Float = 14f): GradientDrawable =
    qdRounded(theme.bgSurface, theme.borderHairline, metrics.dp(1f), metrics.dpf(radiusDp))

internal fun qdPrimaryButtonBg(theme: QdTheme, metrics: UiMetrics, radiusDp: Float = 8f): GradientDrawable =
    GradientDrawable(
        GradientDrawable.Orientation.TOP_BOTTOM,
        intArrayOf(theme.btnPrimaryTop, theme.btnPrimaryBottom)
    ).apply {
        cornerRadius = metrics.dpf(radiusDp)
    }

internal fun qdSecondaryButtonBg(theme: QdTheme, metrics: UiMetrics, radiusDp: Float = 8f): GradientDrawable =
    qdRounded(theme.bgSurface, theme.borderHairline, metrics.dp(1f), metrics.dpf(radiusDp))

internal fun qdDangerSoftBg(theme: QdTheme, metrics: UiMetrics, radiusDp: Float = 8f): GradientDrawable =
    qdRounded(theme.pillRoseBg, 0, 0, metrics.dpf(radiusDp))

internal fun qdInputBg(theme: QdTheme, metrics: UiMetrics): GradientDrawable =
    qdRounded(theme.bgInput, theme.borderHairline, metrics.dp(1f), metrics.dpf(8f))

internal fun qdSegmentedTrackBg(theme: QdTheme, metrics: UiMetrics): GradientDrawable =
    qdRounded(theme.segTrackBg, theme.segTrackBorder, metrics.dp(1f), metrics.dpf(8f))

internal fun qdSegmentedActiveBg(theme: QdTheme, metrics: UiMetrics): GradientDrawable =
    qdRounded(theme.segActiveBg, 0, 0, metrics.dpf(6f))

internal fun qdRipple(
    content: Drawable?,
    theme: QdTheme,
    radiusPx: Float = 0f,
    onPrimary: Boolean = false
): Drawable {
    val rippleColor = if (onPrimary) {
        if (theme.isDark) 0x38000000 else 0x38FFFFFF
    } else {
        if (theme.isDark) 0x28FFFFFF else 0x18111318
    }
    val mask = if (content == null) {
        GradientDrawable().apply {
            setColor(Color.WHITE)
            cornerRadius = radiusPx
        }
    } else {
        null
    }
    return RippleDrawable(ColorStateList.valueOf(rippleColor), content, mask)
}

internal fun qdPrimaryButtonRipple(theme: QdTheme, metrics: UiMetrics, radiusDp: Float = 8f): Drawable =
    qdRipple(qdPrimaryButtonBg(theme, metrics, radiusDp), theme, metrics.dpf(radiusDp), onPrimary = true)

internal fun qdSecondaryButtonRipple(theme: QdTheme, metrics: UiMetrics, radiusDp: Float = 8f): Drawable =
    qdRipple(qdSecondaryButtonBg(theme, metrics, radiusDp), theme, metrics.dpf(radiusDp))

internal fun qdDangerSoftRipple(theme: QdTheme, metrics: UiMetrics, radiusDp: Float = 8f): Drawable =
    qdRipple(qdDangerSoftBg(theme, metrics, radiusDp), theme, metrics.dpf(radiusDp))

internal fun qdCardRipple(theme: QdTheme, metrics: UiMetrics, radiusDp: Float = 14f): Drawable =
    qdRipple(qdSurfaceCard(theme, metrics, radiusDp), theme, metrics.dpf(radiusDp))

/**
 * Loads the exact QuickDesk Desktop Lucide/SVG icon from native Android VectorDrawable XML
 * and tints it to the target color.
 */
internal fun qdIcon(context: Context, icon: QdIcon, color: Int): Drawable? {
    val resId = when (icon) {
        QdIcon.MONITOR -> R.drawable.ic_qd_monitor
        QdIcon.LINK -> R.drawable.ic_qd_link
        QdIcon.SETTINGS -> R.drawable.ic_qd_settings
        QdIcon.PLUS -> R.drawable.ic_qd_plus
        QdIcon.REFRESH -> R.drawable.ic_qd_refresh
        QdIcon.MORE_HORIZONTAL -> R.drawable.ic_qd_more
        QdIcon.CLOSE -> R.drawable.ic_qd_close
        QdIcon.CLIPBOARD_PASTE -> R.drawable.ic_qd_clipboard_paste
        QdIcon.SERVER -> R.drawable.ic_qd_server
        QdIcon.WINDOWS -> R.drawable.ic_qd_windows
        QdIcon.EDIT -> R.drawable.ic_qd_edit
        QdIcon.SHIELD -> R.drawable.ic_qd_shield
        QdIcon.TRASH -> R.drawable.ic_qd_trash
        QdIcon.IMPORT_FILE -> R.drawable.ic_qd_import_file
        QdIcon.LAN -> R.drawable.ic_qd_lan
        QdIcon.CHEVRON_RIGHT -> R.drawable.ic_qd_chevron_right
        QdIcon.SLIDERS -> R.drawable.ic_qd_sliders
        QdIcon.MOUSE -> R.drawable.ic_qd_mouse
        QdIcon.POWER -> R.drawable.ic_qd_power
        QdIcon.ROTATE_CW -> R.drawable.ic_qd_rotate_cw
        QdIcon.EYE -> R.drawable.ic_qd_eye
        QdIcon.SCAN -> R.drawable.ic_qd_scan
        QdIcon.KEYBOARD -> R.drawable.ic_qd_keyboard
        QdIcon.APP_WINDOW -> R.drawable.ic_qd_app_window
        QdIcon.CHEVRON_LEFT -> R.drawable.ic_qd_chevron_left
        QdIcon.CHEVRON_UP -> R.drawable.ic_qd_chevron_up
        QdIcon.CHEVRON_DOWN -> R.drawable.ic_qd_chevron_down
        QdIcon.GRIP -> R.drawable.ic_qd_grip
        QdIcon.BACKSPACE -> R.drawable.ic_qd_backspace
        QdIcon.RETURN -> R.drawable.ic_qd_return
        QdIcon.ARROW_UP -> R.drawable.ic_qd_arrow_up
        QdIcon.ARROW_DOWN -> R.drawable.ic_qd_arrow_down
        QdIcon.ARROW_LEFT -> R.drawable.ic_qd_arrow_left
        QdIcon.ARROW_RIGHT -> R.drawable.ic_qd_arrow_right
    }
    val raw = ContextCompat.getDrawable(context, resId) ?: return null
    val wrapped = DrawableCompat.wrap(raw.mutate())
    DrawableCompat.setTint(wrapped, color)
    return wrapped
}

/**
 * Restrained dark-obsidian QuickDesk preview thumbnail (used only before first desktop screenshot).
 */
internal class QdThumbDrawable(
    seed: Int,
    private val online: Boolean
) : Drawable() {
    private val variant = abs(seed) % 2
    private val bgPaint = Paint(Paint.ANTI_ALIAS_FLAG)
    private val glowPaint = Paint(Paint.ANTI_ALIAS_FLAG)
    private val framePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        color = 0xCCFFFFFF.toInt()
    }
    private val chevronPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeCap = Paint.Cap.ROUND
        strokeJoin = Paint.Join.ROUND
        color = 0xE6FFFFFF.toInt()
    }
    private val chevronPath = Path()

    override fun draw(canvas: Canvas) {
        val b = bounds
        val w = b.width().toFloat()
        val h = b.height().toFloat()
        if (w <= 0f || h <= 0f) return

        val c0 = if (online) 0xFF141720.toInt() else 0xFF23252C.toInt()
        val c1 = if (!online) {
            0xFF2F323B.toInt()
        } else if (variant == 0) {
            0xFF1B2845.toInt()
        } else {
            0xFF1F233A.toInt()
        }
        bgPaint.shader = LinearGradient(
            b.left.toFloat(), b.top.toFloat(), b.right.toFloat(), b.bottom.toFloat(),
            c0, c1, Shader.TileMode.CLAMP
        )
        canvas.drawRect(b, bgPaint)

        glowPaint.color = if (online) 0x3338BDF8 else 0x1894A3B8
        canvas.drawCircle(b.left + w * 0.35f, b.top + h * 0.45f, h * 0.52f, glowPaint)

        // Subtle QuickDesk monitor + '>' mark in center
        val mw = w * 0.36f
        val mh = h * 0.38f
        val mx = b.left + (w - mw) / 2f
        val my = b.top + (h - mh) / 2f - h * 0.04f
        framePaint.strokeWidth = h * 0.038f
        canvas.drawRoundRect(RectF(mx, my, mx + mw, my + mh), h * 0.06f, h * 0.06f, framePaint)
        canvas.drawLine(b.left + w * 0.42f, my + mh + h * 0.09f, b.left + w * 0.58f, my + mh + h * 0.09f, framePaint)

        chevronPaint.strokeWidth = h * 0.045f
        val cx = b.left + w * 0.50f
        val cy = my + mh * 0.50f
        val cs = mh * 0.22f
        chevronPath.reset()
        chevronPath.moveTo(cx - cs * 0.45f, cy - cs)
        chevronPath.lineTo(cx + cs * 0.55f, cy)
        chevronPath.lineTo(cx - cs * 0.45f, cy + cs)
        canvas.drawPath(chevronPath, chevronPaint)
    }

    override fun setAlpha(alpha: Int) {
        bgPaint.alpha = alpha
    }

    override fun setColorFilter(colorFilter: ColorFilter?) {
        bgPaint.colorFilter = colorFilter
    }

    @Deprecated("Deprecated in Java")
    override fun getOpacity(): Int = PixelFormat.OPAQUE
}
