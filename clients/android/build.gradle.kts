plugins {
  alias(libs.plugins.android.application) apply false
  alias(libs.plugins.android.library) apply false
  alias(libs.plugins.compose.compiler) apply false
}

val clientVersionCode =
  providers.gradleProperty("doriyaVersionCode").orNull
    ?.let { raw ->
      raw.toIntOrNull()?.takeIf { it >= 1 }
        ?: throw GradleException("doriyaVersionCode must be an integer >= 1.")
    }
    ?: 1
val clientVersionName =
  providers.gradleProperty("doriyaVersionName").orNull
    ?.takeIf { it.isNotBlank() }
    ?.also {
      require(it.matches(Regex("""\d+\.\d+\.\d+(?:[-+][A-Za-z0-9.-]+)?"""))) {
        "doriyaVersionName must look like 1.2.3 or 1.2.3-rc.1."
      }
    }
    ?: "0.1.0"

extra["doriyaClientVersionCode"] = clientVersionCode
extra["doriyaClientVersionName"] = clientVersionName
