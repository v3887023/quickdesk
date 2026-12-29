plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

fun resolveQuickDeskVersion(): String {
    val override = providers.gradleProperty("quickdeskVersionName").orNull?.trim()
    if (!override.isNullOrEmpty()) return override
    val cargoFile = rootProject.file("../Cargo.toml")
    if (cargoFile.exists()) {
        val match = Regex("""(?m)^version\s*=\s*"([^"]+)"""").find(cargoFile.readText())
        if (match != null) return match.groupValues[1]
    }
    return "0.3.1"
}

fun computeVersionCode(versionName: String): Int {
    val parts = versionName.substringBefore('-').split('.')
    val major = parts.getOrNull(0)?.toIntOrNull() ?: 0
    val minor = parts.getOrNull(1)?.toIntOrNull() ?: 3
    val patch = parts.getOrNull(2)?.toIntOrNull() ?: 0
    return major * 10000 + minor * 100 + patch
}

val resolvedVersionName = resolveQuickDeskVersion()
val resolvedVersionCode = computeVersionCode(resolvedVersionName)
val releaseKeystorePath = System.getenv("ANDROID_KEYSTORE_PATH")?.takeIf { it.isNotBlank() && file(it).exists() }

android {
    namespace = "com.quickdesk.androiddev"
    compileSdk = 35

    buildFeatures {
        buildConfig = true
    }

    defaultConfig {
        applicationId = "com.quickdesk.android"
        minSdk = 29
        targetSdk = 34
        versionCode = resolvedVersionCode
        versionName = resolvedVersionName
        manifestPlaceholders["appLabel"] = "QuickDesk"
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    kotlinOptions {
        jvmTarget = "17"
    }

    signingConfigs {
        create("dev") {
            storeFile = file("../../target/android-dev/local-signing.jks")
            storePassword = "android"
            keyAlias = "androiddebugkey"
            keyPassword = "android"
        }
        if (releaseKeystorePath != null) {
            create("release") {
                storeFile = file(releaseKeystorePath)
                storePassword = System.getenv("ANDROID_KEYSTORE_PASSWORD") ?: ""
                keyAlias = System.getenv("ANDROID_KEY_ALIAS") ?: "quickdesk-release"
                keyPassword = System.getenv("ANDROID_KEY_PASSWORD") ?: ""
            }
        }
    }

    buildTypes {
        getByName("debug") {
            applicationIdSuffix = ".dev"
            versionNameSuffix = "-dev"
            manifestPlaceholders["appLabel"] = "QuickDesk Dev"
            signingConfig = signingConfigs.getByName("dev")
        }
        getByName("release") {
            signingConfig = if (releaseKeystorePath != null) {
                signingConfigs.getByName("release")
            } else {
                signingConfigs.getByName("dev")
            }
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro"
            )
        }
    }

    packaging {
        jniLibs {
            useLegacyPackaging = true
        }
    }

    sourceSets {
        getByName("main") {
            jniLibs.srcDirs("../../target/android-dev/jniLibs")
            val inviteAssets = providers.gradleProperty("quickdeskInviteAssets").orNull
            if (!inviteAssets.isNullOrBlank()) {
                assets.srcDirs(inviteAssets)
            }
        }
    }
}

dependencies {
    implementation("androidx.core:core-ktx:1.15.0")
    implementation("androidx.appcompat:appcompat:1.7.0")
}
