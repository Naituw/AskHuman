// Multi-module Gradle project mirroring ios/Packages/AskHumanKit boundaries.
pluginManagement {
    repositories {
        google {
            content {
                includeGroupByRegex("com\\.android.*")
                includeGroupByRegex("com\\.google.*")
                includeGroupByRegex("androidx.*")
            }
        }
        mavenCentral()
        gradlePluginPortal()
    }
}

dependencyResolutionManagement {
    repositoriesMode.set(RepositoriesMode.FAIL_ON_PROJECT_REPOS)
    repositories {
        google()
        mavenCentral()
    }
}

rootProject.name = "AskHumanAndroid"

include(
    ":core-protocol",
    ":core-markdown",
    ":core-store-api",
    ":core-transport",
    ":core-engine",
    ":core-mock",
    ":android-store",
    ":app",
)
