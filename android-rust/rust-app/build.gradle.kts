plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

android {
    namespace = "digital.ventral.ips.rust"
    compileSdk = 34

    defaultConfig {
        applicationId = "digital.ventral.ips.rust"
        minSdk = 34
        targetSdk = 34
        versionCode = 1
        versionName = "1.0.0-grapheneos"

        ndk {
            abiFilters += listOf("arm64-v8a")
        }
    }

    val releaseKeystorePath = System.getenv("IPS_KEYSTORE_PATH")
    val hasReleaseSigning = !releaseKeystorePath.isNullOrBlank() && file(releaseKeystorePath).exists()

    if (hasReleaseSigning) {
        signingConfigs {
            create("release") {
                storeFile = file(releaseKeystorePath!!)
                storePassword = System.getenv("IPS_KEYSTORE_PASSWORD") ?: ""
                keyAlias = System.getenv("IPS_KEY_ALIAS") ?: ""
                keyPassword = System.getenv("IPS_KEY_PASSWORD") ?: ""
                enableV1Signing = false
                enableV2Signing = true
                enableV3Signing = true
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            vcsInfo.include = false
            if (hasReleaseSigning) {
                signingConfig = signingConfigs.getByName("release")
            }
        }
    }

    // Omit Google Play encrypted dependency metadata block for F-Droid / GrapheneOS reproducibility.
    dependenciesInfo {
        includeInApk = false
        includeInBundle = false
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_11
        targetCompatibility = JavaVersion.VERSION_11
    }

    kotlinOptions {
        jvmTarget = "11"
    }

    packaging {
        jniLibs {
            useLegacyPackaging = false
        }
    }
}

dependencies {
    // Zero Google Play or third-party dependencies.
    // All UI, protocol, crypto, and transport logic lives in libips_slint_ui.so (Rust + Slint).
}
