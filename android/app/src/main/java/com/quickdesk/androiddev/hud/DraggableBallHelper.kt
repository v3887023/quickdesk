package com.quickdesk.androiddev.hud

import android.view.MotionEvent
import android.view.View
import kotlin.math.hypot
import kotlin.math.max
import kotlin.math.min

/**
 * Reusable edge-snapping draggable floating ball touch helper.
 */
internal object DraggableBallHelper {
    fun attach(
        ball: View,
        boundsView: View,
        metrics: UiMetrics,
        onInteractionStart: (() -> Unit)? = null,
        onInteractionEnd: (() -> Unit)? = null,
        onTap: () -> Unit
    ) {
        var downRawX = 0f
        var downRawY = 0f
        var startTx = 0f
        var startTy = 0f
        var moved = false
        val touchSlop = metrics.dpf(8f)

        ball.setOnTouchListener { v, event ->
            when (event.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    onInteractionStart?.invoke()
                    downRawX = event.rawX
                    downRawY = event.rawY
                    startTx = v.translationX
                    startTy = v.translationY
                    moved = false
                    true
                }
                MotionEvent.ACTION_MOVE -> {
                    val dx = event.rawX - downRawX
                    val dy = event.rawY - downRawY
                    if (!moved && hypot(dx, dy) > touchSlop) {
                        moved = true
                    }
                    if (moved) {
                        val pw = boundsView.width
                        val ph = boundsView.height
                        if (pw > 0 && ph > 0) {
                            val minTx = -(pw - v.width - metrics.dp(24f)).toFloat()
                            val maxTx = metrics.dp(8f).toFloat()
                            val maxTy = (ph - v.height - metrics.dp(24f)).toFloat()
                            v.translationX = min(maxTx, max(minTx, startTx + dx))
                            v.translationY = min(maxTy, max(-maxTy, startTy + dy))
                        }
                    }
                    true
                }
                MotionEvent.ACTION_UP -> {
                    if (!moved) {
                        onTap()
                    } else {
                        val pw = boundsView.width
                        if (pw > 0) {
                            val center = v.x + v.width / 2f
                            v.translationX = if (center < pw / 2f) {
                                -(pw - v.width - metrics.dp(28f)).toFloat()
                            } else {
                                0f
                            }
                        }
                    }
                    onInteractionEnd?.invoke()
                    true
                }
                MotionEvent.ACTION_CANCEL -> {
                    onInteractionEnd?.invoke()
                    true
                }
                else -> false
            }
        }
    }
}
