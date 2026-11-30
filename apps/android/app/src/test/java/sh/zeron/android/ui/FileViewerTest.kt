package sh.zeron.android.ui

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
}
