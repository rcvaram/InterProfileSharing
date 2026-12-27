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

    buildTypes {
        release {
            isMinifyEnabled = false
            vcsInfo.include = false
        }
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
