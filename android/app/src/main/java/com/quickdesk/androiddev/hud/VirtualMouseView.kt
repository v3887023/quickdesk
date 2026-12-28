package com.quickdesk.androiddev.hud

import android.content.Context
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Path
import android.graphics.drawable.GradientDrawable
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.widget.FrameLayout
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.TextView
import com.quickdesk.androiddev.desktop.DesktopView
import com.quickdesk.androiddev.home.QdIcon
import com.quickdesk.androiddev.home.qdIcon
import kotlin.math.max
import kotlin.math.min

/**
 * UU-style floating virtual mouse with an attached upper-left pointer arrow.
 * Left/Right/Wheel act at the exact tip of the upper-left pointer.
 */
internal class VirtualMouseView(
    context: Context,
    private val desktopView: DesktopView,
    private val onCollapse: () -> Unit
) : FrameLayout(context) {

    private val density = resources.displayMetrics.density
    private fun dp(v: Float): Int = (v * density).toInt()
    private fun dpf(v: Float): Float = v * density

    private val wheelHandler = Handler(Looper.getMainLooper())
    private var wheelDirection = 0
    private val wheelRepeatRunnable = object : Runnable {
        override fun run() {
            if (wheelDirection != 0) {
                desktopView.sendWheel(wheelDirection)
                wheelHandler.postDelayed(this, 90L)
            }
        }
    }

    private var lastLeftClickAt = 0L
    private var lastRemoteTapX = 0
    private var lastRemoteTapY = 0
    private var lastHoverRemoteX = -1
    private var lastHoverRemoteY = -1
    private var positioned = false
    private var widgetX = 0f
    private var widgetY = 0f

    private var dragHolding = false
    private var edgeDirX = 0
    private var edgeDirY = 0
    private var edgeScrollActive = false
    private val edgeThreshold = dpf(4f)
    private val edgeHoldDelayMs = 120L
    private val edgeFrameMs = 16L
    private val edgeSpeedPxPerFrame = dpf(7f)

    private val edgePanRunnable = object : Runnable {
        override fun run() {
            if (!dragHolding || (edgeDirX == 0 && edgeDirY == 0)) {
                edgeScrollActive = false
                return
            }
            val parent = parent as? ViewGroup ?: return
            val pw = parent.width
            val ph = parent.height
            if (pw <= 0 || ph <= 0) return
            val viewW = if (width > 0) width else layoutParams.width
            val viewH = if (height > 0) height else layoutParams.height
            val maxX = max(0f, (pw - viewW).toFloat())
            val maxY = max(0f, (ph - viewH).toFloat())
            val moved = desktopView.stepVirtualMousePan(
                -edgeDirX * edgeSpeedPxPerFrame,
                -edgeDirY * edgeSpeedPxPerFrame,
                maxX + dpf(3f),
                maxY + dpf(2f)
            )
            if (moved) {
                syncHoverToRemote()
            }
            wheelHandler.postDelayed(this, edgeFrameMs)
        }
    }

    private val pointerMargin = dp(14f)
    private val bodyWidth = dp(104f)
    private val bodyHeight = dp(120f)
    private val closeSize = dp(28f)

    init {
        clipChildren = false
        clipToPadding = false
        layoutParams = LayoutParams(
            pointerMargin + bodyWidth + dp(8f) + closeSize,
            pointerMargin + bodyHeight
        )

        val bodyContainer = FrameLayout(context).apply {
            background = GradientDrawable().apply {
                setColor(0xF0EBF1FA.toInt())
                cornerRadius = dpf(32f)
                setStroke(dp(2f), 0xff94a3b8.toInt())
            }
            elevation = dpf(10f)
        }
        addView(
            bodyContainer,
            LayoutParams(bodyWidth, bodyHeight).apply {
                leftMargin = pointerMargin
                topMargin = pointerMargin
            }
        )

        val topHalfH = bodyHeight / 2
        val halfW = bodyWidth / 2

        val leftBtn = View(context).apply { setOnClickListener { fireButtonClick(right = false) } }
        bodyContainer.addView(leftBtn, LayoutParams(halfW, topHalfH))

        val rightBtn = View(context).apply { setOnClickListener { fireButtonClick(right = true) } }
        bodyContainer.addView(rightBtn, LayoutParams(halfW, topHalfH).apply { leftMargin = halfW })

        val hDivider = View(context).apply { setBackgroundColor(0xff64748b.toInt()) }
        bodyContainer.addView(hDivider, LayoutParams(bodyWidth, dp(1.5f)).apply { topMargin = topHalfH })

        val vDivider = View(context).apply { setBackgroundColor(0xff64748b.toInt()) }
        bodyContainer.addView(vDivider, LayoutParams(dp(1.5f), topHalfH).apply { leftMargin = halfW })

        val wheelPill = LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
            background = GradientDrawable().apply {
                setColor(Color.WHITE)
                cornerRadius = dpf(14f)
                setStroke(dp(1.5f), 0xff64748b.toInt())
            }
            elevation = dpf(4f)
        }
        val wheelUp = FrameLayout(context).apply {
            addView(ImageView(context).apply {
                setImageDrawable(qdIcon(context, QdIcon.CHEVRON_UP, 0xff334155.toInt()))
            }, LayoutParams(dp(14f), dp(14f)).apply { gravity = Gravity.CENTER })
            setOnTouchListener { v, event -> handleWheelTouch(v, event, -90) }
        }
        val wheelDown = FrameLayout(context).apply {
            addView(ImageView(context).apply {
                setImageDrawable(qdIcon(context, QdIcon.CHEVRON_DOWN, 0xff334155.toInt()))
            }, LayoutParams(dp(14f), dp(14f)).apply { gravity = Gravity.CENTER })
            setOnTouchListener { v, event -> handleWheelTouch(v, event, 90) }
        }
        wheelPill.addView(wheelUp, LinearLayout.LayoutParams(-1, 0, 1f))
        wheelPill.addView(wheelDown, LinearLayout.LayoutParams(-1, 0, 1f))
        bodyContainer.addView(
            wheelPill,
            LayoutParams(dp(28f), dp(48f)).apply {
                leftMargin = (bodyWidth - dp(28f)) / 2
                topMargin = dp(8f)
            }
        )

        val dragPad = FrameLayout(context).apply {
            var lastRawX = 0f
            var lastRawY = 0f
            setOnTouchListener { _, event ->
                when (event.actionMasked) {
                    MotionEvent.ACTION_DOWN -> {
                        dragHolding = true
                        lastRawX = event.rawX
                        lastRawY = event.rawY
                        updateEdgeHoldState()
                        true
                    }
                    MotionEvent.ACTION_MOVE -> {
                        val dx = event.rawX - lastRawX
                        val dy = event.rawY - lastRawY
                        lastRawX = event.rawX
                        lastRawY = event.rawY
                        moveBy(dx, dy)
                        true
                    }
                    MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                        dragHolding = false
                        stopEdgePan()
                        true
                    }
                    else -> false
                }
            }
        }
        val handlePill = FrameLayout(context).apply {
            background = GradientDrawable().apply {
                setColor(Color.WHITE)
                cornerRadius = dpf(10f)
                setStroke(dp(1.5f), 0xff64748b.toInt())
            }
            addView(ImageView(context).apply {
                setImageDrawable(qdIcon(context, QdIcon.GRIP, 0xff475569.toInt()))
            }, LayoutParams(dp(16f), dp(16f)).apply { gravity = Gravity.CENTER })
        }
        dragPad.addView(handlePill, LayoutParams(dp(30f), dp(28f)).apply { gravity = Gravity.CENTER })
        bodyContainer.addView(
            dragPad,
            LayoutParams(bodyWidth, bodyHeight - topHalfH).apply { topMargin = topHalfH }
        )

        val closeBtn = FrameLayout(context).apply {
            background = GradientDrawable().apply {
                shape = GradientDrawable.OVAL
                setColor(0xD814181F.toInt())
                setStroke(dp(1f), 0x40FFFFFF)
            }
            addView(ImageView(context).apply {
                setImageDrawable(qdIcon(context, QdIcon.CLOSE, 0xfff8fafc.toInt()))
            }, LayoutParams(dp(14f), dp(14f)).apply { gravity = Gravity.CENTER })
            setOnClickListener { onCollapse() }
        }
        addView(
            closeBtn,
            LayoutParams(closeSize, closeSize).apply {
                leftMargin = pointerMargin + bodyWidth + dp(8f)
                topMargin = pointerMargin + (bodyHeight - closeSize) / 2
            }
        )

        val pointerArrow = object : View(context) {
            private val paint = Paint(Paint.ANTI_ALIAS_FLAG)
            private val path = Path()
            override fun onDraw(canvas: Canvas) {
                super.onDraw(canvas)
                path.reset()
                path.moveTo(dpf(3f), dpf(2f))
                path.lineTo(dpf(3f), dpf(21f))
                path.lineTo(dpf(8.5f), dpf(16f))
                path.lineTo(dpf(13f), dpf(24f))
                path.lineTo(dpf(15.8f), dpf(22.5f))
                path.lineTo(dpf(11.2f), dpf(14.5f))
                path.lineTo(dpf(18.5f), dpf(14.5f))
                path.close()
                paint.color = 0xff0f172a.toInt()
                paint.style = Paint.Style.STROKE
                paint.strokeWidth = dpf(2.2f)
                canvas.drawPath(path, paint)
                paint.color = Color.WHITE
                paint.style = Paint.Style.FILL
                canvas.drawPath(path, paint)
            }
        }
        pointerArrow.elevation = dpf(12f)
        addView(pointerArrow, LayoutParams(dp(26f), dp(26f)))
    }

    fun ensurePlaced() {
        val parent = parent as? ViewGroup ?: return
        val pw = parent.width
        val ph = parent.height
        if (pw <= 0 || ph <= 0) return
        val viewW = if (width > 0) width else layoutParams.width
        val viewH = if (height > 0) height else layoutParams.height
        val maxX = max(0f, (pw - viewW).toFloat())
        val maxY = max(0f, (ph - viewH).toFloat())
        if (!positioned) {
            widgetX = maxX * 0.5f
            widgetY = maxY * 0.42f
            positioned = true
        }
        applyClampedPosition(widgetX, widgetY, pw, ph)
        syncHoverToRemote(force = true)
    }

    private fun moveBy(dx: Float, dy: Float) {
        val parent = parent as? ViewGroup ?: return
        val pw = parent.width
        val ph = parent.height
        if (pw <= 0 || ph <= 0) return
        val viewW = if (width > 0) width else layoutParams.width
        val viewH = if (height > 0) height else layoutParams.height
        val maxX = max(0f, (pw - viewW).toFloat())
        val maxY = max(0f, (ph - viewH).toFloat())

        widgetX = clamp(widgetX + dx, 0f, maxX)
        widgetY = clamp(widgetY + dy, 0f, maxY)
        translationX = widgetX
        translationY = widgetY
        syncHoverToRemote()
        updateEdgeHoldState()
    }

    private fun updateEdgeHoldState() {
        val parent = parent as? ViewGroup ?: return
        val pw = parent.width
        val ph = parent.height
        if (pw <= 0 || ph <= 0) return
        val viewW = if (width > 0) width else layoutParams.width
        val viewH = if (height > 0) height else layoutParams.height
        val maxX = max(0f, (pw - viewW).toFloat())
        val maxY = max(0f, (ph - viewH).toFloat())

        val nextDirX = when {
            maxX > 1f && widgetX >= maxX - edgeThreshold -> 1
            maxX > 1f && widgetX <= edgeThreshold -> -1
            else -> 0
        }
        val nextDirY = when {
            maxY > 1f && widgetY >= maxY - edgeThreshold -> 1
            maxY > 1f && widgetY <= edgeThreshold -> -1
            else -> 0
        }

        if (dragHolding && (nextDirX != 0 || nextDirY != 0)) {
            val wasIdle = edgeDirX == 0 && edgeDirY == 0
            edgeDirX = nextDirX
            edgeDirY = nextDirY
            if (!edgeScrollActive && wasIdle) {
                edgeScrollActive = true
                wheelHandler.removeCallbacks(edgePanRunnable)
                wheelHandler.postDelayed(edgePanRunnable, edgeHoldDelayMs)
            }
        } else {
            stopEdgePan()
        }
    }

    private fun stopEdgePan() {
        edgeDirX = 0
        edgeDirY = 0
        edgeScrollActive = false
        wheelHandler.removeCallbacks(edgePanRunnable)
    }

    private fun applyClampedPosition(nx: Float, ny: Float, pw: Int, ph: Int) {
        val viewW = if (width > 0) width else layoutParams.width
        val viewH = if (height > 0) height else layoutParams.height
        val maxX = max(0f, (pw - viewW).toFloat())
        val maxY = max(0f, (ph - viewH).toFloat())
        widgetX = clamp(nx, 0f, maxX)
        widgetY = clamp(ny, 0f, maxY)
        translationX = widgetX
        translationY = widgetY
    }

    private fun clamp(v: Float, low: Float, high: Float): Float = max(low, min(high, v))

    private fun fireButtonClick(right: Boolean) {
        val tipViewX = widgetX + dpf(3f)
        val tipViewY = widgetY + dpf(2f)
        val remote = desktopView.screenToRemote(tipViewX, tipViewY) ?: return
        if (right) {
            desktopView.sendClickAtRemote(remote.first, remote.second, right = true)
            return
        }
        val now = SystemClock.uptimeMillis()
        if (now - lastLeftClickAt <= 320L) {
            lastLeftClickAt = 0L
            desktopView.sendClickAtRemote(lastRemoteTapX, lastRemoteTapY, right = false, snappedDouble = true)
        } else {
            lastLeftClickAt = now
            lastRemoteTapX = remote.first
            lastRemoteTapY = remote.second
            desktopView.sendClickAtRemote(remote.first, remote.second, right = false)
        }
    }

    private fun handleWheelTouch(v: View, event: MotionEvent, delta: Int): Boolean {
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                v.isPressed = true
                syncHoverToRemote()
                wheelDirection = delta
                desktopView.sendWheel(delta)
                wheelHandler.removeCallbacks(wheelRepeatRunnable)
                wheelHandler.postDelayed(wheelRepeatRunnable, 220L)
                return true
            }
            MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                v.isPressed = false
                wheelDirection = 0
                wheelHandler.removeCallbacks(wheelRepeatRunnable)
                return true
            }
        }
        return false
    }

    fun stopScrolling() {
        dragHolding = false
        stopEdgePan()
        wheelDirection = 0
        wheelHandler.removeCallbacks(wheelRepeatRunnable)
        lastHoverRemoteX = -1
        lastHoverRemoteY = -1
    }

    private fun syncHoverToRemote(force: Boolean = false) {
        val tipViewX = widgetX + dpf(3f)
        val tipViewY = widgetY + dpf(2f)
        val remote = desktopView.screenToRemote(tipViewX, tipViewY) ?: return
        if (force || remote.first != lastHoverRemoteX || remote.second != lastHoverRemoteY) {
            lastHoverRemoteX = remote.first
            lastHoverRemoteY = remote.second
            desktopView.sendHoverAtRemote(remote.first, remote.second)
        }
    }
}
