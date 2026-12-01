package sh.zeron.android.ui

import android.media.ExifInterface
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.zeron_core.CodeSpan
import uniffi.zeron_core.ColorRole
import uniffi.zeron_core.FileException

class FileViewerTest {
    @Test
    fun a_final_newline_does_not_make_an_empty_last_line() {
        assertEquals(listOf("a", "b"), fileLines("a\nb\n"))
        assertEquals(listOf("a", "b"), fileLines("a\nb"))
        assertEquals(listOf("a", "", "b", ""), fileLines("a\n\nb\n\n"))
        assertEquals(listOf(""), fileLines(""))
        assertEquals(listOf(""), fileLines("\n"))
    }

    @Test
    fun a_link_marks_its_lines_inside_the_file() {
        assertEquals(11..11, markedLines(12u, null, 100))
        assertEquals(11..19, markedLines(12u, 20u, 100))
        // A range past the end is cut at the last line.
        assertEquals(97..99, markedLines(98u, 500u, 100))
        // A backwards range marks the one line.
        assertEquals(11..11, markedLines(12u, 5u, 100))
    }

    @Test
    fun a_link_with_no_usable_line_marks_nothing() {
        assertNull(markedLines(null, null, 100))
        assertNull(markedLines(0u, null, 100))
        assertNull(markedLines(101u, null, 100))
        assertNull(markedLines(1u, null, 0))
    }

    @Test
    fun the_header_says_which_lines() {
        assertNull(lineLabel(null, null))
        assertEquals("line 12", lineLabel(12u, null))
        assertEquals("line 12", lineLabel(12u, 12u))
        assertEquals("lines 12–20", lineLabel(12u, 20u))
    }

    @Test
    fun spans_paint_their_stretch_of_the_line() {
        val paint = { role: ColorRole -> if (role == ColorRole.SYNTAX_KEYWORD) Color.Red else Color.Blue }
        val styled = styledLine("let x = 1", listOf(CodeSpan(0u, 3u, ColorRole.SYNTAX_KEYWORD), CodeSpan(8u, 9u, ColorRole.SYNTAX_NUMBER)), paint)
        assertEquals("let x = 1", styled.text)
        assertEquals(listOf(0 to 3, 8 to 9), styled.spanStyles.map { it.start to it.end })
        assertEquals(listOf(Color.Red, Color.Blue), styled.spanStyles.map { it.item.color })
    }

    @Test
    fun spans_outside_the_line_or_empty_are_dropped_not_crashed_on() {
        val paint = { _: ColorRole -> Color.Red }
        val styled = styledLine("ab", listOf(CodeSpan(1u, 9u, ColorRole.SYNTAX_STRING), CodeSpan(5u, 7u, ColorRole.SYNTAX_STRING), CodeSpan(1u, 1u, ColorRole.SYNTAX_STRING)), paint)
        assertEquals(listOf(1 to 2), styled.spanStyles.map { it.start to it.end })
        assertTrue(styledLine("ab", null, paint).spanStyles.isEmpty())
        assertTrue(styledLine("ab", emptyList(), paint).spanStyles.isEmpty())
    }

    @Test
    fun every_refusal_has_its_own_words() {
        val errors = listOf(
            FileException.NotFound(),
            FileException.TooLarge(),
            FileException.Blocked(),
            FileException.NetworkPath(),
            FileException.Offline(),
            FileException.NotAFile(),
            FileException.Unsupported(),
            FileException.Other("boom"),
        )
        val notices = errors.map { fileNotice(it) }
        assertEquals(errors.size, notices.map { it.title }.toSet().size)
        assertTrue(notices.all { it.detail.isNotBlank() })
    }

    @Test
    fun only_a_refusal_that_can_pass_offers_a_retry() {
        assertTrue(fileNotice(FileException.Offline()).retry)
        assertTrue(fileNotice(FileException.Other("boom")).retry)
        assertFalse(fileNotice(FileException.NotFound()).retry)
        assertFalse(fileNotice(FileException.TooLarge()).retry)
        assertFalse(fileNotice(FileException.Blocked()).retry)
        assertFalse(fileNotice(FileException.NotAFile()).retry)
    }

    @Test
    fun the_hosts_own_message_is_shown_for_other() {
        assertEquals("boom", fileNotice(FileException.Other("boom")).detail)
        assertEquals("Something went wrong.", fileNotice(FileException.Other("")).detail)
    }

    @Test
    fun short_lines_are_one_row_each_empty_ones_too() {
        assertEquals(listOf(FileRow(0, 0, 3), FileRow(1, 0, 0), FileRow(2, 0, 1)), fileRows(listOf("abc", "", "d"), chunk = 4))
        // Exactly one chunk long is still one row.
        assertEquals(listOf(FileRow(0, 0, 4)), fileRows(listOf("abcd"), chunk = 4))
    }

    @Test
    fun a_long_line_is_cut_into_rows_that_cover_it_exactly() {
        val rows = fileRows(listOf("ab", "x".repeat(10), "cd"), chunk = 4)
        assertEquals(
            listOf(FileRow(0, 0, 2), FileRow(1, 0, 4), FileRow(1, 4, 8), FileRow(1, 8, 10), FileRow(2, 0, 2)),
            rows,
        )
    }

    @Test
    fun a_cut_never_splits_a_surrogate_pair() {
        // "ab" + 😀 (two chars) + "cd": a cut after 3 chars would fall inside the pair.
        val line = "ab\uD83D\uDE00cd"
        val rows = fileRows(listOf(line), chunk = 3)
        assertEquals(listOf(FileRow(0, 0, 2), FileRow(0, 2, 5), FileRow(0, 5, 6)), rows)
        assertEquals(line, rows.joinToString("") { line.substring(it.from, it.to) })
    }

    @Test
    fun a_minified_file_stays_in_rows_the_list_can_lay_out() {
        val rows = fileRows(listOf("x".repeat(3_000_000)))
        assertTrue(rows.all { it.to - it.from <= ROW_CHARS })
        assertEquals(3_000_000, rows.sumOf { it.to - it.from })
    }

    @Test
    fun a_marked_line_is_found_at_its_first_row() {
        val rows = fileRows(listOf("a", "x".repeat(10), "b"), chunk = 4)
        assertEquals(0, rowIndexOfLine(rows, 0))
        assertEquals(1, rowIndexOfLine(rows, 1))
        assertEquals(4, rowIndexOfLine(rows, 2))
        assertEquals(0, rowIndexOfLine(rows, 9))
    }

    @Test
    fun a_row_takes_the_part_of_the_spans_inside_it_shifted_to_its_start() {
        val paint = { _: ColorRole -> Color.Red }
        val line = "let value = 1"
        val spans = listOf(CodeSpan(0u, 3u, ColorRole.SYNTAX_KEYWORD), CodeSpan(4u, 9u, ColorRole.SYNTAX_VARIABLE), CodeSpan(12u, 13u, ColorRole.SYNTAX_NUMBER))
        val row = styledSlice(line, 2, 10, spans, paint)
        assertEquals("t value ", row.text)
        // "let" keeps its last char, "value" sits at 2..7, the number is past the row.
        assertEquals(listOf(0 to 1, 2 to 7), row.spanStyles.map { it.start to it.end })
        assertEquals("let value = 1", styledSlice(line, 0, line.length, spans, paint).text)
    }

    @Test
    fun a_refusal_of_the_bytes_call_that_is_no_failure_reads_as_a_binary_file() {
        assertTrue(isBinaryNotice(FileException.Unsupported()))
        assertTrue(isBinaryNotice(FileException.Other("the file changed while it was being read")))
        assertFalse(isBinaryNotice(FileException.NotFound()))
        assertFalse(isBinaryNotice(FileException.TooLarge()))
        assertFalse(isBinaryNotice(FileException.Blocked()))
        assertFalse(isBinaryNotice(FileException.NetworkPath()))
        assertFalse(isBinaryNotice(FileException.Offline()))
        assertFalse(isBinaryNotice(FileException.NotAFile()))
    }

    @Test
    fun a_picture_that_fits_is_decoded_whole_a_larger_one_by_the_smallest_power_of_two_that_fits() {
        assertEquals(1, imageSampleSize(96, 64))
        assertEquals(1, imageSampleSize(3072, 100, maxSide = 3072))
        assertEquals(2, imageSampleSize(3073, 100, maxSide = 3072))
        assertEquals(2, imageSampleSize(100, 6144, maxSide = 3072))
        assertEquals(4, imageSampleSize(6145, 100, maxSide = 3072))
        // Either side counts, and a degenerate size never loops.
        assertEquals(8, imageSampleSize(1000, 8000, maxSide = 1000))
        assertEquals(1, imageSampleSize(0, 0))
    }

    @Test
    fun a_sampled_picture_never_exceeds_the_cap() {
        for (side in listOf(1, 4095, 4096, 4097, 12_000, 40_000)) {
            val sample = imageSampleSize(side, side / 2, maxSide = 4096)
            assertTrue((side + sample - 1) / sample <= 4096)
        }
    }

    @Test
    fun exif_turns_a_camera_picture_upright() {
        assertTrue(exifTransform(ExifInterface.ORIENTATION_NORMAL).isIdentity)
        assertTrue(exifTransform(ExifInterface.ORIENTATION_UNDEFINED).isIdentity)
        assertTrue(exifTransform(99).isIdentity)
        assertEquals(ExifTransform(90f, false), exifTransform(ExifInterface.ORIENTATION_ROTATE_90))
        assertEquals(ExifTransform(180f, false), exifTransform(ExifInterface.ORIENTATION_ROTATE_180))
        assertEquals(ExifTransform(-90f, false), exifTransform(ExifInterface.ORIENTATION_ROTATE_270))
        assertEquals(ExifTransform(0f, true), exifTransform(ExifInterface.ORIENTATION_FLIP_HORIZONTAL))
        assertEquals(ExifTransform(180f, true), exifTransform(ExifInterface.ORIENTATION_FLIP_VERTICAL))
        // The two that turn and mirror: rotate 90 either way, then mirror (as Glide does).
        assertEquals(ExifTransform(90f, true), exifTransform(ExifInterface.ORIENTATION_TRANSPOSE))
        assertEquals(ExifTransform(-90f, true), exifTransform(ExifInterface.ORIENTATION_TRANSVERSE))
    }

    @Test
    fun a_jpeg_and_a_webp_may_carry_an_exif_orientation_other_pictures_do_not() {
        assertTrue(hasExifOrientation("image/jpeg"))
        assertTrue(hasExifOrientation("image/webp"))
        assertFalse(hasExifOrientation("image/png"))
        assertFalse(hasExifOrientation("image/gif"))
        assertFalse(hasExifOrientation("application/octet-stream"))
    }

    @Test
    fun a_too_large_picture_by_name_gets_the_bytes_call_anything_else_keeps_its_refusal() {
        assertTrue(shouldTryBytes(FileException.TooLarge(), "/Users/me/DCIM/IMG_0001.JPG"))
        assertTrue(shouldTryBytes(FileException.TooLarge(), "a.png"))
        assertTrue(shouldTryBytes(FileException.TooLarge(), "a.b.jpeg"))
        assertTrue(shouldTryBytes(FileException.TooLarge(), "a.gif"))
        assertTrue(shouldTryBytes(FileException.TooLarge(), "a.WebP"))
        // Not a picture by its name: a large log or binary stays "too large".
        assertFalse(shouldTryBytes(FileException.TooLarge(), "target/debug/zeron"))
        assertFalse(shouldTryBytes(FileException.TooLarge(), "big.log"))
        assertFalse(shouldTryBytes(FileException.TooLarge(), "png"))
        assertFalse(shouldTryBytes(FileException.TooLarge(), "photo.png.bak"))
        assertFalse(shouldTryBytes(FileException.TooLarge(), "photo.svg"))
        // Only "too large" turns to the bytes call; every other refusal is final.
        assertFalse(shouldTryBytes(FileException.NotFound(), "a.png"))
        assertFalse(shouldTryBytes(FileException.Blocked(), "a.png"))
        assertFalse(shouldTryBytes(FileException.Offline(), "a.png"))
        assertFalse(shouldTryBytes(FileException.Other("boom"), "a.png"))
    }

    @Test
    fun a_picture_too_large_for_the_bytes_call_names_its_own_limit() {
        assertTrue(fileNotice(FileException.TooLarge()).detail.contains("8 MiB"))
        assertTrue(fileNotice(FileException.TooLarge(), fromBytes = true).detail.contains("10 MiB"))
        assertEquals(fileNotice(FileException.TooLarge()).title, fileNotice(FileException.TooLarge(), fromBytes = true).title)
        assertFalse(fileNotice(FileException.TooLarge(), fromBytes = true).retry)
    }

    private val screen = Size(1000f, 2000f)

    @Test
    fun a_picture_is_fitted_inside_the_screen_keeping_its_shape() {
        assertEquals(Size(1000f, 500f), fitSize(Size(200f, 100f), screen))
        assertEquals(Size(1000f, 2000f), fitSize(Size(50f, 100f), screen))
        assertEquals(Size.Zero, fitSize(Size(0f, 100f), screen))
        assertEquals(Size.Zero, fitSize(Size(10f, 10f), Size.Zero))
    }

    @Test
    fun a_picture_only_moves_as_far_as_it_overflows_the_screen() {
        assertEquals(0f, panLimit(500f, 1000f, 1f), 0f)
        assertEquals(0f, panLimit(500f, 1000f, 2f), 0f)
        assertEquals(500f, panLimit(1000f, 1000f, 2f), 0f)
        val fit = Size(1000f, 500f)
        // Zoomed 4x: 4000 x 2000 on a 1000 x 2000 screen: it moves sideways, not up or down.
        val zoomed = ZoomState(4f, Offset(9999f, 9999f)).clamped(fit, screen)
        assertEquals(4f, zoomed.scale, 0f)
        assertEquals(Offset(1500f, 0f), zoomed.offset)
    }

    @Test
    fun the_zoom_stays_between_fitted_and_the_most() {
        val fit = Size(1000f, 500f)
        assertEquals(MAX_ZOOM, ZoomState().zoomedAbout(Offset(500f, 1000f), Offset.Zero, 100f, fit, screen).scale, 0f)
        assertEquals(MIN_ZOOM, ZoomState(2f).zoomedAbout(Offset(500f, 1000f), Offset.Zero, 0.01f, fit, screen).scale, 0f)
        // Back at the fitted size the picture is centred again.
        assertEquals(Offset.Zero, ZoomState(2f, Offset(300f, 0f)).zoomedAbout(Offset(500f, 1000f), Offset.Zero, 0.01f, fit, screen).offset)
    }

    @Test
    fun a_pinch_keeps_the_point_under_the_fingers_in_place() {
        val fit = Size(1000f, 1000f)
        val container = Size(1000f, 1000f)
        val focus = Offset(800f, 300f)
        // The picture point under `focus` before: container-centre + offset + scale * (q - centre).
        val before = ZoomState()
        val after = before.zoomedAbout(focus, Offset.Zero, 2f, fit, container)
        assertEquals(2f, after.scale, 0f)
        val centre = Offset(500f, 500f)
        val q = (focus - centre - before.offset) / before.scale
        val shown = centre + after.offset + q * after.scale
        assertEquals(focus.x, shown.x, 1e-3f)
        assertEquals(focus.y, shown.y, 1e-3f)
    }

    @Test
    fun a_drag_moves_a_zoomed_picture_but_not_a_fitted_one() {
        val fit = Size(1000f, 1000f)
        val container = Size(1000f, 1000f)
        assertEquals(Offset.Zero, ZoomState().zoomedAbout(Offset(500f, 500f), Offset(40f, 40f), 1f, fit, container).offset)
        assertEquals(Offset(40f, -40f), ZoomState(2f).zoomedAbout(Offset(500f, 500f), Offset(40f, -40f), 1f, fit, container).offset)
    }

    @Test
    fun a_double_tap_zooms_in_on_the_tap_then_back_out() {
        val fit = Size(1000f, 1000f)
        val container = Size(1000f, 1000f)
        val zoomedIn = ZoomState().doubleTapped(Offset(900f, 500f), fit, container)
        assertEquals(DOUBLE_TAP_ZOOM, zoomedIn.scale, 0f)
        assertTrue(zoomedIn.offset.x < 0f)
        assertEquals(ZoomState(), zoomedIn.doubleTapped(Offset(100f, 100f), fit, container))
    }
}
