package studio.plinth.scan

import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.File
import java.util.zip.ZipFile

/** What happens to a scan after capture: history, review choices, sending, and the underside pass. */
class ScanFlowTest {
    @get:Rule val temp = TemporaryFolder()
    private val identity = FloatArray(16) { if (it % 5 == 0) 1f else 0f }
    private val info = ScanInfo("test", "15", setOf("rgb"), ScanMode.OBJECT, BuildGoal.CLONE_MESH)

    /** A saved scan with only its surface preview: two voxels side by side, one metre in front. */
    private fun scan(): Pair<File, SavedScan> {
        val stage = temp.newFolder()
        val cloud = VoxelCloud()
        cloud.integrate(byteArrayOf(-24, 3, -24, 3), byteArrayOf(-1, -1), Intrinsics(2, 1, 100.0, 100.0, 0.0, 0.0), identity)
        cloud.writePreviewStl(File(stage, "f999999.stl"))
        val (lo, hi) = requireNotNull(cloud.extents())
        val margin = Vec3(VoxelCloud.STEP, VoxelCloud.STEP, VoxelCloud.STEP)
        val manifest = ScanManifest(info, Bounds(lo - margin, hi + margin), Vec3.DOWN,
            CoverageTracker().export(null, null), emptyList(), "f999999.stl")
        val dir = temp.newFolder()
        return dir to BundleWriter.write(manifest, stage, File(dir, info.captureId + ".zip"))
    }

    @Test fun libraryReadsDimensionsAndPreviewBackFromABundle() {
        val (dir, saved) = scan()
        val library = ScanLibrary(dir)
        val entry = library.list().single()
        assertEquals(saved.captureId, entry.id)
        assertEquals(10.0, entry.dimensionsMm.x, 1e-6)
        assertFalse(entry.sent)
        assertNull(entry.caliper)
        val (points, extents) = requireNotNull(library.points(entry.id))
        assertEquals(0, points.limit() % 7)
        assertTrue(points.limit() > 0)
        assertTrue(extents.second.x > extents.first.x)
        library.remember(entry.id, 42, Vec3(.01, .02, .03))
        assertEquals(42, library.load(entry.id)!!.percent)
        assertEquals(.02, library.load(entry.id)!!.dimensionsMm.y, 1e-12)
        library.delete(entry.id)
        assertTrue(library.list().isEmpty())
    }

    @Test fun reviewChoicesAreWrittenIntoTheBundleAndKeepItsAssets() {
        val (dir, saved) = scan()
        val library = ScanLibrary(dir)
        fun preview(file: File) = ZipFile(file).use { zip -> zip.getInputStream(zip.getEntry("f999999.stl")).readBytes() }
        val original = preview(saved.bundle)
        val span = CaliperCalibration(Vec3.ZERO, Vec3(.05, 0.0, 0.0), 51.0)
        val first = library.prepare(saved.captureId, BuildGoal.CLONE_CAD, "keep the bores", span, null)
        assertEquals(saved.captureId, first.captureId)
        val json = BundleWriter.readManifest(first.bundle)
        assertEquals("clone_cad", json.getString("buildGoal"))
        assertEquals("keep the bores", json.getString("prompt"))
        assertEquals(51.0, json.getJSONObject("caliper").getDouble("knownMm"), 0.0)
        assertArrayEquals(original, preview(first.bundle))
        assertEquals(1.02, library.load(first.captureId)!!.caliper!!.scale, 1e-9)

        // The same choices give the same bytes, so a resumed upload continues.
        library.sent(first)
        val again = library.prepare(saved.captureId, BuildGoal.CLONE_CAD, "keep the bores", span, null)
        assertEquals(first.sha256, again.sha256)
        assertEquals(first.captureId, again.captureId)

        // Other choices after sending travel as a new capture.
        val bounds = library.load(again.captureId)!!.bounds
        val other = library.prepare(again.captureId, BuildGoal.BUILD_AROUND, "a flange", null,
            Fit(listOf(bounds), .3, .2))
        assertNotEquals(again.captureId, other.captureId)
        assertFalse(again.bundle.exists())
        val entry = library.list().single()
        assertEquals(other.captureId, entry.id)
        assertEquals(.3, entry.clearanceMm!!, 0.0)
        assertNull(entry.caliper)
        assertFalse(entry.sent)
        assertEquals(other, BundleWriter.inspect(other.bundle))

        val back = library.prepare(other.captureId, BuildGoal.CLONE_MESH, "", null, null)
        assertFalse(BundleWriter.readManifest(back.bundle).has("fit"))
    }

    @Test fun undersideTurnsThePartInPlaceAndNudgesAsSeen() {
        val center = Vec3(.1, .05, -.3)
        fun placed(pose: OpticalPose, point: Vec3) = Underside.rotate(pose.xyzw, point) + pose.translation
        fun same(a: Vec3, b: Vec3) = assertEquals(0.0, (a - b).length(), 1e-9)
        // Camera toward +Z of the part: its right is +X, away is -Z.
        val flip = Underside(center, -90.0)
        same(Vec3(1.0, 0.0, 0.0), flip.right)
        same(Vec3(0.0, 0.0, -1.0), flip.away)
        for (proposal in listOf(flip, flip.copy(sideways = true), flip.turn(30.0))) {
            val pose = proposal.pose()
            same(center, placed(pose, center))
            // What was on top is now underneath.
            same(center - Vec3(0.0, .02, 0.0), placed(pose, center + Vec3(0.0, .02, 0.0)))
        }
        same(center + Vec3(.002, .004, 0.0), placed(flip.nudge(rightMm = 2.0, upMm = 4.0).pose(), center))
        // A turn about up moves a point on the flip axis around the centre, by that angle.
        val moved = placed(flip.turn(90.0).pose(), center + flip.right * .01) - center
        assertEquals(.01, moved.length(), 1e-9)
        assertEquals(0.0, moved.dot(flip.right), 1e-9)
    }

    @Test fun radarBinsAndHeadingFollowRecordedViews() {
        val tracker = CoverageTracker()
        assertEquals(2 * CoverageTracker.VIEWS, tracker.status(0.0).bins.size)
        val (azimuth, elevation) = CoverageTracker.angles(Vec3(0.0, 0.0, -1.0))
        assertEquals(90.0, azimuth, 1e-9)
        assertEquals(0.0, elevation, 1e-9)
        tracker.record(azimuth, elevation)
        val bins = tracker.status(0.0).bins
        assertTrue(bins[9])
        assertEquals(1, bins.count { it })
        tracker.record(azimuth, -30.0, true)
        assertTrue(tracker.status(0.0, true).bins[CoverageTracker.VIEWS + 9])
        tracker.record(azimuth, -55.0, true)
        assertTrue(tracker.status(0.0, true).bins[CoverageTracker.VIEWS + 36 + 4])
    }

    @Test fun sendingPhasesAndUploadLinks() {
        assertEquals(SendPhase.UPLOAD, SendState.phaseOf("validation", 16))
        assertEquals(SendPhase.FUSION, SendState.phaseOf("reconstruction", 20))
        assertEquals(SendPhase.CLEANUP, SendState.phaseOf("preview", 55))
        assertEquals(SendPhase.AUDIT, SendState.phaseOf("audit", 80))
        assertEquals(SendPhase.FUSION, SendState.phaseOf("something new", 30))
        val secret = "x".repeat(43)
        assertEquals("scan.example", ScanTarget.Link.read(" https://scan.example/upload#scan=$secret ")!!.label)
        assertNull(ScanTarget.Link.read("http://192.168.1.2:7337/#pair=abc"))
        assertNull(ScanTarget.Link.read("not a link"))
    }

    @Test fun footprintIsLongestSideFirstAndHeightIsUp() {
        assertEquals("80.0 × 40.0 × 12.3 mm", ScanLibrary.line(Vec3(40.0, 12.34, 80.0), false))
        assertEquals("1.00 × 1.00 × 2.00 in", ScanLibrary.line(Vec3(25.4, 50.8, 25.4), true))
    }
}
