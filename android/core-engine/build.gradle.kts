plugins {
    alias(libs.plugins.kotlin.jvm)
    alias(libs.plugins.kotlin.serialization)
}

kotlin {
    jvmToolchain(17)
}

dependencies {
    api(project(":core-protocol"))
    api(project(":core-store-api"))
    api(project(":core-transport"))
    api(project(":core-markdown"))
    api(libs.kotlinx.coroutines.core)
    api(libs.kotlinx.serialization.json)
    api(libs.okhttp)

    testImplementation(libs.junit.jupiter)
    testImplementation(libs.kotlinx.coroutines.test)
    testRuntimeOnly(libs.junit.platform.launcher)
}

tasks.test {
    useJUnitPlatform()
    systemProperty("askhuman.fixtures.dir", rootProject.file("../ios/Fixtures").absolutePath)
    systemProperty("askhuman.repo.root", rootProject.file("..").absolutePath)
    systemProperty("askhuman.e2e.binary", System.getProperty("askhuman.e2e.binary", ""))
    // The Rust executable can be rebuilt in place between live runs.
    outputs.upToDateWhen { System.getProperty("askhuman.e2e.binary", "").isBlank() }
}
