plugins {
  alias(libs.plugins.android.application)
  alias(libs.plugins.compose.compiler)
}

val clientVersionCode = rootProject.extra["doriyaClientVersionCode"] as Int
val clientVersionName = rootProject.extra["doriyaClientVersionName"] as String

fun releaseProperty(gradleName: String, envName: String): String? =
  providers.gradleProperty(gradleName).orNull?.takeIf { it.isNotBlank() }
    ?: System.getenv(envName)?.takeIf { it.isNotBlank() }

val releaseStoreFile = releaseProperty("doriyaReleaseStoreFile", "DORIYA_RELEASE_STORE_FILE")
val releaseStorePassword =
  releaseProperty("doriyaReleaseStorePassword", "DORIYA_RELEASE_STORE_PASSWORD")
val releaseKeyAlias = releaseProperty("doriyaReleaseKeyAlias", "DORIYA_RELEASE_KEY_ALIAS")
val releaseKeyPassword =
  releaseProperty("doriyaReleaseKeyPassword", "DORIYA_RELEASE_KEY_PASSWORD")
val releaseStore = releaseStoreFile?.let(::file)
val releaseSigningConfigured =
  releaseStore != null &&
    releaseStore.isFile &&
    releaseStorePassword != null &&
    releaseKeyAlias != null &&
    releaseKeyPassword != null

if (!releaseSigningConfigured) {
  logger.warn(
    "[android] Release signing is not configured. app-release.apk and " +
      "app-release.aab will be UNSIGNED. Set doriyaReleaseStoreFile/" +
      "doriyaReleaseStorePassword/doriyaReleaseKeyAlias/doriyaReleaseKeyPassword " +
      "or the matching DORIYA_RELEASE_* environment variables.",
  )
}

android {
  namespace = "com.doriyamedia.app"
  compileSdk = 37
  defaultConfig {
    applicationId = "com.doriyamedia.app"
    minSdk = 28
    targetSdk = 37
    versionCode = clientVersionCode
    versionName = clientVersionName
    buildConfigField("String", "CLIENT_VERSION", "\"$clientVersionName\"")
  }
  buildFeatures {
    compose = true
    buildConfig = true
  }
  signingConfigs {
    if (releaseSigningConfigured) {
      create("release") {
        storeFile = releaseStore
        storePassword = releaseStorePassword
        keyAlias = releaseKeyAlias
        keyPassword = releaseKeyPassword
      }
    }
  }
  buildTypes {
    debug {
      applicationIdSuffix = ".debug"
      versionNameSuffix = "-debug"
    }
    release {
      isMinifyEnabled = true
      isShrinkResources = true
      proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
      signingConfig = signingConfigs.findByName("release")
    }
  }
  compileOptions {
    sourceCompatibility = JavaVersion.VERSION_17
    targetCompatibility = JavaVersion.VERSION_17
  }
  packaging {
    resources {
      excludes += "/META-INF/{AL2.0,LGPL2.1}"
    }
  }
  lint {
    abortOnError = true
    checkReleaseBuilds = false
  }
  testOptions {
    unitTests.isReturnDefaultValues = true
  }
}

androidComponents {
  beforeVariants(selector().withBuildType("release")) { variant ->
    (variant as com.android.build.api.variant.HasUnitTestBuilder)
      .enableUnitTest = true
  }
}

kotlin {
  jvmToolchain(17)
}

dependencies {
  implementation(project(":core:network"))
  implementation(project(":core:security"))
  implementation(project(":feature:library"))
  implementation(project(":feature:player"))

  implementation(libs.androidx.core.ktx)
  implementation(libs.androidx.activity.compose)
  implementation(libs.androidx.browser)
  implementation(libs.androidx.lifecycle.runtime.ktx)
  implementation(libs.androidx.lifecycle.runtime.compose)
  implementation(libs.androidx.lifecycle.viewmodel.compose)
  implementation(libs.kotlinx.coroutines.android)
  implementation(libs.androidx.media3.session)

  implementation(platform(libs.androidx.compose.bom))
  implementation(libs.androidx.compose.ui)
  implementation(libs.androidx.compose.material3)
  implementation(libs.androidx.compose.ui.tooling.preview)
  debugImplementation(libs.androidx.compose.ui.tooling)
  debugImplementation(libs.androidx.compose.ui.test.manifest)

  testImplementation(libs.junit)
  testImplementation(libs.kotlinx.coroutines.test)
  testImplementation(libs.okhttp.mockwebserver)

  androidTestImplementation(platform(libs.androidx.compose.bom))
  androidTestImplementation(libs.androidx.test.core)
  androidTestImplementation(libs.androidx.test.ext.junit)
  androidTestImplementation(libs.androidx.test.runner)
  androidTestImplementation(libs.androidx.compose.ui.test.junit4)
}
