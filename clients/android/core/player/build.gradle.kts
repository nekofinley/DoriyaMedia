plugins {
  alias(libs.plugins.android.library)
}

android {
  namespace = "com.doriyamedia.core.player"
  compileSdk = 37
  defaultConfig {
    minSdk = 28
  }
  compileOptions {
    sourceCompatibility = JavaVersion.VERSION_17
    targetCompatibility = JavaVersion.VERSION_17
  }
  testOptions {
    unitTests.isReturnDefaultValues = true
  }
  lint {
    abortOnError = true
    checkReleaseBuilds = false
  }
}

kotlin {
  jvmToolchain(17)
}

dependencies {
  api(libs.androidx.media3.exoplayer)
  api(libs.androidx.media3.ui)
  api(project(":core:network"))
  implementation(project(":core:security"))
  implementation(libs.androidx.media3.exoplayer.hls)
  implementation(libs.androidx.media3.extractor)
  implementation(libs.androidx.media3.datasource.okhttp)
  implementation(libs.okhttp)
  implementation(libs.kotlinx.coroutines.android)

  testImplementation(libs.junit)
  testImplementation(libs.kotlinx.coroutines.test)
  testImplementation(libs.okhttp.mockwebserver)
  testImplementation(libs.okhttp.tls)

  androidTestImplementation(libs.androidx.test.core)
  androidTestImplementation(libs.androidx.test.ext.junit)
  androidTestImplementation(libs.androidx.test.runner)
  androidTestImplementation(libs.okhttp.mockwebserver)
  androidTestImplementation(libs.okhttp.tls)
}
