# Keep kotlinx.serialization serializers, companions, sealed hierarchies, and protocol/store DTOs.
-keepattributes *Annotation*, InnerClasses, Signature, EnclosingMethod
-dontnote kotlinx.serialization.AnnotationsKt
-keepclassmembers class kotlinx.serialization.json.** { *** Companion; }
-keepclasseswithmembers class kotlinx.serialization.json.** { kotlinx.serialization.KSerializer serializer(...); }
-keep,includedescriptorclasses class com.naituw.humaninloop.**$$serializer { *; }
-keepclassmembers class com.naituw.humaninloop.** { *** Companion; }
-keepclasseswithmembers class com.naituw.humaninloop.** { kotlinx.serialization.KSerializer serializer(...); }
-keep class com.naituw.humaninloop.**$Companion { kotlinx.serialization.KSerializer serializer(...); }
-keep @kotlinx.serialization.Serializable class com.naituw.humaninloop.** { *; }
-keepclassmembers enum com.naituw.humaninloop.** {
    public static **[] values();
    public static ** valueOf(java.lang.String);
}

# BouncyCastle lightweight crypto pulls optional desktop/JCA classes not present on Android.
-dontwarn org.bouncycastle.**
