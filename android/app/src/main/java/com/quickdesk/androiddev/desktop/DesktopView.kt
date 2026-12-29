package com.quickdesk.androiddev.desktop

import android.animation.ValueAnimator
import android.content.Context
import android.graphics.Bitmap
import android.graphics.Matrix
import android.graphics.RectF
import android.graphics.SurfaceTexture
import android.os.Build
import android.util.DisplayMetrics
import android.view.Gravity
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.PointerIcon
import android.view.Surface
import android.view.TextureView
import android.view.View
import android.view.WindowManager
import android.view.animation.DecelerateInterpolator
import android.widget.FrameLayout
import android.widget.TextView
import com.quickdesk.androiddev.RdpBridge
import com.quickdesk.androiddev.session.DisplayPreferences
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt

/**
 * Remote desktop surface container: owns TextureView + ANativeWindow binding,
 * GPU zoom/pan matrix, DisplayControl target sizing, and delegates gestures/overlay.
 */
internal class DesktopView(context: Context) : FrameLayout(context) {
    private val density = resources.displayMetrics.density
    private val textureView: TextureView
    private val overlayView: DesktopOverlayView
    private val connectingView: TextView
    private val gestureHandler = DesktopGestureHandler(this)
    private val hardwareInput = HardwareInputHandler()

    private var activeSurface: Surface? = null
    private val imageArea = RectF()
    private val transformMatrix = Matrix()

    private var desktopWidth = 0
    private var desktopHeight = 0
    private var displayPrefs: DisplayPreferences = DisplayPreferences.load(context)
    private var lastRequestedSpec: Triple<Int, Int, Int>? = null
    private var pendingScheduledSpec: Triple<Int, Int, Int>? = null
    private var pointerGenSynced = -1
    private var firstFrameVisible = false
    private var quickViewMode = false
    var onDesktopSizeChanged: ((Int, Int) -> Unit)? = null

    private var cursorX = 0f
    private var cursorY = 0f
    private var zoom = 1f
    private var zoomBounceAnimator: ValueAnimator? = null
    private var panX = 0f
    private var panY = 0f
    private var extraPanX = 0f
    private var extraPanY = 0f
    private var vmTipMaxX = 0f
    private var vmTipMaxY = 0f
    var keyboardOpen: Boolean = false
        private set
    private var imeBottomInsetPx = 0
    private var panSettleAnimator: ValueAnimator? = null

    var sessionActive: Boolean = false
        set(value) {
            field = value
            if (!value) {
                pendingScheduledSpec = null
                removeCallbacks(resizeRunnable)
            }
        }

    var touchMode: Boolean = true
        set(value) {
            if (field != value) {
                cancelInput()
                field = value
                overlayView.drawCursor = !value
                overlayView.invalidate()
            }
        }

    var readOnly: Boolean = false
        set(value) {
            if (field != value) {
                cancelInput()
                field = value
            }
        }

    private val resizeRunnable = Runnable {
        pendingScheduledSpec = null
        if (!sessionActive) return@Runnable
        val spec = computeTargetDisplaySpec()
        if (spec == lastRequestedSpec) return@Runnable
        if (spec.first == desktopWidth && spec.second == desktopHeight &&
            lastRequestedSpec?.third == spec.third
        ) {
            lastRequestedSpec = spec
            return@Runnable
        }
        lastRequestedSpec = spec
        RdpBridge.resize(spec.first, spec.second, spec.third)
    }

    private fun scheduleResizeIfNeeded(delayMs: Long) {
        if (!sessionActive || width <= 0 || height <= 0) return
        val spec = computeTargetDisplaySpec()
        if (spec == lastRequestedSpec) {
            pendingScheduledSpec = null
            return
        }
        if (spec == pendingScheduledSpec) {
            return
        }
        pendingScheduledSpec = spec
        removeCallbacks(resizeRunnable)
        postDelayed(resizeRunnable, delayMs)
    }

    init {
        contentDescription = "Windows 远程桌面"
        setBackgroundColor(0xff0b0d10.toInt())

        textureView = TextureView(context).apply {
            isOpaque = true
            alpha = 0f
            surfaceTextureListener = object : TextureView.SurfaceTextureListener {
                override fun onSurfaceTextureAvailable(st: SurfaceTexture, width: Int, height: Int) {
                    activeSurface?.release()
                    val surface = Surface(st)
                    activeSurface = surface
                    RdpBridge.setSurface(surface)
                    applyTextureTransform()
                }

                override fun onSurfaceTextureSizeChanged(st: SurfaceTexture, width: Int, height: Int) {
                    applyTextureTransform()
                }

                override fun onSurfaceTextureDestroyed(st: SurfaceTexture): Boolean {
                    RdpBridge.setSurface(null)
                    activeSurface?.release()
                    activeSurface = null
                    return true
                }

                override fun onSurfaceTextureUpdated(st: SurfaceTexture) {}
            }
        }
        addView(textureView, LayoutParams(-1, -1))

        overlayView = DesktopOverlayView(context)
        addView(overlayView, LayoutParams(-1, -1))

        connectingView = TextView(context).apply {
            text = "正在连接…"
            textSize = 14f
            setTextColor(0xff94a3b8.toInt())
            gravity = Gravity.CENTER
            setBackgroundColor(0xff0b0d10.toInt())
        }
        addView(connectingView, LayoutParams(-1, -1))
    }

    fun updateConnectingText(text: String?) {
        if (!firstFrameVisible) {
            connectingView.text = text ?: "正在连接…"
        }
    }

    fun beginSessionSpec(isQuickView: Boolean = false): Triple<Int, Int, Int> {
        quickViewMode = isQuickView
        firstFrameVisible = false
        pendingScheduledSpec = null
        removeCallbacks(resizeRunnable)
        textureView.alpha = 0f
        connectingView.visibility = View.VISIBLE
        connectingView.text = "正在连接…"
        recreateSurface()
        val spec = computeTargetDisplaySpec()
        lastRequestedSpec = spec
        return spec
    }

    private fun recreateSurface() {
        val st = textureView.surfaceTexture ?: return
        if (!textureView.isAvailable) return
        RdpBridge.setSurface(null)
        activeSurface?.release()
        val fresh = Surface(st)
        activeSurface = fresh
        RdpBridge.setSurface(fresh)
    }

    fun applyDisplayPreferences(prefs: DisplayPreferences) {
        displayPrefs = prefs
        scheduleResizeIfNeeded(50L)
    }

    private fun physicalScreenBounds(): Pair<Int, Int> {
        val wm = context.getSystemService(WindowManager::class.java)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R && wm != null) {
            val b = wm.maximumWindowMetrics.bounds
            if (b.width() > 0 && b.height() > 0) {
                return b.width() to b.height()
            }
        }
        val dm = DisplayMetrics()
        @Suppress("DEPRECATION")
        wm?.defaultDisplay?.getRealMetrics(dm)
        if (dm.widthPixels > 0 && dm.heightPixels > 0) {
            return dm.widthPixels to dm.heightPixels
        }
        val resDm = resources.displayMetrics
        return resDm.widthPixels to resDm.heightPixels
    }

    fun computeTargetDisplaySpec(): Triple<Int, Int, Int> {
        val (physW, physH) = physicalScreenBounds()
        val isPortrait = if (width > 0 && height > 0) height > width else physH > physW
        val isTablet = resources.configuration.smallestScreenWidthDp >= 600
        if (quickViewMode && displayPrefs.resolutionPreset == DisplayPreferences.RES_AUTO) {
            val (w, h) = if (isTablet) {
                if (isPortrait) 1200 to 1920 else 1920 to 1200
            } else {
                if (isPortrait) 900 to 1600 else 1600 to 900
            }
            val scale = if (displayPrefs.dpiScale in 100..500) displayPrefs.dpiScale else 100
            return Triple(w, h, scale)
        }
        val (targetW, targetH) = parsePresetDimensions(
            displayPrefs.resolutionPreset,
            physW,
            physH,
            isPortrait,
            isTablet
        )
        val w = (targetW.coerceIn(400, 3840)) and 3.inv()
        val h = (targetH.coerceIn(400, 3840)) and 3.inv()
        val longEdge = max(w, h)
        val scale = if (displayPrefs.dpiScale in 100..500) {
            displayPrefs.dpiScale
        } else if (quickViewMode) {
            100
        } else if (isTablet) {
            if (longEdge >= 2800) 175 else 150
        } else {
            if (longEdge >= 2200) 175 else 150
        }
        return Triple(w, h, scale)
    }

    private fun parsePresetDimensions(
        preset: String,
        physW: Int,
        physH: Int,
        isPortrait: Boolean,
        isTablet: Boolean
    ): Pair<Int, Int> {
        val maxAdaptiveLongEdge = if (isTablet) 3000f else 2560f
        if (preset == DisplayPreferences.RES_FOLLOW_ORIENT) {
            val longEdge = max(physW, physH).coerceAtLeast(400)
            val shortEdge = min(physW, physH).coerceAtLeast(400)
            val factor = if (longEdge > maxAdaptiveLongEdge) maxAdaptiveLongEdge / longEdge else 1f
            val lw = (longEdge * factor).roundToInt()
            val sh = (shortEdge * factor).roundToInt()
            return if (isPortrait) sh to lw else lw to sh
        }
        val parts = preset.split('x')
        if (parts.size == 2) {
            val pw = parts[0].toIntOrNull()
            val ph = parts[1].toIntOrNull()
            if (pw != null && ph != null) {
                return pw to ph
            }
        }
        val landW = max(physW, physH).coerceAtLeast(400)
        val landH = min(physW, physH).coerceAtLeast(400)
        val factor = if (landW > maxAdaptiveLongEdge) maxAdaptiveLongEdge / landW else 1f
        return (landW * factor).roundToInt() to (landH * factor).roundToInt()
    }

    fun syncState() {
        val packed = RdpBridge.desktopSize()
        if (packed != 0) {
            val w = packed ushr 16
            val h = packed and 0xffff
            if (w > 0 && h > 0 && (w != desktopWidth || h != desktopHeight)) {
                desktopWidth = w
                desktopHeight = h
                cursorX = w / 2f
                cursorY = h / 2f
                cancelZoomBounce()
                zoom = 1f
                panX = 0f
                panY = 0f
                extraPanX = 0f
                extraPanY = 0f
                overlayView.desktopWidth = w
                overlayView.desktopHeight = h
                overlayView.cursorX = cursorX
                overlayView.cursorY = cursorY
                applyTextureTransform()
                onDesktopSizeChanged?.invoke(w, h)
            }
        }
        if (!firstFrameVisible && desktopWidth > 0 && desktopHeight > 0 && RdpBridge.hasFirstFrame()) {
            firstFrameVisible = true
            textureView.alpha = 1f
            connectingView.visibility = View.GONE
        }
        val gen = RdpBridge.pointerGen()
        if (gen != pointerGenSynced) {
            pointerGenSynced = gen
            val data = RdpBridge.pointerData()
            if (data != null && data.isNotEmpty()) {
                overlayView.updatePointer(data)
            }
        }
        if (sessionActive && firstFrameVisible && width > 0 && height > 0) {
            checkDisplaySpec()
        }
    }

    fun checkDisplaySpec() {
        scheduleResizeIfNeeded(150L)
    }

    fun clear() {
        cancelInput()
        sessionActive = false
        firstFrameVisible = false
        desktopWidth = 0
        desktopHeight = 0
        lastRequestedSpec = null
        pendingScheduledSpec = null
        pointerGenSynced = -1
        cancelZoomBounce()
        panSettleAnimator?.cancel()
        panSettleAnimator = null
        keyboardOpen = false
        imeBottomInsetPx = 0
        zoom = 1f
        panX = 0f
        panY = 0f
        extraPanX = 0f
        extraPanY = 0f
        vmTipMaxX = 0f
        vmTipMaxY = 0f
        textureView.alpha = 0f
        connectingView.visibility = View.VISIBLE
        connectingView.text = "正在连接…"
        overlayView.desktopWidth = 0
        overlayView.desktopHeight = 0
        overlayView.reset()
        textureView.setTransform(Matrix())
        pointerIcon = null
        onDesktopSizeChanged?.invoke(0, 0)
    }

    fun captureThumbnail(): Bitmap? {
        if (!firstFrameVisible || !textureView.isAvailable || width <= 0 || height <= 0) return null
        return runCatching { textureView.getBitmap(320, 200) }.getOrNull()
    }

    fun captureAnalysisFrame(): Bitmap? {
        if (!firstFrameVisible || !textureView.isAvailable || width <= 0 || height <= 0) return null
        return runCatching { textureView.getBitmap(240, 150) }.getOrNull()
    }

    fun releaseSurface() {
        RdpBridge.setSurface(null)
        activeSurface?.release()
        activeSurface = null
    }

    fun currentZoom(): Float = zoom
    fun cursorX(): Float = cursorX
    fun cursorY(): Float = cursorY
    fun isInImageArea(x: Float, y: Float): Boolean = imageArea.contains(x, y)

    fun resetZoom() {
        cancelZoomBounce()
        panSettleAnimator?.cancel()
        panSettleAnimator = null
        keyboardOpen = false
        imeBottomInsetPx = 0
        zoom = 1f
        panX = 0f
        panY = 0f
        extraPanX = 0f
        extraPanY = 0f
        applyTextureTransform()
    }

    private fun cancelZoomBounce() {
        zoomBounceAnimator?.cancel()
        zoomBounceAnimator = null
    }

    fun settleZoomBounce() {
        if (zoom >= 0.999f) return
        cancelZoomBounce()
        zoomBounceAnimator = ValueAnimator.ofFloat(zoom, 1f).apply {
            duration = 200L
            interpolator = DecelerateInterpolator(2f)
            addUpdateListener { anim ->
                zoom = anim.animatedValue as Float
                panX = 0f
                panY = 0f
                applyTextureTransform()
            }
            start()
        }
    }

    fun clearVirtualMouseOffset() {
        if (extraPanX == 0f && extraPanY == 0f && vmTipMaxX == 0f && vmTipMaxY == 0f) return
        extraPanX = 0f
        extraPanY = 0f
        vmTipMaxX = 0f
        vmTipMaxY = 0f
        applyTextureTransform()
    }

    fun setKeyboardOverlay(open: Boolean, bottomPx: Int) {
        val clamped = if (open) bottomPx.coerceAtLeast(0) else 0
        val wasOpen = keyboardOpen
        keyboardOpen = open
        imeBottomInsetPx = clamped
        if (open) {
            panSettleAnimator?.cancel()
            panSettleAnimator = null
            return
        }
        if (!wasOpen) return
        if (desktopWidth <= 0 || desktopHeight <= 0 || width <= 0 || height <= 0) {
            panX = 0f
            panY = 0f
            return
        }
        val fit = min(width.toFloat() / desktopWidth, height.toFloat() / desktopHeight)
        val w = desktopWidth * fit * zoom
        val h = desktopHeight * fit * zoom
        val maxX = max(0f, (w - width) / 2f)
        val maxY = max(0f, (h - height) / 2f)
        val overscrollX = if (zoom > 1.01f) min(width * 0.16f, 96f * density) else 0f
        val overscrollY = if (zoom > 1.01f) min(height * 0.22f, 110f * density) else 0f
        val startX = panX
        val startY = panY
        val targetX = clamp(startX, -(maxX + overscrollX), maxX + overscrollX)
        val targetY = clamp(startY, -(maxY + overscrollY), maxY + overscrollY)
        if (kotlin.math.abs(targetX - startX) < 0.5f && kotlin.math.abs(targetY - startY) < 0.5f) {
            panX = targetX
            panY = targetY
            applyTextureTransform()
            return
        }
        panSettleAnimator?.cancel()
        panSettleAnimator = ValueAnimator.ofFloat(0f, 1f).apply {
            duration = 180L
            interpolator = DecelerateInterpolator(2f)
            addUpdateListener { anim ->
                val t = anim.animatedValue as Float
                panX = startX + (targetX - startX) * t
                panY = startY + (targetY - startY) * t
                applyTextureTransform()
            }
            start()
        }
    }

    fun stepVirtualMousePan(
        deltaScreenX: Float,
        deltaScreenY: Float,
        tipMaxX: Float,
        tipMaxY: Float
    ): Boolean {
        if (desktopWidth <= 0 || desktopHeight <= 0 || width <= 0 || height <= 0) return false
        vmTipMaxX = tipMaxX
        vmTipMaxY = tipMaxY

        val fit = min(width.toFloat() / desktopWidth, height.toFloat() / desktopHeight)
        val w = desktopWidth * fit * zoom
        val h = desktopHeight * fit * zoom
        val maxX = max(0f, (w - width) / 2f)
        val maxY = max(0f, (h - height) / 2f)
        val rightLimit = min(width.toFloat(), (width + w) / 2f)
        val bottomLimit = min(height.toFloat(), (height + h) / 2f)
        val maxExtraX = if (vmTipMaxX > 0f) max(0f, rightLimit - vmTipMaxX) else 0f
        val maxExtraY = if (vmTipMaxY > 0f) max(0f, bottomLimit - vmTipMaxY) else 0f

        val oldPanX = panX
        val oldPanY = panY
        val oldExtraX = extraPanX
        val oldExtraY = extraPanY

        if (deltaScreenX < 0f) {
            var rem = deltaScreenX
            val panStep = max(rem, -maxX - panX)
            panX += panStep
            rem -= panStep
            val extraStep = max(rem, -maxExtraX - extraPanX)
            extraPanX += extraStep
        } else if (deltaScreenX > 0f) {
            var rem = deltaScreenX
            val extraStep = min(rem, -extraPanX)
            extraPanX += extraStep
            rem -= extraStep
            val panStep = min(rem, maxX - panX)
            panX += panStep
        }

        if (deltaScreenY < 0f) {
            var rem = deltaScreenY
            val panStep = max(rem, -maxY - panY)
            panY += panStep
            rem -= panStep
            val extraStep = max(rem, -maxExtraY - extraPanY)
            extraPanY += extraStep
        } else if (deltaScreenY > 0f) {
            var rem = deltaScreenY
            val extraStep = min(rem, -extraPanY)
            extraPanY += extraStep
            rem -= extraStep
            val panStep = min(rem, maxY - panY)
            panY += panStep
        }

        val changed = panX != oldPanX || panY != oldPanY || extraPanX != oldExtraX || extraPanY != oldExtraY
        if (changed) {
            applyTextureTransform()
        }
        return changed
    }

    fun panViewport(dx: Float, dy: Float) {
        if (desktopWidth <= 0 || desktopHeight <= 0 || (zoom <= 1.01f && !keyboardOpen)) return
        panSettleAnimator?.cancel()
        panSettleAnimator = null
        panX += dx
        panY += dy
        applyTextureTransform()
    }

    fun panAndZoomAround(panDx: Float, panDy: Float, pivotX: Float, pivotY: Float, factor: Float) {
        cancelZoomBounce()
        panSettleAnimator?.cancel()
        panSettleAnimator = null
        val oldZoom = zoom
        val target = oldZoom * factor
        val dampedFactor = if (target < 1f && factor < 1f) {
            1f - (1f - factor) * 0.45f
        } else {
            factor
        }
        zoom = clamp(oldZoom * dampedFactor, 0.80f, 4f)
        if (zoom > 1f || keyboardOpen) {
            panX += panDx
            panY += panDy
            val ratio = zoom / oldZoom
            panX = pivotX - width / 2f - (pivotX - width / 2f - panX) * ratio
            panY = pivotY - height / 2f - (pivotY - height / 2f - panY) * ratio
        } else {
            panX = 0f
            panY = 0f
        }
        applyTextureTransform()
    }

    fun placeCursorFromView(x: Float, y: Float) {
        if (desktopWidth <= 0 || desktopHeight <= 0) return
        cursorX = clamp((x - imageArea.left) * desktopWidth / imageArea.width(), 0f, (desktopWidth - 1).toFloat())
        cursorY = clamp((y - imageArea.top) * desktopHeight / imageArea.height(), 0f, (desktopHeight - 1).toFloat())
        overlayView.cursorX = cursorX
        overlayView.cursorY = cursorY
    }

    fun moveCursorRelative(viewDx: Float, viewDy: Float) {
        if (desktopWidth <= 0 || desktopHeight <= 0 || imageArea.isEmpty) return
        val dx = viewDx * desktopWidth / imageArea.width()
        val dy = viewDy * desktopHeight / imageArea.height()
        cursorX = clamp(cursorX + dx, 0f, (desktopWidth - 1).toFloat())
        cursorY = clamp(cursorY + dy, 0f, (desktopHeight - 1).toFloat())
        overlayView.cursorX = cursorX
        overlayView.cursorY = cursorY
        if (zoom > 1.01f) {
            val sx = imageArea.left + cursorX / desktopWidth * imageArea.width()
            val sy = imageArea.top + cursorY / desktopHeight * imageArea.height()
            val edge = 28f * density
            var autoDx = 0f
            var autoDy = 0f
            if (sx < edge) autoDx = edge - sx
            if (sx > width - edge) autoDx = (width - edge) - sx
            if (sy < edge) autoDy = edge - sy
            if (sy > height - edge) autoDy = (height - edge) - sy
            if (autoDx != 0f || autoDy != 0f) panViewport(autoDx, autoDy)
        }
    }

    fun sendPointerAction(action: Int) {
        RdpBridge.pointer(cursorX.roundToInt(), cursorY.roundToInt(), action)
        overlayView.invalidate()
    }

    fun showHoldFeedback(rx: Float, ry: Float) {
        overlayView.showRipple(rx, ry, 0xff60a5fa.toInt())
    }

    fun sendClick(rx: Float, ry: Float, right: Boolean, snappedDouble: Boolean) {
        cursorX = rx
        cursorY = ry
        overlayView.cursorX = rx
        overlayView.cursorY = ry
        val xi = rx.roundToInt()
        val yi = ry.roundToInt()
        if (right) {
            RdpBridge.pointer(xi, yi, 12)
            overlayView.showRipple(rx, ry, 0xfffbbf24.toInt())
        } else {
            RdpBridge.pointer(xi, yi, 11)
            overlayView.showRipple(rx, ry, if (snappedDouble) 0xff34d399.toInt() else 0xff60a5fa.toInt())
        }
    }

    fun screenToRemote(viewX: Float, viewY: Float): Pair<Int, Int>? {
        if (desktopWidth <= 0 || desktopHeight <= 0) return null
        placeImage()
        if (imageArea.isEmpty) return null
        val rx = clamp((viewX - imageArea.left) * desktopWidth / imageArea.width(), 0f, (desktopWidth - 1).toFloat())
        val ry = clamp((viewY - imageArea.top) * desktopHeight / imageArea.height(), 0f, (desktopHeight - 1).toFloat())
        return rx.roundToInt() to ry.roundToInt()
    }

    fun sendClickAtRemote(rx: Int, ry: Int, right: Boolean, snappedDouble: Boolean = false) {
        if (readOnly) return
        sendClick(rx.toFloat(), ry.toFloat(), right = right, snappedDouble = snappedDouble)
    }

    fun sendHoverAtRemote(rx: Int, ry: Int) {
        if (readOnly) return
        cursorX = rx.toFloat()
        cursorY = ry.toFloat()
        overlayView.cursorX = cursorX
        overlayView.cursorY = cursorY
        RdpBridge.pointer(rx, ry, 0)
    }

    fun sendWheel(delta: Int) {
        if (readOnly) return
        RdpBridge.wheel(delta)
    }

    fun handleHardwareKeyEvent(event: KeyEvent, imeHasFocus: Boolean): Boolean {
        return hardwareInput.handleKeyEvent(event, readOnly, imeHasFocus)
    }

    fun onExternalMouseMove(rx: Int, ry: Int) {
        cursorX = rx.toFloat()
        cursorY = ry.toFloat()
        overlayView.cursorX = cursorX
        overlayView.cursorY = cursorY
        if (pointerIcon == null) {
            pointerIcon = PointerIcon.getSystemIcon(context, PointerIcon.TYPE_NULL)
        }
        if (!overlayView.drawCursor) {
            overlayView.drawCursor = true
        }
        overlayView.invalidate()
    }

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
        super.onSizeChanged(w, h, oldw, oldh)
        cancelZoomBounce()
        panSettleAnimator?.cancel()
        panSettleAnimator = null
        extraPanX = 0f
        extraPanY = 0f
        applyTextureTransform()
        if (sessionActive && w > 0 && h > 0 && (w != oldw || h != oldh)) {
            scheduleResizeIfNeeded(200L)
        }
    }

    private fun placeImage() {
        if (desktopWidth <= 0 || desktopHeight <= 0 || width <= 0 || height <= 0) return
        val fit = min(width.toFloat() / desktopWidth, height.toFloat() / desktopHeight)
        val w = desktopWidth * fit * zoom
        val h = desktopHeight * fit * zoom
        val maxX = max(0f, (w - width) / 2f)
        val maxY = max(0f, (h - height) / 2f)
        val overscrollX = if (zoom > 1.01f) min(width * 0.16f, 96f * density) else 0f
        val overscrollY = if (zoom > 1.01f) min(height * 0.22f, 110f * density) else 0f
        val kbdPanX = if (keyboardOpen) width * 0.35f else 0f
        val kbdPanUp = if (keyboardOpen) max(imeBottomInsetPx.toFloat(), height * 0.55f) else 0f
        val kbdPanDown = if (keyboardOpen) height * 0.15f else 0f
        val limitX = maxX + max(overscrollX, kbdPanX)
        val limitUp = maxY + max(overscrollY, kbdPanUp)
        val limitDown = maxY + max(overscrollY, kbdPanDown)
        panX = clamp(panX, -limitX, limitX)
        panY = clamp(panY, -limitUp, limitDown)
        val rightLimit = min(width.toFloat(), (width + w) / 2f)
        val bottomLimit = min(height.toFloat(), (height + h) / 2f)
        val maxExtraX = if (vmTipMaxX > 0f) max(0f, rightLimit - vmTipMaxX) else 0f
        val maxExtraY = if (vmTipMaxY > 0f) max(0f, bottomLimit - vmTipMaxY) else 0f
        extraPanX = clamp(extraPanX, -maxExtraX, 0f)
        extraPanY = clamp(extraPanY, -maxExtraY, 0f)
        val left = (width - w) / 2f + panX + extraPanX
        val top = (height - h) / 2f + panY + extraPanY
        imageArea.set(left, top, left + w, top + h)
    }

    private fun applyTextureTransform() {
        placeImage()
        if (desktopWidth <= 0 || desktopHeight <= 0 || width <= 0 || height <= 0 || imageArea.isEmpty) return
        transformMatrix.reset()
        transformMatrix.setScale(imageArea.width() / width, imageArea.height() / height)
        transformMatrix.postTranslate(imageArea.left, imageArea.top)
        textureView.setTransform(transformMatrix)
        textureView.invalidate()
        overlayView.imageArea = RectF(imageArea)
        overlayView.invalidate()
    }

    override fun onTouchEvent(event: MotionEvent): Boolean {
        if (desktopWidth <= 0 || desktopHeight <= 0) return true
        placeImage()
        if (imageArea.isEmpty) return true
        if (hardwareInput.isMouseEvent(event)) {
            return hardwareInput.onMouseTouchEvent(this, event)
        }
        if (pointerIcon != null) {
            pointerIcon = null
            if (touchMode && overlayView.drawCursor) {
                overlayView.drawCursor = false
                overlayView.invalidate()
            }
        }
        return gestureHandler.onTouchEvent(event)
    }

    override fun onGenericMotionEvent(event: MotionEvent): Boolean {
        if (hardwareInput.onGenericMotionEvent(this, event)) {
            return true
        }
        return super.onGenericMotionEvent(event)
    }

    fun cancelInput() {
        gestureHandler.cancel()
        hardwareInput.reset()
        RdpBridge.release()
    }

    override fun performClick(): Boolean = super.performClick()

    private fun clamp(n: Float, low: Float, high: Float): Float = max(low, min(high, n))
}
