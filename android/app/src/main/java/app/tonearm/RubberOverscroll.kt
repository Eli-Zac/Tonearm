/*
 * Rubber-band overscroll, adapted from Convx's IosOverscroll.kt (GPL-3.0):
 * https://github.com/cosmictaserdev-creator/Convx
 */
package app.tonearm

import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.TargetBasedAnimation
import androidx.compose.animation.core.VectorConverter
import androidx.compose.animation.core.spring
import androidx.compose.foundation.OverscrollEffect
import androidx.compose.foundation.OverscrollFactory
import androidx.compose.runtime.Composable
import androidx.compose.runtime.MutableFloatState
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.nestedscroll.NestedScrollSource
import androidx.compose.ui.layout.Measurable
import androidx.compose.ui.layout.MeasureResult
import androidx.compose.ui.layout.MeasureScope
import androidx.compose.ui.node.DelegatableNode
import androidx.compose.ui.node.LayoutModifierNode
import androidx.compose.ui.node.ModifierNodeElement
import androidx.compose.ui.node.TraversableNode
import androidx.compose.ui.node.findNearestAncestor
import androidx.compose.ui.platform.InspectorInfo
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.Velocity
import kotlinx.coroutines.Job
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.launch
import kotlin.math.abs
import kotlin.math.sign

// How hard the band resists: the higher, the sooner it stiffens. The
// Windows build's pull (src/overscroll.rs) uses the same curve.
private const val BAND = 0.55f
private const val MOST_SPEED = 10_000f
private const val FAST = 5_000f
private const val STIFF = 247f
private const val STIFF_FAST = 130f

/** How far a pull of [raw] shows, in a list [size] long. */
private fun band(raw: Float, size: Float): Float {
    val d = if (size > 0f) size else 2_000f
    return (1f - 1f / (abs(raw) * BAND / d + 1f)) * d / BAND * sign(raw)
}

/**
 * Dragging a list past its ends pulls it, giving less the further it goes;
 * let go, or flung into an end, it eases back without going past.
 */
private class RubberOverscroll : OverscrollEffect {
    private val pullX = mutableFloatStateOf(0f)
    private val pullY = mutableFloatStateOf(0f)
    private var width = 0f
    private var height = 0f
    // The ease back runs outside the list's own scrolling, so a finger
    // landing meanwhile stops it here and catches the list where it is.
    private var settling: List<Job> = emptyList()
    // Whether the finger's last move went into the stretch, the list already
    // at its end, rather than scrolling it.
    private var stretching = false

    private val pulled get() = pullX.floatValue != 0f || pullY.floatValue != 0f

    // Only a stretch the finger holds counts. While this is true the list
    // takes every touch to catch itself, so a tap during the ease back
    // never reached the row under it. A drag still catches the list.
    override val isInProgress: Boolean
        get() = pulled && settling.none { it.isActive }

    override fun applyToScroll(
        delta: Offset,
        source: NestedScrollSource,
        performScroll: (Offset) -> Offset,
    ): Offset {
        if (source == NestedScrollSource.UserInput) stop()
        // Back from a pull, the pull goes first, then the list scrolls.
        val paidX = pay(pullX, delta.x)
        val paidY = pay(pullY, delta.y)
        val rest = Offset(delta.x - paidX, delta.y - paidY)
        val used = performScroll(rest)
        val left = rest - used
        if (source == NestedScrollSource.UserInput && rest != Offset.Zero) stretching = left != Offset.Zero
        // Only the finger stretches; a fling's leftover comes back as speed
        // in applyToFling.
        var x = 0f
        var y = 0f
        if (source == NestedScrollSource.UserInput) {
            if (left.x != 0f) { pullX.floatValue += left.x; x = left.x }
            if (left.y != 0f) { pullY.floatValue += left.y; y = left.y }
        }
        return Offset(used.x + paidX + x, used.y + paidY + y)
    }

    override suspend fun applyToFling(velocity: Velocity, performFling: suspend (Velocity) -> Velocity) {
        val back = (pullX.floatValue != 0f && velocity.x * pullX.floatValue < 0f) ||
            (pullY.floatValue != 0f && velocity.y * pullY.floatValue < 0f)
        // Let go of a stretch, unless flicked back into the list, it
        // springs back at once: handed to the list's fling first, it stood
        // still a frame while the fling found it could go no further.
        // Otherwise the list flings, and a stretch left from a bounce the
        // finger caught eases away meanwhile.
        val left = if (stretching && pulled && !back) {
            velocity
        } else {
            if (pulled) springHome(Velocity.Zero)
            velocity - performFling(velocity)
        }
        // Not waited for: the list counts as scrolling until this returns.
        if (pulled || left != Velocity.Zero) springHome(left)
    }

    private fun springHome(speed: Velocity) {
        stop()
        if (!rubber.isAttached) return letGo()
        val since = System.nanoTime()
        settling = listOf(
            rubber.coroutineScope.launch { settle(pullX, speed.x, since) },
            rubber.coroutineScope.launch { settle(pullY, speed.y, since) },
        )
    }

    /** Back in place at once, when the list leaves the screen mid-ease. */
    private fun letGo() {
        stop()
        pullX.floatValue = 0f
        pullY.floatValue = 0f
    }

    private fun stop() {
        settling.forEach { it.cancel() }
        settling = emptyList()
    }

    private fun pay(pull: MutableFloatState, delta: Float): Float {
        val now = pull.floatValue
        if (now == 0f || delta == 0f || sign(now) == sign(delta)) return 0f
        val after = now + delta
        val next = if (sign(after) != sign(now)) 0f else after
        pull.floatValue = next
        return next - now
    }

    /** Springs [pull] home, timed from [since] (a [System.nanoTime]), so its
     *  first frame has already moved rather than showing where it started. */
    private suspend fun settle(pull: MutableFloatState, speed: Float, since: Long) {
        if (pull.floatValue == 0f && speed == 0f) return
        val v = speed.coerceIn(-MOST_SPEED, MOST_SPEED)
        val job = currentCoroutineContext()[Job]
        val spring = TargetBasedAnimation(
            animationSpec = spring(
                dampingRatio = Spring.DampingRatioNoBouncy,
                stiffness = if (abs(v) > FAST) STIFF_FAST else STIFF,
            ),
            typeConverter = Float.VectorConverter,
            initialValue = pull.floatValue,
            targetValue = 0f,
            initialVelocity = v,
        )
        do {
            val done = withFrameNanos { now ->
                val t = (now - since).coerceAtLeast(0L)
                // A frame already under way when a finger stops it leaves the drag be.
                if (job?.isActive != false) pull.floatValue = spring.getValueFromNanos(t)
                spring.isFinishedFromNanos(t)
            }
        } while (!done)
        if (job?.isActive != false) pull.floatValue = 0f
    }

    private val rubber = RubberNode(
        x = { band(pullX.floatValue, width) },
        y = { band(pullY.floatValue, height) },
        measured = { w, h -> width = w; height = h },
        gone = ::letGo,
    )
    override val node: DelegatableNode get() = rubber
}

private class RubberNode(
    private val x: () -> Float,
    private val y: () -> Float,
    private val measured: (Float, Float) -> Unit,
    private val gone: () -> Unit,
) : Modifier.Node(), LayoutModifierNode, TraversableNode {
    override val traverseKey: Any get() = RubberNode
    /** How far it is pulled down past its top, in pixels. */
    val down: Float get() = y().coerceAtLeast(0f)

    override fun onDetach() = gone()

    override fun MeasureScope.measure(measurable: Measurable, constraints: Constraints): MeasureResult {
        val placeable = measurable.measure(constraints)
        measured(
            (if (constraints.hasBoundedWidth) constraints.maxWidth else placeable.width).toFloat(),
            (if (constraints.hasBoundedHeight) constraints.maxHeight else placeable.height).toFloat(),
        )
        // Slid as a layer, between whole pixels, so the slow end of the ease
        // back glides rather than stepping a pixel at a time.
        return layout(placeable.width, placeable.height) {
            placeable.placeWithLayer(0, 0) {
                translationX = x()
                translationY = y()
            }
        }
    }

    /** What [staysPut] finds it by. */
    companion object
}

/**
 * Part of a list that stays where it is while the list is pulled down past
 * its top, the rest moving away from it: a page header's art.
 */
fun Modifier.staysPut(): Modifier = this then StaysPutElement

private object StaysPutElement : ModifierNodeElement<StaysPutNode>() {
    override fun create() = StaysPutNode()
    override fun update(node: StaysPutNode) {}
    override fun InspectorInfo.inspectableProperties() { name = "staysPut" }
    override fun equals(other: Any?) = other === this
    override fun hashCode() = 0
}

private class StaysPutNode : Modifier.Node(), LayoutModifierNode {
    private var list: RubberNode? = null
    override fun onAttach() { list = findNearestAncestor(RubberNode) as? RubberNode }
    override fun onDetach() { list = null }

    override fun MeasureScope.measure(measurable: Measurable, constraints: Constraints): MeasureResult {
        val placeable = measurable.measure(constraints)
        return layout(placeable.width, placeable.height) {
            placeable.placeWithLayer(0, 0) { translationY = -(list?.down ?: 0f) }
        }
    }
}

private object RubberFactory : OverscrollFactory {
    override fun createOverscrollEffect(): OverscrollEffect = RubberOverscroll()
    override fun equals(other: Any?): Boolean = other === this
    override fun hashCode(): Int = 0
}

/** The rubber band for every scrolling list under it. */
@Composable
fun rememberRubberOverscroll(): OverscrollFactory = remember { RubberFactory }
