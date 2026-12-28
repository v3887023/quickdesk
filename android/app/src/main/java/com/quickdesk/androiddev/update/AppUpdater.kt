package com.quickdesk.androiddev.update

import android.app.Activity
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.provider.Settings
import androidx.core.content.FileProvider
import com.quickdesk.androiddev.BuildConfig
import org.json.JSONObject
import java.io.File
import java.io.FileOutputStream
import java.net.HttpURLConnection
import java.net.URL
import java.security.MessageDigest

internal data class UpdateInfo(
    val currentVersion: String,
    val latestVersion: String,
    val hasUpdate: Boolean,
    val releaseName: String,
    val releaseNotes: String,
    val htmlUrl: String,
    val downloadUrl: String,
    val assetName: String,
    val assetSize: Long,
    val assetSha256: String
)

internal object AppUpdater {
    private const val RELEASES_API_URL =
        "https://api.github.com/repos/v3887023/quickdesk/releases/latest"
    private const val RELEASES_LATEST_URL =
        "https://github.com/v3887023/quickdesk/releases/latest"
    private const val RELEASES_PAGE_URL =
        "https://github.com/v3887023/quickdesk/releases"

    private val mirrors = listOf(
        "hk.gh-proxy.org" to "https://hk.gh-proxy.org/",
        "gh-proxy.org" to "https://gh-proxy.org/",
        "cdn.gh-proxy.org" to "https://cdn.gh-proxy.org/",
        "hk.gh-proxy.com" to "https://hk.gh-proxy.com/",
        "edgeone.gh-proxy.com" to "https://edgeone.gh-proxy.com/",
        "ghproxy.net" to "https://ghproxy.net/",
        "gh-proxy.com" to "https://gh-proxy.com/"
    )

    private val checkLatestMirrors = listOf(
        "ghproxy.net" to "https://ghproxy.net/",
        "gh-proxy.com" to "https://gh-proxy.com/"
    )

    fun currentVersion(): String = BuildConfig.VERSION_NAME.substringBefore('-')

    fun isNewerVersion(latest: String, current: String): Boolean {
        val a = parseVersion(latest)
        val b = parseVersion(current)
        for (i in 0 until 3) {
            if (a[i] != b[i]) return a[i] > b[i]
        }
        return false
    }

    private fun parseVersion(raw: String): IntArray {
        val clean = raw.trim().trimStart('v', 'V').substringBefore('-')
        val parts = clean.split('.')
        return IntArray(3) { idx -> parts.getOrNull(idx)?.toIntOrNull() ?: 0 }
    }

    fun checkLatestRelease(): UpdateInfo {
        val candidates = mutableListOf<Triple<String, String, Boolean>>()
        for ((name, prefix) in checkLatestMirrors) {
            candidates.add(Triple("镜像 $name", applyMirrorPrefix(prefix, RELEASES_LATEST_URL), false))
        }
        candidates.add(Triple("GitHub API", RELEASES_API_URL, true))
        candidates.add(Triple("GitHub Releases", RELEASES_LATEST_URL, false))

        var lastError: Throwable? = null
        for ((label, url, isRestApi) in candidates) {
            try {
                val body = httpGetText(url, acceptJson = true)
                return if (isRestApi) parseGitHubRestApi(body) else parseGitHubWebLatest(body)
            } catch (t: Throwable) {
                lastError = RuntimeException("$label: ${t.message}", t)
            }
        }
        throw lastError ?: IllegalStateException("检查更新失败")
    }

    fun downloadApk(
        context: Context,
        info: UpdateInfo,
        onProgress: (downloadedBytes: Long, totalBytes: Long) -> Unit
    ): File {
        require(info.downloadUrl.isNotBlank()) { "当前版本暂未附带 Android APK 安装包" }
        val updatesDir = File(context.cacheDir, "updates").apply { mkdirs() }
        updatesDir.listFiles()?.forEach { old ->
            if (old.isFile && old.name.endsWith(".apk")) old.delete()
        }
        val targetName = info.assetName.ifBlank { "quickdesk-android-arm64.apk" }
        val partFile = File(updatesDir, "$targetName.part")
        val finalFile = File(updatesDir, targetName)
        partFile.delete()
        finalFile.delete()

        val candidates = buildDownloadCandidates(info.downloadUrl)
        var lastError: Throwable? = null
        for ((label, url) in candidates) {
            try {
                downloadSingle(url, partFile, info.assetSize, info.assetSha256, onProgress)
                if (finalFile.exists()) finalFile.delete()
                if (!partFile.renameTo(finalFile)) {
                    partFile.copyTo(finalFile, overwrite = true)
                    partFile.delete()
                }
                return finalFile
            } catch (t: Throwable) {
                partFile.delete()
                lastError = RuntimeException("$label: ${t.message}", t)
            }
        }
        throw lastError ?: IllegalStateException("下载安装包失败")
    }

    fun installApk(activity: Activity, apkFile: File): Boolean {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O &&
            !activity.packageManager.canRequestPackageInstalls()
        ) {
            val permIntent = Intent(
                Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                Uri.parse("package:${activity.packageName}")
            )
            activity.startActivity(permIntent)
            return false
        }
        val uri = FileProvider.getUriForFile(
            activity,
            "${BuildConfig.APPLICATION_ID}.fileprovider",
            apkFile
        )
        val intent = Intent(Intent.ACTION_VIEW).apply {
            setDataAndType(uri, "application/vnd.android.package-archive")
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_GRANT_READ_URI_PERMISSION)
        }
        activity.startActivity(intent)
        return true
    }

    private fun buildDownloadCandidates(downloadUrl: String): List<Pair<String, String>> {
        val list = mutableListOf<Pair<String, String>>()
        for ((name, prefix) in mirrors.take(2)) {
            list.add("镜像 $name" to applyMirrorPrefix(prefix, downloadUrl))
        }
        list.add("GitHub 直连" to downloadUrl)
        for ((name, prefix) in mirrors.drop(2)) {
            list.add("镜像 $name" to applyMirrorPrefix(prefix, downloadUrl))
        }
        return list
    }

    private fun applyMirrorPrefix(prefix: String, targetUrl: String): String {
        val base = if (prefix.endsWith("/")) prefix else "$prefix/"
        return base + targetUrl
    }

    private fun httpGetText(urlStr: String, acceptJson: Boolean): String {
        val conn = (URL(urlStr).openConnection() as HttpURLConnection).apply {
            connectTimeout = 8000
            readTimeout = 10000
            instanceFollowRedirects = true
            setRequestProperty("User-Agent", "QuickDesk-Android/${BuildConfig.VERSION_NAME}")
            if (acceptJson) setRequestProperty("Accept", "application/json")
        }
        try {
            val code = conn.responseCode
            if (code !in 200..299) {
                throw IllegalStateException("HTTP $code")
            }
            return conn.inputStream.bufferedReader(Charsets.UTF_8).use { it.readText() }
        } finally {
            conn.disconnect()
        }
    }

    private fun downloadSingle(
        urlStr: String,
        dest: File,
        expectedSize: Long,
        expectedSha256: String,
        onProgress: (Long, Long) -> Unit
    ) {
        val conn = (URL(urlStr).openConnection() as HttpURLConnection).apply {
            connectTimeout = 10000
            readTimeout = 20000
            instanceFollowRedirects = true
            setRequestProperty("User-Agent", "QuickDesk-Android/${BuildConfig.VERSION_NAME}")
        }
        try {
            val code = conn.responseCode
            if (code !in 200..299) {
                throw IllegalStateException("HTTP $code")
            }
            val total = if (conn.contentLengthLong > 0) conn.contentLengthLong else expectedSize
            val digest = MessageDigest.getInstance("SHA-256")
            var downloaded = 0L
            var checkedHeader = false
            val buf = ByteArray(16384)
            conn.inputStream.use { input ->
                FileOutputStream(dest).use { output ->
                    while (true) {
                        val read = input.read(buf)
                        if (read <= 0) break
                        if (!checkedHeader) {
                            if (downloaded == 0L && read >= 4) {
                                val isZip = buf[0] == 0x50.toByte() && buf[1] == 0x4B.toByte() &&
                                    buf[2] == 0x03.toByte() && buf[3] == 0x04.toByte()
                                if (!isZip) throw IllegalStateException("返回内容不是有效的 APK 安装包")
                                checkedHeader = true
                            }
                        }
                        output.write(buf, 0, read)
                        digest.update(buf, 0, read)
                        downloaded += read
                        onProgress(downloaded, total)
                    }
                }
            }
            if (downloaded < 1024 * 100) {
                throw IllegalStateException("安装包体积异常（${downloaded} 字节）")
            }
            if (expectedSha256.isNotBlank()) {
                val actual = digest.digest().joinToString("") { "%02x".format(it) }
                if (!actual.equals(expectedSha256, ignoreCase = true)) {
                    throw IllegalStateException("SHA-256 校验失败")
                }
            }
        } finally {
            conn.disconnect()
        }
    }

    private fun parseGitHubRestApi(body: String): UpdateInfo {
        val json = JSONObject(body)
        val tagName = json.optString("tag_name", "").trim()
        if (tagName.isEmpty()) throw IllegalStateException("未找到有效 Release 版本号")
        val latestVersion = tagName.trimStart('v', 'V')
        val cur = currentVersion()
        val releaseName = json.optString("name", "").trim().ifEmpty { tagName }
        val releaseNotes = json.optString("body", "").trim()
        val htmlUrl = json.optString("html_url", RELEASES_PAGE_URL)

        var downloadUrl = ""
        var assetName = ""
        var assetSize = 0L
        var assetSha256 = ""

        val assets = json.optJSONArray("assets")
        if (assets != null) {
            var bestIdx = -1
            var bestScore = -1
            for (i in 0 until assets.length()) {
                val item = assets.optJSONObject(i) ?: continue
                val name = item.optString("name", "")
                val lower = name.lowercase()
                val score = when {
                    lower == "quickdesk-android-arm64.apk" -> 3
                    lower.contains("android") && lower.endsWith(".apk") -> 2
                    lower.endsWith(".apk") -> 1
                    else -> -1
                }
                if (score > bestScore) {
                    bestScore = score
                    bestIdx = i
                }
            }
            if (bestIdx >= 0) {
                val picked = assets.getJSONObject(bestIdx)
                downloadUrl = picked.optString("browser_download_url", "")
                assetName = picked.optString("name", "")
                assetSize = picked.optLong("size", 0L)
                val rawDigest = picked.optString("digest", "").trim()
                assetSha256 = rawDigest.removePrefix("sha256:").lowercase()
            }
        }

        return UpdateInfo(
            currentVersion = cur,
            latestVersion = latestVersion,
            hasUpdate = isNewerVersion(latestVersion, cur),
            releaseName = releaseName,
            releaseNotes = releaseNotes,
            htmlUrl = htmlUrl,
            downloadUrl = downloadUrl,
            assetName = assetName,
            assetSize = assetSize,
            assetSha256 = assetSha256
        )
    }

    private fun parseGitHubWebLatest(body: String): UpdateInfo {
        val json = JSONObject(body)
        val tagName = json.optString("tag_name", "").trim()
        if (tagName.isEmpty()) throw IllegalStateException("镜像响应中未找到 tag_name")
        val latestVersion = tagName.trimStart('v', 'V')
        val cur = currentVersion()
        return UpdateInfo(
            currentVersion = cur,
            latestVersion = latestVersion,
            hasUpdate = isNewerVersion(latestVersion, cur),
            releaseName = "QuickDesk $tagName",
            releaseNotes = "",
            htmlUrl = "$RELEASES_PAGE_URL/tag/$tagName",
            downloadUrl = "https://github.com/v3887023/quickdesk/releases/download/$tagName/quickdesk-android-arm64.apk",
            assetName = "quickdesk-android-arm64.apk",
            assetSize = 0L,
            assetSha256 = ""
        )
    }
}
