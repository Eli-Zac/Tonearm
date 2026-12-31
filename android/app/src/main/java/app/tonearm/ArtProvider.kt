package app.tonearm

import android.content.ContentProvider
import android.content.ContentValues
import android.database.Cursor
import android.net.Uri
import android.os.ParcelFileDescriptor
import java.io.File
import java.io.FileNotFoundException
import java.net.HttpURLConnection
import java.net.URL
import java.security.MessageDigest
import uniffi.tonearm_android.goneCover

/**
 * Covers for Android Auto. The car's screen reads art only through a
 * content URI, not from the web, so this fetches a cover once, keeps it in
 * the cache folder, and hands the car the file. It serves only covers:
 * YouTube Music's and Spotify's image hosts, Tonearm Mixes' on our site, and
 * the ones on the phone, saved with downloads or drawn for the mixes.
 */
class ArtProvider : ContentProvider() {
    override fun onCreate() = true

    override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor {
        val context = context ?: throw FileNotFoundException("not ready")
        // A Party's pictures, drawn here rather than fetched.
        if (uri.path in PARTY_PATHS) {
            return ParcelFileDescriptor.open(PartyArt.file(context, uri), ParcelFileDescriptor.MODE_READ_ONLY)
        }
        val source = uri.getQueryParameter("u") ?: throw FileNotFoundException("no cover")
        return ParcelFileDescriptor.open(file(context, source), ParcelFileDescriptor.MODE_READ_ONLY)
    }

    override fun getType(uri: Uri) = if (uri.path in PARTY_PATHS) "image/png" else "image/jpeg"
    override fun query(uri: Uri, projection: Array<out String>?, selection: String?, args: Array<out String>?, sort: String?): Cursor? = null
    override fun insert(uri: Uri, values: ContentValues?): Uri? = null
    override fun delete(uri: Uri, selection: String?, args: Array<out String>?) = 0
    override fun update(uri: Uri, values: ContentValues?, selection: String?, args: Array<out String>?) = 0

    companion object {
        private const val AUTHORITY = "app.tonearm.art"
        private const val VERSION = "3"
        private val HOSTS = listOf("googleusercontent.com", "ggpht.com", "ytimg.com", "music.youtube.com", "gstatic.com", "scdn.co", "spotifycdn.com")

        /** Where our site keeps the mixes' covers with no photos. */
        private const val MIXES = "https://tonearm.eli-zac.dev/dj/"

        private val PARTY_PATHS = setOf("/party-qr", "/avatar", "/tile")

        /** The cover's file if it is on disk already, without the network. */
        fun cached(context: android.content.Context, source: String): File? =
            if (onPhone(source) != null) {
                runCatching { local(context, source) }.getOrNull()
            } else {
                val name = MessageDigest.getInstance("SHA-1").digest(source.toByteArray()).joinToString("") { "%02x".format(it) }
                File(File(context.cacheDir, "art"), "$name.jpg").takeIf { it.isFile }
            }

        /** The cover's file, fetched the first time it is asked for. */
        private fun fetch(link: String, folder: File): File {
            val url = runCatching { URL(link) }.getOrNull() ?: throw FileNotFoundException("bad link")
            val ours = link.startsWith(MIXES) && ".." !in link
            if (!ours && (url.protocol != "https" || HOSTS.none { url.host == it || url.host.endsWith(".$it") })) {
                android.util.Log.w("Tonearm", "art: not a cover host: ${url.host}")
                throw FileNotFoundException("not a cover host")
            }
            val name = MessageDigest.getInstance("SHA-1").digest(link.toByteArray()).joinToString("") { "%02x".format(it) }
            val file = File(folder, "$name.jpg")
            if (file.isFile) return file
            folder.mkdirs()
            val connection = url.openConnection() as HttpURLConnection
            connection.connectTimeout = 10_000
            connection.readTimeout = 15_000
            try {
                if (connection.responseCode != 200) throw FileNotFoundException("cover: ${connection.responseCode}")
                // One file per fetch: the car and the session's bitmap loader can
                // ask for the same cover at once, and must not write the same file.
                val part = File.createTempFile(name, ".part", folder)
                try {
                  connection.inputStream.use { input ->
                    part.outputStream().use { output ->
                        // Covers are small; nothing bigger is kept.
                        val buffer = ByteArray(16 * 1024)
                        var total = 0
                        while (true) {
                            val n = input.read(buffer)
                            if (n < 0) break
                            total += n
                            if (total > 4 * 1024 * 1024) throw FileNotFoundException("cover too big")
                            output.write(buffer, 0, n)
                        }
                    }
                  }
                  if (!part.renameTo(file)) throw FileNotFoundException("cover not kept")
                } finally {
                    part.delete()
                }
            } finally {
                connection.disconnect()
            }
            trim(folder)
            return file
        }

        /** Keeps the cache of covers to a few hundred, oldest gone first. */
        private fun trim(folder: File) {
            val files = folder.listFiles { f -> f.extension == "jpg" } ?: return
            if (files.size <= 600) return
            files.sortedBy { it.lastModified() }.take(files.size - 500).forEach { it.delete() }
        }


        /** A Party's QR code, for the car's join tile. */
        fun partyQr(code: String): Uri = party("party-qr", "c", code)

        /** A round picture with a name's first letter, for a member, in their
         *  colour (ARGB). */
        fun avatar(name: String, colour: UInt): Uri =
            party("avatar", "n", name).buildUpon().appendQueryParameter("c", colour.toString()).build()

        /** One of the app's icons on a tile, for the car: "members" or "end". */
        fun tile(icon: String): Uri = party("tile", "i", icon)

        private fun party(path: String, key: String, value: String): Uri =
            Uri.Builder().scheme("content").authority(AUTHORITY).path(path)
                .appendQueryParameter("v", VERSION).appendQueryParameter(key, value).build()

        /** A cover's file on disk: one already on the phone, or a link fetched
         *  once and kept. Blocks on the network, so not for the main thread. */
        fun file(context: android.content.Context, source: String): File {
            if (onPhone(source) == null) return fetch(source, File(context.cacheDir, "art"))
            // One that went with its removed download comes from the web.
            return local(context, source) ?: goneCover(source)?.let { fetch(it, File(context.cacheDir, "art")) }
                ?: throw FileNotFoundException("not a cover")
        }

        /** The path of a cover on the phone; null for a link. */
        private fun onPhone(source: String): String? = source.removePrefix("file:").takeIf { it.startsWith("/") }

        /** That cover's file: only from the app's own folder, a download's or
         *  one drawn for a mix. */
        private fun local(context: android.content.Context, source: String): File? =
            onPhone(source)?.let { File(it).canonicalFile }?.takeIf {
                val home = context.filesDir.canonicalFile
                it.isFile && (it.extension == "jpg" && it.startsWith(home) || it.extension == "png" && it.startsWith(File(home, "data/dj")))
            }

        /** The link or file path inside one of this provider's cover addresses;
         *  anything else comes back as it is. The reverse of [uri]. */
        fun source(art: Uri?): String? {
            if (art == null) return null
            if (art.scheme == "content" && art.authority == AUTHORITY) return art.getQueryParameter("u")
            return art.toString()
        }

        /** The car's and the watch's way to a cover: a link or a file on the phone. */
        fun uri(art: String?): Uri? {
            if (art.isNullOrEmpty()) return null
            // The version is part of the address: Android Auto remembers a cover
            // that failed by its address, so a fix to how covers are served
            // bumps it.
            return Uri.Builder().scheme("content").authority(AUTHORITY).path("art")
                .appendQueryParameter("v", VERSION).appendQueryParameter("u", art).build()
        }
    }
}
