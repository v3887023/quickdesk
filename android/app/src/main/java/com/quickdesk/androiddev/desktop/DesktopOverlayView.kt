package com.quickdesk.androiddev.desktop

import android.content.Context
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Path
import android.graphics.RectF
import android.os.SystemClock
import android.view.View
import java.nio.ByteBuffer

/**
 * Transparent overlay above TextureView drawing click ripples and Pointer-mode remote Windows cursor.
 */
internal class DesktopOverlayView(context: Context) : View(context) {
    private val density = resources.displayMetrics.density
    private val cursorPaint = Paint(Paint.ANTI_ALIAS_FLAG)
    private val pointerBitmapPaint = Paint(Paint.FILTER_BITMAP_FLAG)
    private val ripplePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = 2.5f * density
    }
    private val cursorPath = Path()

    private data class Ripple(
        val remoteX: Float,
        val remoteY: Float,
        val color: Int,
        val createdAt: Long
    )

    private var activeRipple: Ripple? = null
    private var pointerKind = 0 // 0=default, 1=hidden, 2=bitmap
    private var pointerBitmap: Bitmap? = null
    private var pointerHotspotX = 0
    private var pointerHotspotY = 0

    var drawCursor: Boolean = false
    var cursorX: Float = 0f
    var cursorY: Float = 0f
    var desktopWidth: Int = 0
    var desktopHeight: Int = 0
    var imageArea: RectF = RectF()

    fun showRipple(remoteX: Float, remoteY: Float, color: Int) {
        activeRipple = Ripple(remoteX, remoteY, color, SystemClock.uptimeMillis())
        invalidate()
    }

    fun updatePointer(data: ByteArray) {
        when (data[0].toInt() and 0xff) {
            0 -> {
                pointerKind = 0
                pointerBitmap = null
            }
            1 -> {
                pointerKind = 1
                pointerBitmap = null
            }
            2 -> {
                if (data.size < 9) return
                val pw = ((data[1].toInt() and 0xff) shl 8) or (data[2].toInt() and 0xff)
                val ph = ((data[3].toInt() and 0xff) shl 8) or (data[4].toInt() and 0xff)
                val hx = ((data[5].toInt() and 0xff) shl 8) or (data[6].toInt() and 0xff)
                val hy = ((data[7].toInt() and 0xff) shl 8) or (data[8].toInt() and 0xff)
                val expected = 9 + pw * ph * 4
                if (pw <= 0 || ph <= 0 || pw > 256 || ph > 256 || data.size < expected) return
                val bmp = Bitmap.createBitmap(pw, ph, Bitmap.Config.ARGB_8888)
                bmp.copyPixelsFromBuffer(ByteBuffer.wrap(data, 9, pw * ph * 4))
                pointerKind = 2
                pointerBitmap = bmp
                pointerHotspotX = hx
                pointerHotspotY = hy
            }
        }
        invalidate()
    }

    fun reset() {
        activeRipple = null
        pointerKind = 0
        pointerBitmap = null
        invalidate()
    }

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        if (desktopWidth <= 0 || desktopHeight <= 0 || imageArea.isEmpty) return

        activeRipple?.let { ripple ->
            val age = SystemClock.uptimeMillis() - ripple.createdAt
            if (age < 200L) {
                val progress = age / 200f
                val sx = imageArea.left + ripple.remoteX / desktopWidth * imageArea.width()
                val sy = imageArea.top + ripple.remoteY / desktopHeight * imageArea.height()
                ripplePaint.color = ripple.color
                ripplePaint.alpha = ((1f - progress) * 210).toInt().coerceIn(0, 255)
                canvas.drawCircle(sx, sy, (6f + 16f * progress) * density, ripplePaint)
                postInvalidateOnAnimation()
            } else {
                activeRipple = null
            }
        }

        if (drawCursor && pointerKind != 1) {
            val x = imageArea.left + cursorX / desktopWidth * imageArea.width()
            val y = imageArea.top + cursorY / desktopHeight * imageArea.height()
            val bmp = pointerBitmap
            if (pointerKind == 2 && bmp != null) {
                val scale = imageArea.width() / desktopWidth
                val drawLeft = x - pointerHotspotX * scale
                val drawTop = y - pointerHotspotY * scale
                val dst = RectF(
                    drawLeft,
                    drawTop,
                    drawLeft + bmp.width * scale,
                    drawTop + bmp.height * scale
                )
                canvas.drawBitmap(bmp, null, dst, pointerBitmapPaint)
            } else {
                cursorPath.reset()
                cursorPath.moveTo(x, y)
                cursorPath.lineTo(x + 12f * density, y + 22f * density)
                cursorPath.lineTo(x + 14.5f * density, y + 13f * density)
                cursorPath.lineTo(x + 23f * density, y + 13f * density)
                cursorPath.close()

                cursorPaint.color = 0xff0b0d10.toInt()
                cursorPaint.style = Paint.Style.STROKE
                cursorPaint.strokeWidth = 2.5f * density
                canvas.drawPath(cursorPath, cursorPaint)
                cursorPaint.color = 0xffffffff.toInt()
                cursorPaint.style = Paint.Style.FILL
                canvas.drawPath(cursorPath, cursorPaint)
            }
        }
    }
}
