# Minification is disabled for the debug/CI build; keep JNI entry points
# stable if release minify is ever enabled.
-keepclassmembers class net.compuai.gbarust.NativeLib { *; }
