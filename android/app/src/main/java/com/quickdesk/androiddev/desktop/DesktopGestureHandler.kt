package com.quickdesk.androiddev.desktop

import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.view.HapticFeedbackConstants
import android.view.MotionEvent
import com.quickdesk.androiddev.RdpBridge
import kotlin.math.abs
import kotlin.math.hypot
import kotlin.math.max

/**
 * Touch & Pointer gesture state machine for DesktopView.
 * - Single tap: left click (with 16dp double-click snap)
 * - Long press (350ms): left button hold & drag (works zoomed or unzoomed)
 * - Two-finger tap: right click at the FIRST finger's position
 * - Two-finger pinch vs two-finger parallel move: disambiguated into PINCH_ZOOM or SCROLL_2D (V+H)
 */
internal class DesktopGestureHandler(
    private val host: DesktopView
) {
    private enum class TwoFingerMode {
        UNDECIDED,
        PINCH_ZOOM,
        SCROLL_2D
    }

    private val density = host.resources.displayMetrics.density
    private val slop = 8f * density
    private val decideSlop = 12f * density
    private val edgeGuardPx = 18f * density
    private val wheelUnitsPerPx = 9f / density
    private val doubleTapTolerancePx = 16f * density
    private val handler = Handler(Looper.getMainLooper())

    private var lastX = 0f
    private var lastY = 0f
    private var downX = 0f
    private var downY = 0f
    private var downAt = 0L

    private var firstPointerId = MotionEvent.INVALID_POINTER_ID
    private var firstFingerX = 0f
    private var firstFingerY = 0f

    private var pointerId0 = MotionEvent.INVALID_POINTER_ID
    private var pointerId1 = MotionEvent.INVALID_POINTER_ID
    private var initF0X = 0f
    private var initF0Y = 0f
    private var initF1X = 0f
    private var initF1Y = 0f
    private var prevF0X = 0f
    private var prevF0Y = 0f
    private var prevF1X = 0f
    private var prevF1Y = 0f
    private var initSpan = 0f
    private var initMidX = 0f
    private var initMidY = 0f
    private var prevSpan = 0f
    private var prevMidX = 0f
    private var prevMidY = 0f
    private var multiDownAt = 0L
    private var twoFingerMode = TwoFingerMode.UNDECIDED
    private var pendingTwoFingerTap = false
    private var scrollUnitsX = 0f
    private var scrollUnitsY = 0f

    private var moved = false
    private var drag = false
    private var multi = false
    private var longPressed = false
    private var touchStartedInImage = false
    private var touchStartedInEdgeGuard = false

    private var lastTapAt = 0L
    private var lastTapScreenX = 0f
    private var lastTapScreenY = 0f
    private var lastTapRemoteX = 0f
    private var lastTapRemoteY = 0f

    private val longPressRunnable = Runnable {
        if (!multi && !moved && host.touchMode && !host.readOnly && !host.keyboardOpen && touchStartedInImage) {
            longPressed = true
            drag = true
            host.performHapticFeedback(HapticFeedbackConstants.LONG_PRESS)
            host.showHoldFeedback(host.cursorX(), host.cursorY())
            host.sendPointerAction(1)
        }
    }

    fun onTouchEvent(event: MotionEvent): Boolean {
        val x = event.x
        val y = event.y

        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                handler.removeCallbacks(longPressRunnable)
                downAt = SystemClock.uptimeMillis()
                downX = x
                downY = y
                lastX = x
                lastY = y
                firstPointerId = event.getPointerId(0)
                firstFingerX = x
                firstFingerY = y
                moved = false
                drag = false
                multi = false
                longPressed = false
                twoFingerMode = TwoFingerMode.UNDECIDED
                pendingTwoFingerTap = false
                scrollUnitsX = 0f
                scrollUnitsY = 0f
                touchStartedInImage = host.isInImageArea(x, y)
                touchStartedInEdgeGuard = host.height > 0 && (y < edgeGuardPx || y > host.height - edgeGuardPx)
                if (host.touchMode && touchStartedInImage) {
                    host.placeCursorFromView(x, y)
                    if (!host.readOnly && !host.keyboardOpen && host.currentZoom() <= 1.01f) {
                        host.sendPointerAction(0)
                    }
                }
                if (host.touchMode && !host.readOnly && !host.keyboardOpen && touchStartedInImage && !touchStartedInEdgeGuard) {
                    val delay = if (host.currentZoom() > 1.01f) 250L else 220L
                    handler.postDelayed(longPressRunnable, delay)
                }
                return true
            }

            MotionEvent.ACTION_POINTER_DOWN -> {
                handler.removeCallbacks(longPressRunnable)
                if (drag) {
                    host.sendPointerAction(2)
                    drag = false
                }
                if (!multi && event.pointerCount >= 2) {
                    multi = true
                    multiDownAt = SystemClock.uptimeMillis()
                    twoFingerMode = TwoFingerMode.UNDECIDED
                    pendingTwoFingerTap = false
                    scrollUnitsX = 0f
                    scrollUnitsY = 0f

                    val firstIdx = event.findPointerIndex(firstPointerId)
                    if (firstIdx >= 0) {
                        firstFingerX = event.getX(firstIdx)
                        firstFingerY = event.getY(firstIdx)
                    }

                    pointerId0 = event.getPointerId(0)
                    pointerId1 = event.getPointerId(1)
                    initF0X = event.getX(0)
                    initF0Y = event.getY(0)
                    initF1X = event.getX(1)
                    initF1Y = event.getY(1)
                    prevF0X = initF0X
                    prevF0Y = initF0Y
                    prevF1X = initF1X
                    prevF1Y = initF1Y
                    initSpan = hypot(initF0X - initF1X, initF0Y - initF1Y)
                    initMidX = (initF0X + initF1X) / 2f
                    initMidY = (initF0Y + initF1Y) / 2f
                    prevSpan = initSpan
                    prevMidX = initMidX
                    prevMidY = initMidY
                } else if (multi && event.pointerCount >= 2) {
                    reanchorTwoPointers(event)
                }
                return true
            }

            MotionEvent.ACTION_MOVE -> {
                if (multi) {
                    handleTwoFingerMove(event)
                    return true
                }

                if (!moved && hypot(x - downX, y - downY) < slop) return true
                handler.removeCallbacks(longPressRunnable)
                moved = true

                if (drag) {
                    if (host.touchMode) {
                        host.placeCursorFromView(x, y)
                    } else {
                        host.moveCursorRelative(x - lastX, y - lastY)
                    }
                    lastX = x
                    lastY = y
                    host.sendPointerAction(0)
                    return true
                }

                if (host.keyboardOpen || (host.touchMode && host.currentZoom() > 1.01f) || host.readOnly) {
                    host.panViewport(x - lastX, y - lastY)
                    lastX = x
                    lastY = y
                    return true
                }

                if (host.touchMode && (!touchStartedInImage || touchStartedInEdgeGuard)) return true

                if (host.touchMode && !drag && !host.readOnly) {
                    drag = true
                    host.placeCursorFromView(downX, downY)
                    host.sendPointerAction(1)
                } else if (!host.touchMode && SystemClock.uptimeMillis() - downAt >= 350L) {
                    drag = true
                    host.sendPointerAction(1)
                }

                if (host.touchMode) {
                    host.placeCursorFromView(x, y)
                } else {
                    host.moveCursorRelative(x - lastX, y - lastY)
                }
                lastX = x
                lastY = y
                host.sendPointerAction(0)
                return true
            }

            MotionEvent.ACTION_POINTER_UP -> {
                if (twoFingerMode == TwoFingerMode.PINCH_ZOOM) {
                    host.settleZoomBounce()
                }
                if (multi && event.pointerCount == 2 &&
                    twoFingerMode == TwoFingerMode.UNDECIDED &&
                    !pendingTwoFingerTap &&
                    SystemClock.uptimeMillis() - multiDownAt < 350L
                ) {
                    val i0 = event.findPointerIndex(pointerId0)
                    val i1 = event.findPointerIndex(pointerId1)
                    val d0 = if (i0 >= 0) hypot(event.getX(i0) - initF0X, event.getY(i0) - initF0Y) else 0f
                    val d1 = if (i1 >= 0) hypot(event.getX(i1) - initF1X, event.getY(i1) - initF1Y) else 0f
                    if (d0 < decideSlop && d1 < decideSlop) {
                        pendingTwoFingerTap = true
                    }
                }
                if (multi && event.pointerCount > 2) {
                    reanchorTwoPointers(event, excludeIndex = event.actionIndex)
                } else if (multi && event.pointerCount == 2) {
                    val upId = event.getPointerId(event.actionIndex)
                    if (upId == pointerId0) pointerId0 = MotionEvent.INVALID_POINTER_ID
                    if (upId == pointerId1) pointerId1 = MotionEvent.INVALID_POINTER_ID
                }
                return true
            }

            MotionEvent.ACTION_UP -> {
                handler.removeCallbacks(longPressRunnable)
                if (drag) {
                    host.sendPointerAction(2)
                } else if (pendingTwoFingerTap && !host.readOnly) {
                    if (host.touchMode) {
                        host.placeCursorFromView(firstFingerX, firstFingerY)
                    }
                    host.sendClick(host.cursorX(), host.cursorY(), right = true, snappedDouble = false)
                } else if (!multi && !moved && !longPressed && !host.readOnly &&
                    (!host.touchMode || touchStartedInImage)
                ) {
                    handleTapWithDoubleClickSnap(downX, downY)
                    host.performClick()
                }
                drag = false
                multi = false
                pendingTwoFingerTap = false
                host.settleZoomBounce()
                return true
            }

            MotionEvent.ACTION_CANCEL -> {
                cancel()
                return true
            }
        }
        return true
    }

    private fun handleTwoFingerMove(event: MotionEvent) {
        val i0 = event.findPointerIndex(pointerId0)
        val i1 = event.findPointerIndex(pointerId1)
        if (i0 < 0 || i1 < 0) return

        val x0 = event.getX(i0)
        val y0 = event.getY(i0)
        val x1 = event.getX(i1)
        val y1 = event.getY(i1)
        val curSpan = hypot(x0 - x1, y0 - y1)
        val curMidX = (x0 + x1) / 2f
        val curMidY = (y0 + y1) / 2f

        if (twoFingerMode == TwoFingerMode.UNDECIDED) {
            val d0x = x0 - initF0X
            val d0y = y0 - initF0Y
            val d1x = x1 - initF1X
            val d1y = y1 - initF1Y
            val m0 = hypot(d0x, d0y)
            val m1 = hypot(d1x, d1y)
            val cosAngle = if (m0 > 2f && m1 > 2f) {
                (d0x * d1x + d0y * d1y) / (m0 * m1)
            } else {
                0f
            }
            val spanDelta = abs(curSpan - initSpan)
            val midDelta = hypot(curMidX - initMidX, curMidY - initMidY)

            if (spanDelta >= decideSlop && (cosAngle < 0.35f || spanDelta > midDelta * 0.75f)) {
                twoFingerMode = TwoFingerMode.PINCH_ZOOM
                prevSpan = initSpan
                prevMidX = initMidX
                prevMidY = initMidY
            } else if (midDelta >= decideSlop && cosAngle >= 0.35f && spanDelta < midDelta * 0.65f) {
                enterScrollMode(x0, y0, x1, y1, curMidX, curMidY)
            } else if (max(spanDelta, midDelta) >= decideSlop * 1.5f) {
                if (spanDelta >= midDelta * 0.6f) {
                    twoFingerMode = TwoFingerMode.PINCH_ZOOM
                    prevSpan = initSpan
                    prevMidX = initMidX
                    prevMidY = initMidY
                } else {
                    enterScrollMode(x0, y0, x1, y1, curMidX, curMidY)
                }
            }
        }

        when (twoFingerMode) {
            TwoFingerMode.PINCH_ZOOM -> {
                if (prevSpan > 1f && curSpan > 1f) {
                    host.panAndZoomAround(
                        curMidX - prevMidX,
                        curMidY - prevMidY,
                        curMidX,
                        curMidY,
                        curSpan / prevSpan
                    )
                }
            }
            TwoFingerMode.SCROLL_2D -> {
                if (!host.readOnly) {
                    val dx0 = x0 - prevF0X
                    val dy0 = y0 - prevF0Y
                    val dx1 = x1 - prevF1X
                    val dy1 = y1 - prevF1Y
                    val effDx = if (dx0 * dx1 >= 0f) {
                        if (abs(dx0) >= abs(dx1)) dx0 else dx1
                    } else {
                        (dx0 + dx1) * 0.5f
                    }
                    val effDy = if (dy0 * dy1 >= 0f) {
                        if (abs(dy0) >= abs(dy1)) dy0 else dy1
                    } else {
                        (dy0 + dy1) * 0.5f
                    }

                    scrollUnitsY += effDy * wheelUnitsPerPx
                    scrollUnitsX += -effDx * wheelUnitsPerPx

                    if (abs(scrollUnitsY) >= 10f) {
                        val emitY = scrollUnitsY.toInt().coerceIn(-240, 240)
                        if (emitY != 0) {
                            RdpBridge.wheel(emitY)
                            scrollUnitsY -= emitY
                            if (abs(scrollUnitsX) < 30f) {
                                scrollUnitsX *= 0.6f
                            }
                        }
                    }

                    if (abs(scrollUnitsX) >= 10f) {
                        val emitX = scrollUnitsX.toInt().coerceIn(-240, 240)
                        if (emitX != 0) {
                            RdpBridge.hwheel(emitX)
                            scrollUnitsX -= emitX
                            if (abs(scrollUnitsY) < 30f) {
                                scrollUnitsY *= 0.6f
                            }
                        }
                    }
                }
            }
            TwoFingerMode.UNDECIDED -> Unit
        }

        prevF0X = x0
        prevF0Y = y0
        prevF1X = x1
        prevF1Y = y1
        prevSpan = curSpan
        prevMidX = curMidX
        prevMidY = curMidY
    }

    private fun reanchorTwoPointers(event: MotionEvent, excludeIndex: Int = -1) {
        var idx0 = -1
        var idx1 = -1
        for (i in 0 until event.pointerCount) {
            if (i == excludeIndex) continue
            if (idx0 < 0) idx0 = i else if (idx1 < 0) {
                idx1 = i
                break
            }
        }
        if (idx0 < 0 || idx1 < 0) return

        pointerId0 = event.getPointerId(idx0)
        pointerId1 = event.getPointerId(idx1)
        prevF0X = event.getX(idx0)
        prevF0Y = event.getY(idx0)
        prevF1X = event.getX(idx1)
        prevF1Y = event.getY(idx1)
        prevMidX = (prevF0X + prevF1X) / 2f
        prevMidY = (prevF0Y + prevF1Y) / 2f
        prevSpan = hypot(prevF0X - prevF1X, prevF0Y - prevF1Y)
        scrollUnitsX = 0f
        scrollUnitsY = 0f
    }

    private fun enterScrollMode(
        x0: Float,
        y0: Float,
        x1: Float,
        y1: Float,
        curMidX: Float,
        curMidY: Float
    ) {
        twoFingerMode = TwoFingerMode.SCROLL_2D
        prevF0X = x0
        prevF0Y = y0
        prevF1X = x1
        prevF1Y = y1
        prevMidX = curMidX
        prevMidY = curMidY
        scrollUnitsX = 0f
        scrollUnitsY = 0f
        if (host.touchMode && !host.readOnly && host.isInImageArea(firstFingerX, firstFingerY)) {
            host.placeCursorFromView(firstFingerX, firstFingerY)
            host.sendPointerAction(0)
        }
    }

    fun cancel() {
        handler.removeCallbacks(longPressRunnable)
        drag = false
        multi = false
        longPressed = false
        pendingTwoFingerTap = false
        twoFingerMode = TwoFingerMode.UNDECIDED
        host.settleZoomBounce()
    }

    private fun handleTapWithDoubleClickSnap(screenX: Float, screenY: Float) {
        val now = SystemClock.uptimeMillis()
        val dist = hypot(screenX - lastTapScreenX, screenY - lastTapScreenY)
        if (now - lastTapAt <= 320L && dist <= doubleTapTolerancePx) {
            val rx = lastTapRemoteX
            val ry = lastTapRemoteY
            lastTapAt = 0L
            host.sendClick(rx, ry, right = false, snappedDouble = true)
        } else {
            lastTapAt = now
            lastTapScreenX = screenX
            lastTapScreenY = screenY
            lastTapRemoteX = host.cursorX()
            lastTapRemoteY = host.cursorY()
            host.sendClick(host.cursorX(), host.cursorY(), right = false, snappedDouble = false)
        }
    }
}
