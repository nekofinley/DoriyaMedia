plugins {
  alias(libs.plugins.android.library)
}

val clientVersionName = rootProject.extra["doriyaClientVersionName"] as String

android {
  namespace = "com.doriyamedia.core.network"
  compileSdk = 37
  defaultConfig {
    minSdk = 28
    buildConfigField("String", "CLIENT_VERSION", "\"$clientVersionName\"")
  }
  buildFeatures {
    buildConfig = true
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
  api(libs.okhttp)
  implementation(libs.gson)
  implementation(libs.kotlinx.coroutines.android)

  testImplementation(libs.junit)
  testImplementation(libs.kotlinx.coroutines.test)
  testImplementation(libs.okhttp.mockwebserver)
}
