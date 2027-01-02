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

val defaultVersionName = "0.24.0"

fun computeAndroidVersionCode(versionName: String): Int {
    val match = Regex("""^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:\.([1-9]\d*))?(?:-[0-9A-Za-z.]+)?$""")
        .matchEntire(versionName)
        ?: error("Invalid Android versionName '$versionName'; expected canonical X.Y.Z or X.Y.Z.P")
    val major = match.groupValues[1].toInt()
    val minor = match.groupValues[2].toInt()
    val patch = match.groupValues[3].toInt()
    val androidPatch = match.groupValues[4].takeIf { it.isNotEmpty() }?.toInt() ?: 0
    require(major in 0..209) { "Android major version out of range: $major" }
    require(minor in 0..99) { "Android minor version out of range: $minor" }
    require(patch in 0..99) { "Android patch version out of range: $patch" }
    require(androidPatch in 0..999) { "Android hotfix patch out of range: $androidPatch" }
    return major * 10_000_000 + minor * 100_000 + patch * 1_000 + androidPatch
}

fun buildParam(name: String): String? =
    (findProperty(name) as? String)?.takeIf { it.isNotBlank() }
        ?: System.getenv(name)?.takeIf { it.isNotBlank() }

val resolvedVersionName = buildParam("ASKHUMAN_ANDROID_VERSION_NAME") ?: defaultVersionName
val resolvedVersionCode = buildParam("ASKHUMAN_ANDROID_VERSION_CODE")?.toInt()
    ?: computeAndroidVersionCode(resolvedVersionName)
val requireReleaseSigning = buildParam("ASKHUMAN_REQUIRE_RELEASE_SIGNING") == "1"

android {
    namespace = "com.naituw.humaninloop.android"
    compileSdk = 36

    defaultConfig {
        applicationId = "com.naituw.humaninloop.android"
        minSdk = 29
        targetSdk = 36
        versionCode = resolvedVersionCode
        versionName = resolvedVersionName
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
        val storePath = buildParam("ASKHUMAN_RELEASE_STORE_FILE")
        if (!storePath.isNullOrBlank()) {
            val keystoreFile = file(storePath)
            require(keystoreFile.isFile) { "Android release keystore not found: ${keystoreFile.absolutePath}" }
            create("release") {
                storeFile = keystoreFile
                storePassword = requireNotNull(buildParam("ASKHUMAN_RELEASE_STORE_PASSWORD")) {
                    "Missing ASKHUMAN_RELEASE_STORE_PASSWORD"
                }
                keyAlias = requireNotNull(buildParam("ASKHUMAN_RELEASE_KEY_ALIAS")) {
                    "Missing ASKHUMAN_RELEASE_KEY_ALIAS"
                }
                keyPassword = requireNotNull(buildParam("ASKHUMAN_RELEASE_KEY_PASSWORD")) {
                    "Missing ASKHUMAN_RELEASE_KEY_PASSWORD"
                }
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
            val releaseSigning = signingConfigs.findByName("release")
            if (requireReleaseSigning) {
                requireNotNull(releaseSigning) {
                    "ASKHUMAN_REQUIRE_RELEASE_SIGNING=1 requires ASKHUMAN_RELEASE_STORE_FILE/PASSWORD/KEY_ALIAS/KEY_PASSWORD"
                }
            }
            // Fall back to the local debug keystore when no release keystore is configured so local
            // non-debuggable R8 builds upgrade in-place over dev installs without wiping paired data.
            signingConfig = releaseSigning ?: signingConfigs.getByName("debug")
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
