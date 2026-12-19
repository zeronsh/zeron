package sh.zeron.android.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.text.selection.DisableSelection
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.withContext
import sh.zeron.android.R
import sh.zeron.android.design.GeistMono
import sh.zeron.android.design.LocalDarkTheme
import sh.zeron.android.design.TranscriptPalette
import sh.zeron.android.design.ZIcon
import sh.zeron.android.design.ZIcons
import uniffi.zeron_core.CodeSpan
import uniffi.zeron_core.ColorRole
import uniffi.zeron_core.CoreClient
import uniffi.zeron_core.FileException
import uniffi.zeron_core.LinkKind
import uniffi.zeron_core.highlightCode

private sealed interface FileLoad {
    data object Loading : FileLoad

    data class Text(
        val lines: List<String>,
        val rows: List<FileRow>,
        val spans: List<List<CodeSpan>>,
        val truncated: Boolean,
    ) : FileLoad

    data class Image(val bitmap: ImageBitmap, val name: String) : FileLoad

    data object Binary : FileLoad

    data class Failed(val notice: FileNotice) : FileLoad
}

internal data class FileNotice(val title: String, val detail: String, val retry: Boolean)

internal fun fileNotice(error: FileException, fromBytes: Boolean = false): FileNotice = when (error) {
    is FileException.NotFound ->
        FileNotice("File not found", "It may have been moved or deleted on the chat's computer.", retry = false)
    is FileException.TooLarge ->
        FileNotice(
            "File too large to preview",
            if (fromBytes) "Files over 10 MiB aren't sent to the phone." else "Files over 8 MiB aren't sent to the phone.",
            retry = false,
        )
    is FileException.Blocked ->
        FileNotice("Can't open this file", "The chat's computer doesn't share it.", retry = false)
    is FileException.NetworkPath ->
        FileNotice("Network files aren't opened", "This path is on a network share.", retry = false)
    is FileException.Offline ->
        FileNotice("Computer offline", "The chat's computer can't be reached. Try again when it's back online.", retry = true)
    is FileException.NotAFile ->
        FileNotice("Not a file", "This is a folder or a special file, so there's nothing to show.", retry = false)
    is FileException.Unsupported ->
        FileNotice("Update Zeron on the chat's computer", "Its version is too old to send this file.", retry = false)
    is FileException.Other ->
        FileNotice("Couldn't read the file", error.reason.ifBlank { "Something went wrong." }, retry = true)
}

internal fun fileLines(text: String): List<String> {
    val lines = text.split('\n')
    return if (lines.size > 1 && lines.last().isEmpty()) lines.dropLast(1) else lines
}

internal fun markedLines(line: UInt?, endLine: UInt?, count: Int): IntRange? {
    val first = line?.toLong() ?: return null
    if (first < 1 || first > count) return null
    val last = (endLine?.toLong() ?: first).coerceIn(first, count.toLong())
    return (first - 1).toInt()..(last - 1).toInt()
}

internal fun lineLabel(line: UInt?, endLine: UInt?): String? {
    if (line == null || line == 0u) return null
    return if (endLine != null && endLine > line) "lines $line–$endLine" else "line $line"
}

internal const val ROW_CHARS = 4096

internal data class FileRow(val line: Int, val from: Int, val to: Int)

internal fun fileRows(lines: List<String>, chunk: Int = ROW_CHARS): List<FileRow> {
    require(chunk >= 2) { "a row must hold a surrogate pair" }
    val rows = ArrayList<FileRow>(lines.size)
    lines.forEachIndexed { index, text ->
        var from = 0
        do {
            var to = minOf(text.length, from + chunk)
            if (to < text.length && text[to - 1].isHighSurrogate()) to--
            rows.add(FileRow(index, from, to))
            from = to
        } while (from < text.length)
    }
    return rows
}

internal fun rowIndexOfLine(rows: List<FileRow>, line: Int): Int = maxOf(0, rows.indexOfFirst { it.line >= line })

internal fun styledLine(line: String, spans: List<CodeSpan>?, paint: (ColorRole) -> Color): AnnotatedString =
    styledSlice(line, 0, line.length, spans, paint)

internal fun styledSlice(line: String, from: Int, to: Int, spans: List<CodeSpan>?, paint: (ColorRole) -> Color): AnnotatedString {
    val text = if (from == 0 && to == line.length) line else line.substring(from, to)
    if (spans.isNullOrEmpty()) return AnnotatedString(text)
    return buildAnnotatedString {
        append(text)
        for (span in spans) {
            if (span.end.toLong() <= from || span.start.toLong() >= to) continue
            val start = (span.start.toLong() - from).coerceIn(0L, text.length.toLong()).toInt()
            val end = (span.end.toLong() - from).coerceIn(start.toLong(), text.length.toLong()).toInt()
            if (end > start) addStyle(SpanStyle(color = paint(span.role)), start, end)
        }
    }
}

internal fun isBinaryNotice(error: FileException): Boolean =
    error is FileException.Unsupported || error is FileException.Other

private val PICTURE_EXTENSIONS = setOf("png", "jpg", "jpeg", "gif", "webp")

internal fun hasPictureExtension(name: String): Boolean =
    name.substringAfterLast('.', "").lowercase() in PICTURE_EXTENSIONS

internal fun shouldTryBytes(error: FileException, name: String): Boolean =
    error is FileException.TooLarge && hasPictureExtension(name)

private suspend fun readBinaryForViewer(core: CoreClient, chatId: String, link: LinkKind.File): FileLoad =
    try {
        val file = core.readFileBytes(chatId, link.path, link.outside)
        if (!file.isImage) {
            FileLoad.Binary
        } else {
            withContext(Dispatchers.Default) {
                ensureActive()
                decodeImage(file.bytes, file.mime, checkpoint = { ensureActive() })?.let { FileLoad.Image(it, file.name) } ?: FileLoad.Binary
            }
        }
    } catch (e: FileException) {
        if (isBinaryNotice(e)) FileLoad.Binary else FileLoad.Failed(fileNotice(e, fromBytes = true))
    }

private suspend fun readForViewer(core: CoreClient, chatId: String, link: LinkKind.File): FileLoad =
    try {
        val read = try {
            core.readFile(chatId, link.path, link.outside)
        } catch (e: FileException) {
            if (!shouldTryBytes(e, link.path)) throw e
            null
        }
        val text = read?.text
        if (read == null || read.binary || text == null) {
            readBinaryForViewer(core, chatId, link)
        } else {
            withContext(Dispatchers.Default) {
                val lines = fileLines(text)
                FileLoad.Text(lines, fileRows(lines), highlightCode(text, read.language), read.truncated)
            }
        }
    } catch (e: CancellationException) {
        throw e
    } catch (e: FileException) {
        FileLoad.Failed(fileNotice(e))
    } catch (e: Exception) {
        FileLoad.Failed(fileNotice(FileException.Other(e.message ?: "")))
    }

private const val LEAD_LINES = 3

@Composable
fun FileViewer(core: CoreClient, chatId: String, link: LinkKind.File, onDismiss: () -> Unit) {
    var attempt by remember { mutableIntStateOf(0) }
    var load by remember { mutableStateOf<FileLoad>(FileLoad.Loading) }
    LaunchedEffect(chatId, link.path, link.outside, attempt) {
        load = FileLoad.Loading
        load = readForViewer(core, chatId, link)
    }
    Dialog(onDismissRequest = onDismiss, properties = DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false)) {
        DialogSystemBars()
        Surface(Modifier.fillMaxSize().testTag("file-viewer"), color = MaterialTheme.colorScheme.background) {
            Column(Modifier.fillMaxSize().safeDrawingPadding()) {
                val label = (load as? FileLoad.Text)?.let { doc ->
                    markedLines(link.line, link.endLine, doc.lines.size)?.let { lineLabel((it.first + 1).toUInt(), (it.last + 1).toUInt()) }
                }
                ViewerHeader(link, label, onClose = onDismiss)
                when (val state = load) {
                    FileLoad.Loading -> Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) { CircularProgressIndicator() }
                    is FileLoad.Text -> CodeBody(state, link)
                    is FileLoad.Image -> ZoomableImage(
                        state.bitmap,
                        stringResource(R.string.file_viewer_image, state.name),
                        Modifier.testTag("file-viewer-image"),
                    )
                    FileLoad.Binary -> ViewerNotice(
                        FileNotice("No preview for this file", "It isn't text, so there's nothing to show here.", retry = false),
                        onRetry = {},
                    )
                    is FileLoad.Failed -> ViewerNotice(state.notice, onRetry = { attempt++ })
                }
            }
        }
    }
}

@Composable
private fun ViewerHeader(link: LinkKind.File, lines: String?, onClose: () -> Unit) {
    val clipboard = LocalClipboardManager.current
    val name = link.path.trimEnd('/').substringAfterLast('/').ifEmpty { link.path }
    val subtitle = listOfNotNull(link.path.takeIf { it != name }, lines).joinToString(" · ")
    Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
        TonalCircleButton(ZIcons.Close, "Close file", onClick = onClose, container = MaterialTheme.colorScheme.surfaceContainerHighest)
        Column(Modifier.weight(1f).padding(horizontal = 12.dp), horizontalAlignment = Alignment.CenterHorizontally) {
            Text(name, maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.titleMedium)
            if (subtitle.isNotEmpty()) {
                Text(
                    subtitle,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
        TonalCircleButton(
            ZIcons.Copy, "Copy path",
            onClick = { clipboard.setText(AnnotatedString(link.path)) },
            container = MaterialTheme.colorScheme.surfaceContainerHighest,
        )
    }
}

@Composable
private fun CodeBody(doc: FileLoad.Text, link: LinkKind.File) {
    val dark = LocalDarkTheme.current
    val scheme = MaterialTheme.colorScheme
    val palette = remember(scheme, dark) { TranscriptPalette(dark, scheme) }
    val marked = remember(doc, link.line, link.endLine) { markedLines(link.line, link.endLine, doc.lines.size) }
    val listState = rememberLazyListState(
        initialFirstVisibleItemIndex = marked?.let { maxOf(0, rowIndexOfLine(doc.rows, it.first) - LEAD_LINES) } ?: 0,
    )
    val digits = doc.lines.size.toString().length
    val numberWidth = with(LocalDensity.current) { (digits * 7.5f).sp.toDp() }
    val style = remember { TextStyle(fontFamily = GeistMono, fontSize = 12.sp, lineHeight = 18.sp) }
    val numberColor = Color(palette[ColorRole.TEXT_TERTIARY])
    val codeColor = Color(palette[ColorRole.CODE_TEXT])
    val markColor = scheme.primary.copy(alpha = 0.16f)
    Column(Modifier.fillMaxSize()) {
        if (doc.truncated) {
            Text(
                "Showing only the first part of this file",
                Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 6.dp),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        SelectionContainer(Modifier.weight(1f).fillMaxWidth().background(Color(palette[ColorRole.CODE_BACKGROUND]))) {
            LazyColumn(Modifier.fillMaxSize(), state = listState, contentPadding = PaddingValues(vertical = 8.dp)) {
                items(doc.rows) { row ->
                    val text = remember(row, doc.spans, palette) {
                        styledSlice(doc.lines[row.line], row.from, row.to, doc.spans.getOrNull(row.line)) { role -> Color(palette[role]) }
                    }
                    CodeLine(if (row.from == 0) "${row.line + 1}" else "", text, marked != null && row.line in marked, style, numberWidth, numberColor, codeColor, markColor)
                }
            }
        }
    }
}

@Composable
private fun CodeLine(number: String, text: AnnotatedString, marked: Boolean, style: TextStyle, numberWidth: Dp, numberColor: Color, codeColor: Color, markColor: Color) {
    Row(Modifier.fillMaxWidth().then(if (marked) Modifier.background(markColor) else Modifier)) {
        DisableSelection {
            Text(
                number,
                Modifier.padding(start = 12.dp, end = 10.dp).width(numberWidth),
                color = numberColor,
                textAlign = TextAlign.End,
                style = style,
            )
        }
        Text(text, Modifier.weight(1f).padding(end = 12.dp), color = codeColor, style = style)
    }
}

@Composable
private fun ViewerNotice(notice: FileNotice, onRetry: () -> Unit) {
    Column(
        Modifier.fillMaxSize().padding(32.dp).testTag("file-viewer-notice"),
        verticalArrangement = Arrangement.Center,
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        ZIcon(ZIcons.Warning, null, Modifier.size(32.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
        Text(notice.title, Modifier.padding(top = 12.dp), style = MaterialTheme.typography.titleMedium, textAlign = TextAlign.Center)
        Text(
            notice.detail,
            Modifier.padding(top = 4.dp),
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            textAlign = TextAlign.Center,
        )
        if (notice.retry) {
            FilledTonalButton(onClick = onRetry, modifier = Modifier.padding(top = 16.dp)) { Text("Try again") }
        }
    }
}
