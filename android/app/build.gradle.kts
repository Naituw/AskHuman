import org.w3c.dom.Element
import javax.xml.parsers.DocumentBuilderFactory

plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.android)
    alias(libs.plugins.kotlin.compose)
    alias(libs.plugins.kotlin.serialization)
}

// Apply Google Services only when google-services.json is present so source/CI builds work without Firebase secrets.
val hasGoogleServicesJson = listOf(
    file("google-services.json"),
    file("src/direct/google-services.json"),
    file("src/play/google-services.json"),
).any { it.exists() }
if (hasGoogleServicesJson) {
    apply(plugin = "com.google.gms.google-services")
}

android {
    namespace = "com.naituw.humaninloop.android"
    compileSdk = 36

    defaultConfig {
        applicationId = "com.naituw.humaninloop.android"
        minSdk = 29
        targetSdk = 36
        versionCode = 1
        versionName = "0.1.0"
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
    }

    flavorDimensions += "distribution"
    productFlavors {
        create("direct") {
            dimension = "distribution"
            applicationId = "com.naituw.humaninloop.android"
            buildConfigField("boolean", "SUPPORTS_PERSISTENT_MQTT", "true")
            buildConfigField("boolean", "SUPPORTS_DIRECT_UPDATER", "true")
            buildConfigField("String", "DISTRIBUTION_FLAVOR", "\"direct\"")
        }
        create("play") {
            dimension = "distribution"
            applicationId = "com.naituw.humaninloop.android.play"
            buildConfigField("boolean", "SUPPORTS_PERSISTENT_MQTT", "false")
            buildConfigField("boolean", "SUPPORTS_DIRECT_UPDATER", "false")
            buildConfigField("String", "DISTRIBUTION_FLAVOR", "\"play\"")
        }
    }

    signingConfigs {
        val storePath = (findProperty("ASKHUMAN_RELEASE_STORE_FILE") as? String)
            ?: System.getenv("ASKHUMAN_RELEASE_STORE_FILE")
        if (!storePath.isNullOrBlank()) {
            create("release") {
                storeFile = file(storePath)
                storePassword = (findProperty("ASKHUMAN_RELEASE_STORE_PASSWORD") as? String)
                    ?: System.getenv("ASKHUMAN_RELEASE_STORE_PASSWORD")
                keyAlias = (findProperty("ASKHUMAN_RELEASE_KEY_ALIAS") as? String)
                    ?: System.getenv("ASKHUMAN_RELEASE_KEY_ALIAS")
                keyPassword = (findProperty("ASKHUMAN_RELEASE_KEY_PASSWORD") as? String)
                    ?: System.getenv("ASKHUMAN_RELEASE_KEY_PASSWORD")
            }
        }
    }

    buildTypes {
        debug {
            buildConfigField("String", "PUSH_ENV", "\"dev\"")
        }
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            // Fall back to the local debug keystore when no release keystore is configured so local
            // non-debuggable R8 builds upgrade in-place over dev installs without wiping paired data.
            signingConfig = signingConfigs.findByName("release") ?: signingConfigs.getByName("debug")
            buildConfigField("String", "PUSH_ENV", "\"prod\"")
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro",
            )
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    kotlinOptions {
        jvmTarget = "17"
    }
    buildFeatures {
        compose = true
        buildConfig = true
    }
    packaging {
        resources {
            excludes += "/META-INF/{AL2.0,LGPL2.1}"
            excludes += "/META-INF/versions/9/OSGI-INF/MANIFEST.MF"
        }
    }
}

composeCompiler {
    stabilityConfigurationFiles.add(layout.projectDirectory.file("compose_compiler_config.conf"))
}

dependencies {
    implementation(project(":core-protocol"))
    implementation(project(":core-markdown"))
    implementation(project(":core-store-api"))
    implementation(project(":core-transport"))
    implementation(project(":core-engine"))
    implementation(project(":core-mock"))
    implementation(project(":android-store"))

    implementation(libs.androidx.core.ktx)
    implementation(libs.androidx.activity.compose)
    implementation(libs.androidx.lifecycle.runtime.ktx)
    implementation(libs.androidx.lifecycle.runtime.compose)
    implementation(libs.androidx.lifecycle.viewmodel.compose)
    implementation(libs.androidx.navigation.compose)
    implementation(libs.androidx.webkit)
    implementation(libs.androidx.biometric)

    implementation(platform(libs.androidx.compose.bom))
    implementation(libs.androidx.compose.ui)
    implementation(libs.androidx.compose.ui.graphics)
    implementation(libs.androidx.compose.ui.tooling.preview)
    implementation(libs.androidx.compose.material3)
    implementation(libs.androidx.compose.material3.window.size)
    implementation(libs.androidx.compose.material.icons)
    debugImplementation(libs.androidx.compose.ui.tooling)
    debugImplementation(libs.androidx.compose.ui.test.manifest)

    implementation(libs.androidx.camera.camera2)
    implementation(libs.androidx.camera.lifecycle)
    implementation(libs.androidx.camera.view)
    implementation(libs.zxing.core)
    implementation(libs.coil.compose)
    implementation(libs.okhttp)
    implementation(libs.kotlinx.coroutines.android)
    implementation(libs.kotlinx.serialization.json)

    implementation(platform(libs.firebase.bom))
    implementation(libs.firebase.messaging)

    testImplementation(libs.junit4)
    testImplementation(libs.kotlinx.coroutines.test)

    androidTestImplementation(platform(libs.androidx.compose.bom))
    androidTestImplementation(libs.androidx.compose.ui.test.junit4)
    androidTestImplementation(libs.androidx.test.ext.junit)
    androidTestImplementation(libs.androidx.test.runner)
    androidTestImplementation(libs.androidx.test.rules)
    androidTestImplementation(libs.androidx.test.uiautomator)
    androidTestImplementation(libs.kotlinx.coroutines.test)
}

// CI compliance gate: the Play flavor merged manifest must never request restricted background permissions.
val verifyPlayManifest by tasks.registering {
    group = "verification"
    description = "Verify play flavor merged manifest excludes restricted direct-only permissions and services."
    dependsOn("processPlayDebugMainManifest")
    doLast {
        val manifestFile = layout.buildDirectory
            .file("intermediates/merged_manifest/playDebug/processPlayDebugMainManifest/AndroidManifest.xml")
            .get()
            .asFile
        require(manifestFile.exists()) { "Merged Play manifest not found at ${manifestFile.absolutePath}" }
        val forbiddenPermissions = setOf(
            "android.permission.FOREGROUND_SERVICE",
            "android.permission.FOREGROUND_SERVICE_SPECIAL_USE",
            "android.permission.REQUEST_IGNORE_BATTERY_OPTIMIZATIONS",
            "android.permission.REQUEST_INSTALL_PACKAGES",
            "android.permission.RECEIVE_BOOT_COMPLETED",
        )
        val doc = DocumentBuilderFactory.newInstance().newDocumentBuilder().parse(manifestFile)
        val perms = doc.getElementsByTagName("uses-permission")
        val found = mutableListOf<String>()
        for (i in 0 until perms.length) {
            val el = perms.item(i) as? Element ?: continue
            val name = el.getAttribute("android:name")
            if (name in forbiddenPermissions) {
                found += name
            }
        }
        val services = doc.getElementsByTagName("service")
        for (i in 0 until services.length) {
            val el = services.item(i) as? Element ?: continue
            val fgsType = el.getAttribute("android:foregroundServiceType")
            if (fgsType.isNotBlank()) {
                found += "service:${el.getAttribute("android:name")}[foregroundServiceType=$fgsType]"
            }
        }
        if (found.isNotEmpty()) {
            throw GradleException("Play flavor merged manifest contains forbidden declarations: ${found.joinToString(", ")}")
        }
        logger.lifecycle("Play flavor merged manifest verified clean (0 restricted background declarations).")
    }
}
