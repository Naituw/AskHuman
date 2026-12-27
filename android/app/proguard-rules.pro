# Keep kotlinx.serialization serializers and protocol DTOs.
-keepattributes *Annotation*, InnerClasses
-dontnote kotlinx.serialization.AnnotationsKt
-keepclassmembers class kotlinx.serialization.json.** { *** Companion; }
-keepclasseswithmembers class kotlinx.serialization.json.** { kotlinx.serialization.KSerializer serializer(...); }
-keep,includedescriptorclasses class com.naituw.humaninloop.**$$serializer { *; }
-keepclassmembers class com.naituw.humaninloop.** { *** Companion; }
-keepclasseswithmembers class com.naituw.humaninloop.** { kotlinx.serialization.KSerializer serializer(...); }
