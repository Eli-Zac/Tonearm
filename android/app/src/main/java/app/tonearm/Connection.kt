package app.tonearm

import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue

/**
 * Whether the phone can reach the internet, as Android sees it, kept up to
 * date. A page that failed to load for want of a connection loads again by
 * itself once this turns true.
 */
object Connection {
    var online by mutableStateOf(true)
        private set

    private var started = false

    fun start(context: Context) {
        if (started) return
        started = true
        val manager = context.getSystemService(ConnectivityManager::class.java) ?: return
        // The core plays a music video as its song when the video wouldn't
        // show, which on Wi-Fi only depends on the connection being metered.
        val core = (context.applicationContext as TonearmApp).core
        online = manager.getNetworkCapabilities(manager.activeNetwork)?.isUsable() ?: false
        core.setMetered(manager.isActiveNetworkMetered)
        runCatching {
            manager.registerDefaultNetworkCallback(object : ConnectivityManager.NetworkCallback() {
                override fun onCapabilitiesChanged(network: Network, capabilities: NetworkCapabilities) {
                    online = capabilities.isUsable()
                    core.setMetered(!capabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED))
                    core.setLinkSpeed(capabilities.linkDownstreamBandwidthKbps.coerceAtLeast(0).toUInt())
                }

                override fun onLost(network: Network) {
                    online = false
                }
            })
        }
    }

    private fun NetworkCapabilities.isUsable() =
        hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET) &&
            hasCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED)
}

/** Whether a failure's message says the network could not be reached. */
internal fun isNetworkFailure(message: String): Boolean {
    val m = message.lowercase()
    return listOf(
        "network error", "dns", "resolve", "timed out", "timeout", "unreachable",
        "connection refused", "connection reset", "could not reach", "couldn't reach",
        "no address associated", "failed to connect", "network is",
    ).any { it in m }
}
