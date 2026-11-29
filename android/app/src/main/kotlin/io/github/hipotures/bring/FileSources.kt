package io.github.hipotures.bring

import android.content.ContentResolver
import android.net.Uri
import android.provider.MediaStore
import io.github.hipotures.bring.ffi.SourceLookup

/**
 * Where a file came from. Android records, for every photo, video and
 * download, the app that created it (MediaStore `OWNER_PACKAGE_NAME`): a
 * picture saved from X is owned by `com.twitter.android`. The Rust engine
 * asks right before uploading a file, and the answer travels to the Ring and
 * every other device. The web page (`crates/bring-moon/web/app.js`, `SOURCES`)
 * keeps the same list of names.
 */
object FileSources {
    private val NAMES = mapOf(
        "com.twitter.android" to "X (Twitter)",
        "com.instagram.android" to "Instagram",
        "com.facebook.katana" to "Facebook",
        "com.facebook.orca" to "Messenger",
        "com.whatsapp" to "WhatsApp",
        "org.telegram.messenger" to "Telegram",
        "org.thoughtcrime.securesms" to "Signal",
        "com.discord" to "Discord",
        "com.reddit.frontpage" to "Reddit",
        "com.zhiliaoapp.musically" to "TikTok",
        "com.snapchat.android" to "Snapchat",
        "com.google.android.youtube" to "YouTube",
        "com.android.chrome" to "Chrome",
        "org.mozilla.firefox" to "Firefox",
        "com.sec.android.app.sbrowser" to "Samsung Internet",
        "com.android.providers.downloads" to "Downloads",
        "com.android.providers.downloads.ui" to "Downloads",
        "com.google.android.apps.docs" to "Google Drive",
        "com.openai.chatgpt" to "ChatGPT",
        "dji.mimo" to "DJI Mimo",
        "com.sec.android.app.voicenote" to "Voice Recorder",
        "com.sec.android.app.camera" to "Camera",
        "com.google.android.GoogleCamera" to "Camera",
        "com.samsung.android.app.smartcapture" to "Screenshot",
        "com.android.systemui" to "Screenshot",
        "com.google.android.apps.photos" to "Google Photos",
    )

    private val HOSTS = listOf(
        "twimg.com" to "X (Twitter)", "x.com" to "X (Twitter)", "twitter.com" to "X (Twitter)",
        "cdninstagram.com" to "Instagram", "instagram.com" to "Instagram",
        "fbcdn.net" to "Facebook", "redd.it" to "Reddit", "reddit.com" to "Reddit",
        "youtube.com" to "YouTube", "googlevideo.com" to "YouTube",
    )

    /** A readable name: "X (Twitter)", "Camera", a web host, or the package itself. */
    fun label(source: String): String {
        if ("://" in source) {
            val host = runCatching { Uri.parse(source).host }.getOrNull().orEmpty().removePrefix("www.")
            return HOSTS.firstOrNull { (h, _) -> host == h || host.endsWith(".$h") }?.second ?: host.ifEmpty { source }
        }
        return NAMES[source] ?: source
    }

    /** The app that created the file at [path], per MediaStore; null when unknown. */
    fun ownerOf(cr: ContentResolver, path: String): String? = runCatching {
        cr.query(
            MediaStore.Files.getContentUri(MediaStore.VOLUME_EXTERNAL),
            arrayOf(MediaStore.MediaColumns.OWNER_PACKAGE_NAME),
            "${MediaStore.MediaColumns.DATA} = ?",
            arrayOf(path),
            null,
        )?.use { c -> if (c.moveToFirst()) c.getString(0) else null }
    }.getOrNull()?.takeIf { it.isNotBlank() }

    /**
     * Where a shared item came from: its MediaStore owner when it is a
     * MediaStore item, else the app that shared it ([referrer], e.g.
     * `android-app://com.twitter.android`).
     */
    fun ofShared(cr: ContentResolver, uri: Uri, referrer: Uri?, self: String): String? {
        if (uri.authority == MediaStore.AUTHORITY) {
            runCatching {
                cr.query(uri, arrayOf(MediaStore.MediaColumns.OWNER_PACKAGE_NAME), null, null, null)
                    ?.use { c -> if (c.moveToFirst()) c.getString(0) else null }
            }.getOrNull()?.takeIf { it.isNotBlank() }?.let { return it }
        }
        val pkg = referrer?.takeIf { it.scheme == "android-app" }?.host
        return pkg?.takeIf { it != self && it != "android" && !it.startsWith("com.android.intentresolver") }
    }

    /** What the engine calls before each upload. */
    class Lookup(private val cr: ContentResolver) : SourceLookup {
        override fun sourceOf(localPath: String): String? = ownerOf(cr, localPath)
    }
}
