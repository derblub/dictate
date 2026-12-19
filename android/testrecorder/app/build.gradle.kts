// Copyright (C) 2026 Daniel Kurdoghlian
// Pushing Pixels, Vienna <https://pushingpixels.at>
// SPDX-License-Identifier: GPL-3.0-or-later

plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.compose)
}

// The receiver URL the app starts with. It names a machine in a private tailnet, so it is not in the repository:
// pass it at build time (`-Ptestrecorder.receiverUrl=https://<host>.<tailnet>.ts.net:8447`, or the same key in
// ~/.gradle/gradle.properties). Without it the app opens its settings on the first start. Only https is accepted.
val receiverUrl: String = providers.gradleProperty("testrecorder.receiverUrl").getOrElse("").trim().trimEnd('/')
if (receiverUrl.isNotEmpty() && !receiverUrl.startsWith("https://")) {
    throw GradleException("testrecorder.receiverUrl must start with https://")
}
if (receiverUrl.any { it == '"' || it == '\\' || it.isWhitespace() }) {
    throw GradleException("testrecorder.receiverUrl must not contain quotes, backslashes or spaces")
}

android {
    namespace = "at.pushingpixels.dictate.testrecorder"
    // Pinned to what the development machine has installed: platform API 37.2 (plain `compileSdk = 37` asks for
    // 37.0) and build tools 37.0.0. An SDK from a system package is read-only, so AGP cannot fetch others; another
    // machine needs these two packages (`sdkmanager "platforms;android-37.2" "build-tools;37.0.0"`).
    compileSdk {
        version = release(37) { minorApiLevel = 2 }
    }
    buildToolsVersion = "37.0.0"

    defaultConfig {
        applicationId = "at.pushingpixels.dictate.testrecorder"
        minSdk = 29
        targetSdk = 37
        versionCode = 1
        versionName = "0.1.0"
        buildConfigField("String", "DEFAULT_RECEIVER_URL", "\"$receiverUrl\"")
    }

    buildTypes {
        release {
            isMinifyEnabled = false
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    buildFeatures {
        compose = true
        buildConfig = true
    }

    lint {
        // A development tool that is never published: lint findings are listed, the build goes on.
        abortOnError = false
        checkDependencies = false
    }
}

dependencies {
    implementation(platform(libs.compose.bom))
    implementation(libs.compose.ui)
    implementation(libs.compose.foundation)
    implementation(libs.compose.material3)
    implementation(libs.activity.compose)
    implementation(libs.lifecycle.viewmodel)
    implementation(libs.core.ktx)
    testImplementation(libs.junit)
    testImplementation(libs.json)
}
