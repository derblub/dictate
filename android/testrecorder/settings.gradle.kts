// Copyright (C) 2026 Daniel Kurdoghlian
// Pushing Pixels, Vienna <https://pushingpixels.at>
// SPDX-License-Identifier: GPL-3.0-or-later

// Two repositories only: Google's Maven for the Android plugin and AndroidX, Maven Central for Kotlin and the rest.
// Google's repository may serve only Google's groups.
pluginManagement {
    repositories {
        google {
            content {
                includeGroupByRegex("androidx\\..*|com\\.android(\\..*)?|com\\.google\\..*")
            }
        }
        mavenCentral()
    }
}

dependencyResolutionManagement {
    repositoriesMode.set(RepositoriesMode.FAIL_ON_PROJECT_REPOS)
    repositories {
        google {
            content {
                includeGroupByRegex("androidx\\..*|com\\.android(\\..*)?|com\\.google\\..*")
            }
        }
        mavenCentral()
    }
}

rootProject.name = "dictate-testrecorder"
include(":app")
