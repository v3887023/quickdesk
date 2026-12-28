package com.quickdesk.androiddev

import android.content.Context
import android.content.SharedPreferences
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import org.json.JSONObject
import java.nio.charset.StandardCharsets
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

internal class TestProfile private constructor(json: String) {
    val username: String
    val password: String
    val fingerprint: String
    val relay: String

    init {
        val value = JSONObject(json)
        username = value.getString("username")
        password = value.getString("password")
        fingerprint = value.getString("fingerprint")
        val tunnel = value.getJSONObject("relay")
        val server = tunnel.getJSONObject("server")
        require(
            username.trim().isNotEmpty() &&
                fingerprint.matches(Regex("[0-9A-Fa-f]{64}")) &&
                server.getString("id_server").trim().isNotEmpty() &&
                server.getString("relay_server").trim().isNotEmpty()
        ) { "无效的测试机配置" }
        for (field in arrayOf("client_key", "peer_key")) {
            require(Base64.decode(tunnel.getString(field), Base64.DEFAULT).size == 32) {
                "无效的设备密钥"
            }
        }
        relay = tunnel.toString()
    }

    companion object {
        private const val ALIAS = "quickdesk-test-profile-v1"
        private const val IV_BYTES = 12

        private fun storage(context: Context): SharedPreferences =
            context.getSharedPreferences("relay-profile", Context.MODE_PRIVATE)

        fun exists(context: Context): Boolean = storage(context).contains("test")

        private fun key(create: Boolean): SecretKey {
            val store = KeyStore.getInstance("AndroidKeyStore")
            store.load(null)
            if (store.containsAlias(ALIAS)) {
                return store.getKey(ALIAS, null) as SecretKey
            }
            check(create) { "测试配置密钥不存在，请重新导入" }
            val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
            generator.init(
                KeyGenParameterSpec.Builder(
                    ALIAS,
                    KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT
                )
                    .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                    .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                    .setKeySize(256)
                    .build()
            )
            return generator.generateKey()
        }

        fun load(context: Context): TestProfile? {
            val value = storage(context).getString("test", null) ?: return null
            val sealed = Base64.decode(value, Base64.NO_WRAP)
            require(sealed.size > IV_BYTES) { "无效的测试机配置" }
            val cipher = Cipher.getInstance("AES/GCM/NoPadding")
            cipher.init(Cipher.DECRYPT_MODE, key(false), GCMParameterSpec(128, sealed, 0, IV_BYTES))
            val decoded = cipher.doFinal(sealed, IV_BYTES, sealed.size - IV_BYTES)
            return try {
                TestProfile(String(decoded, StandardCharsets.UTF_8))
            } finally {
                decoded.fill(0)
            }
        }

        fun save(context: Context, json: String) {
            TestProfile(json)
            val cipher = Cipher.getInstance("AES/GCM/NoPadding")
            cipher.init(Cipher.ENCRYPT_MODE, key(true))
            val iv = cipher.iv
            check(iv.size == IV_BYTES) { "无效的配置加密参数" }
            val plain = json.toByteArray(StandardCharsets.UTF_8)
            val encrypted = try {
                cipher.doFinal(plain)
            } finally {
                plain.fill(0)
            }
            val sealed = ByteArray(iv.size + encrypted.size)
            System.arraycopy(iv, 0, sealed, 0, iv.size)
            System.arraycopy(encrypted, 0, sealed, iv.size, encrypted.size)
            check(storage(context).edit().putString("test", Base64.encodeToString(sealed, Base64.NO_WRAP)).commit()) {
                "保存测试配置失败"
            }
        }
    }
}
