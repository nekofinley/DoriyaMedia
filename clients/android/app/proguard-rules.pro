# StoredSession is serialized reflectively by Gson. Keep its fields intact so
# an R8/minified build can still restore an encrypted session after upgrade.
-keep class com.doriyamedia.core.network.StoredSession { *; }
-keepattributes Signature
-keepattributes *Annotation*
-keepclassmembers,allowobfuscation class * {
  @com.google.gson.annotations.SerializedName <fields>;
}
-keep class com.google.gson.reflect.TypeToken { *; }
-keep class * extends com.google.gson.reflect.TypeToken

# MediaSessionService is instantiated by the framework from the manifest and
# must retain its no-argument constructor and service contract.
-keep class com.doriyamedia.app.PlaybackService { *; }
