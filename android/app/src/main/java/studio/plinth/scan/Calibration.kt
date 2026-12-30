package studio.plinth.scan

import java.util.Locale
import kotlin.math.abs

object Calibration {
    data class Lock(val scale: Double, val references: List<CaliperCalibration>) {
        val needsConfirmation get() = abs(scale - 1.0) > .15 + 1e-12 || references.any { abs(it.scale - 1) > .15 + 1e-12 }
        // V1 carries one span. Encode the fitted length on the longest measured baseline.
        val manifestReference get() = references.maxBy { it.measuredMm }.let {
            if (references.size == 1) it else it.copy(knownMm = it.measuredMm * scale, uncertaintyMm = null)
        }
    }
    fun fit(references: List<CaliperCalibration>): Lock {
        require(references.isNotEmpty())
        // Weighted least squares through the origin, using independent measurement uncertainties.
        var numerator = 0.0
        var denominator = 0.0
        for (r in references) {
            val sigma = r.uncertaintyMm ?: 1.0
            numerator += (r.knownMm / sigma) * (r.measuredMm / sigma)
            denominator += (r.measuredMm / sigma) * (r.measuredMm / sigma)
        }
        val scale = numerator / denominator
        require(scale.isFinite() && scale > 0)
        return Lock(scale, references.toList())
    }
    fun format(mm: Double, inches: Boolean = false) = if (inches)
        String.format(Locale.US, "%.3f in", mm / 25.4) else String.format(Locale.US, "%.2f mm", mm)
}
