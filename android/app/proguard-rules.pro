# Keep WebView JavascriptInterface methods
-keepclassmembers class * {
    @android.webkit.JavascriptInterface <methods>;
}

# Keep Plinth bridge class
-keep class studio.plinth.MainActivity$PlinthJsBridge { *; }
