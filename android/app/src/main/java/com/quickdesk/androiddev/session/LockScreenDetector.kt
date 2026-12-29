package com.quickdesk.androiddev.session

import android.graphics.Bitmap
import kotlin.math.abs
import kotlin.math.max
import kotlin.math.min

internal data class LockScreenState(
    val blurredFlanks: Boolean,
    val hasPasswordBox: Boolean
)

/**
 * Lightweight pixel-based detector for the Windows lock-screen blurred LogonUI state
 * and centered password input box inside the raw desktop buffer (`TextureView.getBitmap`).
 */
internal object LockScreenDetector {

    fun analyzeWindowsLockScreen(bitmap: Bitmap): LockScreenState {
        val bw = bitmap.width
        val bh = bitmap.height
        if (bw < 80 || bh < 50) return LockScreenState(blurredFlanks = false, hasPasswordBox = false)

        val pixels = IntArray(bw * bh)
        bitmap.getPixels(pixels, 0, bw, 0, 0, bw, bh)

        fun luma(px: Int): Int {
            val r = (px ushr 16) and 0xFF
            val g = (px ushr 8) and 0xFF
            val b = px and 0xFF
            return (77 * r + 150 * g + 29 * b) shr 8
        }

        fun sat(px: Int): Int {
            val r = (px ushr 16) and 0xFF
            val g = (px ushr 8) and 0xFF
            val b = px and 0xFF
            return max(r, max(g, b)) - min(r, min(g, b))
        }

        fun isBrightNeutral(px: Int): Boolean = luma(px) >= 195 && sat(px) <= 45

        // 1. Flank blur check: Windows logon screen blurs the background on both flanks.
        val fy0 = (bh * 0.22f).toInt().coerceIn(0, bh - 2)
        val fy1 = (bh * 0.78f).toInt().coerceIn(fy0 + 1, bh - 1)
        val lx0 = (bw * 0.06f).toInt().coerceIn(0, bw - 2)
        val lx1 = (bw * 0.28f).toInt().coerceIn(lx0 + 1, bw - 1)
        val rx0 = (bw * 0.72f).toInt().coerceIn(0, bw - 2)
        val rx1 = (bw * 0.94f).toInt().coerceIn(rx0 + 1, bw - 1)

        var flankGradSum = 0L
        var flankSharp = 0
        var flankCount = 0

        fun sampleFlank(fx0: Int, fx1: Int) {
            for (y in fy0 until fy1) {
                val rowOff = y * bw
                val nextRowOff = (y + 1) * bw
                for (x in fx0 until fx1) {
                    val c = luma(pixels[rowOff + x])
                    val gx = abs(luma(pixels[rowOff + x + 1]) - c)
                    val gy = abs(luma(pixels[nextRowOff + x]) - c)
                    val g = gx + gy
                    flankGradSum += g
                    if (g >= 18) flankSharp++
                    flankCount++
                }
            }
        }
        sampleFlank(lx0, lx1)
        sampleFlank(rx0, rx1)

        if (flankCount <= 0) return LockScreenState(blurredFlanks = false, hasPasswordBox = false)
        val meanFlankGrad = flankGradSum.toFloat() / flankCount
        val sharpFlankRatio = flankSharp.toFloat() / flankCount
        val blurredFlanks = meanFlankGrad <= 10.0f && sharpFlankRatio <= 0.06f
        if (!blurredFlanks) {
            return LockScreenState(blurredFlanks = false, hasPasswordBox = false)
        }

        // 2. Dot-tolerant centered horizontal white password box search.
        val sy0 = (bh * 0.44f).toInt().coerceIn(0, bh - 1)
        val sy1 = (bh * 0.76f).toInt().coerceIn(sy0 + 1, bh)
        val sx0 = (bw * 0.22f).toInt().coerceIn(0, bw - 1)
        val sx1 = (bw * 0.78f).toInt().coerceIn(sx0 + 1, bw)

        val maxGap = max(6, (bw * 0.06f).toInt())
        val minSpanW = max(14, (bw * 0.09f).toInt())
        val maxSpanW = (bw * 0.38f).toInt()
        val minBandH = 2
        val maxBandH = max(14, (bh * 0.10f).toInt())

        val rowHasMatch = BooleanArray(sy1 - sy0)
        val rowLeft = IntArray(sy1 - sy0)
        val rowRight = IntArray(sy1 - sy0)

        for (y in sy0 until sy1) {
            val rowOff = y * bw
            var bestL = 0
            var bestR = -1
            var bestW = 0

            var x = sx0
            while (x < sx1) {
                if (!isBrightNeutral(pixels[rowOff + x])) {
                    x++
                    continue
                }
                val start = x
                var lastBright = x
                var gap = 0
                var probe = x + 1
                while (probe < sx1) {
                    if (isBrightNeutral(pixels[rowOff + probe])) {
                        lastBright = probe
                        gap = 0
                    } else {
                        gap++
                        if (gap > maxGap) break
                    }
                    probe++
                }
                val spanW = lastBright - start + 1
                if (spanW in minSpanW..maxSpanW) {
                    var brightCount = 0
                    for (px in start..lastBright) {
                        if (isBrightNeutral(pixels[rowOff + px])) brightCount++
                    }
                    val ratio = brightCount.toFloat() / spanW
                    val centerNorm = ((start + lastBright) * 0.5f) / bw
                    if (ratio >= 0.42f && abs(centerNorm - 0.5f) <= 0.08f) {
                        if (spanW > bestW) {
                            bestW = spanW
                            bestL = start
                            bestR = lastBright
                        }
                    }
                }
                x = max(probe, lastBright + 1)
            }

            if (bestW > 0) {
                val idx = y - sy0
                rowHasMatch[idx] = true
                rowLeft[idx] = bestL
                rowRight[idx] = bestR
            }
        }

        // Group matching rows into vertical bands, allowing up to 1 non-matching middle row (dots).
        var i = 0
        while (i < rowHasMatch.size) {
            if (!rowHasMatch[i]) {
                i++
                continue
            }
            var j = i
            var sumL = 0
            var sumR = 0
            var matchedRows = 0
            while (j < rowHasMatch.size) {
                if (rowHasMatch[j]) {
                    sumL += rowLeft[j]
                    sumR += rowRight[j]
                    matchedRows++
                    j++
                } else if (j + 1 < rowHasMatch.size && rowHasMatch[j + 1]) {
                    // Bridge a single middle row broken by password dots / cursor.
                    j++
                } else {
                    break
                }
            }
            val bandH = j - i
            if (bandH in minBandH..maxBandH && matchedRows >= 2) {
                val barTop = sy0 + i
                val barBottom = sy0 + j - 1
                val barLeft = (sumL / matchedRows).coerceIn(0, bw - 1)
                val barRight = (sumR / matchedRows).coerceIn(barLeft, bw - 1)

                var barLumaSum = 0L
                var barLumaCnt = 0
                for (y in barTop..barBottom) {
                    val rowOff = y * bw
                    for (x in barLeft..barRight) {
                        val px = pixels[rowOff + x]
                        if (isBrightNeutral(px)) {
                            barLumaSum += luma(px)
                            barLumaCnt++
                        }
                    }
                }
                if (barLumaCnt > 0) {
                    val barLuma = barLumaSum.toFloat() / barLumaCnt

                    fun regionMeanLuma(rxA: Int, rxB: Int, ryA: Int, ryB: Int): Float? {
                        val clA = rxA.coerceIn(0, bw - 1)
                        val clB = rxB.coerceIn(0, bw - 1)
                        val ctA = ryA.coerceIn(0, bh - 1)
                        val ctB = ryB.coerceIn(0, bh - 1)
                        if (clB < clA || ctB < ctA) return null
                        var sum = 0L
                        var cnt = 0
                        for (y in ctA..ctB) {
                            val rowOff = y * bw
                            for (x in clA..clB) {
                                sum += luma(pixels[rowOff + x])
                                cnt++
                            }
                        }
                        return if (cnt > 0) sum.toFloat() / cnt else null
                    }

                    val above = regionMeanLuma(barLeft, barRight, barTop - 7, barTop - 3)
                    val below = regionMeanLuma(barLeft, barRight, barBottom + 3, barBottom + 8)
                    val left = regionMeanLuma(barLeft - 18, barLeft - 6, barTop, barBottom)
                    val right = regionMeanLuma(
                        barRight + max(6, (bw * 0.04f).toInt()),
                        barRight + max(16, (bw * 0.12f).toInt()),
                        barTop,
                        barBottom
                    )

                    if (above != null && below != null && left != null && right != null &&
                        barLuma - above >= 25f &&
                        barLuma - below >= 25f &&
                        barLuma - left >= 25f &&
                        barLuma - right >= 25f
                    ) {
                        return LockScreenState(blurredFlanks = true, hasPasswordBox = true)
                    }
                }
            }
            i = j
        }

        return LockScreenState(blurredFlanks = true, hasPasswordBox = false)
    }
}
