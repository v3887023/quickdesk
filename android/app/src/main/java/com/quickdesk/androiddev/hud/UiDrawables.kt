package com.quickdesk.androiddev.hud

import android.content.Context
import android.content.res.ColorStateList
import android.graphics.Color
import android.graphics.drawable.Drawable
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.RippleDrawable
import android.view.Gravity
import android.view.HapticFeedbackConstants
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.TextView
import com.quickdesk.androiddev.home.QdIcon
import com.quickdesk.androiddev.home.qdIcon

internal class UiMetrics(context: Context) {
    val density = context.resources.displayMetrics.density
    fun dp(v: Float): Int = (v * density).toInt()
    fun dpf(v: Float): Float = v * density

    fun circleDrawable(fill: Int, stroke: Int) = GradientDrawable().apply {
        shape = GradientDrawable.OVAL
        setColor(fill)
        if (stroke != 0) setStroke(dp(1f), stroke)
    }

    fun pillDrawable(fill: Int, stroke: Int) = GradientDrawable().apply {
        setColor(fill)
        cornerRadius = dpf(999f)
        if (stroke != 0) setStroke(dp(1f), stroke)
    }

    fun roundedDrawable(fill: Int, stroke: Int, radiusDp: Float) = GradientDrawable().apply {
        setColor(fill)
        cornerRadius = dpf(radiusDp)
        if (stroke != 0) setStroke(dp(1f), stroke)
    }

    fun darkRipple(content: Drawable?, radiusDp: Float = 8f): Drawable {
        val mask = if (content == null) {
            GradientDrawable().apply {
                setColor(Color.WHITE)
                cornerRadius = dpf(radiusDp)
            }
        } else {
            null
        }
        return RippleDrawable(ColorStateList.valueOf(0x33FFFFFF), content, mask)
    }

    fun makeChipButton(context: Context, label: String, accent: Boolean, onClick: () -> Unit): TextView =
        TextView(context).apply {
            text = label
            textSize = 12f
            isClickable = true
            isFocusable = true
            setTextColor(if (accent) Color.WHITE else 0xFFF1F5F9.toInt())
            background = darkRipple(
                roundedDrawable(
                    if (accent) 0xFF3B82F6.toInt() else 0x18FFFFFF,
                    0x22FFFFFF,
                    8f
                ),
                8f
            )
            setPadding(dp(10f), dp(6f), dp(10f), dp(6f))
            setOnClickListener {
                it.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
                onClick()
            }
        }

    fun makeTile(context: Context, icon: QdIcon, label: String, danger: Boolean, onClick: () -> Unit): IconTileView {
        val fg = if (danger) 0xFFFCA5A5.toInt() else 0xFFE2E8F0.toInt()
        return IconTileView(context, this, icon, label, fg).apply {
            background = darkRipple(roundedDrawable(0x14FFFFFF, 0x16FFFFFF, 12f), 12f)
            setOnClickListener {
                it.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
                onClick()
            }
        }
    }
}

internal class IconTileView(
    context: Context,
    metrics: UiMetrics,
    private val icon: QdIcon,
    label: String,
    initialColor: Int
) : LinearLayout(context) {
    private val iconView = ImageView(context).apply {
        setImageDrawable(qdIcon(context, icon, initialColor))
    }
    private val labelView = TextView(context).apply {
        text = label
        textSize = 10f
        gravity = Gravity.CENTER
        setTextColor(initialColor)
    }

    init {
        orientation = VERTICAL
        gravity = Gravity.CENTER
        isClickable = true
        isFocusable = true
        setPadding(metrics.dp(4f), metrics.dp(8f), metrics.dp(4f), metrics.dp(8f))
        addView(iconView, LayoutParams(metrics.dp(17f), metrics.dp(17f)))
        addView(labelView, LayoutParams(-2, -2).apply { topMargin = metrics.dp(4f) })
    }

    fun setColors(color: Int) {
        iconView.setImageDrawable(qdIcon(context, icon, color))
        labelView.setTextColor(color)
    }
}

internal fun TextView.withEndMargin(px: Int): TextView {
    layoutParams = LinearLayout.LayoutParams(-2, -2).apply { marginEnd = px }
    return this
}

internal fun TextView.withStartMargin(px: Int): TextView {
    layoutParams = LinearLayout.LayoutParams(-2, -2).apply { marginStart = px }
    return this
}
