plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

val probeTargetSdk = (project.findProperty("probeTargetSdk") as String?)?.toIntOrNull() ?: 34

android {
    namespace = "digital.ventral.ips.probe"
    compileSdk = 34

    defaultConfig {
        applicationId = "digital.ventral.ips.probe"
        minSdk = 34
        targetSdk = probeTargetSdk
        versionCode = 1
        versionName = "0.1.0-probe"
    }

    buildTypes {
        release {
            isMinifyEnabled = false
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_11
        targetCompatibility = JavaVersion.VERSION_11
    }

    kotlinOptions {
        jvmTarget = "11"
    }
}

dependencies {
    // Intentionally zero third-party or Google Play dependencies.
}
